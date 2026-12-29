//! Effet réactif logiciel du clavier, Snap Tap logiciel et crochet clavier bas niveau.
//!
//! Un crochet clavier bas niveau (WH_KEYBOARD_LL) observe les appuis. Il sert à trois choses :
//! - **Réactif** : chaque touche du clavier (matrice 5 × 15) s'allume, une couleur aléatoire à
//!   chaque nouvel appui (ou une couleur fixe au choix) ; plus on martèle une touche, plus elle
//!   monte jusqu'à 100 % et plus elle diffuse sa couleur sur les touches voisines, comme une
//!   **heatmap** (propagation croissante jusqu'à deux touches de distance), puis tout s'éteint.
//! - **Snap Tap logiciel** : quand deux touches opposées (A/D, positions physiques) sont tenues
//!   en même temps, la première est relâchée dès que la seconde est enfoncée (dernier appui
//!   prioritaire), et les relâchements devenus inutiles sont avalés.
//! - **Macros** : pendant un enregistrement, les touches sont avalées et transmises au fil
//!   d'enregistrement ; le raccourci de lecture d'une macro ne fuit jamais vers l'application active.
//!
//! Les touches sont repérées par leur CODE SCAN physique (set 1), pas par leur code virtuel :
//! le rendu est donc identique sur tous les claviers du monde (AZERTY, QWERTY, QWERTZ…).
//! Le rendu est envoyé au clavier uniquement quand l'image change (aucune écriture au repos).

use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const ROWS: usize = 5;
pub const COLS: usize = 15;
/// Cadence de rendu (~25 images/s), uniquement pendant qu'une touche est allumée.
pub const FRAME_INTERVAL: Duration = Duration::from_millis(40);

/// Image complète : une couleur RGB par LED de la matrice.
pub type Frame = [[(u8, u8, u8); COLS]; ROWS];

/// Appui ou relâchement d'une touche, tel que vu par le crochet clavier.
#[derive(Debug, Clone, Copy)]
pub struct KeyEvent {
    /// Code scan physique (set 1).
    pub scan: u32,
    /// Touche « étendue » (Ctrl droit, AltGr, Win, Menu, flèches…).
    pub extended: bool,
    pub down: bool,
    /// Code virtuel Windows (sert aux raccourcis de macros).
    pub vk: u16,
    /// Événement fabriqué par l'application elle-même (SendInput d'une macro) : ignoré partout.
    pub injected: bool,
}

/// Réglages du mode réactif : vitesse de montée / retombée (1 à 4), force du halo (0 à 100 %),
/// couleurs aléatoires (une teinte par appui) ou couleur fixe `rgb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReactiveTune {
    pub speed: u8,
    pub bloom: u8,
    pub random: bool,
    pub rgb: (u8, u8, u8),
}

impl Default for ReactiveTune {
    fn default() -> Self {
        Self { speed: 2, bloom: 70, random: true, rgb: (0x44, 0xD6, 0x2C) }
    }
}

impl ReactiveTune {
    /// Multiplicateur appliqué aux vitesses de montée et de retombée.
    pub fn speed_mul(&self) -> f32 {
        match self.speed {
            0 | 1 => 0.65,
            2 => 1.0,
            3 => 1.55,
            _ => 2.3,
        }
    }

    /// Couleur fixe (0..1) utilisée quand les couleurs aléatoires sont désactivées.
    pub fn fixed_color(&self) -> (f32, f32, f32) {
        (self.rgb.0 as f32 / 255.0, self.rgb.1 as f32 / 255.0, self.rgb.2 as f32 / 255.0)
    }
}

/// Position (ligne, colonne) de la LED d'une touche dans la matrice (5 × 15), à partir de son
/// code scan physique (set 1) et du drapeau « touche étendue ».
/// None = touche sans LED (F1–F12, pavé, flèches, Fn droite…) ou inconnue.
pub fn cell_of(scan: u32, extended: bool) -> Option<(usize, usize)> {
    if extended {
        return match scan as u8 {
            0x1D => Some((4, 14)), // Ctrl droit
            0x38 => Some((4, 11)), // Alt Gr
            0x5B => Some((4, 2)),  // Windows gauche
            0x5D => Some((4, 13)), // Menu
            _ => None,
        };
    }
    let sc = scan as u8;
    let rc = match sc {
        0x01 => (0, 1),
        0x02..=0x0B => (0, 2 + (sc - 0x02)),
        0x0C => (0, 12),
        0x0D => (0, 13),
        0x0E => (0, 14),
        0x0F => (1, 1),
        0x10..=0x19 => (1, 2 + (sc - 0x10)),
        0x1A => (1, 12),
        0x1B => (1, 13),
        0x1C => (2, 14),
        0x1D => (4, 1),
        0x1E..=0x26 => (2, 2 + (sc - 0x1E)),
        0x27 => (2, 11),
        0x28 => (2, 12),
        0x29 => (2, 13),
        0x2A => (3, 1),
        0x2B => (1, 14),
        0x2C..=0x32 => (3, 3 + (sc - 0x2C)),
        0x33 => (3, 10),
        0x34 => (3, 11),
        0x35 => (3, 12),
        0x36 => (3, 14),
        0x56 => (3, 2),
        0x38 => (4, 3),
        0x39 => (4, 7),
        0x3A => (2, 1),
        _ => return None,
    };
    Some((rc.0 as usize, rc.1 as usize))
}

/// Code scan (non étendu) de la LED (ligne, colonne) : l'opération inverse de `cell_of`.
/// None pour les colonnes sans touche simple (par exemple Ctrl droit, qui est une touche étendue).
pub fn scan_of_cell(r: usize, c: usize) -> Option<u16> {
    (0u32..=0x60).find(|&sc| cell_of(sc, false) == Some((r, c))).map(|sc| sc as u16)
}

/// Construit une image fixe (5 × 15) à partir de couleurs par touche (code scan non étendu et
/// couleur RGB), pour les profils RGB par jeu. Les touches non citées restent éteintes.
pub fn frame_from_keys(keys: &[(u16, [u8; 3])]) -> Frame {
    let mut frame = [[(0u8, 0u8, 0u8); COLS]; ROWS];
    for &(scan, rgb) in keys {
        if let Some((r, c)) = cell_of(scan as u32, false) {
            frame[r][c] = (rgb[0], rgb[1], rgb[2]);
        }
    }
    frame
}

// ---- Snap Tap logiciel : machine à états (dernier appui prioritaire) ----

/// Touches proposées par défaut au Snap Tap : positions physiques de A (0x1E) et D (0x20),
/// c'est-à-dire les touches Q / D d'un clavier AZERTY (gauche / droite en ZQSD) ou A / D
/// d'un clavier QWERTY. L'utilisateur peut y ajouter jusqu'à SNAP_MAX - 2 autres touches.
pub const SNAP_SCANS_DEFAULT: [u16; 2] = [0x1E, 0x20];
/// Nombre maximal de touches surveillées par le Snap Tap.
pub const SNAP_MAX: usize = 8;

/// Ce que le crochet doit faire d'un appui après l'avoir confié à la machine Snap Tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapAction {
    /// Transmettre la touche normalement.
    Pass,
    /// Avaler l'événement (relâchement déjà effectué, ou répétition d'une touche relâchée).
    Swallow,
    /// Transmettre l'appui et relâcher d'abord la touche active (indice de la touche à relâcher).
    ReleaseOther(usize),
    /// La touche `usize` est toujours tenue physiquement mais avait été relâchée par le logiciel :
    /// la réenclencher (renvoyer son appui) juste après avoir laissé passer ce relâchement.
    PressOther(usize),
}

/// État du Snap Tap : présence physique des touches, touches déjà relâchées par le logiciel et
/// pile des touches tenues, de la plus ancienne à la plus récente.
///
/// Règle : entre toutes les touches surveillées, la dernière enfoncée est la seule active. Quand
/// on la relâche alors que d'autres touches surveillées sont toujours tenues, la plus récente de
/// celles-ci reprend immédiatement la main (réenclenchement), sans qu'il faille la relâcher puis
/// la ré-appuyer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapState {
    pub phys: [bool; SNAP_MAX],
    pub suppressed: [bool; SNAP_MAX],
    /// Pile des touches physiquement tenues (la dernière est la touche active).
    stack: [usize; SNAP_MAX],
    len: usize,
}

impl Default for SnapState {
    fn default() -> Self {
        Self { phys: [false; SNAP_MAX], suppressed: [false; SNAP_MAX], stack: [0; SNAP_MAX], len: 0 }
    }
}

impl SnapState {
    /// Traite un événement physique (non injecté) sur la touche `idx` (0 à SNAP_MAX - 1).
    pub fn on_key(&mut self, idx: usize, down: bool) -> SnapAction {
        if idx >= SNAP_MAX {
            return SnapAction::Pass;
        }
        if down {
            if self.phys[idx] {
                // Répétition automatique : ignorée si la touche a été relâchée par le logiciel.
                return if self.suppressed[idx] { SnapAction::Swallow } else { SnapAction::Pass };
            }
            // Touche active précédente = sommet de la pile (s'il y en a une).
            let prev = if self.len > 0 { Some(self.stack[self.len - 1]) } else { None };
            self.phys[idx] = true;
            self.stack[self.len] = idx;
            self.len += 1;
            match prev {
                Some(other) => {
                    self.suppressed[other] = true;
                    SnapAction::ReleaseOther(other)
                }
                None => SnapAction::Pass,
            }
        } else {
            if !self.phys[idx] {
                return SnapAction::Pass;
            }
            self.phys[idx] = false;
            // Retire la touche de la pile des touches tenues.
            if let Some(pos) = self.stack[..self.len].iter().position(|&k| k == idx) {
                self.stack.copy_within(pos + 1..self.len, pos);
                self.len -= 1;
                self.stack[self.len] = 0;
            }
            if self.suppressed[idx] {
                // La touche avait déjà été relâchée par le logiciel : ce relâchement est sans objet.
                self.suppressed[idx] = false;
                SnapAction::Swallow
            } else if self.len > 0 {
                // La touche active est relâchée : la plus récente des touches encore tenues reprend la main.
                let next = self.stack[self.len - 1];
                self.suppressed[next] = false;
                SnapAction::PressOther(next)
            } else {
                SnapAction::Pass
            }
        }
    }

    /// Oublie tout (Snap Tap désactivé) : les prochains relâchements repasseront normalement.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

// ---- Crochet clavier (installé une seule fois, sur son propre thread) ----

static KEY_TX: OnceLock<Mutex<Sender<KeyEvent>>> = OnceLock::new();
static KEY_RX: Mutex<Option<Receiver<KeyEvent>>> = Mutex::new(None);
static HOOK_STARTED: OnceLock<()> = OnceLock::new();

#[cfg(windows)]
mod hook {
    use super::{KEY_RX, KEY_TX, KeyEvent, SNAP_MAX, SnapAction, SnapState};
    use crate::macros::HOTKEYS;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
    use std::sync::mpsc::channel;
    use std::sync::Mutex;
    use std::thread;

    /// Vrai quand le crochet clavier est bien installé auprès de Windows.
    pub static HOOK_OK: AtomicBool = AtomicBool::new(false);
    /// Snap Tap logiciel actif.
    static SNAP_ON: AtomicBool = AtomicBool::new(false);
    /// Touches surveillées par le Snap Tap : codes scan (non étendus) et nombre de touches.
    /// Lu sous verrou par le crochet à chaque appui.
    struct SnapKeys {
        scans: [u16; SNAP_MAX],
        n: usize,
    }
    static SNAP_KEYS: Mutex<SnapKeys> =
        Mutex::new(SnapKeys { scans: [0x1E, 0x20, 0, 0, 0, 0, 0, 0], n: 2 });
    static SNAP: Mutex<SnapState> = Mutex::new(SnapState { phys: [false; SNAP_MAX], suppressed: [false; SNAP_MAX], stack: [0; SNAP_MAX], len: 0 });
    /// Enregistrement de macro en cours : toutes les touches sont avalées et transmises.
    static RECORDING: AtomicBool = AtomicBool::new(false);
    /// Touches physiquement tenues pendant l'enregistrement (pour filtrer les répétitions).
    static REC_DOWN: Mutex<[bool; 64]> = Mutex::new([false; 64]);
    /// Raccourcis de lecture de macros à avaler : bit i = HOTKEYS[i] (F6–F12), 0 = aucun.
    static HOTKEY_MASK: AtomicU8 = AtomicU8::new(0);
    /// Marque des événements injectés par l'application (en plus du drapeau « injected » de Windows).
    const INJECT_MAGIC: usize = 0x5252_5354;

    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, SendInput,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, MSG,
        SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    /// Fabrique et injecte un événement clavier (code scan uniquement, comme un vrai clavier).
    pub fn inject(scan: u16, extended: bool, down: bool) {
        let mut flags: u32 = KEYEVENTF_SCANCODE;
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !down {
            flags |= KEYEVENTF_KEYUP;
        }
        let mut input: INPUT = unsafe { std::mem::zeroed() };
        input.r#type = INPUT_KEYBOARD;
        input.Anonymous.ki = KEYBDINPUT {
            wVk: 0,
            wScan: scan,
            dwFlags: flags,
            time: 0,
            dwExtraInfo: INJECT_MAGIC,
        };
        unsafe {
            SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
        }
    }

    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let down = match wparam as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
                WM_KEYUP | WM_SYSKEYUP => Some(false),
                _ => None,
            };
            if let Some(down) = down {
                let kb = unsafe { *(lparam as *const KBDLLHOOKSTRUCT) };
                let flags = kb.flags;
                // Événements fabriqués par l'application (Snap Tap, macros) : on les laisse passer
                // sans les réinterpréter (sinon boucle infinie).
                if (flags & LLKHF_INJECTED) == 0 {
                    let scan = kb.scanCode;
                    let extended = (flags & LLKHF_EXTENDED) != 0;
                    let recording = RECORDING.load(Ordering::Relaxed);
                    let ev = if recording {
                        // Pendant un enregistrement : seuls les vrais appuis / relâchements comptent.
                        if let Ok(mut rec) = REC_DOWN.lock() {
                            let slot = if extended { 32 + (scan & 31) as usize } else { (scan & 31) as usize };
                            let was = rec[slot];
                            if down && was {
                                None // répétition automatique : ignorée
                            } else {
                                rec[slot] = down;
                                Some(KeyEvent { scan, extended, down, vk: kb.vkCode as u16, injected: false })
                            }
                        } else {
                            Some(KeyEvent { scan, extended, down, vk: kb.vkCode as u16, injected: false })
                        }
                    } else {
                        Some(KeyEvent { scan, extended, down, vk: kb.vkCode as u16, injected: false })
                    };
                    if let Some(ev) = ev {
                        if let Some(tx) = KEY_TX.get() {
                            if let Ok(tx) = tx.lock() {
                                let _ = tx.send(ev);
                            }
                        }
                    }
                    if recording {
                        // Les touches ne doivent pas s'écrire dans la fenêtre active pendant l'enregistrement.
                        return 1;
                    }
                    // Raccourci de lecture d'une macro : avalé pour ne pas fuir vers l'application active.
                    let mask = HOTKEY_MASK.load(Ordering::Relaxed);
                    if mask != 0 && !extended {
                        if let Some(i) = HOTKEYS.iter().position(|(s, _)| *s == scan as u16) {
                            if mask & (1 << i) != 0 {
                                return 1;
                            }
                        }
                    }
                    // Snap Tap : les touches choisies par l'utilisateur (deux par défaut, jusqu'à SNAP_MAX).
                    if SNAP_ON.load(Ordering::Relaxed) && !extended {
                        // Recherche de la touche dans la liste courante, puis application de la règle
                        // (les verrous sont relâchés avant d'injecter, jamais injecter en tenant un verrou).
                        let mut action: Option<SnapAction> = None;
                        let mut scans = [0u16; SNAP_MAX];
                        if let Ok(keys) = SNAP_KEYS.lock() {
                            scans = keys.scans;
                            if let Some(idx) = keys.scans[..keys.n].iter().position(|&s| s == scan as u16) {
                                if let Ok(mut st) = SNAP.lock() {
                                    action = Some(st.on_key(idx, down));
                                }
                            }
                        }
                        match action {
                            None | Some(SnapAction::Pass) => {}
                            Some(SnapAction::Swallow) => return 1,
                            Some(SnapAction::ReleaseOther(other)) => {
                                // Relâche la touche active avant de laisser passer le nouvel appui.
                                inject(scans[other], false, false);
                            }
                            Some(SnapAction::PressOther(other)) => {
                                // Réenclenche la touche encore tenue, juste après avoir laissé passer
                                // le relâchement de la touche active.
                                inject(scans[other], false, true);
                            }
                        }
                    }
                }
            }
        }
        unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
    }

    fn hook_thread() {
        let hook: HHOOK = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), GetModuleHandleW(ptr::null()), 0) };
        if hook.is_null() {
            return;
        }
        HOOK_OK.store(true, Ordering::SeqCst);
        // Boucle de messages : Windows exige qu'elle tourne pour appeler le crochet.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {}
        unsafe { UnhookWindowsHookEx(hook) };
    }

    pub fn start() {
        let (tx, rx) = channel();
        let _ = KEY_TX.set(std::sync::Mutex::new(tx));
        if let Ok(mut slot) = KEY_RX.lock() {
            *slot = Some(rx);
        }
        let _ = thread::Builder::new().name("razer-rust-clavier".into()).spawn(hook_thread);
    }

    /// Active ou coupe le Snap Tap et retient les touches (codes scan) à surveiller.
    /// L'état repart de zéro : aucune touche n'est considérée comme tenue au moment du changement.
    pub fn set_snap(on: bool, scans: &[u16]) {
        let mut n = 0usize;
        if let Ok(mut keys) = SNAP_KEYS.lock() {
            keys.scans = [0; SNAP_MAX];
            for &s in scans {
                if s != 0 && n < SNAP_MAX && !keys.scans[..n].contains(&s) {
                    keys.scans[n] = s;
                    n += 1;
                }
            }
            keys.n = n;
        }
        SNAP_ON.store(on && n > 0, Ordering::Relaxed);
        if let Ok(mut st) = SNAP.lock() {
            st.reset();
        }
    }

    pub fn set_recording(on: bool) {
        if on {
            if let Ok(mut rec) = REC_DOWN.lock() {
                *rec = [false; 64];
            }
        }
        RECORDING.store(on, Ordering::Relaxed);
    }

    pub fn set_hotkeys(mask: u8) {
        HOTKEY_MASK.store(mask, Ordering::Relaxed);
    }
}

/// Installe le crochet clavier (une seule fois). Sans effet hors Windows.
pub fn start_hook() {
    HOOK_STARTED.get_or_init(|| {
        #[cfg(windows)]
        hook::start();
    });
}

/// Récupère le flux d'appuis (un seul propriétaire : le thread de fond).
pub fn take_receiver() -> Option<Receiver<KeyEvent>> {
    KEY_RX.lock().ok().and_then(|mut slot| slot.take())
}

/// Vrai si le crochet clavier a pu être installé.
pub fn hook_installed() -> bool {
    #[cfg(windows)]
    {
        hook::HOOK_OK.load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Active ou coupe le Snap Tap logiciel sur les touches choisies (codes scan du clavier, non
/// étendus : par exemple [0x1E, 0x20] pour les positions physiques de A et D ; jusqu'à SNAP_MAX).
pub fn set_snap_tap(on: bool, scans: &[u16]) {
    #[cfg(windows)]
    hook::set_snap(on, scans);
    #[cfg(not(windows))]
    let _ = (on, scans);
}

/// Active ou coupe l'enregistrement de macro (les touches sont alors avalées).
pub fn set_recording(on: bool) {
    #[cfg(windows)]
    hook::set_recording(on);
    #[cfg(not(windows))]
    let _ = on;
}

/// Raccourcis de lecture de macros à avaler (masque : bit i = HOTKEYS[i], 0 = aucun).
pub fn set_macro_hotkeys(mask: u8) {
    #[cfg(windows)]
    hook::set_hotkeys(mask);
    #[cfg(not(windows))]
    let _ = mask;
}

/// Injecte un événement clavier (lecture d'une macro).
pub fn inject_key(scan: u16, extended: bool, down: bool) {
    #[cfg(windows)]
    hook::inject(scan, extended, down);
    #[cfg(not(windows))]
    let _ = (scan, extended, down);
}

// ---- Session réactive ----

/// Gain d'intensité par nouvel appui : la montée est progressive (environ 24 % par appui ;
/// il faut 4 à 5 appuis rapides, ou une touche tenue un moment, pour atteindre 100 %).
const PRESS_GAIN: f32 = 0.24;
/// Montée par seconde quand la touche reste enfoncée (douce : environ 2 secondes pour 100 %).
const HOLD_RATE: f32 = 0.55;
/// Retombée par seconde après relâchement (douce elle aussi, pour que le halo s'éteigne en fondu).
const DECAY_RATE: f32 = 0.65;
/// Seuil en dessous duquel une touche ne diffuse pas de halo.
const HALO_THRESHOLD: f32 = 0.08;

/// Voisinage de la heatmap : (déplacement ligne, déplacement colonne, poids à 100 %).
/// Les touches voisines (côté, diagonale, puis deux pas) s'allument d'autant plus que la
/// touche frappée est chaude.
const HALO_KERNEL: [(i32, i32, f32); 20] = [
    (-1, 0, 0.50),
    (1, 0, 0.50),
    (0, -1, 0.50),
    (0, 1, 0.50),
    (-1, -1, 0.24),
    (-1, 1, 0.24),
    (1, -1, 0.24),
    (1, 1, 0.24),
    (-2, 0, 0.16),
    (2, 0, 0.16),
    (0, -2, 0.16),
    (0, 2, 0.16),
    (-2, -1, 0.07),
    (-2, 1, 0.07),
    (2, -1, 0.07),
    (2, 1, 0.07),
    (-1, -2, 0.07),
    (-1, 2, 0.07),
    (1, -2, 0.07),
    (1, 2, 0.07),
];

#[derive(Clone, Copy)]
struct Cell {
    held: bool,
    /// Intensité 0..1 de la touche elle-même.
    level: f32,
    /// Couleur de base (0..1), tirée au premier appui (aléatoire ou fixe) et gardée tant que la touche reste allumée.
    color: (f32, f32, f32),
}

pub struct Reactive {
    cells: Vec<Cell>,
    rng: u64,
    last: Frame,
    last_tick: Option<Instant>,
    /// Vrai une fois l'effet « image personnalisée » envoyé au clavier.
    pub custom_sent: bool,
}

impl Reactive {
    pub fn new() -> Self {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x1234_5678)
            ^ 0x9E37_79B9_7F4A_7C15;
        Self {
            cells: vec![Cell { held: false, level: 0.0, color: (1.0, 1.0, 1.0) }; ROWS * COLS],
            rng: seed | 1,
            last: [[(0, 0, 0); COLS]; ROWS],
            last_tick: None,
            custom_sent: false,
        }
    }

    fn next_unit(&mut self) -> f32 {
        // Générateur xorshift : rapide, sans dépendance.
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        ((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / ((1u32 << 24) as f32)
    }

    /// Un appui : +0,40 d'intensité (spam → 100 %), nouvelle couleur si la touche était éteinte
    /// (teinte aléatoire, ou couleur fixe choisie). Un relâchement : la touche retombe doucement.
    pub fn on_key(&mut self, ev: KeyEvent, tune: ReactiveTune) {
        if ev.injected {
            return;
        }
        let Some((r, c)) = cell_of(ev.scan, ev.extended) else { return };
        if ev.down {
            if self.cells[r * COLS + c].held {
                return; // répétition automatique d'une touche déjà tenue : on ne compte pas
            }
            // Nouvelle couleur seulement si la touche n'est plus allumée (le halo garde la même teinte).
            if self.cells[r * COLS + c].level <= 0.03 {
                self.cells[r * COLS + c].color = if tune.random {
                    let hue = self.next_unit();
                    // Légère variation de saturation pour que deux appuis ne se ressemblent jamais.
                    let sat = 0.72 + 0.28 * self.next_unit();
                    hsv_to_rgb(hue, sat, 1.0)
                } else {
                    tune.fixed_color()
                };
            }
            let cell = &mut self.cells[r * COLS + c];
            cell.held = true;
            cell.level = (cell.level + PRESS_GAIN).min(1.0);
        } else {
            self.cells[r * COLS + c].held = false;
        }
    }

    /// Fait avancer l'animation. Renvoie l'image à envoyer seulement si elle a changé.
    pub fn tick(&mut self, now: Instant, tune: ReactiveTune) -> Option<Frame> {
        let dt = match self.last_tick {
            Some(t) => now.duration_since(t).as_secs_f32().clamp(0.0, 0.25),
            None => 0.0,
        };
        self.last_tick = Some(now);
        let mul = tune.speed_mul();

        // 1) Niveau de chaque touche.
        for cell in self.cells.iter_mut() {
            if cell.held {
                if cell.level < 1.0 {
                    cell.level = (cell.level + dt * HOLD_RATE * mul).min(1.0);
                }
            } else if cell.level > 0.0 {
                cell.level = (cell.level - dt * DECAY_RATE * mul).max(0.0);
            }
        }

        // 2) Rendu : couleur propre de la touche + heatmap additive des voisines allumées.
        let mut out = [[(0.0f32, 0.0f32, 0.0f32); COLS]; ROWS];
        for r in 0..ROWS {
            for c in 0..COLS {
                let cell = &self.cells[r * COLS + c];
                if cell.level > 0.0 {
                    out[r][c] = (cell.color.0 * cell.level, cell.color.1 * cell.level, cell.color.2 * cell.level);
                }
            }
        }
        let bloom = tune.bloom.min(100) as f32 / 100.0;
        if bloom > 0.0 {
            for r in 0..ROWS {
                for c in 0..COLS {
                    let src = &self.cells[r * COLS + c];
                    if src.level <= HALO_THRESHOLD {
                        continue;
                    }
                    // Courbe : sous 8 % rien, puis montée régulière jusqu'à 100 % (la chaleur gagne les voisines).
                    let t = (src.level - HALO_THRESHOLD) / (1.0 - HALO_THRESHOLD);
                    let strength = t * bloom;
                    for &(dr, dc, w) in HALO_KERNEL.iter() {
                        let nr = r as i32 + dr;
                        let nc = c as i32 + dc;
                        if nr < 0 || nc < 0 || nr >= ROWS as i32 || nc >= COLS as i32 {
                            continue;
                        }
                        let k = w * strength;
                        let dst = &mut out[nr as usize][nc as usize];
                        dst.0 += src.color.0 * k;
                        dst.1 += src.color.1 * k;
                        dst.2 += src.color.2 * k;
                    }
                }
            }
        }

        // 3) Conversion en octets + détection de changement.
        let mut changed = false;
        let mut frame: Frame = [[(0, 0, 0); COLS]; ROWS];
        for r in 0..ROWS {
            for c in 0..COLS {
                let (rr, gg, bb) = out[r][c];
                let rgb = (
                    (rr * 255.0).round().clamp(0.0, 255.0) as u8,
                    (gg * 255.0).round().clamp(0.0, 255.0) as u8,
                    (bb * 255.0).round().clamp(0.0, 255.0) as u8,
                );
                frame[r][c] = rgb;
                if rgb != self.last[r][c] {
                    changed = true;
                }
            }
        }
        if !changed {
            return None;
        }
        self.last = frame;
        Some(frame)
    }
}

/// Conversion teinte/saturation/valeur → RGB (0..1).
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = (h.fract() + 1.0).fract() * 6.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i.rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(scan: u32, extended: bool, down: bool) -> KeyEvent {
        KeyEvent { scan, extended, down, vk: 0, injected: false }
    }

    fn luma(rgb: (u8, u8, u8)) -> u32 {
        rgb.0 as u32 + rgb.1 as u32 + rgb.2 as u32
    }

    #[test]
    fn scancodes_physiques() {
        // Code scan physique (set 1), pas la lettre imprimée : 0x10 est la position du « Q » QWERTY,
        // qui porte la lettre « A » sur un clavier AZERTY (matrice ligne 1, col 2).
        assert_eq!(cell_of(0x10, false), Some((1, 2)));
        // 0x1E est la position du « A » QWERTY, qui porte la lettre « Q » en AZERTY (ligne 2, col 2).
        assert_eq!(cell_of(0x1E, false), Some((2, 2)));
        // Ponctuation propre à l'AZERTY : « ) » (0x29) et « <> » (0x56).
        assert_eq!(cell_of(0x29, false), Some((2, 13)));
        assert_eq!(cell_of(0x56, false), Some((3, 2)));
        assert_eq!(cell_of(0x39, false), Some((4, 7)));
        assert_eq!(cell_of(0x1D, true), Some((4, 14)));
        assert_eq!(cell_of(0x3B, false), None);
    }

    #[test]
    fn heatmap_qui_monte_avec_les_appuis() {
        let mut r = Reactive::new();
        let t0 = Instant::now();
        let press = key(0x1E, false, true);
        let release = key(0x1E, false, false);
        // Couleur fixe blanche : la mesure de luminosité (somme R+G+B) ne dépend pas du tirage
        // aléatoire de la teinte (les couleurs aléatoires sont vérifiées par le test suivant).
        let tune = ReactiveTune { speed: 2, bloom: 80, random: false, rgb: (255, 255, 255) };
        let mut frame = [[(0, 0, 0); COLS]; ROWS];
        let mut neighbour_after_1 = 0;
        let mut self_after_1 = 0;
        for i in 0..3 {
            r.on_key(press, tune);
            frame = r.tick(t0 + Duration::from_millis(40 * (i * 2 + 1)), tune).unwrap();
            r.on_key(release, tune);
            frame = r.tick(t0 + Duration::from_millis(40 * (i * 2 + 2)), tune).unwrap();
            if i == 0 {
                neighbour_after_1 = luma(frame[2][3]);
                self_after_1 = luma(frame[2][2]);
            }
        }
        // La montée est progressive : un seul appui ne sature pas la touche (environ 24 %),
        // et après 3 appuis elle est déjà bien chaude sans être au maximum.
        assert!((120..300).contains(&self_after_1), "premier appui trop lumineux ou trop sombre : {self_after_1}");
        let l3 = luma(frame[2][2]);
        assert!((430..640).contains(&l3), "après 3 appuis, luminosité inattendue : {l3}");
        // La voisine directe (2,3) s'allume et devient plus lumineuse à mesure qu'on martèle.
        let neighbour_after_3 = luma(frame[2][3]);
        assert!(neighbour_after_1 > 20, "halo absent après 1 appui ({neighbour_after_1})");
        assert!(neighbour_after_3 > neighbour_after_1, "halo non croissant ({neighbour_after_1} -> {neighbour_after_3})");
        // La diagonale (3,3) et le deuxième pas (2,4) reçoivent aussi de la lumière.
        assert!(luma(frame[3][3]) > 10, "diagonale éteinte");
        assert!(luma(frame[2][4]) > 10, "deuxième pas éteint");
        // Une touche éloignée reste éteinte.
        assert_eq!(frame[0][14], (0, 0, 0));
        // Tout finit par s'éteindre : la touche frappée, puis ses voisines.
        let mut off_at = None;
        for k in 0..60 {
            if let Some(f) = r.tick(t0 + Duration::from_millis(700 + 100 * k), tune) {
                if f[2][2] == (0, 0, 0) && luma(f[2][3]) == 0 && luma(f[3][3]) == 0 {
                    off_at = Some(k);
                    break;
                }
            }
        }
        assert!(off_at.is_some(), "la touche et ses voisines ne s'éteignent pas");
        // Une fois tout éteint, plus aucune image n'est envoyée (rien à changer).
        assert!(r.tick(t0 + Duration::from_secs(30), tune).is_none());
    }

    #[test]
    fn couleurs_aleatoires_ou_fixes() {
        let t0 = Instant::now();
        let press = key(0x1E, false, true);
        // Couleur fixe : la touche prend exactement la couleur demandée.
        let fixed = ReactiveTune { speed: 2, bloom: 0, random: false, rgb: (0xFF, 0x00, 0x80) };
        let mut r = Reactive::new();
        r.on_key(press, fixed);
        let mut f = r.tick(t0, fixed).unwrap();
        // À l'appui, la touche démarre à 24 % de sa couleur (elle monte ensuite tant qu'on la tient).
        assert_eq!(f[2][2], (61, 0, 31));
        for k in 1..10 {
            if let Some(next) = r.tick(t0 + Duration::from_millis(250 * k), fixed) {
                f = next;
            }
        }
        // Touche maintenue : elle atteint exactement la couleur fixe demandée.
        assert_eq!(f[2][2], (0xFF, 0x00, 0x80));
        // Couleurs aléatoires : deux appuis successifs sur deux touches n'ont pas la même teinte.
        let random = ReactiveTune { speed: 2, bloom: 0, random: true, rgb: (255, 255, 255) };
        let mut r = Reactive::new();
        r.on_key(press, random);
        r.on_key(key(0x20, false, true), random);
        let f = r.tick(t0, random).unwrap();
        let (a, b) = (f[2][2], f[2][4]);
        assert_ne!(a, b, "deux touches devraient avoir des teintes différentes");
        assert_ne!(a, (255, 255, 255), "la couleur devrait être aléatoire, pas la couleur fixe");
    }

    #[test]
    fn snap_tap_dernier_appui_prioritaire() {
        let mut s = SnapState::default();
        // A enfoncé : passe.
        assert_eq!(s.on_key(0, true), SnapAction::Pass);
        // D enfoncé pendant que A est tenu : D passe, A est relâché.
        assert_eq!(s.on_key(1, true), SnapAction::ReleaseOther(0));
        // Répétition de D : passe (D reste la touche active).
        assert_eq!(s.on_key(1, true), SnapAction::Pass);
        // Relâchement physique de A (déjà relâché) : avalé.
        assert_eq!(s.on_key(0, false), SnapAction::Swallow);
        // A ré-appuyé pendant que D est tenu : A passe, D est relâché.
        assert_eq!(s.on_key(0, true), SnapAction::ReleaseOther(1));
        // Relâchement de D : avalé ; relâchement de A : passe.
        assert_eq!(s.on_key(1, false), SnapAction::Swallow);
        assert_eq!(s.on_key(0, false), SnapAction::Pass);
        // État revenu au repos.
        assert_eq!(s, SnapState::default());

        // Réenclenchement : Q tenu, puis D appuyé (Q relâché), puis D relâché sans avoir lâché Q.
        assert_eq!(s.on_key(0, true), SnapAction::Pass);
        assert_eq!(s.on_key(1, true), SnapAction::ReleaseOther(0));
        // Relâcher D réenclenche Q, toujours tenu.
        assert_eq!(s.on_key(1, false), SnapAction::PressOther(0));
        assert_eq!(s.phys[..2], [true, false]);
        assert_eq!(s.suppressed[..2], [false, false]);
        // Q redevient la touche active : une répétition de Q passe.
        assert_eq!(s.on_key(0, true), SnapAction::Pass);
        // D ré-appuyé : Q est de nouveau relâché.
        assert_eq!(s.on_key(1, true), SnapAction::ReleaseOther(0));
        // Q relâché physiquement pendant que D est tenu : avalé, D reste active et se relâche normalement.
        assert_eq!(s.on_key(0, false), SnapAction::Swallow);
        assert_eq!(s.on_key(1, false), SnapAction::Pass);
        // Relâcher D quand Q a déjà été relâché physiquement : simple passage, pas de réenclenchement.
        assert_eq!(s.on_key(0, true), SnapAction::Pass);
        assert_eq!(s.on_key(1, true), SnapAction::ReleaseOther(0));
        assert_eq!(s.on_key(0, false), SnapAction::Swallow);
        assert_eq!(s.on_key(1, false), SnapAction::Pass);
        // Relâcher la touche active alors que l'autre n'a jamais été enfoncée : rien à réenclencher.
        assert_eq!(s.on_key(1, true), SnapAction::Pass);
        assert_eq!(s.on_key(1, false), SnapAction::Pass);
        assert_eq!(s, SnapState::default());
        // Deux touches jamais tenues en même temps : rien n'est avalé.
        assert_eq!(s.on_key(0, true), SnapAction::Pass);
        assert_eq!(s.on_key(0, false), SnapAction::Pass);
        assert_eq!(s.on_key(1, true), SnapAction::Pass);
        assert_eq!(s.on_key(1, false), SnapAction::Pass);
    }

    #[test]
    fn snap_tap_plusieurs_touches() {
        // Trois touches surveillées (par exemple Q, D et Espace) : la dernière enfoncée est active,
        // et relâcher la touche active rend la main à la plus récente des touches encore tenues.
        let mut s = SnapState::default();
        assert_eq!(s.on_key(0, true), SnapAction::Pass);
        assert_eq!(s.on_key(1, true), SnapAction::ReleaseOther(0));
        assert_eq!(s.on_key(2, true), SnapAction::ReleaseOther(1));
        // Touches 0 et 1 relâchées pendant que 2 est active : avalées.
        assert_eq!(s.on_key(0, false), SnapAction::Swallow);
        assert_eq!(s.on_key(1, false), SnapAction::Swallow);
        // Répétition de la touche active : passe.
        assert_eq!(s.on_key(2, true), SnapAction::Pass);
        // Relâcher la touche active sans autre touche tenue : simple passage.
        assert_eq!(s.on_key(2, false), SnapAction::Pass);
        assert_eq!(s, SnapState::default());
        // 0 tenue, 1 appuyée, 2 appuyée : 2 est active ; relâcher 2 réenclenche 1 (la plus récente
        // encore tenue), puis relâcher 1 réenclenche 0.
        assert_eq!(s.on_key(0, true), SnapAction::Pass);
        assert_eq!(s.on_key(1, true), SnapAction::ReleaseOther(0));
        assert_eq!(s.on_key(2, true), SnapAction::ReleaseOther(1));
        assert_eq!(s.on_key(2, false), SnapAction::PressOther(1));
        assert_eq!(s.on_key(1, false), SnapAction::PressOther(0));
        assert_eq!(s.phys[..3], [true, false, false]);
        assert_eq!(s.suppressed[..3], [false, false, false]);
        // Relâcher 0 : plus rien de tenu.
        assert_eq!(s.on_key(0, false), SnapAction::Pass);
        // Relâcher une touche qui n'est pas tenue : sans effet.
        assert_eq!(s.on_key(5, false), SnapAction::Pass);
        // Indice hors limites : simple passage.
        assert_eq!(s.on_key(SNAP_MAX, true), SnapAction::Pass);
        // 0 tenue, 2 appuyée, 1 appuyée, puis 0 relâchée (avalée) : relâcher 1 réenclenche 2.
        assert_eq!(s.on_key(0, true), SnapAction::Pass);
        assert_eq!(s.on_key(2, true), SnapAction::ReleaseOther(0));
        assert_eq!(s.on_key(1, true), SnapAction::ReleaseOther(2));
        assert_eq!(s.on_key(0, false), SnapAction::Swallow);
        assert_eq!(s.on_key(1, false), SnapAction::PressOther(2));
        assert_eq!(s.on_key(2, false), SnapAction::Pass);
        assert_eq!(s, SnapState::default());
    }
}
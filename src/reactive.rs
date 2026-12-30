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
//!
//! Un crochet souris bas niveau (WH_MOUSE_LL), installé sur le même thread, gère l'appui long
//! des boutons de la souris (voir `mousehold.rs`) : un bouton maintenu au-delà du seuil
//! déclenche un raccourci (piste suivante, macro…) au lieu de son action normale ; un appui
//! court rejoue exactement le clic habituel.

use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::mousehold::HoldAction;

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
/// File des raccourcis d'appui long (bouton de souris, raccourci retenu), remplie par le crochet souris.
static HOLD_TX: OnceLock<Mutex<Sender<(u8, HoldAction)>>> = OnceLock::new();
static HOLD_RX: Mutex<Option<Receiver<(u8, HoldAction)>>> = Mutex::new(None);
static HOOK_STARTED: OnceLock<()> = OnceLock::new();

#[cfg(windows)]
mod hook {
    use super::{HOLD_RX, HOLD_TX, KEY_RX, KEY_TX, KeyEvent, SNAP_MAX, SnapAction, SnapState};
    use crate::mousehold::{HoldAction, MAX_THRESHOLD_MS, MIN_THRESHOLD_MS};
    use crate::macros::HOTKEYS;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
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

    use std::time::Instant;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE,
        MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, KillTimer, LLKHF_EXTENDED, LLKHF_INJECTED,
        LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx,
        WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
        PM_NOREMOVE, WM_USER, WM_XBUTTONDOWN, WM_XBUTTONUP,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;

    /// Périphériques « raw input » à retirer : le clavier (page générique, usage clavier) et la
    /// souris (page générique, usage souris). Windows exige RIDEV_REMOVE avec aucune fenêtre cible.
    fn raw_input_to_remove() -> [RAWINPUTDEVICE; 2] {
        let dev = |us: u16| RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: us, dwFlags: RIDEV_REMOVE, hwndTarget: ptr::null_mut() };
        [dev(0x06), dev(0x02)]
    }

    /// Retire l'enregistrement « raw input » clavier et souris du processus.
    ///
    /// La bibliothèque de fenêtres (winit, via eframe) demande le raw input pour le clavier et la
    /// souris à la création de sa boucle d'événements. Or Windows cesse d'appeler les crochets
    /// clavier de bas niveau (WH_KEYBOARD_LL) — le nôtre comme celui des autres applications —
    /// tant qu'une fenêtre du processus qui a demandé le raw input est au premier plan. Sans ce
    /// retrait, le réactif, Snap Tap et les raccourcis de macro ne reçoivent plus aucune touche
    /// quand la fenêtre de Razer-Rust est active.
    pub fn release_raw_input() {
        let devices = raw_input_to_remove();
        unsafe {
            RegisterRawInputDevices(devices.as_ptr(), devices.len() as u32, std::mem::size_of::<RAWINPUTDEVICE>() as u32);
        }
    }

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

    /// Simule une touche virtuelle multimédia (piste suivante, lecture/pause, volume…) :
    /// appui puis relâchement, comme un vrai clavier multimédia.
    pub fn inject_vk(vk: u16) {
        let mut inputs: [INPUT; 2] = unsafe { std::mem::zeroed() };
        for (i, down) in [true, false].into_iter().enumerate() {
            inputs[i].r#type = INPUT_KEYBOARD;
            inputs[i].Anonymous.ki = KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: KEYEVENTF_EXTENDEDKEY | if down { 0 } else { KEYEVENTF_KEYUP },
                time: 0,
                dwExtraInfo: INJECT_MAGIC,
            };
        }
        unsafe {
            SendInput(2, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
        }
    }

    // ---- Appui long sur les boutons de la souris (crochet souris bas niveau) ----
    // Le bouton surveillé est retenu (avalé) dès son appui : l'application active ne le voit pas.
    // Une minuterie démarre pour le seuil : si le bouton est toujours tenu, le raccourci part et
    // le relâchement sera avalé lui aussi. S'il est relâché avant, un clic normal est rejoué :
    // l'application reçoit exactement le clic habituel (bouton précédent / suivant, molette…).

    /// Valeurs de XBUTTON1 / XBUTTON2 (mot fort de mouseData pour les messages X, et SendInput).
    const XBUTTON_BACK: u32 = 0x0001;
    const XBUTTON_FORWARD: u32 = 0x0002;

    /// Vrai quand le crochet souris est bien installé auprès de Windows.
    pub static MOUSE_HOOK_OK: AtomicBool = AtomicBool::new(false);

    /// Réglage courant de l'appui long : seuil (ms) et raccourci de chaque bouton surveillé.
    struct HoldSetup {
        threshold_ms: u32,
        binds: Vec<(u8, HoldAction)>,
    }
    static HOLD_SETUP: Mutex<HoldSetup> =
        Mutex::new(HoldSetup { threshold_ms: crate::mousehold::DEFAULT_THRESHOLD_MS as u32, binds: Vec::new() });

    /// État d'un bouton surveillé pendant un appui : appui retenu (avalé), heure d'appui, et
    /// raccourci déjà déclenché (vrai dès que le seuil est atteint).
    #[derive(Clone, Copy)]
    struct HoldSlot {
        down: bool,
        fired: bool,
        pressed_at: Option<Instant>,
    }
    const NO_SLOT: HoldSlot = HoldSlot { down: false, fired: false, pressed_at: None };
    /// Un emplacement par bouton surveillé : [0] = 3 (clic molette), [1] = 4 (pouce arrière), [2] = 5 (pouce avant).
    static HOLD_SLOTS: Mutex<[HoldSlot; 3]> = Mutex::new([NO_SLOT; 3]);

    /// Emplacement d'un bouton surveillé (None pour tout autre bouton).
    fn hold_slot(button: u8) -> Option<usize> {
        match button {
            3 => Some(0),
            4 => Some(1),
            5 => Some(2),
            _ => None,
        }
    }

    fn slot_button(slot: usize) -> u8 {
        [3u8, 4, 5][slot]
    }

    /// Identifiant de minuterie Windows d'un emplacement (1 à 3 ; 0 est réservé).
    fn timer_id(slot: usize) -> usize {
        slot + 1
    }

    // Règle d'or : les verrous HOLD_SETUP et HOLD_SLOTS ne sont jamais tenus en même temps
    // (le thread de fond les prend dans un autre ordre), et on n'injecte rien en tenant un verrou.

    fn current_threshold() -> u32 {
        HOLD_SETUP.lock().map(|s| s.threshold_ms).unwrap_or(crate::mousehold::DEFAULT_THRESHOLD_MS as u32)
    }

    /// Bit par bouton surveillé (bit 0 = bouton 3, bit 1 = bouton 4, bit 2 = bouton 5), lisible
    /// sans verrou par le crochet : un bouton sans raccourci passe directement, sans aucun traitement.
    static BOUND_MASK: AtomicU32 = AtomicU32::new(0);

    fn is_bound(button: u8) -> bool {
        match hold_slot(button) {
            Some(slot) => (BOUND_MASK.load(Ordering::Relaxed) & (1 << slot)) != 0,
            None => false,
        }
    }

    fn bound_action(button: u8) -> Option<HoldAction> {
        HOLD_SETUP.lock().ok().and_then(|s| s.binds.iter().find(|(b, _)| *b == button).map(|(_, a)| a.clone()))
    }

    /// Envoie le raccourci au thread de fond (sans tenir aucun verrou).
    fn fire(button: u8, action: HoldAction) {
        if let Some(tx) = HOLD_TX.get() {
            if let Ok(tx) = tx.lock() {
                let _ = tx.send((button, action));
            }
        }
    }

    /// Issue de la surveillance d'un bouton pour un événement souris.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum HoldFlow {
        /// Laisser passer l'événement à l'application.
        Pass,
        /// Avaler l'événement, sans autre effet.
        Swallow,
        /// Avaler et rejouer un clic normal (appui court).
        Replay,
        /// Avaler et déclencher le raccourci du bouton.
        Fire,
    }

    /// Appui sur un bouton : s'il est surveillé et lié à un raccourci, l'appui est retenu et la
    /// minuterie doit être armée pour le seuil renvoyé. Sinon l'événement passe normalement.
    fn hold_on_down(button: u8, now: Instant) -> (HoldFlow, Option<u32>) {
        let Some(slot) = hold_slot(button) else {
            return (HoldFlow::Pass, None);
        };
        if !is_bound(button) {
            return (HoldFlow::Pass, None);
        }
        if let Ok(mut slots) = HOLD_SLOTS.lock() {
            slots[slot] = HoldSlot { down: true, fired: false, pressed_at: Some(now) };
        }
        (HoldFlow::Swallow, Some(current_threshold()))
    }

    /// Relâchement d'un bouton : appui court → clic normal à rejouer ; seuil atteint juste avant la
    /// minuterie → raccourci à déclencher maintenant ; raccourci déjà parti → simple relâchement
    /// avalé. Un relâchement sans appui retenu (bouton non lié, ou réglage changé entre-temps)
    /// passe tel quel.
    fn hold_on_up(button: u8, now: Instant) -> HoldFlow {
        let Some(slot) = hold_slot(button) else {
            return HoldFlow::Pass;
        };
        let threshold = current_threshold();
        let mut flow = HoldFlow::Pass;
        if let Ok(mut slots) = HOLD_SLOTS.lock() {
            let s = &mut slots[slot];
            if s.down {
                flow = if s.fired {
                    HoldFlow::Swallow
                } else {
                    let elapsed =
                        s.pressed_at.map(|t| now.saturating_duration_since(t).as_millis() as u32).unwrap_or(u32::MAX);
                    if elapsed >= threshold {
                        HoldFlow::Fire
                    } else {
                        HoldFlow::Replay
                    }
                };
                s.fired = true;
                s.down = false;
            }
        }
        flow
    }

    /// Minuterie arrivée à échéance : le seuil est atteint ; si le bouton est toujours tenu et que
    /// le raccourci n'est pas déjà parti, il faut le déclencher (une seule fois par appui).
    fn hold_on_timer(slot: usize) -> HoldFlow {
        if let Ok(mut slots) = HOLD_SLOTS.lock() {
            let s = &mut slots[slot];
            if s.down && !s.fired {
                s.fired = true;
                return HoldFlow::Fire;
            }
        }
        HoldFlow::Pass
    }

    /// Minuterie de l'appui long : appelée sur le thread du crochet quand le seuil est atteint.
    unsafe extern "system" fn hold_timer_proc(_hwnd: HWND, _msg: u32, id: usize, _time: u32) {
        if (1..=3).contains(&id) {
            let slot = id - 1;
            unsafe { KillTimer(ptr::null_mut(), timer_id(slot)) };
            if hold_on_timer(slot) == HoldFlow::Fire {
                let button = slot_button(slot);
                if let Some(action) = bound_action(button) {
                    fire(button, action);
                }
            }
        }
    }

    /// Rejoue un clic normal (appui puis relâchement) pour un bouton dont l'appui a été retenu.
    fn replay_click(button: u8) {
        for down in [true, false] {
            let mut input: INPUT = unsafe { std::mem::zeroed() };
            input.r#type = INPUT_MOUSE;
            let xtra: u32 = if button == 4 { XBUTTON_BACK } else { XBUTTON_FORWARD };
            let (flags, data): (u32, u32) = match (button, down) {
                (3, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                (3, false) => (MOUSEEVENTF_MIDDLEUP, 0),
                (_, true) => (MOUSEEVENTF_XDOWN, xtra),
                (_, false) => (MOUSEEVENTF_XUP, xtra),
            };
            input.Anonymous.mi =
                MOUSEINPUT { dx: 0, dy: 0, mouseData: data, dwFlags: flags, time: 0, dwExtraInfo: INJECT_MAGIC };
            unsafe {
                SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
            }
        }
    }

    /// Crochet souris : retient l'appui d'un bouton surveillé, déclenche le raccourci au seuil,
    /// ou rejoue un clic normal si le bouton est relâché avant.
    unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let msg = wparam as u32;
            let down = match msg {
                WM_XBUTTONDOWN | WM_MBUTTONDOWN => Some(true),
                WM_XBUTTONUP | WM_MBUTTONUP => Some(false),
                _ => None,
            };
            if let Some(down) = down {
                let ms = unsafe { *(lparam as *const MSLLHOOKSTRUCT) };
                // Clics rejoués par l'application elle-même : laissés passer tels quels.
                if (ms.flags & LLMHF_INJECTED) == 0 {
                    let button = if msg == WM_MBUTTONDOWN || msg == WM_MBUTTONUP {
                        3
                    } else if ((ms.mouseData >> 16) as u32) == XBUTTON_BACK {
                        4
                    } else {
                        5
                    };
                    // Bouton sans raccourci d'appui long : Razer-Rust n'a rien à en faire, le clic
                    // passe tel quel et sans verrou (entrée brute pour le jeu ou l'application).
                    if !is_bound(button) {
                        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
                    }
                    // Appui retenu : l'application ne le voit pas tant qu'on ne sait pas s'il s'agit
                    // d'un appui court (rejoué au relâchement) ou long (raccourci).
                    let flow = if down {
                        let (flow, wait) = hold_on_down(button, Instant::now());
                        if let (HoldFlow::Swallow, Some(ms), Some(slot)) = (flow, wait, hold_slot(button)) {
                            unsafe { SetTimer(ptr::null_mut(), timer_id(slot), ms, Some(hold_timer_proc)) };
                        }
                        flow
                    } else {
                        let flow = hold_on_up(button, Instant::now());
                        if let Some(slot) = hold_slot(button) {
                            unsafe { KillTimer(ptr::null_mut(), timer_id(slot)) };
                        }
                        flow
                    };
                    match flow {
                        HoldFlow::Pass => {}
                        HoldFlow::Swallow => return 1,
                        HoldFlow::Replay => {
                            replay_click(button);
                            return 1;
                        }
                        HoldFlow::Fire => {
                            if let Some(action) = bound_action(button) {
                                fire(button, action);
                            }
                            return 1;
                        }
                    }
                }
            }
        }
        unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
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

    /// Message (au thread du crochet) demandant d'installer ou de retirer le crochet souris.
    const WM_APP_MOUSE_HOOK: u32 = WM_APP + 0x51;
    /// Thread ID du thread du crochet ; 0 tant qu'il n'a pas créé sa file de messages.
    static HOOK_TID: AtomicU32 = AtomicU32::new(0);
    /// Vrai quand au moins un bouton a un raccourci d'appui long (le crochet souris est alors utile).
    static MOUSE_WANTED: AtomicBool = AtomicBool::new(false);

    /// Demande l'installation ou le retrait du crochet souris. Sans raccourci d'appui long, le
    /// crochet souris n'est pas installé du tout : la souris ne passe pas par Razer-Rust.
    fn request_mouse_hook(want: bool) {
        // Ordre voulu : on publie la demande *puis* on lit le thread ID ; le thread publie son ID
        // *puis* lit la demande. L'un des deux voit donc forcément le changement de l'autre.
        MOUSE_WANTED.store(want, Ordering::SeqCst);
        let tid = HOOK_TID.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe { PostThreadMessageW(tid, WM_APP_MOUSE_HOOK, usize::from(want), 0) };
        }
    }

    /// Installe ou retire le crochet souris (toujours sur le thread du crochet).
    fn apply_mouse_hook(want: bool, mouse_hook: &mut HHOOK) {
        if want && mouse_hook.is_null() {
            *mouse_hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), GetModuleHandleW(ptr::null()), 0) };
        } else if !want && !mouse_hook.is_null() {
            unsafe { UnhookWindowsHookEx(*mouse_hook) };
            *mouse_hook = ptr::null_mut();
        }
        MOUSE_HOOK_OK.store(!mouse_hook.is_null(), Ordering::SeqCst);
    }

    fn hook_thread() {
        // File de messages créée avant de publier le thread ID : quand `request_mouse_hook` voit le
        // thread, `PostThreadMessageW` ne peut plus échouer.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        unsafe { PeekMessageW(&mut msg, ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE) };
        HOOK_TID.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
        let hook: HHOOK = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), GetModuleHandleW(ptr::null()), 0) };
        HOOK_OK.store(!hook.is_null(), Ordering::SeqCst);
        // Crochet souris (appui long des boutons) : même thread, même boucle de messages, donc aussi
        // les minuteurs du seuil. Il n'est installé que si des raccourcis d'appui long existent.
        let mut mouse_hook: HHOOK = ptr::null_mut();
        apply_mouse_hook(MOUSE_WANTED.load(Ordering::SeqCst), &mut mouse_hook);
        // Boucle de messages : Windows exige qu'elle tourne pour appeler les crochets. DispatchMessageW
        // est indispensable pour les minuteurs de l'appui long : sans lui, le rappel d'un minuteur
        // (WM_TIMER avec fonction de rappel) n'est jamais invoqué.
        loop {
            let r = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
            if r <= 0 {
                break;
            }
            if msg.hwnd.is_null() && msg.message == WM_APP_MOUSE_HOOK {
                apply_mouse_hook(msg.wParam != 0, &mut mouse_hook);
            } else {
                unsafe { DispatchMessageW(&msg) };
            }
        }
        if !mouse_hook.is_null() {
            unsafe { UnhookWindowsHookEx(mouse_hook) };
        }
        if !hook.is_null() {
            unsafe { UnhookWindowsHookEx(hook) };
        }
        HOOK_TID.store(0, Ordering::SeqCst);
        MOUSE_HOOK_OK.store(false, Ordering::SeqCst);
    }

    pub fn start() {
        let (tx, rx) = channel();
        let _ = KEY_TX.set(std::sync::Mutex::new(tx));
        if let Ok(mut slot) = KEY_RX.lock() {
            *slot = Some(rx);
        }
        let (hold_tx, hold_rx) = channel();
        let _ = HOLD_TX.set(std::sync::Mutex::new(hold_tx));
        if let Ok(mut slot) = HOLD_RX.lock() {
            *slot = Some(hold_rx);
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

    /// Applique les raccourcis d'appui long : seuil (ms) et liste (bouton, raccourci).
    /// Tout appui en cours est oublié : il ne déclenchera rien et son relâchement passera tel quel.
    pub fn set_mouse_hold(threshold_ms: u16, binds: &[(u8, HoldAction)]) {
        let clean: Vec<(u8, HoldAction)> = binds.iter().filter(|(b, _)| hold_slot(*b).is_some()).cloned().collect();
        let mut mask: u32 = 0;
        for (b, _) in &clean {
            if let Some(slot) = hold_slot(*b) {
                mask |= 1 << slot;
            }
        }
        BOUND_MASK.store(mask, Ordering::SeqCst);
        if let Ok(mut setup) = HOLD_SETUP.lock() {
            setup.threshold_ms = threshold_ms.clamp(MIN_THRESHOLD_MS, MAX_THRESHOLD_MS) as u32;
            setup.binds = clean;
        }
        if let Ok(mut slots) = HOLD_SLOTS.lock() {
            *slots = [NO_SLOT; 3];
        }
        // Le crochet souris n'est installé que lorsqu'au moins un bouton a un raccourci ; sinon il
        // est retiré et la souris repasse entièrement en direct, sans Razer-Rust.
        request_mouse_hook(mask != 0);
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::Mutex as StdMutex;
        use std::time::Duration;

        /// Les tests partagent les mêmes statiques (réglage + emplacements) : un seul à la fois.
        static TESTS: StdMutex<()> = StdMutex::new(());

        fn lock() -> std::sync::MutexGuard<'static, ()> {
            TESTS.lock().unwrap_or_else(|e| e.into_inner())
        }

        fn setup(threshold_ms: u16, binds: &[(u8, HoldAction)]) {
            set_mouse_hold(threshold_ms, binds);
        }

        #[test]
        fn appui_court_rejoue_un_clic_normal() {
            let _g = lock();
            setup(450, &[(5, HoldAction::NextTrack)]);
            let t0 = Instant::now();
            let (flow, wait) = hold_on_down(5, t0);
            assert_eq!(flow, HoldFlow::Swallow);
            assert_eq!(wait, Some(450));
            // Relâché au bout de 200 ms : le clic habituel est rejoué.
            assert_eq!(hold_on_up(5, t0 + Duration::from_millis(200)), HoldFlow::Replay);
            // Un relâchement sans nouvel appui ne fait plus rien.
            assert_eq!(hold_on_up(5, t0 + Duration::from_millis(210)), HoldFlow::Pass);
        }

        #[test]
        fn appui_long_declenche_le_raccourci_une_seule_fois() {
            let _g = lock();
            setup(450, &[(4, HoldAction::PlayPause)]);
            let t0 = Instant::now();
            assert_eq!(hold_on_down(4, t0).0, HoldFlow::Swallow);
            let slot = hold_slot(4).unwrap();
            // Le seuil est atteint : la minuterie déclenche le raccourci.
            assert_eq!(hold_on_timer(slot), HoldFlow::Fire);
            // Une seconde échéance du même appui ne redéclenche rien.
            assert_eq!(hold_on_timer(slot), HoldFlow::Pass);
            // Le relâchement est avalé (aucun clic rejoué) et rien ne part une deuxième fois.
            assert_eq!(hold_on_up(4, t0 + Duration::from_secs(2)), HoldFlow::Swallow);
            assert_eq!(hold_on_timer(slot), HoldFlow::Pass);
        }

        #[test]
        fn seuil_atteint_juste_avant_la_minuterie() {
            let _g = lock();
            setup(450, &[(3, HoldAction::Mute)]);
            let t0 = Instant::now();
            assert_eq!(hold_on_down(3, t0).0, HoldFlow::Swallow);
            // 449 ms : encore un appui court, le clic normal est rejoué.
            assert_eq!(hold_on_up(3, t0 + Duration::from_millis(449)), HoldFlow::Replay);
            // Exactement au seuil : le raccourci part au relâchement, une seule fois.
            let t1 = Instant::now();
            assert_eq!(hold_on_down(3, t1).0, HoldFlow::Swallow);
            assert_eq!(hold_on_up(3, t1 + Duration::from_millis(450)), HoldFlow::Fire);
            assert_eq!(hold_on_timer(hold_slot(3).unwrap()), HoldFlow::Pass);
        }

        #[test]
        fn boutons_non_lies_ou_non_surveilles_passent() {
            let _g = lock();
            setup(450, &[(5, HoldAction::NextTrack)]);
            let t0 = Instant::now();
            // Sans raccourci : jamais retenus.
            assert_eq!(hold_on_down(3, t0), (HoldFlow::Pass, None));
            assert_eq!(hold_on_down(4, t0), (HoldFlow::Pass, None));
            assert_eq!(hold_on_up(3, t0 + Duration::from_millis(10)), HoldFlow::Pass);
            // Clic gauche, droit et boutons latéraux supplémentaires : jamais surveillés.
            assert_eq!(hold_on_down(1, t0), (HoldFlow::Pass, None));
            assert_eq!(hold_on_down(2, t0), (HoldFlow::Pass, None));
            assert_eq!(hold_on_down(6, t0), (HoldFlow::Pass, None));
        }

        #[test]
        fn retirer_le_raccourci_pendant_un_appui_ne_bloque_rien() {
            let _g = lock();
            setup(450, &[(5, HoldAction::NextTrack)]);
            let t0 = Instant::now();
            assert_eq!(hold_on_down(5, t0).0, HoldFlow::Swallow);
            let slot = hold_slot(5).unwrap();
            // Le raccourci est retiré pendant que le bouton est tenu : l'appui en cours est oublié.
            setup(450, &[]);
            assert_eq!(hold_on_timer(slot), HoldFlow::Pass);
            // Le relâchement passe tel quel (l'appui, lui, avait été avalé) : aucun raccourci.
            assert_eq!(hold_on_up(5, t0 + Duration::from_secs(5)), HoldFlow::Pass);
        }

        #[test]
        fn seuil_borne_et_boutons_invalides_ignores() {
            let _g = lock();
            setup(10, &[(5, HoldAction::Mute), (1, HoldAction::Mute), (9, HoldAction::Mute)]);
            let t0 = Instant::now();
            let (flow, wait) = hold_on_down(5, t0);
            assert_eq!(flow, HoldFlow::Swallow);
            assert_eq!(wait, Some(MIN_THRESHOLD_MS as u32));
            assert_eq!(hold_on_up(5, t0), HoldFlow::Replay);
            // Un bouton hors liste ne peut pas être lié, même si on l'a demandé.
            setup(450, &[(1, HoldAction::Mute)]);
            assert_eq!(hold_on_down(1, t0), (HoldFlow::Pass, None));
            // Seuil trop grand : ramené au maximum.
            setup(9999, &[(3, HoldAction::Stop)]);
            assert_eq!(hold_on_down(3, t0).1, Some(MAX_THRESHOLD_MS as u32));
            assert_eq!(hold_on_up(3, t0 + Duration::from_millis(MAX_THRESHOLD_MS as u64 - 1)), HoldFlow::Replay);
        }

        /// Le retrait du raw input vise bien le clavier et la souris, sans fenêtre cible.
        #[test]
        fn retrait_raw_input_vise_clavier_et_souris() {
            let d = raw_input_to_remove();
            assert_eq!((d[0].usUsagePage, d[0].usUsage), (0x01, 0x06));
            assert_eq!((d[1].usUsagePage, d[1].usUsage), (0x01, 0x02));
            for dev in d {
                assert_eq!(dev.dwFlags, RIDEV_REMOVE);
                assert!(dev.hwndTarget.is_null());
            }
        }
    }
}

/// Installe le crochet clavier (une seule fois). Sans effet hors Windows.
pub fn start_hook() {
    HOOK_STARTED.get_or_init(|| {
        #[cfg(windows)]
        hook::start();
    });
}

/// Retire l'enregistrement « raw input » clavier et souris posé par la bibliothèque de fenêtres
/// (winit) : sans cela, Windows n'appelle plus aucun crochet clavier de bas niveau tant que la
/// fenêtre de Razer-Rust est au premier plan (voir `hook::release_raw_input`). Sans effet hors Windows.
pub fn release_raw_input() {
    #[cfg(windows)]
    hook::release_raw_input();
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

/// Récupère le flux des raccourcis d'appui long (un seul propriétaire : le thread de fond).
pub fn take_hold_receiver() -> Option<Receiver<(u8, HoldAction)>> {
    HOLD_RX.lock().ok().and_then(|mut slot| slot.take())
}

/// Vrai si le crochet souris est actuellement installé (uniquement quand un bouton a un
/// raccourci d'appui long ; sans raccourci, la souris ne passe pas par Razer-Rust).
pub fn mouse_hook_installed() -> bool {
    #[cfg(windows)]
    {
        hook::MOUSE_HOOK_OK.load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Applique les raccourcis d'appui long sur les boutons de la souris (seuil en ms, bouton, raccourci).
pub fn set_mouse_hold(threshold_ms: u16, binds: &[(u8, HoldAction)]) {
    #[cfg(windows)]
    hook::set_mouse_hold(threshold_ms, binds);
    #[cfg(not(windows))]
    let _ = (threshold_ms, binds);
}

/// Simule une touche multimédia virtuelle (piste suivante, lecture/pause, volume…).
pub fn inject_vk(vk: u16) {
    #[cfg(windows)]
    hook::inject_vk(vk);
    #[cfg(not(windows))]
    let _ = vk;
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
    /// Vrai quand la prochaine image doit être renvoyée au clavier même si elle n'a pas changé
    /// (le clavier a été occupé entre-temps par un profil RGB de jeu, par exemple).
    force: bool,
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
            force: false,
        }
    }

    /// Demande que la prochaine image soit renvoyée au clavier même si elle est identique à la
    /// précédente (après un affichage qui a occupé le clavier à la place du réactif).
    pub fn invalidate(&mut self) {
        self.force = true;
    }

    /// Vrai quand la prochaine image doit être renvoyée au clavier même si elle n'a pas changé
    /// (image complète demandée par `invalidate`).
    pub fn full_frame_pending(&self) -> bool {
        self.force
    }

    /// Après une veille de l'ordinateur : les touches tenues au moment de l'endormissement n'ont
    /// jamais été relâchées (aucun relâchement n'arrive pendant la veille). On les oublie toutes
    /// et on redemande une image complète, même si elle est toute noire : le clavier ne garde
    /// ainsi aucune touche allumée pour rien au réveil.
    pub fn release_all(&mut self) {
        for cell in &mut self.cells {
            cell.held = false;
            cell.level = 0.0;
        }
        self.force = true;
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
        if !changed && !self.force {
            return None;
        }
        self.force = false;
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

    #[test]
    fn image_forcee_apres_un_profil_de_jeu() {
        // Le réactif n'écrit rien quand un profil de jeu occupe le clavier ; à la reprise, la
        // première image (même identique à la dernière envoyée) doit être renvoyée au clavier.
        let tune = ReactiveTune::default();
        let t0 = Instant::now();
        let mut r = Reactive::new();
        r.on_key(key(0x1E, false, true), tune);
        assert!(r.tick(t0 + Duration::from_millis(40), tune).is_some());
        r.on_key(key(0x1E, false, false), tune);
        let mut t = t0;
        for _ in 0..30 {
            t += Duration::from_millis(100);
            let _ = r.tick(t, tune);
        }
        // Tout est éteint : plus rien à envoyer tant que rien ne change.
        assert!(r.tick(t + Duration::from_millis(100), tune).is_none());
        // Le clavier est rendu au réactif : l'image suivante part même sans changement.
        r.invalidate();
        let forced = r.tick(t + Duration::from_millis(200), tune).expect("image forcée");
        assert_eq!(forced, [[(0, 0, 0); COLS]; ROWS]);
        // Une seule fois : l'image suivante, inchangée, n'est plus renvoyée.
        assert!(r.tick(t + Duration::from_millis(300), tune).is_none());
    }

    #[test]
    fn apres_une_veille_les_touches_oubliees_sont_relachees_et_l_image_renvoyee() {
        // Une touche tenue juste avant la veille n'est jamais relâchée pendant celle-ci : au
        // réveil, le réactif doit l'oublier et renvoyer une image complète, même toute noire.
        let tune = ReactiveTune::default();
        let t0 = Instant::now();
        let mut r = Reactive::new();
        r.on_key(key(0x1E, false, true), tune);
        let lit = r.tick(t0 + Duration::from_millis(40), tune).expect("image avec la touche allumée");
        assert!(lit.iter().flatten().any(|&rgb| rgb != (0, 0, 0)));
        // Veille : aucune image n'est calculée pendant ce temps ; au réveil, on oublie les touches.
        r.release_all();
        assert!(r.full_frame_pending());
        let apres = r.tick(t0 + Duration::from_secs(600), tune).expect("image complète renvoyée");
        assert_eq!(apres, [[(0, 0, 0); COLS]; ROWS], "plus aucune touche allumée après la veille");
        // L'image n'étant pas changée ensuite, rien n'est renvoyé inutilement.
        assert!(r.tick(t0 + Duration::from_secs(600) + Duration::from_millis(40), tune).is_none());
        // La touche peut être ré-appuyée normalement : elle n'est plus considérée comme tenue.
        r.on_key(key(0x1E, false, true), tune);
        let re = r.tick(t0 + Duration::from_secs(600) + Duration::from_millis(80), tune).expect("nouvel appui pris en compte");
        assert!(re.iter().flatten().any(|&rgb| rgb != (0, 0, 0)));
    }
}
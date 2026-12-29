//! Effet réactif logiciel du clavier.
//!
//! Un crochet clavier bas niveau (WH_KEYBOARD_LL) observe les appuis sans jamais bloquer ni
//! modifier la frappe. Chaque touche du Huntsman Mini (matrice 5 × 15) s'allume avec une couleur
//! aléatoire par appui ; plus on martèle une touche, plus elle monte jusqu'à 100 %, et elle
//! diffuse un léger halo de sa couleur sur les touches voisines.
//!
//! Les touches sont repérées par leur CODE SCAN physique (set 1), pas par leur code virtuel :
//! le clavier est en AZERTY, où « A » et « Q » sont inversés par rapport au QWERTY.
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
}

/// Réglages du mode réactif : vitesse de montée / retombée (1 à 4) et force du halo (0 à 100 %).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReactiveTune {
    pub speed: u8,
    pub bloom: u8,
}

impl Default for ReactiveTune {
    fn default() -> Self {
        Self { speed: 2, bloom: 60 }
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
}

/// Position (ligne, colonne) de la LED d'une touche dans la matrice du Huntsman Mini,
/// à partir de son code scan physique (set 1) et du drapeau « touche étendue ».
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

// ---- Crochet clavier (installé une seule fois, sur son propre thread) ----

static KEY_TX: OnceLock<Mutex<Sender<KeyEvent>>> = OnceLock::new();
static KEY_RX: Mutex<Option<Receiver<KeyEvent>>> = Mutex::new(None);
static HOOK_STARTED: OnceLock<()> = OnceLock::new();

#[cfg(windows)]
mod hook {
    use super::{KEY_RX, KEY_TX, KeyEvent};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;
    use std::thread;

    /// Vrai quand le crochet clavier est bien installé auprès de Windows.
    pub static HOOK_OK: AtomicBool = AtomicBool::new(false);
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_UP, MSG, SetWindowsHookExW,
        UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let down = match wparam as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
                WM_KEYUP | WM_SYSKEYUP => Some(false),
                _ => None,
            };
            if let Some(down) = down {
                // Lecture seule : on ne bloque jamais la touche, on recopie juste l'événement.
                let kb = unsafe { *(lparam as *const KBDLLHOOKSTRUCT) };
                let flags = kb.flags;
                if let Some(tx) = KEY_TX.get() {
                    if let Ok(tx) = tx.lock() {
                        let _ = tx.send(KeyEvent {
                            scan: kb.scanCode,
                            extended: (flags & LLKHF_EXTENDED) != 0,
                            down: down && (flags & LLKHF_UP) == 0,
                        });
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
        let _ = thread::Builder::new().name("razer-lite-clavier".into()).spawn(hook_thread);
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

// ---- Session réactive ----

/// Gain d'intensité par nouvel appui : 3 appuis rapprochés suffisent à atteindre 100 %.
const PRESS_GAIN: f32 = 0.34;
/// Montée par seconde quand la touche reste enfoncée.
const HOLD_RATE: f32 = 0.8;
/// Retombée par seconde après relâchement.
const DECAY_RATE: f32 = 0.85;
/// Seuil en dessous duquel une touche ne diffuse pas de halo.
const HALO_THRESHOLD: f32 = 0.15;

/// Voisinage du halo : (déplacement ligne, déplacement colonne, poids à 100 %).
const HALO_KERNEL: [(i32, i32, f32); 12] = [
    (-1, 0, 0.36),
    (1, 0, 0.36),
    (0, -1, 0.36),
    (0, 1, 0.36),
    (-1, -1, 0.16),
    (-1, 1, 0.16),
    (1, -1, 0.16),
    (1, 1, 0.16),
    (-2, 0, 0.09),
    (2, 0, 0.09),
    (0, -2, 0.09),
    (0, 2, 0.09),
];

#[derive(Clone, Copy)]
struct Cell {
    held: bool,
    /// Intensité 0..1 de la touche elle-même.
    level: f32,
    /// Couleur de base (0..1), tirée au premier appui et conservée tant que la touche reste allumée.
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

    /// Un appui : +0,34 d'intensité (spam → 100 %), nouvelle couleur si la touche était éteinte.
    /// Un relâchement : la touche retombe doucement.
    pub fn on_key(&mut self, ev: KeyEvent) {
        let Some((r, c)) = cell_of(ev.scan, ev.extended) else { return };
        if ev.down {
            if self.cells[r * COLS + c].held {
                return; // répétition automatique d'une touche déjà tenue : on ne compte pas
            }
            // Nouvelle couleur seulement si la touche n'est plus allumée (le halo garde la même teinte).
            if self.cells[r * COLS + c].level <= 0.03 {
                let hue = self.next_unit();
                // Légère variation de saturation pour que deux appuis ne se ressemblent jamais.
                let sat = 0.72 + 0.28 * self.next_unit();
                self.cells[r * COLS + c].color = hsv_to_rgb(hue, sat, 1.0);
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

        // 2) Rendu : couleur propre de la touche + halo additif des voisines allumées.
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
                    // Courbe : sous 15 % rien, puis montée progressive jusqu'à 100 %.
                    let t = (src.level - HALO_THRESHOLD) / (1.0 - HALO_THRESHOLD);
                    let strength = t.powf(1.15) * bloom;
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

    #[test]
    fn azerty_scancodes() {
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
    fn spam_and_bloom() {
        let mut r = Reactive::new();
        let t0 = Instant::now();
        let press = KeyEvent { scan: 0x1E, extended: false, down: true };
        let release = KeyEvent { scan: 0x1E, extended: false, down: false };
        let mut frame = [[(0, 0, 0); COLS]; ROWS];
        for i in 0..3 {
            r.on_key(press);
            frame = r.tick(t0 + Duration::from_millis(40 * (i * 2 + 1)), ReactiveTune { speed: 2, bloom: 80 }).unwrap();
            r.on_key(release);
            frame = r.tick(t0 + Duration::from_millis(40 * (i * 2 + 2)), ReactiveTune { speed: 2, bloom: 80 }).unwrap();
        }
        // Après 3 appuis, la touche A (2,2) est à 100 % moins une petite retombée.
        assert!(frame[2][2].0 > 200 || frame[2][2].1 > 200 || frame[2][2].2 > 200);
        // Le voisin droit (2,3) reçoit un peu de lumière (halo).
        let n = frame[2][3];
        assert!(n.0 > 10 || n.1 > 10 || n.2 > 10);
        // Une touche éloignée reste éteinte.
        assert_eq!(frame[0][14], (0, 0, 0));
    }
}

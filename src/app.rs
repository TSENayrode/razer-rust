//! Interface graphique (egui) : thème sombre néon, sidebar appareils, cartes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Painter, Pos2,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, TextStyle, TextureHandle, TextureOptions, Ui, Vec2,
};

use crate::audio::AudioState;
use crate::devices::{DeviceDef, DeviceKind};
use crate::layout::{self, LayoutInfo};
use crate::macros::{self, Macro};
use crate::mousehold::{self, HoldAction, HoldCfg};
use crate::piles;
use crate::profiles::{self, ButtonCfg, Profile};
use crate::rgbprofiles::{self, KeyColor, RgbProfile};
use crate::razer::{ButtonMap, DpiStage, Effect};
use crate::reactive::{Frame as LedFrame, ReactiveTune, COLS, ROWS};
use crate::worker::{ButtonSlot, Command, DeviceState, Event};

/// Identifiant réservé du pseudo-appareil « Casque & micro » (audio Windows), hors appareils Razer.
const HEADSET_ID: u16 = 0xFFFF;
/// Identifiant réservé du pseudo-appareil « Macros » (raccourcis clavier), hors appareils Razer.
const MACROS_ID: u16 = 0xFFFE;
/// Identifiant réservé de l'écran de recherche de connexion (aucun appareil Razer détecté).
const WELCOME_ID: u16 = 0xFFFD;

// ---- Photos réelles des appareils (incorporées dans l'exécutable, aucune image externe requise) ----
// Souris : Basilisk V3 X HyperSpeed détourée (355 × 608, RGBA). Clavier : Huntsman Mini (840 × 301, RGBA).
// Les images source (PNG/JPG) sont dans `assets/` ; les `.rgba` sont les pixels bruts lus par l'app.
const MOUSE_IMG_W: usize = 355;
const MOUSE_IMG_H: usize = 608;
const MOUSE_IMG_RGBA: &[u8] = include_bytes!("../assets/mouse_basilisk.rgba");
const KB_IMG_W: usize = 840;
const KB_IMG_H: usize = 301;
const KB_IMG_RGBA: &[u8] = include_bytes!("../assets/keyboard_huntsman.rgba");

// ---- Palette ----
const BG: Color32 = Color32::from_rgb(0x0B, 0x0D, 0x10);
const SIDEBAR_BG: Color32 = Color32::from_rgb(0x0F, 0x12, 0x16);
const CARD: Color32 = Color32::from_rgb(0x15, 0x19, 0x1F);
const CARD_HOVER: Color32 = Color32::from_rgb(0x1A, 0x1F, 0x26);
const CARD_BORDER: Color32 = Color32::from_rgb(0x22, 0x29, 0x32);
const CHIP_BG: Color32 = Color32::from_rgb(0x1C, 0x22, 0x2A);
const TRACK: Color32 = Color32::from_rgb(0x24, 0x2B, 0x34);
const ACCENT: Color32 = Color32::from_rgb(0x44, 0xD6, 0x2C);
const ACCENT_DARK: Color32 = Color32::from_rgb(0x10, 0x2A, 0x12);
const ACCENT_BORDER: Color32 = Color32::from_rgb(0x2E, 0x6B, 0x29);
const TEXT: Color32 = Color32::from_rgb(0xEC, 0xF1, 0xF5);
const TEXT_SOFT: Color32 = Color32::from_rgb(0xD5, 0xDD, 0xE4);
const MUTED: Color32 = Color32::from_rgb(0x8B, 0x96, 0xA3);
const WARN: Color32 = Color32::from_rgb(0xFF, 0xB0, 0x2E);
const DANGER: Color32 = Color32::from_rgb(0xFF, 0x5C, 0x5C);

const TOAST_DURATION: Duration = Duration::from_secs(4);
/// Durée du fondu de sortie du toast, à la fin de TOAST_DURATION.
const TOAST_FADE: Duration = Duration::from_millis(500);

const DPI_PRESETS: [u16; 6] = [400, 800, 1600, 3200, 6400, 12000];
const SWATCHES: [(u8, u8, u8); 9] = [
    (0x44, 0xD6, 0x2C), // vert Razer
    (0x00, 0xE5, 0xFF), // cyan
    (0x2F, 0x7B, 0xFF), // bleu
    (0x9D, 0x4E, 0xFF), // violet
    (0xFF, 0x2D, 0x87), // rose
    (0xFF, 0x3B, 0x30), // rouge
    (0xFF, 0x8A, 0x00), // orange
    (0xFF, 0xE6, 0x00), // jaune
    (0xFF, 0xFF, 0xFF), // blanc
];

// ---- Actions des boutons de la souris (couche normale et couche HyperShift) ----
#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnAction {
    Off,
    Left,
    Right,
    Middle,
    Back,
    Forward,
    WheelUp,
    WheelDown,
    Clutch,
    Hypershift,
    DpiCycle,
    Key,
    Other,
}

/// Action usine d'un bouton sur une couche donnée (relevée sur la Basilisk V3 X HyperSpeed).
fn default_action(button: u8, layer: u8) -> BtnAction {
    match (button, layer) {
        (3, _) => BtnAction::Middle,
        (4, 0) => BtnAction::Back,
        (5, 0) => BtnAction::Forward,
        (4, 1) | (5, 1) => BtnAction::Off,
        (9, _) => BtnAction::WheelUp,
        (10, _) => BtnAction::WheelDown,
        (96, _) => BtnAction::DpiCycle,
        (57, 0) => BtnAction::Middle,
        (57, 1) => BtnAction::Hypershift,
        _ => BtnAction::Off,
    }
}

fn default_label(button: u8, layer: u8) -> &'static str {
    match (button, layer) {
        (3, _) => "Par défaut (clic milieu)",
        (4, 0) => "Par défaut (précédent)",
        (4, 1) => "Par défaut (désactivé)",
        (5, 0) => "Par défaut (suivant)",
        (5, 1) => "Par défaut (désactivé)",
        (9, _) => "Par défaut (molette haut)",
        (10, _) => "Par défaut (molette bas)",
        (96, _) => "Par défaut (changer d'étage DPI)",
        (57, 0) => "Par défaut (clic milieu)",
        (57, 1) => "Par défaut (HyperShift)",
        _ => "Par défaut",
    }
}

fn btn_action(map: &ButtonMap) -> BtnAction {
    let n = (map.len as usize).min(5);
    match map.id {
        0 => BtnAction::Off,
        1 if n >= 1 => match map.data[0] {
            1 => BtnAction::Left,
            2 => BtnAction::Right,
            3 => BtnAction::Middle,
            4 => BtnAction::Back,
            5 => BtnAction::Forward,
            9 => BtnAction::WheelUp,
            10 => BtnAction::WheelDown,
            _ => BtnAction::Other,
        },
        2 if n >= 2 => BtnAction::Key,
        6 if n >= 1 => match map.data[0] {
            5 => BtnAction::Clutch,
            6 => BtnAction::DpiCycle,
            _ => BtnAction::Other,
        },
        12 => BtnAction::Hypershift,
        _ => BtnAction::Other,
    }
}

fn action_label(a: BtnAction) -> &'static str {
    match a {
        BtnAction::Off => "Désactivé",
        BtnAction::Left => "Clic gauche",
        BtnAction::Right => "Clic droit",
        BtnAction::Middle => "Clic milieu",
        BtnAction::Back => "Bouton 4 (précédent)",
        BtnAction::Forward => "Bouton 5 (suivant)",
        BtnAction::WheelUp => "Molette haut",
        BtnAction::WheelDown => "Molette bas",
        BtnAction::Clutch => "DPI momentané (400)",
        BtnAction::Hypershift => "Touche HyperShift",
        BtnAction::DpiCycle => "Changer d'étage DPI",
        BtnAction::Key => "Touche clavier",
        BtnAction::Other => "Action personnalisée",
    }
}

/// Action OBM à écrire pour obtenir l'action choisie (la touche clavier est gardée si elle existe déjà).
fn action_map(action: BtnAction, layer: u8, current: &ButtonMap) -> ButtonMap {
    match action {
        BtnAction::Off => ButtonMap::off(),
        BtnAction::Left => ButtonMap::mouse_button(1),
        BtnAction::Right => ButtonMap::mouse_button(2),
        BtnAction::Middle => ButtonMap::mouse_button(3),
        BtnAction::Back => ButtonMap::mouse_button(4),
        BtnAction::Forward => ButtonMap::mouse_button(5),
        BtnAction::WheelUp => ButtonMap::mouse_button(9),
        BtnAction::WheelDown => ButtonMap::mouse_button(10),
        BtnAction::Clutch => ButtonMap::dpi_clutch(400, 400),
        // Sur la gâchette, la couche HyperShift stocke exactement f12 [0] : on la restitue à l'identique.
        BtnAction::Hypershift => if layer == 1 { ButtonMap::raw(12, &[0]) } else { ButtonMap::hypershift() },
        BtnAction::DpiCycle => ButtonMap::raw(6, &[6]),
        BtnAction::Key => {
            if current.id == 2 && current.len >= 2 {
                *current
            } else {
                ButtonMap::key(0, 0x04)
            }
        }
        BtnAction::Other => *current,
    }
}

/// Action OBM usine d'un bouton sur une couche (None si elle ne se reproduit pas à l'identique).
fn default_map(button: u8, layer: u8) -> Option<ButtonMap> {
    Some(match (button, layer) {
        (3, _) | (57, 0) => ButtonMap::mouse_button(3),
        (4, 0) => ButtonMap::mouse_button(4),
        (5, 0) => ButtonMap::mouse_button(5),
        (4, 1) | (5, 1) => ButtonMap::off(),
        (9, _) => ButtonMap::mouse_button(9),
        (10, _) => ButtonMap::mouse_button(10),
        (96, _) => ButtonMap::raw(6, &[6]),
        (57, 1) => ButtonMap::raw(12, &[0]),
        _ => return None,
    })
}

/// Choix proposés dans la liste d'actions d'un bouton (None = action usine).
fn action_options(button: u8, layer: u8, allow_hypershift: bool) -> Vec<Option<BtnAction>> {
    let mut v: Vec<Option<BtnAction>> = vec![None, Some(BtnAction::Off)];
    v.extend([
        Some(BtnAction::Left),
        Some(BtnAction::Right),
        Some(BtnAction::Middle),
        Some(BtnAction::Back),
        Some(BtnAction::Forward),
        Some(BtnAction::DpiCycle),
        Some(BtnAction::Clutch),
        Some(BtnAction::Key),
    ]);
    if allow_hypershift && !(button == 57 && layer == 1) {
        v.push(Some(BtnAction::Hypershift));
    }
    v
}

/// Numéro du repère du schéma de la souris associé à un bouton.
fn hotspot_of(button: u8) -> u8 {
    match button {
        3 => 3,
        4 => 4,
        5 => 5,
        57 => 6,
        9 | 10 => 7,
        96 => 8,
        _ => 0,
    }
}

/// Modificateurs clavier (bits de la fonction « Key » OBM).
const HID_MODS: [(&str, u8); 5] = [
    ("Aucun", 0),
    ("Ctrl", 1),
    ("Maj", 2),
    ("Alt", 4),
    ("Ctrl+Maj", 3),
];

/// Touches assignables (usage HID, page 7).
const HID_KEYS: &[(&str, u8)] = &[
    ("A", 0x04), ("B", 0x05), ("C", 0x06), ("D", 0x07), ("E", 0x08), ("F", 0x09), ("G", 0x0A),
    ("H", 0x0B), ("I", 0x0C), ("J", 0x0D), ("K", 0x0E), ("L", 0x0F), ("M", 0x10), ("N", 0x11),
    ("O", 0x12), ("P", 0x13), ("Q", 0x14), ("R", 0x15), ("S", 0x16), ("T", 0x17), ("U", 0x18),
    ("V", 0x19), ("W", 0x1A), ("X", 0x1B), ("Y", 0x1C), ("Z", 0x1D),
    ("1", 0x1E), ("2", 0x1F), ("3", 0x20), ("4", 0x21), ("5", 0x22), ("6", 0x23), ("7", 0x24),
    ("8", 0x25), ("9", 0x26), ("0", 0x27),
    ("Entrée", 0x28), ("Échap", 0x29), ("Retour arrière", 0x2A), ("Tab", 0x2B), ("Espace", 0x2C),
    ("F1", 0x3A), ("F2", 0x3B), ("F3", 0x3C), ("F4", 0x3D), ("F5", 0x3E), ("F6", 0x3F),
    ("F7", 0x40), ("F8", 0x41), ("F9", 0x42), ("F10", 0x43), ("F11", 0x44), ("F12", 0x45),
    ("Impr. écran", 0x46), ("Début", 0x4A), ("Page préc.", 0x4B), ("Suppr", 0x4C), ("Fin", 0x4D),
    ("Page suiv.", 0x4E), ("Flèche droite", 0x4F), ("Flèche gauche", 0x50), ("Flèche bas", 0x51),
    ("Flèche haut", 0x52),
];

// ---- État local d'édition ----
#[derive(Clone)]
struct Edit {
    init: bool,
    dpi_x: u16,
    dpi_y: u16,
    link_xy: bool,
    dpi_dirty: bool,
    stages: Vec<DpiStage>,
    active_stage: u8,
    stages_dirty: bool,
    effect: Effect,
    color: [u8; 3],
    speed: u8,
    color_dirty: bool,
    brightness: u8,
    bright_dirty: bool,
    /// Mode réactif logiciel (clavier) : vitesse 1 à 4, halo 0 à 100 %,
    /// couleurs aléatoires à chaque appui ou couleur fixe (`color`).
    reactive_speed: u8,
    reactive_bloom: u8,
    reactive_random: bool,
    /// Calculateur de piles (souris) : capacité des piles (mAh) ; l'autonomie en est déduite.
    pile_cap: u32,
    /// Vrai une fois les valeurs reprises de la configuration enregistrée par le worker.
    pile_init: bool,
}

impl Edit {
    fn new() -> Self {
        Self {
            init: false,
            dpi_x: 1600,
            dpi_y: 1600,
            link_xy: true,
            dpi_dirty: false,
            stages: Vec::new(),
            active_stage: 0,
            stages_dirty: false,
            effect: Effect::Static,
            color: [0x44, 0xD6, 0x2C],
            speed: 2,
            color_dirty: false,
            brightness: 200,
            bright_dirty: false,
            reactive_speed: 2,
            reactive_bloom: 60,
            reactive_random: true,
            pile_cap: piles::DEFAULT_CAPACITY_MAH,
            pile_init: false,
        }
    }

    fn reactive_tune(&self) -> ReactiveTune {
        ReactiveTune {
            speed: self.reactive_speed.clamp(1, 4),
            bloom: self.reactive_bloom.min(100),
            random: self.reactive_random,
            rgb: (self.color[0], self.color[1], self.color[2]),
        }
    }

    fn uses_color(&self) -> bool {
        matches!(self.effect, Effect::Static | Effect::Breathing | Effect::Reactive)
    }
}

/// Durée lisible : « moins d'une minute », « 3 min », « 5 h 20 », « 12 j 04 h ».
fn duration_label(secs: u64) -> String {
    let mins = secs / 60;
    if mins < 1 {
        "moins d'une minute".to_string()
    } else if mins < 60 {
        format!("{mins} min")
    } else if mins < 60 * 24 {
        format!("{} h {:02}", mins / 60, mins % 60)
    } else {
        format!("{} j {:02} h", mins / 1440, (mins % 1440) / 60)
    }
}

/// Édition en cours d'un profil RGB par jeu (couleurs par touche).
#[derive(Clone)]
struct RgbEdit {
    /// Nom du profil d'origine ; None = nouveau profil.
    original: Option<String>,
    name: String,
    exe: String,
    keys: Vec<KeyColor>,
    /// Couleur appliquée au clic sur une touche (pinceau).
    color: [u8; 3],
    /// Gomme : le clic retire la couleur de la touche.
    eraser: bool,
    /// Message d'erreur à afficher (nom vide, doublon…).
    error: Option<String>,
}

impl RgbEdit {
    fn from_profile(p: &RgbProfile) -> Self {
        Self {
            original: Some(p.name.clone()),
            name: p.name.clone(),
            exe: p.exe.clone(),
            keys: p.keys.clone(),
            color: [0x44, 0xD6, 0x2C],
            eraser: false,
            error: None,
        }
    }

    fn blank() -> Self {
        Self {
            original: None,
            name: String::new(),
            exe: String::new(),
            keys: Vec::new(),
            color: [0x44, 0xD6, 0x2C],
            eraser: false,
            error: None,
        }
    }
}

/// Action demandée depuis la carte « Profils ».
enum ProfileOp {
    Save,
    Apply(String),
    Delete(String),
}

struct Toast {
    ok: bool,
    text: String,
    at: Instant,
}

pub struct App {
    tx: Sender<Command>,
    /// File des événements du worker de fond (partagée avec la session : elle survit à la fenêtre).
    rx: Arc<Mutex<Receiver<Event>>>,
    /// Raison de la fermeture de la fenêtre (réduite près de l'horloge ou fermeture définitive).
    exit: Arc<AtomicU8>,
    states: HashMap<u16, DeviceState>,
    edits: HashMap<u16, Edit>,
    present: Vec<u16>,
    selected: u16,
    /// Vrai quand l'écran de recherche de connexion est affiché : aucun appareil Razer détecté,
    /// on ne montre alors rien de l'installation d'origine (ni la souris, ni le clavier).
    welcome: bool,
    toast: Option<Toast>,
    started: bool,
    // -- Casque & micro (audio Windows) --
    audio: Option<AudioState>,
    /// Valeurs en cours d'édition : [0] sortie (casque), [1] entrée (micro), de 0 à 1.
    audio_vol: [f32; 2],
    audio_mute: [bool; 2],
    audio_dragging: [bool; 2],
    /// Balance gauche / droite de la sortie (-1 à +1 ; 0 = centré).
    audio_balance: f32,
    audio_bal_dragging: bool,
    /// Vumètre du micro : niveau affiché (avec retombée progressive) et fenêtre d'affichage active.
    mic_level: f32,
    mic_watch: bool,
    // -- Clavier : aperçu en direct de l'image réactive --
    live_frame: Option<LedFrame>,
    // -- Snap Tap logiciel (la dernière enfoncée des touches choisies est prioritaire), désactivé au démarrage --
    snap_tap: bool,
    /// Les touches surveillées par le Snap Tap (codes scan ; deux par défaut, jusqu'à SNAP_MAX).
    snap_scans: Vec<u16>,
    /// Position dont la touche est en cours de choix (égale au nombre de touches = ajout d'une
    /// nouvelle touche) : en attente de l'appui suivant.
    snap_capture: Option<usize>,
    // -- Souris : raccourcis sur appui long (bouton maintenu au-delà d'un seuil), enregistrés et actifs au démarrage --
    mouse_hold: HoldCfg,
    // -- Profils RGB par jeu (clavier) : une couleur par touche, affichée quand le jeu est au premier plan --
    rgb_auto: bool,
    rgb_profiles: Vec<RgbProfile>,
    /// Profil en cours d'édition dans l'interface (nouveau ou existant).
    rgb_edit: Option<RgbEdit>,
    /// Fenêtres visibles proposées pour choisir l'exécutable d'un jeu (liste ouverte).
    rgb_window_pick: Option<Vec<(String, String)>>,
    /// Nom du profil dont la suppression est en attente de confirmation.
    confirm_rgb_delete: Option<String>,
    // -- Souris : repère du schéma mis en évidence (survol d'une carte ou d'un repère) --
    hover_hotspot: Option<u8>,
    /// Hauteur commune (mémorisée) des cartes « Batterie » et « Sensibilité » côte à côte.
    mouse_row_h: f32,
    // -- Photos réelles (chargées une seule fois au démarrage) --
    tex_mouse: Option<TextureHandle>,
    tex_kb: Option<TextureHandle>,
    // -- Mise à jour : vérifiée en arrière-plan au démarrage, puis à la demande --
    update: crate::update::UpdateState,
    update_rx: Option<Receiver<Result<crate::update::CheckOutcome, String>>>,
    update_dl_rx: Option<Receiver<Result<std::path::PathBuf, String>>>,
    /// Vrai si la vérification en cours a été demandée à la main (sinon, échec discret).
    update_manual: bool,
    // -- Fermeture demandée pour de bon (icône « Quitter », installation d'une mise à jour) :
    //    la croix de la fenêtre ne la transforme alors plus en passage près de l'horloge. --
    quitting: bool,
    // -- Photos réelles activées (RAZER_LITE_SCHEMA=1 force les schémas vectoriels de secours) --
    photos: bool,
    // -- Profils JSON de l'appareil sélectionné --
    profile_names: Vec<String>,
    new_profile_name: String,
    confirm_delete: Option<String>,
    // -- Macros clavier (pseudo-appareil « Macros ») --
    macros: Vec<Macro>,
    macro_recording: bool,
    new_macro_name: String,
    /// Raccourci choisi pour la macro en cours de création (0 = aucun, sinon F6–F12).
    new_macro_hotkey: u16,
    confirm_macro_delete: Option<String>,
}

impl App {
    /// Construit l'interface pour une nouvelle fenêtre. Le worker de fond, l'icône près de
    /// l'horloge et les réglages en cours (réactif, Snap Tap…) vivent dans la session et
    /// survivent à la destruction de la fenêtre : une fenêtre rouverte les retrouve à l'identique.
    pub fn new(cc: &eframe::CreationContext<'_>, handles: crate::GuiHandles) -> Self {
        setup_style(&cc.egui_ctx);
        load_cjk_font_if_needed(&cc.egui_ctx);
        // Le worker de fond réveille cette fenêtre tant qu'elle existe (plus rien après sa fermeture).
        crate::tray::set_ctx(Some(cc.egui_ctx.clone()));
        let crate::GuiHandles { tx: cmd_tx, rx: event_rx, exit } = handles;
        let mut states = HashMap::new();
        let mut edits = HashMap::new();
        for def in crate::devices::all() {
            states.insert(def.pid, DeviceState::initial(def));
            edits.insert(def.pid, Edit::new());
        }
        // Page choisie au lancement : variable RAZER_LITE_SELECT (tests, diagnostic), sinon l'écran
        // de recherche de connexion. Rien de l'installation d'origine n'est montré tant qu'aucun
        // appareil Razer n'est détecté ; dès qu'il y en a un, sa page s'ouvre toute seule.
        let env_selected = std::env::var("RAZER_LITE_SELECT")
            .ok()
            .and_then(|v| {
                let v = v.trim();
                if v.eq_ignore_ascii_case("casque") {
                    Some(HEADSET_ID)
                } else if v.eq_ignore_ascii_case("macros") {
                    Some(MACROS_ID)
                } else {
                    u16::from_str_radix(v.trim_start_matches("0x"), 16).ok()
                }
            })
            .filter(|pid| {
                *pid == HEADSET_ID || *pid == MACROS_ID || crate::devices::all().iter().any(|d| d.pid == *pid)
            });
        let welcome = env_selected.is_none();
        let selected = env_selected.unwrap_or(crate::devices::BASILISK.pid);
        let profile_names = if selected == HEADSET_ID || selected == MACROS_ID { Vec::new() } else { profiles::list(selected) };
        // Profils RGB par jeu enregistrés (fichier %APPDATA%\RazerRust\rgb_profiles.json).
        let rgb_file = rgbprofiles::load();
        let (rgb_auto_init, rgb_profiles_init) = (rgb_file.auto, rgb_file.profiles);
        // Vérification de mise à jour en arrière-plan : n'a jamais bloqué le démarrage.
        let update_rx = Some(spawn_update_check(&cc.egui_ctx));
        Self {
            tx: cmd_tx,
            rx: event_rx,
            exit,
            states,
            edits,
            present: Vec::new(),
            selected,
            welcome,
            toast: None,
            started: false,
            audio: None,
            audio_vol: [0.5, 0.8],
            audio_mute: [false, false],
            audio_dragging: [false, false],
            audio_balance: 0.0,
            audio_bal_dragging: false,
            mic_level: 0.0,
            mic_watch: false,
            live_frame: None,
            snap_tap: false,
            snap_scans: crate::reactive::SNAP_SCANS_DEFAULT.to_vec(),
            snap_capture: None,
            mouse_hold: HoldCfg::default(),
            rgb_auto: rgb_auto_init,
            rgb_profiles: rgb_profiles_init,
            rgb_edit: None,
            rgb_window_pick: None,
            confirm_rgb_delete: None,
            hover_hotspot: None,
            mouse_row_h: 0.0,
            tex_mouse: Some(cc.egui_ctx.load_texture("photo_souris", egui::ColorImage::from_rgba_unmultiplied([MOUSE_IMG_W, MOUSE_IMG_H], MOUSE_IMG_RGBA), TextureOptions::LINEAR)),
            tex_kb: Some(cc.egui_ctx.load_texture("photo_clavier", egui::ColorImage::from_rgba_unmultiplied([KB_IMG_W, KB_IMG_H], KB_IMG_RGBA), TextureOptions::LINEAR)),
            update: crate::update::UpdateState::Checking,
            update_rx,
            update_dl_rx: None,
            update_manual: false,
            quitting: false,
            photos: std::env::var_os("RAZER_LITE_SCHEMA").is_none(),
            profile_names,
            new_profile_name: String::new(),
            confirm_delete: None,
            macros: Vec::new(),
            macro_recording: false,
            new_macro_name: String::new(),
            new_macro_hotkey: 0,
            confirm_macro_delete: None,
        }
    }

    fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }

    /// Affiche la page d'un appareil (ou d'un outil) et abandonne l'écran de recherche.
    fn open_page(&mut self, pid: u16) {
        self.selected = pid;
        self.welcome = false;
        // La carte « Profils » affiche les profils enregistrés sur disque pour cet appareil.
        self.profile_names = if pid == HEADSET_ID || pid == MACROS_ID { Vec::new() } else { profiles::list(pid) };
        self.confirm_delete = None;
        self.confirm_macro_delete = None;
    }

    /// La liste des appareils Razer branchés vient de changer. Sans aucun appareil, on n'affiche que
    /// l'écran de recherche de connexion (rien de l'installation d'origine dans la barre latérale) ;
    /// quand le premier appareil est branché, sa page s'ouvre toute seule.
    fn on_presence(&mut self, list: Vec<u16>) {
        let was_empty = self.present.is_empty();
        self.present = list;
        let on_tool = self.selected == HEADSET_ID || self.selected == MACROS_ID;
        if self.present.is_empty() {
            if !on_tool {
                self.welcome = true;
            }
            return;
        }
        if was_empty && self.welcome {
            if let Some(pid) = crate::devices::all().iter().map(|d| d.pid).find(|p| self.present.contains(p)) {
                self.open_page(pid);
            }
        }
    }

    fn drain_events(&mut self) {
        // Tous les événements en attente sont pris d'un coup (le verrou de la file n'est tenu
        // que le temps de la vider).
        let mut batch = Vec::new();
        match self.rx.lock() {
            Ok(g) => {
                while let Ok(event) = g.try_recv() {
                    batch.push(event);
                }
            }
            Err(_) => return,
        }
        for event in batch {
            match event {
                Event::Presence(list) => self.on_presence(list),
                Event::Snapshot(state) => {
                    // Aperçu en direct : seulement quand le clavier Huntsman joue le mode réactif.
                    // Les instantanés des autres appareils (la souris, par exemple) ne doivent pas
                    // effacer l'aperçu en cours.
                    if state.def.kind == DeviceKind::Keyboard && state.pid == crate::devices::HUNTSMAN.pid && !state.reactive {
                        self.live_frame = None;
                    }
                    let edit = self.edits.entry(state.pid).or_insert_with(Edit::new);
                    if state.connected {
                        if let Some(Ok((x, y))) = &state.dpi {
                            if !edit.dpi_dirty {
                                edit.dpi_x = *x;
                                edit.dpi_y = *y;
                            }
                        }
                        if let Some(Ok((active, stages))) = &state.stages {
                            if !edit.stages_dirty && !stages.is_empty() {
                                edit.active_stage = *active;
                                edit.stages = stages.clone();
                            }
                        }
                        if let Some(Ok(b)) = &state.brightness {
                            if !edit.bright_dirty {
                                edit.brightness = *b;
                            }
                        }
                        // Calculateur de piles : valeurs enregistrées reprises une première fois.
                        if let Some(cfg) = &state.piles {
                            if !edit.pile_init {
                                edit.pile_cap = cfg.capacity_mah;
                                edit.pile_init = true;
                            }
                        }
                        edit.init = true;
                    }
                    self.states.insert(state.pid, state);
                }
                Event::Toast { ok, text } => {
                    self.toast = Some(Toast { ok, text, at: Instant::now() });
                }
                Event::ReactiveFrame(frame) => {
                    self.live_frame = Some(frame);
                }
                Event::Audio(a) => {
                    // Ne pas remettre le curseur à sa place pendant que l'utilisateur le déplace.
                    for i in 0..2 {
                        let ep = if i == 0 { &a.output } else { &a.input };
                        if let Some(Ok(ep)) = ep {
                            if !self.audio_dragging[i] {
                                self.audio_vol[i] = ep.volume.clamp(0.0, 1.0);
                                self.audio_mute[i] = ep.mute;
                            }
                            if i == 0 && !self.audio_bal_dragging {
                                self.audio_balance = ep.balance.clamp(-1.0, 1.0);
                            }
                        }
                    }
                    self.audio = Some(a);
                }
                Event::MicLevel(level) => {
                    // Le vumètre monte instantanément ; sa retombée est arrondie à l'image suivante.
                    self.mic_level = self.mic_level.max(level.clamp(0.0, 1.0));
                }
                Event::Macros(list) => self.macros = list,
                Event::MacroRecording(on) => {
                    self.macro_recording = on;
                }
                Event::SnapKey { index, scan } => {
                    // Choix d'une touche du Snap Tap terminé : on retient la touche (sauf annulation)
                    // et on réapplique l'état, ce qui réarme le Snap Tap mis en pause pendant le choix.
                    self.snap_capture = None;
                    if let Some(scan) = scan {
                        if index < self.snap_scans.len() {
                            self.snap_scans[index] = scan;
                        } else if index == self.snap_scans.len() && self.snap_scans.len() < crate::reactive::SNAP_MAX {
                            self.snap_scans.push(scan);
                        }
                    }
                    self.send(Command::SetSnapTap { on: self.snap_tap, scans: self.snap_scans.clone() });
                }
                Event::UiSync(s) => {
                    // État gardé par le worker (réactif, Snap Tap) : il fait foi, notamment quand
                    // la fenêtre vient d'être rouverte après un passage près de l'horloge.
                    self.snap_tap = s.snap_on;
                    self.snap_scans = s.snap_scans;
                    self.snap_capture = s.snap_capture;
                    self.mouse_hold = s.mouse_hold;
                    if let Some((pid, restore, _rgb, speed)) = s.reactive {
                        let edit = self.edits.entry(pid).or_insert_with(Edit::new);
                        edit.effect = restore;
                        edit.speed = speed;
                        edit.color_dirty = false;
                    }
                    let kb = self.edit(crate::devices::HUNTSMAN.pid);
                    kb.reactive_speed = s.tune.speed.clamp(1, 4);
                    kb.reactive_bloom = s.tune.bloom.min(100);
                    kb.reactive_random = s.tune.random;
                    if s.reactive.is_some() {
                        // Pendant le réactif, la couleur affichée est celle du réactif (fixe ou dernière choisie).
                        kb.color = [s.tune.rgb.0, s.tune.rgb.1, s.tune.rgb.2];
                    }
                }
            }
        }
    }

    fn edit(&mut self, pid: u16) -> &mut Edit {
        self.edits.entry(pid).or_insert_with(Edit::new)
    }
}

fn setup_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = CARD;
    visuals.extreme_bg_color = Color32::from_rgb(0x0E, 0x12, 0x16);
    visuals.faint_bg_color = CARD;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = Color32::from_rgb(0x2A, 0x5A, 0x26);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, CARD_BORDER);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(10);
    for w in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(10);
    }
    visuals.widgets.inactive.bg_fill = CHIP_BG;
    visuals.widgets.inactive.weak_bg_fill = CHIP_BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, CARD_BORDER);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x26, 0x2E, 0x38);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x26, 0x2E, 0x38);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_BORDER);
    visuals.widgets.active.bg_fill = Color32::from_rgb(0x2E, 0x3A, 0x32);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(0x2E, 0x3A, 0x32);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.open.bg_fill = CHIP_BG;
    visuals.widgets.open.weak_bg_fill = CHIP_BG;
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.slider_width = 220.0;
        style.spacing.interact_size.y = 28.0;
        style.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
        style.text_styles.insert(TextStyle::Heading, FontId::proportional(22.0));
        style.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.0));
    });
}

// ---- Petits composants ----

fn section_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(11.0).color(MUTED).strong());
}

/// Bouton de mise à jour (deux lignes : titre + action) dans le pied de la barre latérale.
fn update_button(ui: &mut Ui, title: &str, action: &str) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 50.0), Sense::click());
    let hover = resp.hovered();
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(11),
        if hover { Color32::from_rgb(0x16, 0x36, 0x19) } else { ACCENT_DARK },
        Stroke::new(1.0, if hover { ACCENT } else { ACCENT_BORDER }),
        StrokeKind::Inside,
    );
    p.text(
        rect.left_top() + Vec2::new(12.0, 9.0),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(12.5),
        TEXT,
    );
    p.text(
        rect.left_bottom() + Vec2::new(12.0, -9.0),
        Align2::LEFT_BOTTOM,
        action,
        FontId::proportional(12.0),
        ACCENT,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Petit lien texte pleine largeur (action secondaire : vérifier à nouveau, réessayer).
fn link_button(ui: &mut Ui, text: &str) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 18.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let color = if resp.hovered() { ACCENT } else { Color32::from_rgb(0x9A, 0xA5, 0xB1) };
    let p = ui.painter();
    let text_rect = p.text(
        rect.left_center() + Vec2::new(0.0, -0.5),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(11.5),
        color,
    );
    if resp.hovered() {
        p.hline(text_rect.x_range(), text_rect.bottom() + 1.0, Stroke::new(1.0, color));
    }
    resp.clicked()
}

/// Carte sombre avec bordure fine.
fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(16.0)
        .inner_margin(Margin::same(15))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Carte sombre dont la hauteur extérieure est étirée jusqu'à `min_h` (pour aligner deux cartes
/// côte à côte). Renvoie le résultat du contenu et sa hauteur naturelle (sans étirement), afin
/// que l'appelant puisse calculer la hauteur commune.
fn card_h<R>(ui: &mut Ui, min_h: f32, add: impl FnOnce(&mut Ui) -> R) -> (R, f32) {
    const PAD: f32 = 15.0;
    const BORDER: f32 = 1.0;
    let mut content_h = 0.0f32;
    let out = Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(BORDER, CARD_BORDER))
        .corner_radius(16.0)
        .inner_margin(Margin::same(PAD as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let r = add(ui);
            content_h = ui.min_rect().height();
            // L'étirement est demandé après le contenu : la carte s'allonge, pas ses réglages.
            let inner_min = min_h - 2.0 * (PAD + BORDER);
            if inner_min > content_h {
                ui.set_min_height(inner_min - content_h);
            }
            r
        });
    let fill = 2.0 * (PAD + BORDER);
    (out.inner, content_h + fill)
}


/// Charge une police système couvrant le chinois / japonais / coréen, uniquement si un profil
/// enregistré en contient (sinon rien n'est chargé : l'outil reste léger).
fn load_cjk_font_if_needed(ctx: &egui::Context) {
    if !profiles::needs_cjk() {
        return;
    }
    let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\msyh.ttc") else { return };
    let data = egui::FontData::from_blob(std::sync::Arc::new(bytes), 0);
    let families = vec![
        egui::epaint::text::InsertFontFamily { family: egui::FontFamily::Proportional, priority: egui::epaint::text::FontPriority::Lowest },
        egui::epaint::text::InsertFontFamily { family: egui::FontFamily::Monospace, priority: egui::epaint::text::FontPriority::Lowest },
    ];
    ctx.add_font(egui::epaint::text::FontInsert::new("cjk", data, families));
}

// ---- Schémas vectoriels (dessinés avec le painter egui) ----

const BODY_FILL: Color32 = Color32::from_rgb(0x1E, 0x25, 0x2E);
const BODY_CAP: Color32 = Color32::from_rgb(0x28, 0x31, 0x3C);
const BODY_EDGE: Color32 = Color32::from_rgb(0x3A, 0x46, 0x54);

/// Dégradé vertical doux dans un rectangle arrondi (bandes empilées ; coins arrondis en haut et en
/// bas). Sert aux schémas vectoriels de secours, pour un rendu plus « produit » que des aplats.
fn grad_rect(p: &Painter, r: egui::Rect, radius: u8, top: Color32, bottom: Color32) {
    const N: usize = 8;
    let mix = |a: Color32, b: Color32, t: f32| -> Color32 {
        let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
        Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
    };
    for i in 0..N {
        let y0 = r.top() + r.height() * i as f32 / N as f32;
        let y1 = if i == N - 1 { r.bottom() } else { r.top() + r.height() * (i + 1) as f32 / N as f32 };
        let c = mix(top, bottom, (i as f32 + 0.5) / N as f32);
        let rad = if i == 0 {
            CornerRadius { nw: radius, ne: radius, sw: 0, se: 0 }
        } else if i == N - 1 {
            CornerRadius { nw: 0, ne: 0, sw: radius, se: radius }
        } else {
            CornerRadius::ZERO
        };
        p.rect_filled(egui::Rect::from_min_max(Pos2::new(r.left(), y0), Pos2::new(r.right(), y1)), rad, c);
    }
}
/// Repères du schéma de la souris : numéro et libellé.
const MOUSE_HOTSPOTS: [(u8, &str); 8] = [
    (1, "Clic gauche"),
    (2, "Clic droit"),
    (3, "Clic molette (appui)"),
    (4, "Bouton 4 · pouce arrière"),
    (5, "Bouton 5 · pouce avant"),
    (6, "Gâchette multifonction"),
    (7, "Molette haut / bas"),
    (8, "Bouton DPI"),
];

/// Position des pastilles numérotées sur le schéma (fractions de la zone de dessin).
const MOUSE_BADGES: [(u8, f32, f32); 8] = [
    (1, 0.30, 0.17),
    (2, 0.70, 0.17),
    (3, 0.50, 0.150),
    (4, 0.085, 0.675),
    (5, 0.085, 0.560),
    (6, 0.085, 0.450),
    (7, 0.618, 0.150),
    (8, 0.50, 0.325),
];

// ---- Photos réelles : souris et clavier reconnus ----

/// Repères de la photo de la souris (numéro + position en fractions de l'image 355 × 608).
const PHOTO_BADGES: [(u8, f32, f32); 8] = [
    (1, 0.245, 0.125),
    (2, 0.815, 0.125),
    (3, 0.592, 0.068),
    (4, 0.070, 0.700),
    (5, 0.070, 0.590),
    (6, 0.070, 0.475),
    (7, 0.830, 0.270),
    (8, 0.570, 0.445),
];

/// Zones mises en évidence quand un repère de la photo est survolé (x0, y0, x1, y1 en fractions).
const PHOTO_ZONES: [(u8, f32, f32, f32, f32); 8] = [
    (1, 0.100, 0.045, 0.555, 0.330),
    (2, 0.630, 0.045, 0.955, 0.360),
    (3, 0.532, 0.150, 0.652, 0.355),
    (4, 0.100, 0.645, 0.250, 0.750),
    (5, 0.095, 0.545, 0.215, 0.640),
    (6, 0.085, 0.450, 0.190, 0.545),
    (7, 0.532, 0.150, 0.652, 0.355),
    (8, 0.515, 0.398, 0.628, 0.492),
];

/// Petits traits reliant un repère à la zone qu'il désigne : (numéro, départ, arrivée).
const PHOTO_LEADERS: [(u8, (f32, f32), (f32, f32)); 5] = [
    (3, (0.592, 0.092), (0.592, 0.158)),
    (7, (0.806, 0.270), (0.660, 0.270)),
    (6, (0.092, 0.475), (0.130, 0.500)),
    (5, (0.092, 0.590), (0.150, 0.590)),
    (4, (0.092, 0.700), (0.170, 0.700)),
];

/// Pastille numérotée d'un repère (même style que les schémas vectoriels).
fn badge(p: &Painter, c: Pos2, id: u8, on: bool) {
    if on {
        p.circle_filled(c, 14.0, Color32::from_rgba_unmultiplied(0x44, 0xD6, 0x2C, 46));
        p.circle(c, 10.5, ACCENT, Stroke::new(1.5, ACCENT));
        p.text(c, Align2::CENTER_CENTER, id.to_string(), FontId::proportional(11.5), BG);
    } else {
        p.circle(c, 10.5, Color32::from_rgb(0x0F, 0x14, 0x1A), Stroke::new(1.5, BODY_EDGE));
        p.text(c, Align2::CENTER_CENTER, id.to_string(), FontId::proportional(11.5), TEXT_SOFT);
    }
}

/// Photo réelle de la Basilisk V3 X HyperSpeed (détourée) avec ses 8 repères ; renvoie le repère survolé.
fn mouse_photo(ui: &mut Ui, tex: &TextureHandle, prior: Option<u8>) -> Option<u8> {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(228.0, 384.0), Sense::hover());
    let p = ui.painter_at(rect);
    let h = rect.height();
    let w = h * MOUSE_IMG_W as f32 / MOUSE_IMG_H as f32;
    let img = egui::Rect::from_center_size(rect.center(), Vec2::new(w, h));
    let pt = |x: f32, y: f32| Pos2::new(img.left() + x * w, img.top() + y * h);
    let hover_pos = ui.ctx().pointer_hover_pos().filter(|pos| rect.contains(*pos));

    let hit = |pos: Pos2| -> Option<u8> {
        for &(id, bx, by) in PHOTO_BADGES.iter() {
            if (pos - pt(bx, by)).length() <= 16.0 {
                return Some(id);
            }
        }
        let nx = (pos.x - img.left()) / w;
        let ny = (pos.y - img.top()) / h;
        if !(0.0..=1.0).contains(&nx) || !(0.0..=1.0).contains(&ny) {
            return None;
        }
        // Flanc gauche : gâchette (6) devant, puis bouton 5 et bouton 4 vers l'arrière.
        if nx < 0.24 {
            if (0.42..0.53).contains(&ny) {
                return Some(6);
            }
            if (0.53..0.64).contains(&ny) {
                return Some(5);
            }
            if (0.64..0.76).contains(&ny) {
                return Some(4);
            }
        }
        // Molette : moitié haute = clic molette (3), moitié basse = molette haut/bas (7).
        if (0.50..0.665).contains(&nx) {
            if (0.145..0.235).contains(&ny) {
                return Some(3);
            }
            if (0.235..0.365).contains(&ny) {
                return Some(7);
            }
            if (0.395..0.495).contains(&ny) {
                return Some(8);
            }
        }
        if (0.665..0.80).contains(&nx) && (0.235..0.36).contains(&ny) {
            return Some(7);
        }
        if nx >= 0.60 && ny < 0.42 {
            return Some(2);
        }
        if (0.06..0.60).contains(&nx) && (0.03..0.40).contains(&ny) {
            return Some(1);
        }
        None
    };
    let local = hover_pos.and_then(hit);
    let hot = local.or(prior);

    // Ombre portée douce sous la souris (l'image a un fond transparent).
    let sh = img.shrink2(Vec2::new(10.0, 6.0)).translate(Vec2::new(0.0, 4.0));
    p.rect_filled(sh, CornerRadius::same(70), Color32::from_rgba_unmultiplied(0, 0, 0, 70));
    // Photo.
    p.image(
        tex.id(),
        img,
        egui::Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );

    // Traits de rappel vers la zone désignée.
    for &(id, (ax, ay), (bx, by)) in PHOTO_LEADERS.iter() {
        let on = hot == Some(id);
        let col = if on { ACCENT } else { Color32::from_rgba_unmultiplied(0xEC, 0xF1, 0xF5, 60) };
        p.line_segment([pt(ax, ay), pt(bx, by)], Stroke::new(if on { 1.6 } else { 1.0 }, col));
        p.circle_filled(pt(bx, by), if on { 3.2 } else { 2.2 }, col);
    }
    // Zone survolée (ou désignée par un réglage plus bas) : contour vert.
    if let Some(id) = hot {
        if let Some(&(_, x0, y0, x1, y1)) = PHOTO_ZONES.iter().find(|z| z.0 == id) {
            let zr = egui::Rect::from_min_max(pt(x0, y0), pt(x1, y1));
            p.rect(
                zr,
                CornerRadius::same(9),
                Color32::from_rgba_unmultiplied(0x44, 0xD6, 0x2C, 30),
                Stroke::new(1.6, ACCENT),
                StrokeKind::Inside,
            );
        }
    }
    // Pastilles.
    for &(id, bx, by) in PHOTO_BADGES.iter() {
        badge(&p, pt(bx, by), id, hot == Some(id));
    }
    local
}

/// Position physique (en unités de touche, 15 u par rangée, disposition ANSI 60 %) de chaque colonne
/// de la matrice LED du Huntsman Mini : (début, largeur). `None` = aucune touche à cet endroit
/// (colonne de la touche « <> » ISO, absente d'un clavier ANSI comme sur la photo).
fn kb_geometry(r: usize, c: usize) -> Option<(f32, f32)> {
    match (r, c) {
        (0, 1..=13) => Some((c as f32 - 1.0, 1.0)),
        (0, 14) => Some((13.0, 2.0)),
        (1, 1) => Some((0.0, 1.5)),
        (1, 2..=13) => Some((c as f32 - 0.5, 1.0)),
        (1, 14) => Some((13.5, 1.5)),
        (2, 1) => Some((0.0, 1.75)),
        (2, 2..=13) => Some((c as f32 - 0.25, 1.0)),
        (2, 14) => Some((13.75, 1.25)),
        (3, 1) => Some((0.0, 2.25)),
        (3, 3..=12) => Some((c as f32 - 0.75, 1.0)),
        (3, 14) => Some((12.25, 2.75)),
        (4, 1) => Some((0.0, 1.25)),
        (4, 2) => Some((1.25, 1.25)),
        (4, 3) => Some((2.5, 1.25)),
        (4, 4..=10) => Some((3.75, 6.25)),
        (4, 11) => Some((10.0, 1.25)),
        (4, 12) => Some((11.25, 1.25)),
        (4, 13) => Some((12.5, 1.25)),
        (4, 14) => Some((13.75, 1.25)),
        _ => None,
    }
}

/// Photo réelle du Huntsman Mini (mesures relevées sur l'image 1155 × 414) : la première touche
/// commence à x = 16 px, une touche mesure 74,78 px, la rangée 0 est centrée à y = 66 px et les
/// rangées sont espacées de 75 px. Les lettres de la disposition active du PC sont superposées aux
/// touches de la photo (le clavier physique, lui, envoie toujours les mêmes codes de touches).
fn keyboard_photo(ui: &mut Ui, tex: &TextureHandle, frame: Option<&LedFrame>, info: &LayoutInfo) {
    const PHOTO_W: f32 = 1155.0;
    const PHOTO_H: f32 = 414.0;
    const X0: f32 = 16.0;
    const UNIT: f32 = 74.78;
    const Y0: f32 = 66.0;
    const PITCH: f32 = 75.0;
    let avail = ui.available_width().clamp(320.0, 720.0);
    let h = (avail * PHOTO_H / PHOTO_W).round();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(avail, h), Sense::hover());
    let p = ui.painter_at(rect);
    p.image(
        tex.id(),
        rect,
        egui::Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
    let s = avail / PHOTO_W;
    let live = frame.is_some();
    if live {
        // La photo est assombrie pour que l'éclairage réel envoyé au clavier ressorte nettement.
        p.rect_filled(rect, CornerRadius::same(10), Color32::from_rgba_unmultiplied(6, 8, 11, 170));
    }
    let chip = |r: usize, k: f32, span: f32| -> egui::Rect {
        let cx = rect.left() + (X0 + UNIT * (k + span * 0.5)) * s;
        let cy = rect.top() + (Y0 + PITCH * r as f32) * s;
        let half_w = ((span * UNIT - 15.0) * 0.5 * s).max(8.0);
        let half_h = 29.0 * s;
        egui::Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(half_w * 2.0, half_h * 2.0))
    };
    let lit = |r: usize, c: usize| -> Option<(u8, u8, u8)> {
        frame.map(|f| f[r][c]).filter(|rgb| rgb.0 as u32 + rgb.1 as u32 + rgb.2 as u32 >= 24)
    };
    // 1) Halos des touches allumées (dessinés sous les pastilles).
    if live {
        for r in 0..ROWS {
            for c in 0..COLS {
                if let (Some((rr, gg, bb)), Some((k, span))) = (lit(r, c), kb_geometry(r, c)) {
                    let kr = chip(r, k, span).expand(3.0);
                    p.rect_filled(kr, CornerRadius::same(9), Color32::from_rgba_unmultiplied(rr, gg, bb, 84));
                }
            }
        }
    }
    // 2) Pastilles AZERTY : lettres lisibles à la place des légendes QWERTY de la photo.
    let u1 = UNIT * s;
    for r in 0..ROWS {
        for c in 0..COLS {
            let label = info.labels[r][c].as_str();
            if label.is_empty() {
                continue;
            }
            let Some((k, span)) = kb_geometry(r, c) else { continue };
            let kr = chip(r, k, span);
            let (fill, stroke, tcol) = match lit(r, c) {
                Some((rr, gg, bb)) => {
                    let lum = 0.299 * rr as f32 + 0.587 * gg as f32 + 0.114 * bb as f32;
                    (
                        Color32::from_rgb(rr, gg, bb),
                        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 60)),
                        if lum > 120.0 { BG } else { TEXT },
                    )
                }
                None => (
                    Color32::from_rgba_unmultiplied(10, 13, 17, if live { 226 } else { 216 }),
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 16)),
                    TEXT_SOFT,
                ),
            };
            p.rect(kr, CornerRadius::same(6), fill, stroke, StrokeKind::Inside);
            let n = label.chars().count();
            let fs = if n >= 5 {
                (u1 * 0.215).clamp(8.0, 11.5)
            } else if n >= 3 {
                (u1 * 0.27).clamp(9.0, 13.0)
            } else {
                (u1 * 0.36).clamp(10.0, 16.0)
            };
            p.text(kr.center(), Align2::CENTER_CENTER, label, FontId::proportional(fs), tcol);
        }
    }
}
/// Dessine la souris vue de dessus avec ses 8 repères ; renvoie le repère survolé.
fn mouse_schema(ui: &mut Ui, prior: Option<u8>) -> Option<u8> {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(228.0, 384.0), Sense::hover());
    let p = ui.painter_at(rect);
    let w = rect.width();
    let h = rect.height();
    let pt = |x: f32, y: f32| Pos2::new(rect.left() + x * w, rect.top() + y * h);
    let hover_pos = ui.ctx().pointer_hover_pos().filter(|pos| rect.contains(*pos));

    let hit = |pos: Pos2| -> Option<u8> {
        for &(id, bx, by) in MOUSE_BADGES.iter() {
            if (pos - pt(bx, by)).length() <= 16.0 {
                return Some(id);
            }
        }
        let in_r = |x0: f32, y0: f32, x1: f32, y1: f32| {
            pos.x >= pt(x0, 0.0).x && pos.x <= pt(x1, 0.0).x && pos.y >= pt(0.0, y0).y && pos.y <= pt(0.0, y1).y
        };
        if in_r(0.01, 0.405, 0.15, 0.495) {
            return Some(6);
        }
        if in_r(0.01, 0.515, 0.15, 0.605) {
            return Some(5);
        }
        if in_r(0.01, 0.625, 0.15, 0.725) {
            return Some(4);
        }
        if in_r(0.44, 0.05, 0.575, 0.255) {
            return Some(3);
        }
        if in_r(0.44, 0.28, 0.56, 0.37) {
            return Some(8);
        }
        if in_r(0.13, 0.03, 0.49, 0.38) {
            return Some(1);
        }
        if in_r(0.51, 0.03, 0.87, 0.38) {
            return Some(2);
        }
        None
    };
    let local = hover_pos.and_then(hit);
    let hot = local.or(prior);

    let rr = |x0: f32, y0: f32, x1: f32, y1: f32| egui::Rect::from_min_max(pt(x0, y0), pt(x1, y1));

    // 1) Ombre portée douce (deux couches) puis halo vert derrière le corps.
    p.rect_filled(rr(0.095, 0.045, 0.905, 1.01), CornerRadius::same(72), Color32::from_rgba_unmultiplied(0, 0, 0, 55));
    p.rect_filled(rr(0.11, 0.03, 0.89, 0.992), CornerRadius::same(70), Color32::from_rgba_unmultiplied(0, 0, 0, 70));
    p.rect_filled(rr(0.16, 0.02, 0.84, 0.975), CornerRadius::same(60), Color32::from_rgba_unmultiplied(0x44, 0xD6, 0x2C, 14));

    // 2) Flanc gauche : gâchette (6) puis boutons du pouce (5 avant, 4 arrière), en dégradé.
    for (id, y0, y1) in [(6u8, 0.405f32, 0.495f32), (5, 0.515, 0.605), (4, 0.625, 0.725)] {
        let on = hot == Some(id);
        let r = rr(0.012, y0, 0.165, y1);
        if on {
            p.rect_filled(r, CornerRadius::same(9), ACCENT_DARK);
        } else {
            grad_rect(&p, r, 9, Color32::from_rgb(0x30, 0x3A, 0x46), Color32::from_rgb(0x1F, 0x26, 0x2F));
        }
        p.rect(r, CornerRadius::same(9), Color32::TRANSPARENT, Stroke::new(1.5, if on { ACCENT } else { BODY_EDGE }), StrokeKind::Inside);
        p.line_segment([pt(0.03, y0 + 0.012), pt(0.03, y1 - 0.012)], Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 18)));
    }

    // 3) Corps : dégradé vertical + liseré clair en haut (reflet) + contour.
    let body = rr(0.12, 0.015, 0.88, 0.985);
    grad_rect(&p, body, 68, Color32::from_rgb(0x2B, 0x34, 0x3F), Color32::from_rgb(0x12, 0x16, 0x1B));
    p.rect(body, CornerRadius::same(68), Color32::TRANSPARENT, Stroke::new(1.5, BODY_EDGE), StrokeKind::Inside);
    // Reflet vertical sur le flanc gauche du corps (comme sur une coque noire satinée).
    p.line_segment([pt(0.135, 0.10), pt(0.135, 0.86)], Stroke::new(1.2, Color32::from_rgba_unmultiplied(255, 255, 255, 22)));

    // 4) Boutons principaux (séparés par une fine fente), en dégradé ; vert sombre au survol.
    for (id, x0, x1) in [(1u8, 0.133f32, 0.488f32), (2, 0.512, 0.867)] {
        let on = hot == Some(id);
        let r = rr(x0, 0.026, x1, 0.365);
        if on {
            p.rect_filled(r, CornerRadius::same(56), Color32::from_rgb(0x22, 0x3A, 0x26));
        } else {
            grad_rect(&p, r, 56, Color32::from_rgb(0x3A, 0x46, 0x55), Color32::from_rgb(0x25, 0x2E, 0x39));
        }
        p.rect(r, CornerRadius::same(56), Color32::TRANSPARENT, Stroke::new(1.5, if on { ACCENT } else { BODY_EDGE }), StrokeKind::Inside);
        // Reflet en arc sur le haut du bouton.
        let (cx0, cx1) = (x0 + 0.05, x1 - 0.05);
        p.line_segment([pt(cx0, 0.058), pt(cx1, 0.058)], Stroke::new(1.6, Color32::from_rgba_unmultiplied(255, 255, 255, 30)));
    }
    // Fente entre les deux boutons et ligne de séparation avec le reste du corps.
    p.line_segment([pt(0.50, 0.03), pt(0.50, 0.36)], Stroke::new(2.0, Color32::from_rgb(0x10, 0x14, 0x18)));
    p.line_segment([pt(0.135, 0.375), pt(0.865, 0.375)], Stroke::new(1.0, Color32::from_rgb(0x0E, 0x12, 0x16)));

    // 5) Molette (3) : logement sombre, halo vert quand elle est survolée, crans.
    let wheel_on = hot == Some(3) || hot == Some(7);
    if wheel_on {
        p.rect_filled(rr(0.44, 0.045, 0.56, 0.255), CornerRadius::same(14), Color32::from_rgba_unmultiplied(0x44, 0xD6, 0x2C, 36));
    }
    grad_rect(&p, rr(0.453, 0.055, 0.547, 0.245), 11, Color32::from_rgb(0x1B, 0x21, 0x28), Color32::from_rgb(0x08, 0x0B, 0x0E));
    p.rect(rr(0.453, 0.055, 0.547, 0.245), CornerRadius::same(11), Color32::TRANSPARENT, Stroke::new(1.5, if wheel_on { ACCENT } else { BODY_EDGE }), StrokeKind::Inside);
    for i in 1..5 {
        let y = 0.055 + 0.19 * (i as f32 / 5.0);
        p.line_segment([pt(0.474, y), pt(0.526, y)], Stroke::new(1.2, Color32::from_rgb(0x3A, 0x46, 0x54)));
    }
    // Bouton DPI (8), juste derrière la molette.
    let dpi_on = hot == Some(8);
    let dpi_r = rr(0.452, 0.283, 0.548, 0.367);
    if dpi_on {
        p.rect_filled(dpi_r, CornerRadius::same(8), ACCENT_DARK);
    } else {
        grad_rect(&p, dpi_r, 8, Color32::from_rgb(0x2C, 0x3A, 0x2E), Color32::from_rgb(0x17, 0x21, 0x19));
    }
    p.rect(dpi_r, CornerRadius::same(8), Color32::TRANSPARENT, Stroke::new(1.5, if dpi_on { ACCENT } else { ACCENT_BORDER }), StrokeKind::Inside);
    // Petits chevrons « haut / bas » de part et d'autre de la molette pour le repère 7.
    for (dir, y) in [(-1.0f32, 0.085f32), (1.0, 0.205)] {
        let c = pt(0.50, y);
        let s = 5.0;
        let tri = vec![
            c + Vec2::new(0.0, -dir * s * 0.6),
            c + Vec2::new(-s, dir * s * 0.6),
            c + Vec2::new(s, dir * s * 0.6),
        ];
        let col = if hot == Some(7) { ACCENT } else { MUTED };
        p.add(egui::Shape::convex_polygon(tri, col, Stroke::NONE));
    }

    // Pastilles numérotées.
    for &(id, bx, by) in MOUSE_BADGES.iter() {
        let c = pt(bx, by);
        let on = hot == Some(id);
        if on {
            p.circle_filled(c, 13.0, Color32::from_rgba_unmultiplied(0x44, 0xD6, 0x2C, 40));
            p.circle(c, 10.5, ACCENT, Stroke::new(1.5, ACCENT));
            p.text(c, Align2::CENTER_CENTER, id.to_string(), FontId::proportional(11.5), BG);
        } else {
            p.circle(c, 10.5, Color32::from_rgb(0x0F, 0x14, 0x1A), Stroke::new(1.5, BODY_EDGE));
            p.text(c, Align2::CENTER_CENTER, id.to_string(), FontId::proportional(11.5), TEXT_SOFT);
        }
    }
    local
}

/// Légende numérotée du schéma de la souris (le repère mis en évidence est en vert).
/// `generic` : souris non détaillée, la phrase de bas de légende reste valable pour tous les modèles.
fn mouse_legend(ui: &mut Ui, hot: Option<u8>, generic: bool) {
    ui.vertical(|ui| {
        // Largeur bornée : la phrase d'explication passe à la ligne au lieu d'élargir la carte.
        let w = (ui.available_width() - 6.0).clamp(220.0, 380.0);
        ui.set_max_width(w);
        ui.add_space(8.0);
        for (id, label) in MOUSE_HOTSPOTS {
            let on = hot == Some(id);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                let c = r.center();
                let p = ui.painter();
                if on {
                    p.circle_filled(c, 10.5, ACCENT);
                    p.text(c, Align2::CENTER_CENTER, id.to_string(), FontId::proportional(11.0), BG);
                } else {
                    p.circle(c, 9.5, Color32::from_rgb(0x0F, 0x14, 0x1A), Stroke::new(1.0, BODY_EDGE));
                    p.text(c, Align2::CENTER_CENTER, id.to_string(), FontId::proportional(11.0), TEXT_SOFT);
                }
                ui.add_space(2.0);
                ui.label(RichText::new(label).size(13.0).color(if on { ACCENT } else { TEXT_SOFT }).strong());
            });
            ui.add_space(5.0);
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new(if generic {
                "Libellés génériques : ce modèle n'est pas détaillé par Razer-Rust. Survolez un repère pour le retrouver dans la liste."
            } else {
                "Les boutons 4, 5 et la gâchette sont sur le flanc gauche, sous le pouce. Survolez un réglage plus bas : son repère s'allume."
            })
            .size(11.0)
            .color(MUTED),
        );
    });
}

/// Haut et bas du dégradé des touches éteintes du schéma vectoriel de secours.
const KEY_TOP: Color32 = Color32::from_rgb(0x20, 0x28, 0x32);
const KEY_BOTTOM: Color32 = Color32::from_rgb(0x12, 0x17, 0x1D);

/// Dessine le clavier avec les libellés de la disposition active du PC (5 lignes × 15 touches, la même
/// grille que la matrice LED du Huntsman Mini). Avec une image (mode réactif actif), chaque touche prend
/// la couleur réellement affichée par le clavier, avec un léger halo autour des touches allumées.
fn keyboard_schema(ui: &mut Ui, frame: Option<&LedFrame>, info: &LayoutInfo) {
    let avail = ui.available_width();
    let gap = 4.0;
    let key_w = ((avail - gap * (COLS as f32 - 1.0)) / COLS as f32).clamp(30.0, 44.0);
    let key_h = (key_w * 0.84).round().max(27.0);
    let total_w = key_w * COLS as f32 + gap * (COLS as f32 - 1.0);
    let total_h = key_h * ROWS as f32 + gap * (ROWS as f32 - 1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total_w, total_h), Sense::hover());
    let p = ui.painter_at(rect);

    let led = |r: usize, c: usize| -> Option<(u8, u8, u8)> {
        frame.map(|f| f[r][c]).filter(|rgb| *rgb != (0, 0, 0))
    };
    let key_rect = |r: usize, c0: usize, span: usize| -> egui::Rect {
        let x = rect.left() + c0 as f32 * (key_w + gap);
        let y = rect.top() + r as f32 * (key_h + gap);
        egui::Rect::from_min_size(Pos2::new(x, y), Vec2::new(key_w * span as f32 + gap * (span as f32 - 1.0), key_h))
    };
    // Petit halo autour des touches allumées (dessiné avant les touches).
    if let Some(f) = frame {
        for r in 0..ROWS {
            for c in 0..COLS {
                let (rr, gg, bb) = f[r][c];
                if (rr as u32 + gg as u32 + bb as u32) < 24 {
                    continue;
                }
                let kr = key_rect(r, c, 1).expand(3.0);
                p.rect_filled(kr, CornerRadius::same(9), Color32::from_rgba_unmultiplied(rr, gg, bb, 70));
            }
        }
    }
    // Touches.
    for r in 0..ROWS {
        let mut c = 0usize;
        while c < COLS {
            let label = info.labels[r][c].as_str();
            if r == 4 && c == 4 {
                // Barre d'espace : une seule touche qui couvre les colonnes 4 à 10 (LED au centre, colonne 7).
                let label = info.labels[4][7].as_str();
                let kr = key_rect(4, 4, 7);
                let rgb = led(4, 7);
                let (fill, stroke, text_col) = match rgb {
                    Some((rr, gg, bb)) => {
                        let lum = 0.299 * rr as f32 + 0.587 * gg as f32 + 0.114 * bb as f32;
                        (Color32::from_rgb(rr, gg, bb), Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 40)), if lum > 120.0 { BG } else { TEXT })
                    }
                    None => (Color32::TRANSPARENT, Stroke::new(1.0, CARD_BORDER), MUTED),
                };
                if fill.a() == 0 {
                    grad_rect(&p, kr, 7, KEY_TOP, KEY_BOTTOM);
                    p.rect(kr, CornerRadius::same(7), Color32::TRANSPARENT, stroke, StrokeKind::Inside);
                } else {
                    p.rect(kr, CornerRadius::same(7), fill, stroke, StrokeKind::Inside);
                }
                p.text(kr.center(), Align2::CENTER_CENTER, label, FontId::proportional((key_w * 0.27).clamp(9.5, 12.0)), text_col);
                c = 11;
                continue;
            }
            if !label.is_empty() {
                let kr = key_rect(r, c, 1);
                let rgb = led(r, c);
                let (fill, stroke, text_col) = match rgb {
                    Some((rr, gg, bb)) => {
                        let lum = 0.299 * rr as f32 + 0.587 * gg as f32 + 0.114 * bb as f32;
                        (Color32::from_rgb(rr, gg, bb), Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 40)), if lum > 120.0 { BG } else { TEXT })
                    }
                    None => (Color32::TRANSPARENT, Stroke::new(1.0, CARD_BORDER), TEXT_SOFT),
                };
                if fill.a() == 0 {
                    grad_rect(&p, kr, 7, KEY_TOP, KEY_BOTTOM);
                    p.rect(kr, CornerRadius::same(7), Color32::TRANSPARENT, stroke, StrokeKind::Inside);
                    // Reflet discret sur le bord supérieur de la touche.
                    p.line_segment([Pos2::new(kr.left() + 6.0, kr.top() + 2.5), Pos2::new(kr.right() - 6.0, kr.top() + 2.5)], Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 14)));
                } else {
                    p.rect(kr, CornerRadius::same(7), fill, stroke, StrokeKind::Inside);
                }
                let fs = if label.chars().count() >= 5 { (key_w * 0.23).clamp(8.5, 10.5) } else { (key_w * 0.29).clamp(10.0, 12.5) };
                p.text(kr.center(), Align2::CENTER_CENTER, label, FontId::proportional(fs), text_col);
            }
            c += 1;
        }
    }
}

/// Schéma vectoriel générique pour un produit Razer non détaillé : silhouette selon le type
/// (souris, clavier ou autre produit) dans le même cadre que le schéma de la souris.
fn generic_schema(ui: &mut Ui, kind: DeviceKind) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(228.0, 384.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect(
        rect.shrink(1.0),
        CornerRadius::same(14),
        Color32::from_rgb(0x0F, 0x14, 0x1A),
        Stroke::new(1.0, CARD_BORDER),
        StrokeKind::Inside,
    );
    let c = rect.center();
    let body = Color32::from_rgb(0x1A, 0x21, 0x2A);
    let edge = Stroke::new(1.5, BODY_EDGE);
    match kind {
        DeviceKind::Mouse => {
            // Souris stylisée vue de dessus : corps, séparation des deux boutons, molette, flancs.
            let b = egui::Rect::from_center_size(c + Vec2::new(0.0, 4.0), Vec2::new(108.0, 188.0));
            p.rect_filled(b, CornerRadius::same(50), body);
            p.rect(b, CornerRadius::same(50), Color32::TRANSPARENT, edge, StrokeKind::Inside);
            p.line_segment([Pos2::new(c.x, b.top() + 8.0), Pos2::new(c.x, b.top() + 66.0)], Stroke::new(1.5, BODY_EDGE));
            let wheel = egui::Rect::from_center_size(Pos2::new(c.x, b.top() + 40.0), Vec2::new(12.0, 28.0));
            p.rect(wheel, CornerRadius::same(6), ACCENT_DARK, Stroke::new(1.2, ACCENT_BORDER), StrokeKind::Inside);
            // Flancs (boutons latéraux suggérés).
            p.line_segment([Pos2::new(b.left() + 2.0, c.y + 14.0), Pos2::new(b.left() + 26.0, c.y + 14.0)], Stroke::new(1.5, BODY_EDGE));
            p.line_segment([Pos2::new(b.left() + 2.0, c.y + 30.0), Pos2::new(b.left() + 26.0, c.y + 30.0)], Stroke::new(1.5, BODY_EDGE));
            p.circle_filled(Pos2::new(c.x, b.bottom() - 44.0), 14.0, Color32::from_rgb(0x11, 0x17, 0x1F));
            bolt(&p, Pos2::new(c.x, b.bottom() - 44.0), 15.0, ACCENT);
        }
        DeviceKind::Keyboard => {
            // Clavier stylisé : grille de touches, la barre d'espace allongée et une touche allumée.
            let b = egui::Rect::from_center_size(c, Vec2::new(196.0, 104.0));
            p.rect_filled(b, CornerRadius::same(10), body);
            p.rect(b, CornerRadius::same(10), Color32::TRANSPARENT, edge, StrokeKind::Inside);
            let rows = 5usize;
            let cols = 12usize;
            let pad = 10.0;
            let gap = 4.0;
            let kw = (b.width() - pad * 2.0 - gap * (cols as f32 - 1.0)) / cols as f32;
            let kh = (b.height() - pad * 2.0 - gap * (rows as f32 - 1.0)) / rows as f32;
            for r in 0..rows {
                for k in 0..cols {
                    if r == 4 && (4..8).contains(&k) {
                        continue;
                    }
                    let x = b.left() + pad + k as f32 * (kw + gap);
                    let y = b.top() + pad + r as f32 * (kh + gap);
                    let kr = egui::Rect::from_min_size(Pos2::new(x, y), Vec2::new(kw, kh));
                    let lit = (r == 1 && k == 2) || (r == 2 && k == 5);
                    let (fill, stroke) = if lit {
                        (ACCENT_DARK, Stroke::new(1.0, ACCENT))
                    } else {
                        (Color32::from_rgb(0x24, 0x2D, 0x38), Stroke::new(1.0, CARD_BORDER))
                    };
                    p.rect(kr, CornerRadius::same(3), fill, stroke, StrokeKind::Inside);
                }
            }
            // Barre d'espace (colonnes 4 à 7 de la dernière rangée).
            let x = b.left() + pad + 4.0 * (kw + gap);
            let y = b.top() + pad + 4.0 * (kh + gap);
            let space = egui::Rect::from_min_size(Pos2::new(x, y), Vec2::new(kw * 4.0 + gap * 3.0, kh));
            p.rect(space, CornerRadius::same(3), Color32::from_rgb(0x24, 0x2D, 0x38), Stroke::new(1.0, CARD_BORDER), StrokeKind::Inside);
        }
        DeviceKind::Other => {
            // Autre produit (casque, enceinte, tapis…) : carré arrondi et éclair aux couleurs de l'app.
            let b = egui::Rect::from_center_size(c, Vec2::new(140.0, 140.0));
            p.rect_filled(b, CornerRadius::same(30), body);
            p.rect(b, CornerRadius::same(30), Color32::TRANSPARENT, edge, StrokeKind::Inside);
            p.circle_filled(c, 42.0, ACCENT_DARK);
            p.circle_stroke(c, 42.0, Stroke::new(1.5, ACCENT_BORDER));
            bolt(&p, c, 42.0, ACCENT);
        }
    }
    p.text(
        Pos2::new(c.x, rect.bottom() - 30.0),
        Align2::CENTER_CENTER,
        "SCHÉMA GÉNÉRIQUE",
        FontId::proportional(10.5),
        MUTED,
    );
}

/// Libellé lisible d'un raccourci de macro (0 = aucun).
fn macro_hotkey_text(hotkey: u16) -> String {
    if hotkey == 0 {
        "Sans raccourci".to_string()
    } else {
        macros::hotkey_label(hotkey).to_string()
    }
}
/// Libellé lisible d'une balance : « Centré », « 40 % à gauche », « 25 % à droite ».
fn balance_label(b: f32) -> String {
    if b.abs() < 0.01 {
        "Centré".to_string()
    } else if b < 0.0 {
        format!("{} % à gauche", (-b * 100.0).round() as u32)
    } else {
        format!("{} % à droite", (b * 100.0).round() as u32)
    }
}

/// Nom court d'une sortie audio pour les boutons de choix :
/// « Casque (Realtek(R) Audio) » → « Casque · Realtek », « Haut-parleurs (THX Spatial) » → « Haut-parleurs · THX Spatial ».
fn short_output(name: &str) -> String {
    match name.split_once(" (") {
        Some((dev, rest)) => {
            let vendor = rest.trim_end_matches(')');
            let vendor = vendor.split(" Audio").next().unwrap_or(vendor).replace("(R)", "");
            let vendor = vendor.trim();
            if vendor.is_empty() { dev.to_string() } else { format!("{dev} · {vendor}") }
        }
        None => name.to_string(),
    }
}

/// Niveau de batterie à signaler comme faible (≤ 20 %, hors charge) : sert aux pastilles d'alerte.
fn battery_low(state: &DeviceState) -> Option<u8> {
    let charging = matches!(state.charging, Some(Ok(true)));
    match state.battery {
        Some(Ok(level)) if !charging && level <= crate::worker::BATT_LOW => Some(level),
        _ => None,
    }
}

/// Bouton « puce » avec une infobulle au survol (par exemple le nom complet d'une sortie audio).
fn chip_hover(ui: &mut Ui, label: &str, selected: bool, hover: &str) -> bool {
    let text = RichText::new(label)
        .size(13.0)
        .color(if selected { BG } else { TEXT_SOFT })
        .strong();
    let btn = egui::Button::new(text)
        .fill(if selected { ACCENT } else { CHIP_BG })
        .stroke(if selected { Stroke::NONE } else { Stroke::new(1.0, CARD_BORDER) })
        .corner_radius(15.0)
        .min_size(Vec2::new(0.0, 30.0));
    ui.add(btn).on_hover_text(hover.to_string()).clicked()
}

/// Bouton « puce » : plein vert quand sélectionné.
fn chip(ui: &mut Ui, label: &str, selected: bool) -> bool {
    let text = RichText::new(label)
        .size(13.0)
        .color(if selected { BG } else { TEXT_SOFT })
        .strong();
    let btn = egui::Button::new(text)
        .fill(if selected { ACCENT } else { CHIP_BG })
        .stroke(if selected { Stroke::NONE } else { Stroke::new(1.0, CARD_BORDER) })
        .corner_radius(15.0)
        .min_size(Vec2::new(0.0, 30.0));
    ui.add(btn).clicked()
}

/// Bouton d'action principal (vert) ou secondaire.
fn action_button(ui: &mut Ui, label: &str, primary: bool) -> bool {
    let text = RichText::new(label)
        .size(13.5)
        .color(if primary { BG } else { TEXT })
        .strong();
    let btn = egui::Button::new(text)
        .fill(if primary { ACCENT } else { CHIP_BG })
        .stroke(if primary { Stroke::NONE } else { Stroke::new(1.0, CARD_BORDER) })
        .corner_radius(10.0)
        .min_size(Vec2::new(0.0, 32.0));
    ui.add(btn).clicked()
}

fn pill(ui: &mut Ui, text: &str, color: Color32, bg: Color32, border: Color32) {
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(12.0)
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).color(color).strong());
        });
}

/// Ligne d'appareil peinte à la main dans la sidebar.
/// Nom abrégé (28 caractères au plus) pour les titres de cartes.
fn short_name(name: &str) -> String {
    if name.chars().count() > 28 {
        format!("{}…", name.chars().take(27).collect::<String>())
    } else {
        name.to_string()
    }
}

fn device_row(ui: &mut Ui, name: &str, subtitle: &str, connected: bool, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 60.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    let bg = if selected {
        CARD
    } else if resp.hovered() {
        CARD_HOVER
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected {
        Stroke::new(1.0, ACCENT_BORDER)
    } else {
        Stroke::NONE
    };
    p.rect(rect, 12.0, bg, stroke, StrokeKind::Inside);
    if selected {
        let bar = egui::Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 18.0),
            Pos2::new(rect.left() + 4.0, rect.bottom() - 18.0),
        );
        p.rect_filled(bar, 2.0, ACCENT);
    }
    let dot_c = Pos2::new(rect.left() + 24.0, rect.center().y);
    if connected {
        p.circle_stroke(dot_c, 8.0, Stroke::new(1.5, Color32::from_rgba_unmultiplied(0x44, 0xD6, 0x2C, 90)));
        p.circle_filled(dot_c, 4.5, ACCENT);
    } else {
        p.circle_stroke(dot_c, 4.5, Stroke::new(1.5, MUTED));
    }
    // Les noms très longs (produits détectés) sont abrégés pour tenir dans la barre latérale.
    let shown = if name.chars().count() > 30 {
        format!("{}…", name.chars().take(29).collect::<String>())
    } else {
        name.to_string()
    };
    p.text(
        Pos2::new(rect.left() + 42.0, rect.center().y - 10.0),
        Align2::LEFT_CENTER,
        shown,
        FontId::proportional(13.5),
        if selected { TEXT } else { TEXT_SOFT },
    );
    p.text(
        Pos2::new(rect.left() + 42.0, rect.center().y + 10.0),
        Align2::LEFT_CENTER,
        subtitle,
        FontId::proportional(11.5),
        MUTED,
    );
    resp
}

/// Anneau de recherche animé (écran de connexion) : halo néon et point qui tourne.
fn search_ring(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(96.0), Sense::hover());
    let c = rect.center();
    let p = ui.painter();
    let radius = 34.0;
    p.circle_filled(c, radius + 7.0, Color32::from_rgba_unmultiplied(0x44, 0xD6, 0x2C, 22));
    p.circle_stroke(c, radius, Stroke::new(2.0, TRACK));
    // Comète de 14 points qui tourne autour de l'anneau (1 tour en ~2,4 s).
    let t = ui.ctx().input(|i| i.time);
    let head = (t * std::f64::consts::TAU / 2.4) as f32;
    for k in 0..14 {
        let a = head - k as f32 * 0.11;
        let alpha = (1.0 - k as f32 / 14.0).powf(1.6);
        let pos = Pos2::new(c.x + a.cos() * radius, c.y + a.sin() * radius);
        p.circle_filled(pos, 2.6 - k as f32 * 0.08, ACCENT.gamma_multiply(alpha));
    }
    // Éclair central, comme dans le logo.
    bolt(p, c, 26.0, ACCENT);
}

/// Ligne numérotée du guide de branchement (pastille verte + titre + explication).
fn step_row(ui: &mut Ui, num: &str, title: &str, detail: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
        let p = ui.painter();
        p.circle_filled(rect.center(), 13.0, ACCENT_DARK);
        p.circle_stroke(rect.center(), 13.0, Stroke::new(1.0, ACCENT_BORDER));
        p.text(rect.center(), Align2::CENTER_CENTER, num, FontId::proportional(13.0), ACCENT);
        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(13.5).strong().color(TEXT));
            ui.label(RichText::new(detail).size(12.5).color(MUTED));
        });
    });
}

/// Jauge circulaire (batterie). Centre vierge, l'appelant écrit dedans.
fn gauge(ui: &mut Ui, diameter: f32, fraction: Option<f32>, color: Color32) -> egui::Rect {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::hover());
    let p = ui.painter();
    let center = rect.center();
    let radius = diameter * 0.5 - 8.0;
    p.circle_stroke(center, radius, Stroke::new(9.0, TRACK));
    if let Some(f) = fraction {
        let f = f.clamp(0.0, 1.0);
        if f > 0.002 {
            let segments = ((f * 72.0).ceil() as usize).max(2);
            let start = -std::f32::consts::FRAC_PI_2;
            let sweep = f * std::f32::consts::TAU;
            let mut pts = Vec::with_capacity(segments + 1);
            for i in 0..=segments {
                let a = start + sweep * (i as f32 / segments as f32);
                pts.push(center + Vec2::new(a.cos(), a.sin()) * radius);
            }
            if let (Some(&first), Some(&last)) = (pts.first(), pts.last()) {
                p.circle_filled(first, 4.5, color);
                p.circle_filled(last, 4.5, color);
            }
            p.line(pts, Stroke::new(9.0, color));
        }
    }
    rect
}

/// Petit éclair dessiné (pour l'état « en charge » et le logo).
fn bolt(p: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let pts = vec![
        center + Vec2::new(0.12, -0.5) * size,
        center + Vec2::new(-0.28, 0.06) * size,
        center + Vec2::new(-0.02, 0.06) * size,
        center + Vec2::new(-0.14, 0.5) * size,
        center + Vec2::new(0.28, -0.08) * size,
        center + Vec2::new(0.02, -0.08) * size,
    ];
    p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

fn swatch(ui: &mut Ui, rgb: (u8, u8, u8), selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    let color = Color32::from_rgb(rgb.0, rgb.1, rgb.2);
    if selected {
        p.rect_stroke(rect, 9.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
    } else if resp.hovered() {
        p.rect_stroke(rect, 9.0, Stroke::new(1.5, Color32::from_rgb(0x4A, 0x55, 0x62)), StrokeKind::Inside);
    }
    p.rect_filled(rect.shrink(5.0), 7.0, color);
    resp.clicked()
}

fn error_line(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.5).color(WARN));
}

/// Peint une touche d'un profil RGB (remplace la couleur si la touche en avait déjà une).
fn set_key_color(keys: &mut Vec<KeyColor>, scan: u16, rgb: [u8; 3]) {
    match keys.iter_mut().find(|k| k.scan == scan) {
        Some(k) => k.rgb = rgb,
        None => keys.push(KeyColor { scan, rgb }),
    }
}

/// Ligne cliquable de la liste des fenêtres ouvertes (titre à gauche, exécutable à droite) :
/// renvoie vrai si elle a été cliquée.
fn window_row(ui: &mut Ui, title: &str, exe: &str) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(6), CARD);
    }
    ui.painter().text(
        Pos2::new(rect.left() + 6.0, rect.center().y),
        Align2::LEFT_CENTER,
        short_name(title),
        FontId::proportional(12.5),
        if resp.hovered() { TEXT } else { TEXT_SOFT },
    );
    ui.painter().text(
        Pos2::new(rect.right() - 6.0, rect.center().y),
        Align2::RIGHT_CENTER,
        short_name(exe),
        FontId::proportional(11.0),
        MUTED,
    );
    resp.clicked()
}

impl eframe::App for App {
    /// Appelé à chaque passage de l'interface (la fenêtre n'existe que lorsqu'elle est affichée).
    /// On y suit l'icône près de l'horloge (fermeture définitive demandée, retour au premier plan)
    /// et la vérification de mise à jour.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tray_events(ctx);
        self.poll_update(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Croix de la fenêtre : on laisse la fenêtre se fermer pour de bon et l'interface graphique
        // est entièrement détruite (fenêtre, contexte graphique, textures) ; l'application continue
        // près de l'horloge grâce au worker de fond (réactif, Snap Tap, macros, compteur des piles).
        // Refusé pendant un enregistrement de macro ou un téléchargement de mise à jour ; sans icône
        // disponible (ou pendant l'arrêt de Windows), on ferme normalement l'application.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            if self.macro_recording {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.toast = Some(Toast {
                    ok: false,
                    text: "Enregistrement de macro en cours : cliquez sur « Arrêter » avant de fermer.".into(),
                    at: Instant::now(),
                });
            } else if self.update_dl_rx.is_some() && !crate::tray::system_shutting_down() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.toast = Some(Toast {
                    ok: false,
                    text: "Téléchargement de la mise à jour en cours : attendez la fin avant de fermer la fenêtre.".into(),
                    at: Instant::now(),
                });
            } else if crate::tray::available() && !crate::tray::system_shutting_down() {
                // La boucle principale (main.rs) verra EXIT_HIDE et attendra le clic sur l'icône.
                self.exit.store(crate::EXIT_HIDE, Ordering::Release);
                crate::tray::notify_background();
                return;
            }
        }
        if !self.started {
            self.started = true;
            self.send(Command::Refresh);
            // Réglages gardés par le worker (réactif, Snap Tap, macros) : une fenêtre rouverte
            // après un passage près de l'horloge les retrouve tels quels.
            self.send(Command::SyncUi);
        }
        self.drain_events();
        self.poll_update(&ctx);
        if let Some(t) = &self.toast {
            // Un seul réveil programmé pour la fin de l'affichage (puis ~30 images/s pendant le
            // court fondu de sortie, 0,5 s), au lieu de redessiner 4 fois par seconde pendant 4 s.
            let elapsed = t.at.elapsed();
            if elapsed > TOAST_DURATION {
                self.toast = None;
            } else if elapsed >= TOAST_DURATION - TOAST_FADE {
                ctx.request_repaint_after(Duration::from_millis(33));
            } else {
                ctx.request_repaint_after(TOAST_DURATION - TOAST_FADE - elapsed);
            }
        }
        self.sidebar(ui);
        self.main_panel(ui);
        self.confirm_delete_modal(&ctx);
        self.confirm_macro_delete_modal(&ctx);
        self.toast_layer(&ctx);
    }
}

// ---- Sidebar ----

impl Drop for App {
    fn drop(&mut self) {
        // La fenêtre disparaît : le worker de fond ne doit plus réveiller d'ancien contexte graphique.
        crate::tray::set_ctx(None);
        if self.exit.load(Ordering::Acquire) == crate::EXIT_HIDE {
            // Réduite près de l'horloge : le worker garde tout (réactif, Snap Tap, compteur des
            // piles, profils RGB par jeu) et continue exactement comme avant.
            return;
        }
        // Fermeture définitive : si le mode réactif logiciel tourne encore sur un clavier, on remet
        // l'effet firmware et on attend brièvement que le thread de fond ait traité la demande.
        let active_kbs: Vec<u16> = self
            .states
            .iter()
            .filter(|(_, s)| s.def.kind == DeviceKind::Keyboard && s.reactive)
            .map(|(pid, _)| *pid)
            .collect();
        if active_kbs.is_empty() {
            return;
        }
        for kb in &active_kbs {
            let Some(edit) = self.edits.get(kb).cloned() else { continue };
            let _ = self.tx.send(Command::SetReactive {
                pid: *kb,
                on: false,
                restore: edit.effect,
                rgb: (edit.color[0], edit.color[1], edit.color[2]),
                speed: edit.speed,
                tune: edit.reactive_tune(),
            });
        }
        let deadline = Instant::now() + Duration::from_millis(900);
        while Instant::now() < deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            let got = match self.rx.lock() {
                Ok(g) => g.recv_timeout(left.max(Duration::from_millis(1))),
                Err(_) => break,
            };
            match got {
                Ok(Event::Toast { .. }) => break,
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
}

/// Lance la vérification de la dernière Release dans un thread (l'interface reste fluide).
fn spawn_update_check(ctx: &egui::Context) -> Receiver<Result<crate::update::CheckOutcome, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(crate::update::check());
        ctx.request_repaint();
    });
    rx
}

impl App {
    /// Suit les demandes venues de l'icône près de l'horloge : rouvrir la fenêtre, ou quitter.
    fn tray_events(&mut self, ctx: &egui::Context) {
        use egui::ViewportCommand;
        if crate::tray::take_quit() {
            self.quitting = true;
            crate::tray::shutdown();
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if crate::tray::take_show() {
            // Fenêtre déjà ouverte (relance de l'exécutable) : on la ramène simplement au premier plan.
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            ctx.request_repaint();
        }
    }

    /// Suit la vérification de mise à jour (thread de fond) et le téléchargement en cours.
    fn poll_update(&mut self, ctx: &egui::Context) {
        use crate::update::{CheckOutcome, UpdateState};
        if let Some(rx) = &self.update_rx {
            match rx.try_recv() {
                Ok(Ok(CheckOutcome::Newer(info))) => {
                    self.update_rx = None;
                    self.update = UpdateState::Available(info);
                }
                Ok(Ok(CheckOutcome::UpToDate(tag))) => {
                    self.update_rx = None;
                    self.update = UpdateState::UpToDate(tag);
                }
                Ok(Err(msg)) => {
                    self.update_rx = None;
                    // Vérification automatique du démarrage : un échec reste discret.
                    self.update = if self.update_manual { UpdateState::Failed(msg) } else { UpdateState::Idle };
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.update_rx = None;
                    self.update = if self.update_manual {
                        UpdateState::Failed("vérification interrompue".into())
                    } else {
                        UpdateState::Idle
                    };
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.update_dl_rx {
            match rx.try_recv() {
                Ok(Ok(path)) => {
                    self.update_dl_rx = None;
                    match crate::update::run(&path) {
                        Ok(()) => {
                            // L'installateur est lancé : on ferme vraiment Razer-Rust pour qu'il
                            // puisse remplacer l'exécutable, puis il relance la nouvelle version.
                            self.update = UpdateState::Launched(path);
                            self.quitting = true;
                            crate::tray::shutdown();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(e) => self.update = UpdateState::Failed(e),
                    }
                }
                Ok(Err(e)) => {
                    self.update_dl_rx = None;
                    self.update = UpdateState::Failed(e);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.update_dl_rx = None;
                    self.update = UpdateState::Failed("téléchargement interrompu".into());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    /// Relance une vérification de mise à jour (« Vérifier les mises à jour », « Réessayer »).
    fn start_update_check(&mut self, ctx: &egui::Context) {
        if self.update_rx.is_some() || self.update_dl_rx.is_some() {
            return;
        }
        self.update = crate::update::UpdateState::Checking;
        self.update_manual = true;
        self.update_rx = Some(spawn_update_check(ctx));
    }

    /// Lance le téléchargement de la mise à jour dans un thread (l'interface reste fluide).
    fn start_update_download(&mut self, ctx: &egui::Context, info: crate::update::ReleaseInfo) {
        if self.update_dl_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.update_dl_rx = Some(rx);
        self.update = crate::update::UpdateState::Downloading(info.clone());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::update::download(&info));
            ctx.request_repaint();
        });
    }

    /// Pied de la barre latérale : état de la mise à jour et accès à la vérification.
    fn update_footer(&mut self, ui: &mut Ui) {
        use crate::update::UpdateState;
        let mut download: Option<crate::update::ReleaseInfo> = None;
        let mut recheck = false;
        ui.vertical(|ui| {
            match &self.update {
                UpdateState::Available(info) => {
                    if update_button(ui, &format!("Mise à jour {} disponible", info.tag), "Installer maintenant") {
                        download = Some(info.clone());
                    }
                    ui.add_space(4.0);
                    recheck = link_button(ui, "Vérifier à nouveau");
                }
                UpdateState::Checking => {
                    ui.label(RichText::new("Recherche de mise à jour…").size(11.5).color(ACCENT));
                }
                UpdateState::UpToDate(tag) => {
                    ui.label(RichText::new(format!("À jour · {tag}")).size(11.5).color(MUTED));
                    ui.add_space(2.0);
                    recheck = link_button(ui, "Vérifier à nouveau");
                }
                UpdateState::Downloading(_) => {
                    ui.label(RichText::new("Téléchargement de la mise à jour…").size(11.5).color(ACCENT));
                }
                UpdateState::Launched(_) => {
                    ui.label(RichText::new("Installation en cours…").size(11.5).color(ACCENT));
                }
                UpdateState::Failed(msg) => {
                    ui.add(
                        egui::Label::new(RichText::new(format!("Mise à jour impossible : {msg}")).size(11.0).color(WARN)).wrap(),
                    );
                    ui.add_space(2.0);
                    recheck = link_button(ui, "Réessayer");
                }
                UpdateState::Idle => {
                    recheck = link_button(ui, "Vérifier les mises à jour");
                }
            }
            if crate::tray::available() {
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(
                        RichText::new("Fermer la fenêtre laisse l'app active près de l'horloge.").size(10.5).color(MUTED),
                    )
                    .wrap(),
                );
            }
        });
        if let Some(info) = download {
            let ctx = ui.ctx().clone();
            self.start_update_download(&ctx, info);
        }
        if recheck {
            let ctx = ui.ctx().clone();
            self.start_update_check(&ctx);
        }
    }
}
impl App {
    fn sidebar(&mut self, root: &mut Ui) {
        egui::Panel::left("sidebar")
            .resizable(false)
            .exact_size(272.0)
            .frame(
                Frame::new()
                    .fill(SIDEBAR_BG)
                    .inner_margin(Margin { left: 18, right: 18, top: 22, bottom: 18 }),
            )
            .show(root, |ui| {
                // Logo + titre.
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
                    ui.painter().rect_filled(rect, 11.0, ACCENT);
                    bolt(ui.painter(), rect.center(), 24.0, BG);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add_space(1.0);
                        ui.label(RichText::new("RAZER-RUST").size(17.0).strong().color(TEXT));
                        ui.label(RichText::new("Contrôle local · sans Synapse").size(11.0).color(MUTED));
                    });
                });
                ui.add_space(26.0);
                section_label(ui, "APPAREILS");
                ui.add_space(4.0);

                let mut clicked: Option<u16> = None;
                if self.present.is_empty() {
                    // Aucun appareil Razer branché : on ne montre ni la souris ni le clavier de
                    // l'installation d'origine, seulement la recherche de connexion (pour tout le
                    // monde, y compris quelqu'un qui n'a aucun matériel Razer).
                    if device_row(ui, "Recherche de connexion", "En attente d'un appareil", true, self.welcome).clicked() {
                        clicked = Some(WELCOME_ID);
                    }
                    ui.add_space(6.0);
                } else {
                    // Appareils du registre : les deux produits détaillés, puis tout autre produit Razer détecté.
                    for def in crate::devices::all() {
                        let connected = self.present.contains(&def.pid);
                        let subtitle = match def.kind {
                            DeviceKind::Mouse => format!("Souris · {:04X}", def.pid),
                            DeviceKind::Keyboard => format!("Clavier · {:04X}", def.pid),
                            DeviceKind::Other => format!("Produit Razer · {:04X}", def.pid),
                        };
                        if device_row(ui, def.name, &subtitle, connected, !self.welcome && self.selected == def.pid).clicked() {
                            clicked = Some(def.pid);
                        }
                        ui.add_space(6.0);
                    }
                }
                ui.add_space(8.0);
                section_label(ui, "OUTILS");
                ui.add_space(4.0);
                // Pseudo-appareil « Casque & micro » : volume / sourdine de Windows.
                let audio_ok = matches!(&self.audio, Some(a) if matches!(&a.output, Some(Ok(_))));
                if device_row(ui, "Casque & micro", "Audio Windows · volume", audio_ok, !self.welcome && self.selected == HEADSET_ID).clicked() {
                    clicked = Some(HEADSET_ID);
                }
                ui.add_space(6.0);
                // Pseudo-appareil « Macros » : raccourcis clavier F6–F12.
                let macros_sub = if self.macro_recording {
                    "Enregistrement en cours…".to_string()
                } else {
                    format!("{} enregistrée(s) · raccourcis", self.macros.len())
                };
                let macros_on = self.macro_recording || !self.macros.is_empty();
                if device_row(ui, "Macros", &macros_sub, macros_on, !self.welcome && self.selected == MACROS_ID).clicked() {
                    clicked = Some(MACROS_ID);
                }
                if let Some(pid) = clicked {
                    if pid == WELCOME_ID {
                        self.welcome = true;
                    } else {
                        self.open_page(pid);
                    }
                }

                // Pied de sidebar, collé en bas.
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    // Pied de sidebar : version + état de la mise à jour.
                    ui.add_space(2.0);
                    ui.label(RichText::new(format!("v{} · contrôle local, sans Synapse", crate::update::CURRENT)).size(11.0).color(MUTED));
                    self.update_footer(ui);
                    ui.add_space(10.0);
                    let sep = ui.available_rect_before_wrap();
                    ui.painter().hline(sep.x_range(), sep.bottom(), Stroke::new(1.0, CARD_BORDER));
                    ui.add_space(8.0);
                });
            });
    }
}

// ---- Panneau principal ----

impl App {
    fn main_panel(&mut self, root: &mut Ui) {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(26)))
            .show(root, |ui| {
                let pid = self.selected;
                // Le niveau du micro n'est lu en continu que lorsque la vue « Casque & micro » est affichée.
                let watch_mic = !self.welcome && pid == HEADSET_ID;
                if watch_mic != self.mic_watch {
                    self.mic_watch = watch_mic;
                    if !watch_mic {
                        self.mic_level = 0.0;
                    }
                    self.send(Command::WatchMic { on: watch_mic });
                }
                // Aucun appareil Razer détecté : rien de l'installation d'origine, seulement la recherche.
                if self.welcome {
                    self.welcome_panel(ui);
                    return;
                }
                if pid == HEADSET_ID {
                    self.headset_panel(ui);
                    return;
                }
                if pid == MACROS_ID {
                    self.macros_panel(ui);
                    return;
                }
                let state = self.states.get(&pid).cloned();
                let Some(state) = state else { return };
                let def = state.def;

                // En-tête.
                ui.horizontal(|ui| {
                    ui.label(RichText::new(def.name).size(22.0).strong().color(TEXT));
                    ui.add_space(4.0);
                    let kind = match def.kind {
                        DeviceKind::Mouse => "SOURIS",
                        DeviceKind::Keyboard => "CLAVIER",
                        DeviceKind::Other => "PRODUIT RAZER",
                    };
                    pill(ui, kind, TEXT_SOFT, CHIP_BG, CARD_BORDER);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Actualiser").size(12.5).color(TEXT_SOFT))
                                    .fill(CHIP_BG)
                                    .stroke(Stroke::new(1.0, CARD_BORDER))
                                    .corner_radius(10.0),
                            )
                            .on_hover_text("Relire les réglages de l'appareil")
                            .clicked()
                        {
                            self.profile_names = profiles::list(pid);
                            self.send(Command::Refresh);
                        }
                        ui.add_space(4.0);
                        if state.connected {
                            pill(ui, "Connecté", ACCENT, ACCENT_DARK, ACCENT_BORDER);
                        } else {
                            pill(ui, "Non détecté", MUTED, CHIP_BG, CARD_BORDER);
                        }
                        // Alerte batterie faible : visible dès l'en-tête de l'appareil.
                        if let Some(level) = battery_low(&state) {
                            pill(ui, &format!("Batterie faible · {level} %"), DANGER, Color32::from_rgb(0x2A, 0x14, 0x14), Color32::from_rgb(0x7A, 0x2E, 0x2E));
                        }
                    });
                });
                ui.add_space(14.0);

                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    if !state.connected {
                        self.disconnected_card(ui, &def);
                        return;
                    }
                    match def.kind {
                        DeviceKind::Mouse => self.mouse_view(ui, &state, &def),
                        DeviceKind::Keyboard => self.keyboard_view(ui, &state, &def),
                        DeviceKind::Other => self.other_view(ui, &state, &def),
                    }
                });
            });
    }

    // -- Écran de recherche de connexion (aucun appareil Razer détecté) --
    fn welcome_panel(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Recherche de connexion").size(22.0).strong().color(TEXT));
            ui.add_space(4.0);
            pill(ui, "RECHERCHE EN COURS", ACCENT, ACCENT_DARK, ACCENT_BORDER);
        });
        ui.add_space(14.0);
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Carte principale : anneau animé, message, bouton de recherche immédiate.
            card(ui, |ui| {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    search_ring(ui);
                    ui.add_space(16.0);
                    ui.label(RichText::new("Aucun périphérique Razer détecté").size(18.0).strong().color(TEXT));
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Branchez votre clavier ou votre souris Razer, puis rallumez-le. La recherche est automatique : \
                             l'appareil s'affichera ici et s'ouvrira tout seul dès qu'il sera reconnu.",
                        )
                        .size(13.5)
                        .color(TEXT_SOFT),
                    );
                    ui.add_space(16.0);
                    if action_button(ui, "Rechercher maintenant", true) {
                        self.send(Command::Refresh);
                    }
                });
                ui.add_space(16.0);
            });
            ui.add_space(14.0);
            // Guide de branchement en trois étapes.
            card(ui, |ui| {
                section_label(ui, "COMMENT BRANCHER VOTRE APPAREIL");
                ui.add_space(10.0);
                step_row(ui, "1", "Branchez", "Câble USB, ou récepteur sans fil 2,4 GHz sur un port USB de l'ordinateur.");
                ui.add_space(10.0);
                step_row(ui, "2", "Allumez", "Interrupteur sous la souris ou au dos du clavier. Un clavier filaire n'a rien à allumer.");
                ui.add_space(10.0);
                step_row(ui, "3", "Laissez faire la recherche", "L'appareil est reconnu en quelques secondes. Sinon, cliquez sur « Rechercher maintenant ».");
            });
            ui.add_space(14.0);
            // Compatibilité, pour savoir à quoi s'attendre avec un autre matériel.
            card(ui, |ui| {
                section_label(ui, "QUELS APPAREILS SONT PRIS EN CHARGE ?");
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Contrôle complet (éclairage, DPI, batterie, boutons…) : Razer Basilisk V3 X HyperSpeed et Razer Huntsman Mini.",
                    )
                    .size(13.0)
                    .color(TEXT_SOFT),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Autres produits Razer (claviers, souris, casques…) : reconnus automatiquement, avec les réglages génériques disponibles.",
                    )
                    .size(13.0)
                    .color(TEXT_SOFT),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Pas de matériel Razer ? « Casque & micro » et « Macros », dans la colonne de gauche, fonctionnent avec n'importe quel PC.",
                    )
                    .size(13.0)
                    .color(MUTED),
                );
            });
        });
        // Anneau animé : la fenêtre se redessine à ~20 images/s tant que cet écran est affiché.
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }

    fn disconnected_card(&mut self, ui: &mut Ui, def: &DeviceDef) {
        card(ui, |ui| {
            ui.add_space(18.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Appareil non détecté").size(17.0).strong().color(TEXT));
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "Branchez ou rallumez « {} » puis relancez la recherche.",
                        def.name
                    ))
                    .size(13.0)
                    .color(MUTED),
                );
                ui.add_space(14.0);
                if action_button(ui, "Rechercher", true) {
                    self.send(Command::Refresh);
                }
            });
            ui.add_space(18.0);
        });
    }

    // -- Souris --
    fn mouse_view(&mut self, ui: &mut Ui, state: &DeviceState, def: &DeviceDef) {
        // Souris non détaillée (produit détecté) : schéma et cartes génériques, sans les réglages propres à la Basilisk.
        if !def.is_featured() {
            self.other_view(ui, state, def);
            return;
        }
        // Cartes « Batterie » et « Sensibilité » côte à côte, à la même hauteur.
        self.battery_dpi_row(ui, state, def);
        ui.add_space(10.0);
        self.lighting_card(ui, state, def);
        ui.add_space(10.0);
        self.schema_card(ui, def);
        ui.add_space(10.0);
        // Les étages DPI sont désormais dans la carte « Sensibilité », juste au-dessus.
        self.trigger_card(ui, state);
        ui.add_space(10.0);
        self.hypershift_card(ui, state);
        ui.add_space(10.0);
        self.side_buttons_card(ui, state);
        ui.add_space(10.0);
        self.long_press_card(ui);
        ui.add_space(10.0);
        self.profiles_card(ui, def);
    }

    /// Range les cartes « Batterie » et « Sensibilité » côte à côte. Elles partagent la même
    /// hauteur : celle de la plus haute des deux, retenue d'une image à l'autre pour que leurs
    /// bords hauts et bas coïncident (sauf pendant l'image qui suit un changement de contenu).
    fn battery_dpi_row(&mut self, ui: &mut Ui, state: &DeviceState, def: &DeviceDef) {
        let avail = ui.available_width();
        let battery_w = 262.0_f32.min(avail * 0.42).max(220.0);
        let stored = self.mouse_row_h;
        let mut natural = 0.0f32;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(battery_w);
                natural = natural.max(self.battery_card(ui, state, stored));
            });
            ui.add_space(8.0);
            ui.vertical(|ui| {
                natural = natural.max(self.dpi_card(ui, state, def, stored));
            });
        });
        if (natural - stored).abs() > 0.5 {
            // Une image de plus pour que les deux cartes prennent la hauteur commune.
            self.mouse_row_h = natural;
            ui.ctx().request_repaint();
        }
    }

    /// Carte « VOTRE SOURIS » : photo réelle de la Basilisk V3 X HyperSpeed + repères numérotés.
    /// Pour un autre produit (PID inconnu), le schéma vectoriel raffiné prend le relais.
    /// Le repère du réglage survolé plus bas s'allume (et inversement, survoler un repère le nomme).
    fn schema_card(&mut self, ui: &mut Ui, def: &DeviceDef) {
        let prior = self.hover_hotspot.take();
        let mut local: Option<u8> = None;
        // Photo réelle uniquement pour la souris détaillée ; tout autre produit a droit à un schéma vectoriel.
        let featured = def.is_featured();
        let photo = if self.photos && def.pid == crate::devices::BASILISK.pid { self.tex_mouse.clone() } else { None };
        let title = if featured {
            "Basilisk V3 X HyperSpeed · vue de dessus".to_string()
        } else if photo.is_some() {
            "Vue de dessus".to_string()
        } else {
            format!("{} · schéma générique", short_name(def.name))
        };
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_label(ui, "VOTRE SOURIS");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(title).size(11.0).color(MUTED));
                });
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                local = match &photo {
                    Some(tex) => mouse_photo(ui, tex, prior),
                    None => mouse_schema(ui, prior),
                };
                ui.add_space(14.0);
                mouse_legend(ui, local.or(prior), !featured);
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new(match (&photo, featured) {
                    (Some(_), true) => "Photo produit © Razer · repères ajoutés par Razer-Rust. Aucune image externe n'est requise : tout est intégré à l'application.",
                    (Some(_), false) => "Photo produit © Razer · repères ajoutés par Razer-Rust.",
                    (None, true) => "Schéma vectoriel de secours (photo non disponible pour ce produit) · repères ajoutés par Razer-Rust.",
                    (None, false) => "Schéma vectoriel générique (produit non détaillé) · repères ajoutés par Razer-Rust.",
                })
                .size(10.5)
                .color(MUTED),
            );
        });
        if local.or(prior).is_some() {
            // Le survol des cartes situées plus bas est connu après le dessin du schéma :
            // on redessine une image de plus pour que le repère suive tout de suite.
            ui.ctx().request_repaint();
        }
    }

    /// Une ligne « libellé + liste d'actions » pour un bouton (couche 0 ou 1). Renvoie vrai si l'utilisateur la survole.
    fn action_row(&mut self, ui: &mut Ui, label: &str, hint: &str, pid: u16, slot: &ButtonSlot, layer: u8, allow_hypershift: bool) -> bool {
        let button = slot.id;
        let map = if layer == 0 { slot.normal } else { slot.hyper };
        let action = btn_action(&map);
        let def_action = default_action(button, layer);
        let selected_text = if action == def_action { default_label(button, layer) } else { action_label(action) };
        // Largeurs adaptées à la place disponible (carte étroite ou colonne sur deux).
        let avail = ui.available_width();
        let label_w = if avail < 420.0 { 102.0 } else { 116.0 };
        let combo_w = (avail - label_w - 10.0).clamp(120.0, 214.0);
        let mut hovered = false;
        ui.horizontal(|ui| {
            ui.add_sized(
                [label_w, 24.0],
                egui::Label::new(RichText::new(label).size(12.5).color(TEXT_SOFT)).truncate(),
            );
            let resp = egui::ComboBox::from_id_salt(("btn_action", button, layer))
                .width(combo_w)
                .selected_text(RichText::new(selected_text).size(12.5))
                .show_ui(ui, |ui| {
                    for opt in action_options(button, layer, allow_hypershift) {
                        let text = match opt {
                            None => default_label(button, layer),
                            Some(a) => action_label(a),
                        };
                        let sel = match opt {
                            None => action == def_action,
                            Some(a) => action == a && action != def_action,
                        };
                        if ui.selectable_label(sel, text).clicked() {
                            let new_map = match opt {
                                None => default_map(button, layer).unwrap_or(map),
                                Some(a) => action_map(a, layer, &map),
                            };
                            if !new_map.same_action(&map) {
                                self.send(Command::SetButtonMap { pid, button, layer, map: new_map });
                            }
                        }
                    }
                });
            hovered = resp.response.hovered();
        });
        // Réglage fin d'une touche clavier : modificateur + touche.
        if action == BtnAction::Key && map.id == 2 && map.len >= 2 {
            let (mods, usage) = (map.data[0], map.data[1]);
            let key_w = (avail - label_w - 4.0 - 70.0 - 14.0).clamp(84.0, 138.0);
            ui.horizontal(|ui| {
                ui.add_space(label_w + 4.0);
                let mod_text = HID_MODS.iter().find(|(_, m)| *m == mods).map(|(n, _)| *n).unwrap_or("Perso");
                egui::ComboBox::from_id_salt(("btn_mod", button, layer))
                    .width(70.0)
                    .selected_text(RichText::new(mod_text).size(12.0))
                    .show_ui(ui, |ui| {
                        for (name, m) in HID_MODS {
                            if ui.selectable_label(mods == m, name).clicked() && m != mods {
                                self.send(Command::SetButtonMap { pid, button, layer, map: ButtonMap::key(m, usage) });
                            }
                        }
                    });
                let key_text = HID_KEYS.iter().find(|(_, u)| *u == usage).map(|(n, _)| *n).unwrap_or("Autre touche");
                egui::ComboBox::from_id_salt(("btn_key", button, layer))
                    .width(key_w)
                    .selected_text(RichText::new(key_text).size(12.0))
                    .show_ui(ui, |ui| {
                        for &(name, u) in HID_KEYS {
                            if ui.selectable_label(usage == u, name).clicked() && u != usage {
                                self.send(Command::SetButtonMap { pid, button, layer, map: ButtonMap::key(mods, u) });
                            }
                        }
                    });
            });
        }
        if !hint.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(label_w + 4.0);
                ui.vertical(|ui| {
                    ui.set_max_width((avail - label_w - 16.0).max(110.0));
                    ui.label(RichText::new(hint).size(11.0).color(MUTED));
                });
            });
        }
        ui.add_space(6.0);
        hovered
    }

    /// Carte « GÂCHETTE & HYPERSHIFT » : action de la gâchette multifonction (repère 6) et son rôle HyperShift.
    fn trigger_card(&mut self, ui: &mut Ui, state: &DeviceState) {
        let pid = state.def.pid;
        let buttons = match &state.buttons {
            Some(Ok(list)) => list.clone(),
            Some(Err(e)) => {
                card(ui, |ui| {
                    section_label(ui, "GÂCHETTE & HYPERSHIFT");
                    ui.add_space(4.0);
                    error_line(ui, "Lecture impossible");
                    ui.label(RichText::new(e).size(11.5).color(MUTED));
                });
                return;
            }
            None => return,
        };
        card(ui, |ui| {
            section_label(ui, "GÂCHETTE & HYPERSHIFT");
            ui.add_space(6.0);
            let Some(slot) = buttons.iter().find(|b| b.id == 57).copied() else {
                ui.label(RichText::new("Gâchette non détectée sur cet appareil.").size(12.0).color(MUTED));
                return;
            };
            if self.action_row(ui, "Gâchette", "Quand vous l'appuyez (clic milieu par défaut).", pid, &slot, 0, true) {
                self.hover_hotspot = Some(6);
            }
            if self.action_row(ui, "Rôle HyperShift", "Maintenue, elle active les actions secondaires.", pid, &slot, 1, false) {
                self.hover_hotspot = Some(6);
            }
            if slot.hyper.is_hypershift() {
                pill(ui, "HyperShift prêt", ACCENT, ACCENT_DARK, ACCENT_BORDER);
            } else {
                pill(ui, "HyperShift inactif", WARN, CHIP_BG, CARD_BORDER);
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Choisissez « Par défaut (HyperShift) » ci-dessus pour que la gâchette active de nouveau les actions secondaires.")
                        .size(11.5)
                        .color(MUTED),
                );
            }
        });
    }

    /// Carte « ACTIONS HYPERSHIFT » : ce que fait chaque bouton quand la gâchette est maintenue (couche 1).
    fn hypershift_card(&mut self, ui: &mut Ui, state: &DeviceState) {
        let pid = state.def.pid;
        let buttons = match &state.buttons {
            Some(Ok(list)) => list.clone(),
            _ => return,
        };
        card(ui, |ui| {
            section_label(ui, "ACTIONS HYPERSHIFT");
            ui.label(RichText::new("Gâchette maintenue, chaque bouton exécute l'action choisie ici.").size(11.5).color(MUTED));
            ui.add_space(8.0);
            ui.columns(2, |cols| {
                let left: [u8; 3] = [3, 4, 5];
                let right: [u8; 3] = [96, 9, 10];
                for (ci, ids) in [left, right].into_iter().enumerate() {
                    for id in ids {
                        let Some(slot) = buttons.iter().find(|b| b.id == id).copied() else { continue };
                        if self.action_row(&mut cols[ci], Self::button_row_label(id), "", pid, &slot, 1, false) {
                            self.hover_hotspot = Some(hotspot_of(id));
                        }
                    }
                }
            });
        });
    }

    /// Carte « BOUTONS LATÉRAUX » : action normale (couche 0) des boutons 4 et 5.
    fn side_buttons_card(&mut self, ui: &mut Ui, state: &DeviceState) {
        let pid = state.def.pid;
        let buttons = match &state.buttons {
            Some(Ok(list)) => list.clone(),
            _ => return,
        };
        if !buttons.iter().any(|b| b.id == 4 || b.id == 5) {
            return;
        }
        card(ui, |ui| {
            section_label(ui, "BOUTONS LATÉRAUX · APPUI NORMAL");
            ui.label(RichText::new("Quand la gâchette n'est pas maintenue (couche normale).").size(11.5).color(MUTED));
            ui.add_space(8.0);
            for id in [4u8, 5u8] {
                let Some(slot) = buttons.iter().find(|b| b.id == id).copied() else { continue };
                if self.action_row(ui, Self::button_row_label(id), "", pid, &slot, 0, false) {
                    self.hover_hotspot = Some(hotspot_of(id));
                }
            }
            ui.label(
                RichText::new("Mémorisé dans la souris : tout fonctionne sans Razer-Rust ouvert. « DPI momentané » baisse la sensibilité tant que le bouton est tenu.")
                    .size(11.0)
                    .color(MUTED),
            );
        });
    }

    /// Carte « APPUI LONG · RACCOURCIS » : quand un bouton de la souris reste enfoncé au-delà
    /// d'un seuil, un raccourci se déclenche (piste suivante, lecture/pause, macro…) ; un appui
    /// court garde l'action normale du bouton (précédent, suivant, clic molette). L'appui long
    /// est géré par logiciel (crochet souris) : il fonctionne tant que Razer-Rust est ouvert.
    fn long_press_card(&mut self, ui: &mut Ui) {
        let cfg = self.mouse_hold.clone();
        let macros = self.macros.clone();
        let mut threshold = cfg.threshold_ms;
        let mut threshold_changed = false;
        let mut send_threshold = false;
        // (bouton, nouveau raccourci ; None = appui normal) à envoyer au worker.
        let mut changes: Vec<(u8, Option<HoldAction>)> = Vec::new();
        card(ui, |ui| {
            section_label(ui, "APPUI LONG · RACCOURCIS");
            ui.label(
                RichText::new("Quand un bouton reste enfoncé plus longtemps que le seuil, il déclenche le raccourci choisi (par exemple rester appuyé sur le bouton 5 pour passer la piste suivante). Un appui court garde l'action normale du bouton (précédent, suivant, clic molette).")
                    .size(12.5)
                    .color(TEXT_SOFT),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Durée d'appui qui déclenche (ms)").size(12.0).color(TEXT_SOFT));
                ui.add_space(8.0);
                let r = ui.add(
                    egui::DragValue::new(&mut threshold)
                        .range(mousehold::MIN_THRESHOLD_MS..=mousehold::MAX_THRESHOLD_MS)
                        .speed(10),
                );
                // Pendant un glissé, la valeur s'affiche tout de suite mais n'est envoyée au worker
                // qu'au relâchement (une seule écriture au lieu d'une par pas de glissé).
                if r.changed() {
                    threshold_changed = true;
                    if !r.dragged() {
                        send_threshold = true;
                    }
                }
                if r.drag_stopped() {
                    send_threshold = true;
                }
            });
            ui.add_space(8.0);
            for button in mousehold::HOLD_BUTTONS {
                let current = cfg.get(button).cloned();
                let selected = match &current {
                    None => "Aucun (appui normal)".to_string(),
                    Some(a) => a.label(),
                };
                ui.horizontal(|ui| {
                    let avail = ui.available_width();
                    let label_w = if avail < 420.0 { 150.0 } else { 190.0 };
                    let combo_w = (avail - label_w - 10.0).clamp(150.0, 260.0);
                    ui.add_sized(
                        [label_w, 24.0],
                        egui::Label::new(RichText::new(mousehold::button_label(button)).size(12.5).color(TEXT_SOFT)).truncate(),
                    );
                    egui::ComboBox::from_id_salt(("hold_action", button))
                        .width(combo_w)
                        .selected_text(RichText::new(selected).size(12.5))
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(current.is_none(), "Aucun (appui normal)").clicked() && current.is_some() {
                                changes.push((button, None));
                            }
                            for action in mousehold::MEDIA_ACTIONS {
                                let sel = current.as_ref() == Some(&action);
                                if ui.selectable_label(sel, action.label()).clicked() && !sel {
                                    changes.push((button, Some(action)));
                                }
                            }
                            if !macros.is_empty() {
                                ui.separator();
                                ui.label(RichText::new("Macros enregistrées").size(11.0).color(MUTED));
                                for m in &macros {
                                    let action = HoldAction::Macro(m.name.clone());
                                    let sel = current.as_ref() == Some(&action);
                                    if ui.selectable_label(sel, action.label()).clicked() && !sel {
                                        changes.push((button, Some(action)));
                                    }
                                }
                            }
                            // Raccourci vers une macro supprimée depuis : il reste visible pour le
                            // constater, et peut être remplacé ou retiré ici.
                            if let Some(HoldAction::Macro(name)) = &current {
                                if !macros.iter().any(|m| m.name == *name) {
                                    ui.separator();
                                    ui.label(
                                        RichText::new(format!("Macro « {name} » : supprimée depuis, ce raccourci ne fait plus rien"))
                                            .size(11.0)
                                            .color(WARN),
                                    );
                                }
                            }
                        });
                });
                ui.add_space(4.0);
            }
            ui.add_space(2.0);
            ui.label(
                RichText::new("Exécutés par Razer-Rust (crochet souris) : les raccourcis fonctionnent tant que Razer-Rust est ouvert, gardés d'une session à l'autre. Les raccourcis multimédia agissent sur le lecteur actif de Windows (musique, vidéo, navigateur) ; « Macro » rejoue une macro enregistrée dans Macros.")
                    .size(11.5)
                    .color(MUTED),
            );
        });
        if threshold_changed {
            self.mouse_hold.threshold_ms = threshold;
        }
        if send_threshold || !changes.is_empty() {
            for (button, action) in &changes {
                self.mouse_hold.set(*button, action.clone());
            }
            self.mouse_hold = self.mouse_hold.clone().sanitized();
            self.send(Command::SetMouseHold { threshold_ms: self.mouse_hold.threshold_ms, bindings: changes });
        }
    }

    /// Carte « BATTERIE ». Renvoie la hauteur naturelle de son contenu pour l'aligner sur la carte voisine.
    fn battery_card(&mut self, ui: &mut Ui, state: &DeviceState, min_h: f32) -> f32 {
        card_h(ui, min_h, |ui| {
            section_label(ui, "BATTERIE");
            ui.add_space(6.0);
            let battery = state.battery.clone();
            let charging = state.charging.clone().and_then(|r| r.ok()).unwrap_or(false);

            let (fraction, color) = match &battery {
                Some(Ok(p)) => {
                    let c = if *p >= 40 {
                        ACCENT
                    } else if *p >= 15 {
                        WARN
                    } else {
                        DANGER
                    };
                    (Some(*p as f32 / 100.0), c)
                }
                _ => (None, MUTED),
            };

            ui.vertical_centered(|ui| {
                ui.add_space(4.0);
                let rect = gauge(ui, 130.0, fraction, color);
                let p = ui.painter();
                match &battery {
                    Some(Ok(pct)) => {
                        let text_pos = rect.center() + Vec2::new(0.0, if charging { -8.0 } else { 0.0 });
                        p.text(
                            text_pos,
                            Align2::CENTER_CENTER,
                            format!("{pct} %"),
                            FontId::proportional(30.0),
                            TEXT,
                        );
                        if charging {
                            bolt(p, rect.center() + Vec2::new(0.0, 22.0), 16.0, ACCENT);
                        }
                    }
                    Some(Err(_)) => {
                        p.text(rect.center(), Align2::CENTER_CENTER, "—", FontId::proportional(30.0), MUTED);
                    }
                    None => {}
                }
            });
            ui.add_space(10.0);
            match (&battery, &state.charging) {
                (Some(Ok(_)), Some(Ok(true))) => {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("En charge").size(13.0).strong().color(ACCENT));
                    });
                }
                (Some(Ok(_)), _) => {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("Sur batterie").size(13.0).color(TEXT_SOFT));
                    });
                }
                (Some(Err(e)), _) => {
                    error_line(ui, "Lecture impossible");
                    ui.label(RichText::new(e).size(11.5).color(MUTED));
                }
                _ => {}
            }
            ui.add_space(6.0);
            if let Some(level) = battery_low(state) {
                // Alerte batterie faible : même message que le toast et la notification Windows,
                // pour que l'information reste visible dans la carte tant que le niveau est bas.
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(format!("Batterie faible · {level} %")).size(13.0).strong().color(DANGER));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("La souris clignote en rouge. Rechargez ou remplacez les piles : l'alerte s'arrête au-dessus de 25 % ou dès que la souris est en charge.")
                            .size(11.5)
                            .color(TEXT_SOFT),
                    );
                });
                ui.add_space(6.0);
            }
            ui.vertical_centered(|ui| {
                if matches!(battery, Some(Err(_))) && action_button(ui, "Réessayer", false) {
                    self.send(Command::Refresh);
                }
            });
            ui.add_space(4.0);
            // Information honnête : le pourcentage vient du firmware de la souris (calibré pour des
            // piles alcalines) ; avec des piles rechargeables il reste approximatif malgré le lissage.
            ui.label(
                RichText::new("Niveau estimé par la souris (approximatif avec des piles rechargeables : il peut faire des bonds, les variations isolées sont ignorées).")
                    .size(11.0)
                    .color(MUTED),
            );

            // ---- Calculateur de piles rechargeables (estimation par le temps d'utilisation) ----
            ui.add_space(10.0);
            let sep = ui.available_rect_before_wrap();
            ui.painter().hline(sep.x_range(), sep.top(), Stroke::new(1.0, CARD_BORDER));
            ui.add_space(10.0);
            section_label(ui, "CALCULATEUR DE PILES");
            ui.add_space(4.0);
            let pid = state.pid;
            let mut edit = self.edit(pid).clone();
            if let Some(p) = &state.piles {
                if !edit.pile_init {
                    edit.pile_cap = p.capacity_mah;
                    edit.pile_init = true;
                }
                let mut send_cfg = false;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Capacité des piles (mAh)").size(11.0).color(MUTED));
                    let r = ui.add(
                        egui::DragValue::new(&mut edit.pile_cap)
                            .range(piles::MIN_CAPACITY_MAH..=piles::MAX_CAPACITY_MAH)
                            .speed(25),
                    );
                    if r.changed() {
                        send_cfg = true;
                    }
                });
                ui.add_space(6.0);
                // L'autonomie d'une charge n'est pas saisie : elle est calculée à partir de la capacité
                // (loi linéaire, consommation moyenne supposée constante ≈ 4,4 mA, 2000 mAh ≈ 450 h).
                let auto_h = p.autonomy_h();
                ui.label(
                    RichText::new(format!("Autonomie estimée : ≈ {:.0} h", auto_h.round()))
                        .size(12.5)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    RichText::new(format!(
                        "Calculée d'après la capacité ({} mAh), avec une consommation moyenne supposée d'environ {:.1} mA (2000 mAh ≈ 450 h sur cette souris).",
                        p.capacity_mah,
                        piles::AVG_CURRENT_MA
                    ))
                    .size(11.0)
                    .color(MUTED),
                );
                ui.add_space(8.0);
                let est = p.estimate();
                let ec = if est >= 40.0 {
                    ACCENT
                } else if est >= 15.0 {
                    WARN
                } else {
                    DANGER
                };
                ui.label(RichText::new(format!("Reste estimé : {:.0} %", est.round())).size(13.5).strong().color(ec));
                ui.add_space(2.0);
                // Barre de progression de l'estimation.
                let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
                ui.painter().rect_filled(bar, CornerRadius::same(3), CHIP_BG);
                let frac = (est / 100.0).clamp(0.0, 1.0);
                if frac > 0.0 {
                    let fill = egui::Rect::from_min_size(bar.min, Vec2::new((bar.width() * frac).max(6.0), bar.height()));
                    ui.painter().rect_filled(fill, CornerRadius::same(3), ec);
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Utilisées : {} · reste environ {}",
                        duration_label(p.used_secs as u64),
                        duration_label(p.remaining_secs() as u64)
                    ))
                    .size(11.5)
                    .color(TEXT_SOFT),
                );
                if p.changed_at > 0 {
                    let since = piles::now_secs().saturating_sub(p.changed_at);
                    ui.label(
                        RichText::new(format!("Piles en place depuis {}", duration_label(since)))
                            .size(11.0)
                            .color(MUTED),
                    );
                }
                if let (Some(Ok(meas)), false) = (&battery, charging) {
                    ui.label(
                        RichText::new(format!("La souris indique {meas} % (pour comparaison : son calcul est fait pour des piles alcalines)."))
                            .size(11.0)
                            .color(MUTED),
                    );
                }
                ui.add_space(6.0);
                if action_button(ui, "J'ai changé les piles", false) {
                    self.send(Command::PileChanged { pid });
                }
                if send_cfg {
                    self.send(Command::PileConfig { pid, capacity_mah: edit.pile_cap });
                }
            }
            self.edits.insert(pid, edit);
            ui.add_space(6.0);
            ui.label(
                RichText::new("Estimation calculée à partir du temps où la souris est connectée et Razer-Rust ouvert (il ne compte pas quand l'application est fermée) et de l'autonomie déduite de la capacité : c'est une estimation, pas la jauge de la souris. En vrai, baisser le taux de sondage ou l'éclairage augmente l'autonomie.")
                    .size(11.0)
                    .color(MUTED),
            );        })
        .1
    }

    /// Carte « SENSIBILITÉ (DPI) », taux de sondage et étages DPI. Renvoie la hauteur naturelle du contenu.
    fn dpi_card(&mut self, ui: &mut Ui, state: &DeviceState, def: &DeviceDef, min_h: f32) -> f32 {
        let pid = def.pid;
        let max = def.dpi_max.max(100);
        let dpi = state.dpi.clone();
        let polling = state.polling.clone();
        let mut edit = self.edit(pid).clone();
        let mut apply_stages = false;

        let natural = card_h(ui, min_h, |ui| {
            section_label(ui, "SENSIBILITÉ (DPI)");
            ui.add_space(4.0);

            match &dpi {
                Some(Ok((x, y))) => {
                    ui.horizontal(|ui| {
                        let shown = if edit.link_xy {
                            format!("{}", edit.dpi_x)
                        } else {
                            format!("{} × {}", edit.dpi_x, edit.dpi_y)
                        };
                        ui.label(RichText::new(shown).size(32.0).strong().color(TEXT));
                        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                            ui.add_space(3.0);
                            ui.label(RichText::new("DPI").size(12.0).color(MUTED).strong());
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if *x != edit.dpi_x || *y != edit.dpi_y {
                                ui.label(RichText::new(format!("appareil : {x} × {y}")).size(11.5).color(MUTED));
                            }
                        });
                    });
                    let _ = (x, y);
                }
                Some(Err(e)) => {
                    ui.label(RichText::new("— DPI").size(28.0).strong().color(MUTED));
                    error_line(ui, "Lecture impossible");
                    ui.label(RichText::new(e).size(11.5).color(MUTED));
                    ui.add_space(4.0);
                }
                None => {
                    ui.label(RichText::new("…").size(28.0).color(MUTED));
                }
            }

            ui.add_space(8.0);
            let mut changed = false;
            if edit.link_xy {
                let r = ui.add(
                    egui::Slider::new(&mut edit.dpi_x, 100..=max)
                        .logarithmic(true)
                        .trailing_fill(true)
                        .show_value(false),
                );
                changed |= r.changed();
                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                    edit.dpi_y = edit.dpi_x;
                    edit.dpi_dirty = false;
                    self.send(Command::SetDpi { pid, x: edit.dpi_x, y: edit.dpi_x });
                }
            } else {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("X").size(12.0).color(MUTED));
                    let r = ui.add(egui::Slider::new(&mut edit.dpi_x, 100..=max).logarithmic(true).trailing_fill(true).show_value(false));
                    changed |= r.changed();
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        edit.dpi_dirty = false;
                        self.send(Command::SetDpi { pid, x: edit.dpi_x, y: edit.dpi_y });
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Y").size(12.0).color(MUTED));
                    let r = ui.add(egui::Slider::new(&mut edit.dpi_y, 100..=max).logarithmic(true).trailing_fill(true).show_value(false));
                    changed |= r.changed();
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        edit.dpi_dirty = false;
                        self.send(Command::SetDpi { pid, x: edit.dpi_x, y: edit.dpi_y });
                    }
                });
            }
            if changed {
                edit.dpi_dirty = true;
            }

            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut edit.link_xy, RichText::new("Lier X et Y").size(12.5).color(TEXT_SOFT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("max {max}")).size(11.5).color(MUTED));
                });
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for preset in DPI_PRESETS {
                    if preset > max {
                        continue;
                    }
                    let selected = edit.link_xy && edit.dpi_x == preset;
                    if chip(ui, &preset.to_string(), selected) {
                        edit.dpi_x = preset;
                        edit.dpi_y = preset;
                        edit.dpi_dirty = false;
                        self.send(Command::SetDpi { pid, x: preset, y: preset });
                    }
                }
            });

            ui.add_space(10.0);
            let sep_rect = ui.available_rect_before_wrap();
            ui.painter().hline(sep_rect.x_range(), sep_rect.top(), Stroke::new(1.0, CARD_BORDER));
            ui.add_space(10.0);

            section_label(ui, "TAUX DE SONDAGE");
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                match &polling {
                    Some(Ok(current)) => {
                        for hz in [125u16, 500, 1000] {
                            if chip(ui, &format!("{hz} Hz"), *current == hz) {
                                self.send(Command::SetPolling { pid, hz });
                            }
                        }
                    }
                    Some(Err(e)) => {
                        ui.vertical(|ui| {
                            ui.set_max_width(300.0);
                            error_line(ui, "Lecture impossible");
                            ui.label(RichText::new(e).size(11.5).color(MUTED));
                        });
                    }
                    None => {}
                }
            });

            // Étages DPI : le bouton DPI physique change d'étage. Intégrés ici, avec la sensibilité.
            if matches!(&state.stages, Some(Ok(_))) {
                ui.add_space(10.0);
                let sep2 = ui.available_rect_before_wrap();
                ui.painter().hline(sep2.x_range(), sep2.top(), Stroke::new(1.0, CARD_BORDER));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    section_label(ui, "ÉTAGES DPI");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if edit.stages_dirty { "Appliquer" } else { "Réappliquer" };
                        if action_button(ui, label, edit.stages_dirty) {
                            apply_stages = true;
                        }
                    });
                });
                ui.label(RichText::new("Le bouton DPI physique change d'étage.").size(11.5).color(MUTED));
                ui.add_space(4.0);
                if edit.stages.is_empty() {
                    ui.label(RichText::new("Chargement…").size(12.5).color(MUTED));
                } else {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        for stage in edit.stages.iter_mut() {
                            // Le firmware renvoie le numéro d'étage (champ « index », 1 à 5), pas sa position.
                            let stage_index = stage.index;
                            let active = stage_index == edit.active_stage;
                            ui.horizontal(|ui| {
                                if ui
                                    .radio(active, format!("#{stage_index}"))
                                    .on_hover_text("Étage actif")
                                    .clicked()
                                {
                                    edit.active_stage = stage_index;
                                    edit.stages_dirty = true;
                                }
                                let mut x = stage.x;
                                let r = ui.add(
                                    egui::DragValue::new(&mut x)
                                        .range(100..=max)
                                        .speed(10.0)
                                        .suffix(" dpi"),
                                );
                                if r.changed() {
                                    stage.x = x;
                                    stage.y = x;
                                    edit.stages_dirty = true;
                                }
                            });
                        }
                    });
                }
            }
        })
        .1;
        if apply_stages {
            let stages = edit.stages.clone();
            self.send(Command::SetDpiStages { pid, active: edit.active_stage, stages });
            edit.stages_dirty = false;
        }
        self.edits.insert(pid, edit);
        natural
    }

    /// Libellé d'un bouton de la souris dans les cartes d'actions.
    fn button_row_label(button: u8) -> &'static str {
        match button {
            3 => "Clic molette",
            4 => "Bouton 4 arrière",
            5 => "Bouton 5 avant",
            57 => "Gâchette",
            96 => "Bouton DPI",
            9 => "Molette haut",
            10 => "Molette bas",
            _ => "Bouton",
        }
    }

    // -- Profils JSON --
    /// Construit un profil à partir du réglage affiché (état de l'appareil + édition en cours).
    fn snapshot_profile(&mut self, pid: u16, name: &str) -> Profile {
        let mut p = Profile::new(name);
        let Some(state) = self.states.get(&pid).cloned() else { return p };
        let edit = self.edits.get(&pid).cloned().unwrap_or_else(Edit::new);
        if let Some(Ok((x, y))) = &state.dpi {
            p.dpi_x = Some(*x);
            p.dpi_y = Some(*y);
        }
        if let Some(Ok((_, stages))) = &state.stages {
            let list = if edit.stages.is_empty() { stages.clone() } else { edit.stages.clone() };
            if !list.is_empty() {
                p.stages = Some(profiles::stages_to_cfg(&list));
                p.active_stage = Some(edit.active_stage.max(1));
            }
        }
        if let Some(Ok(hz)) = &state.polling {
            p.poll_hz = Some(*hz);
        }
        if let Some(Ok(b)) = &state.brightness {
            p.brightness = Some(*b);
        }
        // Effet : le réactif logiciel s'il tourne sur le clavier, sinon l'effet choisi.
        p.effect = Some(if state.reactive { "reactive".to_string() } else { edit.effect.key().to_string() });
        p.color = Some(edit.color);
        p.speed = Some(edit.speed);
        if let Some(Ok(buttons)) = &state.buttons {
            for slot in buttons {
                if matches!(slot.id, 3 | 4 | 5 | 57 | 96 | 9 | 10) {
                    p.buttons.push(ButtonCfg::from_map(slot.id, 0, &slot.normal));
                }
                // Couche HyperShift : tout sauf la gâchette elle-même (son rôle HyperShift reste en place).
                if matches!(slot.id, 3 | 4 | 5 | 96 | 9 | 10) {
                    p.buttons.push(ButtonCfg::from_map(slot.id, 1, &slot.hyper));
                } else if slot.id == 57 && !slot.hyper.is_hypershift() {
                    p.buttons.push(ButtonCfg::from_map(slot.id, 1, &slot.hyper));
                }
            }
        }
        p.reactive_speed = Some(edit.reactive_speed);
        p.reactive_bloom = Some(edit.reactive_bloom);
        p.reactive_random = Some(edit.reactive_random);
        p
    }

    /// Recopie un profil appliqué dans les champs d'édition de l'interface (pour que l'affichage suive tout de suite).
    fn adopt_profile_in_edit(&mut self, pid: u16, p: &Profile) {
        let edit = self.edits.entry(pid).or_insert_with(Edit::new);
        if let Some(x) = p.dpi_x {
            edit.dpi_x = x;
            edit.dpi_y = p.dpi_y.unwrap_or(x);
            edit.dpi_dirty = false;
        }
        if let Some(cfgs) = &p.stages {
            if !cfgs.is_empty() {
                edit.stages = cfgs
                    .iter()
                    .enumerate()
                    .take(5)
                    .map(|(i, s)| DpiStage { index: i as u8 + 1, x: s.x, y: s.y })
                    .collect();
                edit.active_stage = p.active_stage.unwrap_or(1).clamp(1, edit.stages.len() as u8);
                edit.stages_dirty = false;
            }
        }
        if let Some(eff) = p.effect() {
            edit.effect = eff;
            edit.color_dirty = false;
        }
        if let Some(c) = p.color {
            edit.color = c;
        }
        if let Some(s) = p.speed {
            edit.speed = s;
        }
        if let Some(b) = p.brightness {
            edit.brightness = b;
            edit.bright_dirty = false;
        }
        if let Some(s) = p.reactive_speed {
            edit.reactive_speed = s.clamp(1, 4);
        }
        if let Some(b) = p.reactive_bloom {
            edit.reactive_bloom = b.min(100);
        }
        if let Some(r) = p.reactive_random {
            edit.reactive_random = r;
        }
    }

    /// Carte « PROFILS » : enregistrer le réglage actuel, appliquer ou supprimer un profil JSON.
    fn profiles_card(&mut self, ui: &mut Ui, def: &DeviceDef) {
        let pid = def.pid;
        let names = self.profile_names.clone();
        let last = profiles::last_name(pid);
        let mut op: Option<ProfileOp> = None;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_label(ui, "PROFILS");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("{} enregistré(s) · {}", names.len(), profiles::dir_display())).size(11.0).color(MUTED));
                });
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new("Un profil mémorise les réglages de cet appareil : DPI, étages, sondage, éclairage, boutons (couche normale et HyperShift) et réglages du réactif. Le dernier profil appliqué est ré-appliqué tout seul au démarrage.")
                    .size(12.0)
                    .color(MUTED),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_profile_name)
                        .hint_text("Ex. Bureau, Jeu, Nuit")
                        .desired_width(240.0)
                        .char_limit(profiles::MAX_NAME),
                );
                if action_button(ui, "Enregistrer le réglage actuel", true) {
                    op = Some(ProfileOp::Save);
                }
            });
            ui.add_space(6.0);
            if names.is_empty() {
                ui.label(RichText::new("Aucun profil pour cet appareil pour l'instant.").size(12.0).color(MUTED));
            } else {
                for name in &names {
                    ui.horizontal(|ui| {
                        let is_last = last.as_deref().map(|l| l.eq_ignore_ascii_case(name)).unwrap_or(false);
                        ui.label(RichText::new(name).size(13.0).color(TEXT).strong());
                        if is_last {
                            pill(ui, "Dernier choisi", ACCENT, ACCENT_DARK, ACCENT_BORDER);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if action_button(ui, "Supprimer", false) {
                                op = Some(ProfileOp::Delete(name.clone()));
                            }
                            if action_button(ui, "Appliquer", false) {
                                op = Some(ProfileOp::Apply(name.clone()));
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            }
        });
        match op {
            Some(ProfileOp::Save) => {
                let name = self.new_profile_name.trim().to_string();
                match profiles::valid_name(&name) {
                    Ok(clean) => {
                        let p = self.snapshot_profile(pid, &clean);
                        match profiles::save(pid, &p) {
                            Ok(()) => {
                                self.new_profile_name.clear();
                                self.profile_names = profiles::list(pid);
                                self.toast = Some(Toast { ok: true, text: format!("Profil « {clean} » enregistré"), at: Instant::now() });
                            }
                            Err(e) => self.toast = Some(Toast { ok: false, text: format!("Échec : {e}"), at: Instant::now() }),
                        }
                    }
                    Err(e) => self.toast = Some(Toast { ok: false, text: e, at: Instant::now() }),
                }
            }
            Some(ProfileOp::Apply(name)) => match profiles::load(pid, &name) {
                Ok(p) => {
                    self.adopt_profile_in_edit(pid, &p);
                    self.send(Command::ApplyProfile { pid, profile: p });
                }
                Err(e) => self.toast = Some(Toast { ok: false, text: e, at: Instant::now() }),
            },
            Some(ProfileOp::Delete(name)) => {
                // Un profil supprimé ne revient pas : on demande confirmation.
                self.confirm_delete = Some(name);
            }
            None => {}
        }
    }

    /// Petite fenêtre de confirmation avant de supprimer un profil.
    fn confirm_delete_modal(&mut self, ctx: &egui::Context) {
        let Some(name) = self.confirm_delete.clone() else { return };
        let pid = self.selected;
        let mut close = false;
        let mut confirmed = false;
        egui::Window::new("Supprimer le profil")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(Frame::new().fill(CARD).stroke(Stroke::new(1.0, CARD_BORDER)).corner_radius(16.0).inner_margin(Margin::same(18)))
            .show(ctx, |ui| {
                ui.set_width(330.0);
                ui.label(RichText::new(format!("Supprimer définitivement le profil « {name} » ?")).size(13.5).color(TEXT));
                ui.add_space(4.0);
                ui.label(RichText::new("Les réglages actuels de l'appareil ne changent pas.").size(12.0).color(MUTED));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if action_button(ui, "Supprimer", true) {
                        confirmed = true;
                        close = true;
                    }
                    if action_button(ui, "Annuler", false) {
                        close = true;
                    }
                });
            });
        if confirmed {
            match profiles::delete(pid, &name) {
                Ok(()) => {
                    self.profile_names = profiles::list(pid);
                    self.toast = Some(Toast { ok: true, text: format!("Profil « {name} » supprimé"), at: Instant::now() });
                }
                Err(e) => self.toast = Some(Toast { ok: false, text: format!("Échec : {e}"), at: Instant::now() }),
            }
        }
        if close {
            self.confirm_delete = None;
        }
    }

    // -- Casque & micro (audio Windows) --
    /// Panneau principal de la vue « Casque & micro » : sortie utilisée, volume, sourdine, balance et niveau du micro.
    fn headset_panel(&mut self, ui: &mut Ui) {
        let audio_ok = matches!(&self.audio, Some(a)
            if matches!(&a.output, Some(Ok(_))) || matches!(&a.input, Some(Ok(_))));
        ui.horizontal(|ui| {
            ui.label(RichText::new("Casque & micro").size(22.0).strong().color(TEXT));
            ui.add_space(4.0);
            pill(ui, "AUDIO WINDOWS", TEXT_SOFT, CHIP_BG, CARD_BORDER);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Actualiser").size(12.5).color(TEXT_SOFT))
                            .fill(CHIP_BG)
                            .stroke(Stroke::new(1.0, CARD_BORDER))
                            .corner_radius(10.0),
                    )
                    .on_hover_text("Relire le volume et la sourdine de Windows")
                    .clicked()
                {
                    self.send(Command::Refresh);
                }
                ui.add_space(4.0);
                if audio_ok {
                    pill(ui, "Connecté", ACCENT, ACCENT_DARK, ACCENT_BORDER);
                } else {
                    pill(ui, "Non détecté", MUTED, CHIP_BG, CARD_BORDER);
                }
            });
        });
        ui.add_space(14.0);
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            self.headset_view(ui);
        });
    }

    /// Vue « Casque & micro » : sortie audio utilisée, volume / sourdine / balance du casque,
    /// volume / sourdine et niveau en direct du micro.
    fn headset_view(&mut self, ui: &mut Ui) {
        let audio = self.audio.clone();
        if audio.is_none() {
            card(ui, |ui| {
                ui.add_space(8.0);
                ui.label(RichText::new("Lecture de l'audio Windows…").size(13.0).color(MUTED));
                ui.add_space(8.0);
            });
            return;
        }
        let audio = audio.unwrap();

        // Choix de la sortie par défaut : utile seulement s'il y a plusieurs sorties actives
        // (casque, haut-parleurs, sortie virtuelle THX…).
        let out_id = audio
            .output
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map(|e| e.id.clone())
            .unwrap_or_default();
        if audio.outputs.len() > 1 {
            card(ui, |ui| {
                section_label(ui, "SORTIE AUDIO UTILISÉE");
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Choisissez ce que vous voulez entendre (casque, haut-parleurs, sortie virtuelle). C'est le même réglage que la sortie par défaut de Windows, fait d'un clic ici.")
                        .size(12.5)
                        .color(TEXT_SOFT),
                );
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for dev in &audio.outputs {
                        let selected = dev.id == out_id;
                        if chip_hover(ui, &short_output(&dev.name), selected, &dev.name) && !selected {
                            self.send(Command::SetOutput { id: dev.id.clone() });
                        }
                    }
                });
            });
            ui.add_space(10.0);
        }

        card(ui, |ui| {
            section_label(ui, "CASQUE · SORTIE AUDIO");
            ui.add_space(6.0);
            match &audio.output {
                Some(Ok(ep)) => {
                    let name = ep.name.clone();
                    let stereo = ep.stereo;
                    ui.label(RichText::new(name).size(13.0).color(TEXT_SOFT));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Volume").size(12.5).color(TEXT_SOFT));
                        let r = ui.add(
                            egui::Slider::new(&mut self.audio_vol[0], 0.0..=1.0)
                                .show_value(false)
                                .trailing_fill(true)
                                .custom_formatter(|v, _| format!("{} %", (v * 100.0).round() as u32)),
                        );
                        ui.label(RichText::new(format!("{} %", (self.audio_vol[0] * 100.0).round() as u32)).size(14.0).strong().color(TEXT));
                        self.audio_dragging[0] = r.dragged();
                        if r.drag_stopped() || (r.changed() && !r.dragged()) {
                            self.audio_dragging[0] = false;
                            self.send(Command::SetVolume { input: false, volume: self.audio_vol[0] });
                        }
                    });
                    if stereo {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Balance").size(12.5).color(TEXT_SOFT));
                            let r = ui.add(
                                egui::Slider::new(&mut self.audio_balance, -1.0..=1.0)
                                    .show_value(false)
                                    .trailing_fill(true),
                            );
                            self.audio_bal_dragging = r.dragged();
                            let b = self.audio_balance;
                            ui.label(RichText::new(balance_label(b)).size(12.5).color(if b.abs() < 0.01 { MUTED } else { TEXT }));
                            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                                self.audio_bal_dragging = false;
                                self.send(Command::SetBalance { balance: b });
                            }
                        });
                    }
                    ui.add_space(6.0);
                    let muted = self.audio_mute[0];
                    if chip(ui, if muted { "Son coupé · rétablir" } else { "Couper le son du casque" }, muted) {
                        self.audio_mute[0] = !muted;
                        self.send(Command::SetMute { input: false, mute: !muted });
                    }
                }
                Some(Err(e)) => {
                    error_line(ui, "Aucune sortie audio contrôlable");
                    ui.label(RichText::new(e).size(11.5).color(MUTED));
                }
                None => {}
            }
        });
        ui.add_space(10.0);

        // Retombée douce du vumètre entre deux mesures (le worker en envoie environ 14 par seconde).
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        self.mic_level = (self.mic_level - dt * 1.6).max(0.0);

        card(ui, |ui| {
            section_label(ui, "MICRO · ENTRÉE AUDIO");
            ui.add_space(6.0);
            match &audio.input {
                Some(Ok(ep)) => {
                    let name = ep.name.clone();
                    ui.label(RichText::new(name).size(13.0).color(TEXT_SOFT));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Volume").size(12.5).color(TEXT_SOFT));
                        let r = ui.add(
                            egui::Slider::new(&mut self.audio_vol[1], 0.0..=1.0)
                                .show_value(false)
                                .trailing_fill(true)
                                .custom_formatter(|v, _| format!("{} %", (v * 100.0).round() as u32)),
                        );
                        ui.label(RichText::new(format!("{} %", (self.audio_vol[1] * 100.0).round() as u32)).size(14.0).strong().color(TEXT));
                        self.audio_dragging[1] = r.dragged();
                        if r.drag_stopped() || (r.changed() && !r.dragged()) {
                            self.audio_dragging[1] = false;
                            self.send(Command::SetVolume { input: true, volume: self.audio_vol[1] });
                        }
                    });
                    ui.add_space(8.0);
                    // Vumètre : barre qui suit le niveau du micro pour vérifier qu'il capte bien la voix.
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Niveau").size(12.5).color(TEXT_SOFT));
                        let w = (ui.available_width() - 150.0).clamp(80.0, 300.0);
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 10.0), Sense::hover());
                        let frac = self.mic_level.sqrt().clamp(0.0, 1.0);
                        let p = ui.painter();
                        p.rect_filled(rect, CornerRadius::same(5), Color32::from_rgb(0x0E, 0x12, 0x16));
                        if frac > 0.015 {
                            let mut fill = rect;
                            fill.set_width((rect.width() * frac).max(10.0));
                            let color = if frac > 0.88 {
                                DANGER
                            } else if frac > 0.68 {
                                WARN
                            } else {
                                ACCENT
                            };
                            p.rect_filled(fill, CornerRadius::same(5), color);
                        }
                        let muted = self.audio_mute[1];
                        let state = if muted {
                            "Micro coupé"
                        } else if self.mic_level > 0.02 {
                            "Son détecté"
                        } else {
                            "Parlez pour tester"
                        };
                        ui.label(RichText::new(state).size(11.5).color(if self.mic_level > 0.02 && !muted { ACCENT } else { MUTED }));
                    });
                    ui.add_space(6.0);
                    let muted = self.audio_mute[1];
                    if chip(ui, if muted { "Micro coupé · réactiver" } else { "Couper le micro" }, muted) {
                        self.audio_mute[1] = !muted;
                        self.send(Command::SetMute { input: true, mute: !muted });
                    }
                }
                Some(Err(e)) => {
                    error_line(ui, "Aucune entrée micro contrôlable");
                    ui.label(RichText::new(e).size(11.5).color(MUTED));
                }
                None => {}
            }
        });
        ui.add_space(10.0);

        card(ui, |ui| {
            section_label(ui, "BASSES, ÉGALISEUR ET EFFETS");
            ui.add_space(4.0);
            ui.label(
                RichText::new("Le choix de la sortie, le volume, la sourdine, la balance et le niveau du micro ci-dessus agissent directement sur le son de Windows, quel que soit le casque. En revanche, les basses, l'égaliseur, le mode « jeu / film / musique » et les effets surround sont calculés par le pilote du casque (Realtek Audio Console, THX Spatial ou l'application Razer) : une application légère et sans droits administrateur ne peut pas les piloter. Ils restent à régler dans ce logiciel-là.")
                    .size(12.5)
                    .color(TEXT_SOFT),
            );
            ui.add_space(8.0);
            if action_button(ui, "Ouvrir les réglages audio de Windows", false) {
                let _ = std::process::Command::new("control.exe").arg("mmsys.cpl").spawn();
            }
        });
    }
    // -- Éclairage (commun souris / clavier) --
    fn lighting_card(&mut self, ui: &mut Ui, state: &DeviceState, def: &DeviceDef) {
        let pid = def.pid;
        let mut edit = self.edit(pid).clone();
        let brightness = state.brightness.clone();

        card(ui, |ui| {
            section_label(ui, "ÉCLAIRAGE RGB");
            ui.add_space(8.0);

            // Effets.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for effect in Effect::all() {
                    let selected = edit.effect == effect;
                    if chip(ui, effect.label(), selected) {
                        edit.effect = effect;
                        edit.color_dirty = false;
                        self.send(Command::SetEffect {
                            pid,
                            effect,
                            rgb: (edit.color[0], edit.color[1], edit.color[2]),
                            speed: edit.speed,
                        });
                    }
                }
            });
            ui.add_space(10.0);

            // Couleur + vitesse.
            if edit.uses_color() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    ui.label(RichText::new("Couleur").size(12.5).color(TEXT_SOFT));
                    ui.add_space(4.0);
                    let current = (edit.color[0], edit.color[1], edit.color[2]);
                    for c in SWATCHES {
                        if swatch(ui, c, current == c) {
                            edit.color = [c.0, c.1, c.2];
                            edit.color_dirty = false;
                            self.send(Command::SetEffect {
                                pid,
                                effect: edit.effect,
                                rgb: c,
                                speed: edit.speed,
                            });
                        }
                    }
                    ui.add_space(4.0);
                    let picker = egui::color_picker::color_edit_button_srgb(ui, &mut edit.color);
                    if picker.changed() {
                        edit.color_dirty = true;
                    }
                    let hex = format!("#{:02X}{:02X}{:02X}", edit.color[0], edit.color[1], edit.color[2]);
                    ui.label(RichText::new(hex).size(12.0).color(MUTED).monospace());
                    if edit.color_dirty {
                        let rgb = (edit.color[0], edit.color[1], edit.color[2]);
                        if action_button(ui, "Appliquer la couleur", true) {
                            edit.color_dirty = false;
                            self.send(Command::SetEffect { pid, effect: edit.effect, rgb, speed: edit.speed });
                        }
                    }
                });
                if edit.effect == Effect::Reactive {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Vitesse").size(12.5).color(TEXT_SOFT));
                        let r = ui.add(egui::Slider::new(&mut edit.speed, 1..=4).trailing_fill(true).show_value(false));
                        if r.drag_stopped() || (r.changed() && !r.dragged()) {
                            self.send(Command::SetEffect {
                                pid,
                                effect: edit.effect,
                                rgb: (edit.color[0], edit.color[1], edit.color[2]),
                                speed: edit.speed,
                            });
                        }
                        ui.label(RichText::new(["", "Lente", "Douce", "Rapide", "Très rapide"][edit.speed.clamp(1, 4) as usize]).size(12.0).color(MUTED));
                    });
                }
            } else {
                ui.label(
                    RichText::new(match edit.effect {
                        Effect::None => "Le rétroéclairage est éteint.",
                        Effect::Spectrum => "Le spectre fait défiler toutes les couleurs automatiquement.",
                        _ => "La vague traverse le rétroéclairage en continu.",
                    })
                    .size(12.5)
                    .color(MUTED),
                );
            }

            ui.add_space(10.0);
            let sep_rect = ui.available_rect_before_wrap();
            ui.painter().hline(sep_rect.x_range(), sep_rect.top(), Stroke::new(1.0, CARD_BORDER));
            ui.add_space(10.0);

            // Luminosité.
            match &brightness {
                Some(Ok(_)) => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Luminosité").size(12.5).color(TEXT_SOFT));
                        let r = ui.add(
                            egui::Slider::new(&mut edit.brightness, 0..=255)
                                .trailing_fill(true)
                                .show_value(false)
                                .custom_formatter(|v, _| format!("{} %", (v * 100.0 / 255.0).round() as u32)),
                        );
                        ui.label(
                            RichText::new(format!("{} %", (edit.brightness as f32 * 100.0 / 255.0).round() as u32))
                                .size(13.0)
                                .strong()
                                .color(TEXT),
                        );
                        if r.changed() {
                            edit.bright_dirty = true;
                        }
                        if r.drag_stopped() || (r.changed() && !r.dragged()) {
                            edit.bright_dirty = false;
                            self.send(Command::SetBrightness { pid, value: edit.brightness });
                        }
                    });
                }
                Some(Err(e)) => {
                    error_line(ui, "Luminosité : lecture impossible");
                    ui.label(RichText::new(e).size(11.5).color(MUTED));
                }
                None => {}
            }
        });
        self.edits.insert(pid, edit);
    }

    // -- Clavier --
    fn keyboard_view(&mut self, ui: &mut Ui, state: &DeviceState, def: &DeviceDef) {
        self.lighting_card(ui, state, def);
        ui.add_space(10.0);

        // Disposition réelle du clavier du PC (langue choisie dans Windows), lue une fois puis gardée en cache.
        let info = layout::current();
        let featured = def.is_featured();
        // Matrice 5 × 15 connue du firmware du Huntsman Mini : seuls ces claviers ont l'aperçu en direct.
        let detailed = def.pid == crate::devices::HUNTSMAN.pid;

        // Photo réelle du clavier détaillé (ou schéma vectoriel), avec les lettres de VOTRE disposition
        // superposées et l'aperçu en direct de l'image envoyée au clavier quand le réactif tourne.
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_label(ui, &format!("VOTRE CLAVIER · {}", info.kind));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if state.reactive && detailed && self.live_frame.is_some() {
                        pill(ui, "APERÇU EN DIRECT", ACCENT, ACCENT_DARK, ACCENT_BORDER);
                    }
                });
            });
            ui.add_space(2.0);
            if state.reactive && detailed {
                ui.label(
                    RichText::new("Les touches s'allument comme sur votre clavier : appuyez, martelez une touche et regardez la couleur se diffuser autour.")
                        .size(12.0)
                        .color(MUTED),
                );
            } else if detailed {
                ui.label(
                    RichText::new(format!("Disposition « {} » de votre PC, superposée aux touches du Huntsman Mini. Activez le réactif ci-dessous pour voir le clavier s'éclairer ici, en direct.", info.name))
                        .size(12.0)
                        .color(MUTED),
                );
            } else {
                ui.label(
                    RichText::new(format!("Disposition « {} » de votre PC. Ce produit n'est pas détaillé par Razer-Rust : le schéma reste générique.", info.name))
                        .size(12.0)
                        .color(MUTED),
                );
            }
            ui.add_space(8.0);
            let frame = if state.reactive && detailed { self.live_frame.as_ref() } else { None };
            let photo = if self.photos && featured { self.tex_kb.clone() } else { None };
            match &photo {
                Some(tex) => keyboard_photo(ui, tex, frame, &info),
                None => keyboard_schema(ui, frame, &info),
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(match (&photo, featured) {
                    (Some(_), _) => "Photo produit © Razer (clavier QWERTY d'origine) · lettres de votre disposition et aperçu en direct ajoutés par Razer-Rust.",
                    (None, true) => "Schéma vectoriel du Huntsman Mini (photo désactivée) · lettres de votre disposition et aperçu en direct ajoutés par Razer-Rust.",
                    (None, false) => "Schéma vectoriel générique (produit non détaillé) · lettres de votre disposition ajoutées par Razer-Rust.",
                })
                .size(10.5)
                .color(MUTED),
            );
        });
        ui.add_space(10.0);

        if detailed {
            self.reactive_card(ui, state, def);
            ui.add_space(10.0);
        }
        self.snap_tap_card(ui);
        ui.add_space(10.0);
        self.rgb_profiles_card(ui);
        ui.add_space(10.0);
        self.profiles_card(ui, def);
    }

    /// Carte « SNAP TAP » : émulation logicielle, le firmware du Huntsman Mini ne le gère pas.
    /// La dernière enfoncée des touches choisies est prioritaire ; si une autre touche surveillée
    /// est toujours tenue quand on relâche la touche active, la plus récente reprend la main.
    /// Deux touches par défaut (positions physiques A / D, affichées Q / D en AZERTY) ; on peut en
    /// ajouter d'autres (jusqu'à SNAP_MAX), chacune étant repérée par son code scan.
    fn snap_tap_card(&mut self, ui: &mut Ui) {
        let on = self.snap_tap;
        let scans = self.snap_scans.clone();
        let capturing = self.snap_capture;
        let max = crate::reactive::SNAP_MAX;
        let mut toggle = false;
        // Some(Some(i)) = lancer le choix de la touche à la position i (i = nombre de touches : ajout) ;
        // Some(None) = annuler le choix en cours.
        let mut capture: Option<Option<usize>> = None;
        let mut remove: Option<usize> = None;
        let mut reset = false;
        let info = layout::current();
        let key_name = |scan: u16| -> String {
            crate::reactive::cell_of(scan as u32, false)
                .and_then(|(r, c)| info.labels.get(r).and_then(|row| row.get(c)))
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| format!("Touche {scan:02X}"))
        };
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_label(ui, "SNAP TAP");
                let row_w = ui.available_width();
                ui.allocate_ui_with_layout(Vec2::new(row_w, 34.0), Layout::right_to_left(Align::Center), |ui| {
                    if on {
                        if action_button(ui, "Désactiver", false) {
                            toggle = true;
                        }
                    } else if action_button(ui, "Activer", true) {
                        toggle = true;
                    }
                });
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new("Le Snap Tap rend la dernière enfoncée des touches choisies immédiatement prioritaire : quand plusieurs sont tenues, relâcher la plus récente ne coupe plus le déplacement. Si tu gardes le doigt sur une autre touche et que tu relâches la touche prioritaire, la plus récente des touches encore tenues reprend aussitôt la main toute seule (par exemple Q tenu, D appuyé puis relâché : Q se réenclenche).")
                    .size(12.5)
                    .color(TEXT_SOFT),
            );
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                ui.label(RichText::new("Touches :").size(12.5).color(TEXT_SOFT));
                for i in 0..scans.len() {
                    let waiting = capturing == Some(i);
                    let label = if waiting { "Appuie sur une touche…".to_string() } else { key_name(scans[i]) };
                    let text = RichText::new(label)
                        .size(13.5)
                        .color(if waiting { ACCENT } else { TEXT })
                        .strong();
                    let btn = egui::Button::new(text)
                        .fill(if waiting { ACCENT_DARK } else { CHIP_BG })
                        .stroke(Stroke::new(1.0, if waiting { ACCENT_BORDER } else { CARD_BORDER }))
                        .corner_radius(10.0)
                        .min_size(Vec2::new(58.0, 34.0));
                    if ui.add(btn).on_hover_text("Cliquer puis appuyer sur la nouvelle touche").clicked() {
                        capture = Some(if waiting { None } else { Some(i) });
                    }
                    if scans.len() > 1 {
                        let x = egui::Button::new(RichText::new("×").size(12.0).color(MUTED))
                            .fill(CHIP_BG)
                            .stroke(Stroke::new(1.0, CARD_BORDER))
                            .corner_radius(8.0)
                            .min_size(Vec2::new(26.0, 34.0));
                        if ui.add(x).on_hover_text("Retirer cette touche").clicked() {
                            remove = Some(i);
                        }
                    }
                }
                if scans.len() < max {
                    let waiting_new = capturing == Some(scans.len());
                    let label = if waiting_new { "Appuie sur une touche…".to_string() } else { "+ Ajouter une touche".to_string() };
                    let btn = egui::Button::new(
                        RichText::new(label)
                            .size(12.5)
                            .color(if waiting_new { ACCENT } else { TEXT_SOFT })
                            .strong(),
                    )
                    .fill(if waiting_new { ACCENT_DARK } else { CHIP_BG })
                    .stroke(Stroke::new(1.0, if waiting_new { ACCENT_BORDER } else { CARD_BORDER }))
                    .corner_radius(10.0)
                    .min_size(Vec2::new(58.0, 34.0));
                    if ui.add(btn).clicked() {
                        capture = Some(if waiting_new { None } else { Some(scans.len()) });
                    }
                }
            });
            ui.add_space(4.0);
            if let Some(i) = capturing {
                ui.label(
                    RichText::new(if i < scans.len() {
                        format!("Appuie maintenant sur la nouvelle touche pour remplacer « {} » (Échap pour annuler).", key_name(scans[i]))
                    } else {
                        "Appuie maintenant sur la touche à ajouter (Échap pour annuler).".to_string()
                    })
                    .size(11.5)
                    .color(ACCENT),
                );
            } else {
                ui.label(
                    RichText::new(format!("Clique sur une touche pour la remplacer, sur « × » pour la retirer, ou sur « + Ajouter une touche » pour en surveiller une de plus ({max} au maximum). La prochaine touche enfoncée est retenue : lettres, chiffres, Espace, Maj, Ctrl… (les flèches et le pavé numérique ne sont pas gérés)."))
                        .size(11.5)
                        .color(MUTED),
                );
            }
            ui.add_space(4.0);
            if scans != crate::reactive::SNAP_SCANS_DEFAULT.to_vec() && capturing.is_none() {
                let btn = egui::Button::new(RichText::new("Remettre les deux touches par défaut (A / D physiques)").size(12.0).color(TEXT_SOFT))
                    .fill(CHIP_BG)
                    .stroke(Stroke::new(1.0, CARD_BORDER))
                    .corner_radius(8.0)
                    .min_size(Vec2::new(0.0, 28.0));
                if ui.add(btn).clicked() {
                    reset = true;
                }
                ui.add_space(4.0);
            }
            ui.label(
                RichText::new(if on {
                    format!("Activé tant que Razer-Rust est ouvert (même réduit dans la barre des tâches). Seules ces {} touches sont concernées ; la frappe normale n'est pas modifiée.", scans.len())
                } else {
                    "Le firmware du Huntsman Mini ne gère pas le Snap Tap : Razer-Rust l'émule par logiciel. Seules ces touches sont concernées ; la frappe normale n'est pas modifiée.".to_string()
                })
                .size(11.5)
                .color(MUTED),
            );
        });
        if let Some(target) = capture {
            self.snap_capture = target;
            self.send(Command::SnapTapCapture { index: target });
        }
        if let Some(i) = remove {
            let mut new_scans = scans.clone();
            if i < new_scans.len() && new_scans.len() > 1 {
                new_scans.remove(i);
                self.snap_scans = new_scans;
                if let Some(c) = self.snap_capture {
                    self.snap_capture = if c == i { None } else if c > i { Some(c - 1) } else { Some(c) };
                }
                self.send(Command::SetSnapTap { on: self.snap_tap, scans: self.snap_scans.clone() });
            }
        }
        if reset {
            self.snap_scans = crate::reactive::SNAP_SCANS_DEFAULT.to_vec();
            self.send(Command::SetSnapTap { on: self.snap_tap, scans: self.snap_scans.clone() });
        }
        if toggle {
            self.snap_tap = !on;
            self.send(Command::SetSnapTap { on: self.snap_tap, scans: self.snap_scans.clone() });
        }
    }
    /// Carte « PROFILS RGB PAR JEU » : une couleur par touche, affichée sur le clavier quand le jeu
    /// associé est au premier plan. Razer-Rust ne lit pas les raccourcis des jeux : les couleurs
    /// se peignent à la main sur un mini-clavier, puis le profil est appliqué automatiquement.
    fn rgb_profiles_card(&mut self, ui: &mut Ui) {
        let auto = self.rgb_auto;
        let mut auto_val = auto;
        let profiles = self.rgb_profiles.clone();
        let confirming = self.confirm_rgb_delete.clone();
        let mut open_new = false;
        let mut open_edit: Option<String> = None;
        let mut apply: Option<String> = None;
        let mut ask_delete: Option<String> = None;
        let mut confirm_del: Option<String> = None;
        let mut cancel_del = false;
        let mut save_now = false;
        let mut cancel_edit = false;
        let mut edit = self.rgb_edit.clone();
        let mut window_pick = self.rgb_window_pick.clone();
        let editing = edit.is_some();
        let at_max = profiles.len() >= rgbprofiles::MAX_PROFILES;
        let info = layout::current();

        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_label(ui, "PROFILS RGB PAR JEU");
                let row_w = ui.available_width();
                ui.allocate_ui_with_layout(Vec2::new(row_w, 34.0), Layout::right_to_left(Align::Center), |ui| {
                    pill(ui, &format!("{} / {} profils", profiles.len(), rgbprofiles::MAX_PROFILES), TEXT_SOFT, CHIP_BG, CARD_BORDER);
                });
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new("Une couleur par touche (par exemple les touches de déplacement en rouge, la capacité et les pings en bleu), affichée sur le clavier quand le jeu associé est au premier plan. L'effet d'éclairage choisi ci-dessus revient dès que vous quittez le jeu.")
                    .size(12.5)
                    .color(TEXT_SOFT),
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new("Razer-Rust ne lit pas les raccourcis des jeux (chaque jeu a son propre format) : les couleurs se peignent à la main ci-dessous, touche par touche.")
                    .size(11.5)
                    .color(MUTED),
            );
            ui.add_space(6.0);
            ui.checkbox(&mut auto_val, RichText::new("Changer automatiquement de profil quand le jeu est au premier plan").size(12.5).color(TEXT_SOFT))
                .on_hover_text("Décoché : les profils ne s'affichent que quand vous cliquez sur « Appliquer ».");
            ui.add_space(8.0);

            // ---- Liste des profils enregistrés ----
            if profiles.is_empty() {
                ui.label(RichText::new("Aucun profil pour l'instant : créez-en un pour colorer les touches de votre jeu.").size(12.0).color(MUTED));
            } else {
                let mut del: Option<String> = None;
                ScrollArea::vertical()
                    .max_height(190.0)
                    .auto_shrink([false, true])
                    .id_salt("rgb_profiles_list")
                    .show(ui, |ui| {
                        for p in &profiles {
                            let is_confirm = confirming.as_deref() == Some(p.name.as_str());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&p.name).size(13.0).color(TEXT).strong());
                                let sub = if p.exe.trim().is_empty() {
                                    "à la main".to_string()
                                } else {
                                    p.exe.clone()
                                };
                                ui.label(RichText::new(format!("· {sub} · {} touche(s) colorée(s)", p.keys.len())).size(11.5).color(MUTED));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if is_confirm {
                                        if action_button(ui, "Oui, supprimer", false) {
                                            del = Some(p.name.clone());
                                        }
                                        if action_button(ui, "Annuler", false) {
                                            cancel_del = true;
                                        }
                                        ui.label(RichText::new("Supprimer ce profil ?").size(12.0).color(WARN));
                                    } else {
                                        if action_button(ui, "Suppr.", false) {
                                            ask_delete = Some(p.name.clone());
                                        }
                                        if action_button(ui, "Appliquer", false) {
                                            apply = Some(p.name.clone());
                                        }
                                        if action_button(ui, "Modifier", false) {
                                            open_edit = Some(p.name.clone());
                                        }
                                    }
                                });
                            });
                            ui.add_space(4.0);
                        }
                    });
                if let Some(name) = del {
                    confirm_del = Some(name);
                }
            }
            if !editing {
                ui.add_space(4.0);
                if at_max {
                    ui.label(
                        RichText::new(format!("Maximum de {} profils atteint : supprimez-en un pour en créer un autre.", rgbprofiles::MAX_PROFILES))
                            .size(11.5)
                            .color(MUTED),
                    );
                } else if action_button(ui, "Nouveau profil", true) {
                    open_new = true;
                }
            }

            // ---- Éditeur de profil (couleurs par touche) ----
            if let Some(e) = edit.as_mut() {
                ui.add_space(10.0);
                let sep = ui.available_rect_before_wrap();
                ui.painter().hline(sep.x_range(), sep.top(), Stroke::new(1.0, CARD_BORDER));
                ui.add_space(10.0);
                match &e.original {
                    Some(n) => section_label(ui, &format!("MODIFIER LE PROFIL « {n} »")),
                    None => section_label(ui, "NOUVEAU PROFIL"),
                }
                ui.add_space(6.0);

                // Nom du profil.
                ui.horizontal(|ui| {
                    ui.add_sized([132.0, 24.0], egui::Label::new(RichText::new("Nom du profil").size(12.5).color(TEXT_SOFT)));
                    ui.add(
                        egui::TextEdit::singleline(&mut e.name)
                            .hint_text("Ex. Valorant, CS2, Fortnite")
                            .desired_width(280.0)
                            .char_limit(rgbprofiles::MAX_NAME),
                    );
                });
                ui.add_space(4.0);
                // Jeu associé (nom de l'exécutable) + choix parmi les fenêtres ouvertes.
                ui.horizontal(|ui| {
                    ui.add_sized([132.0, 24.0], egui::Label::new(RichText::new("Jeu (exécutable)").size(12.5).color(TEXT_SOFT)));
                    ui.add(
                        egui::TextEdit::singleline(&mut e.exe)
                            .hint_text("Ex. cs2.exe (vide = à la main)")
                            .desired_width(280.0)
                            .char_limit(120),
                    );
                    let label = if window_pick.is_some() { "Masquer les fenêtres" } else { "Fenêtres ouvertes…" };
                    if action_button(ui, label, false) {
                        // Liste relue à chaque ouverture : elle montre les fenêtres ouvertes à cet instant.
                        window_pick = if window_pick.is_some() { None } else { Some(rgbprofiles::visible_windows()) };
                    }
                });
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Le profil s'affiche quand la fenêtre de ce programme est au premier plan (majuscules et « .exe » sans importance). Laissez vide pour un profil appliqué seulement à la main.")
                        .size(11.0)
                        .color(MUTED),
                );
                if let Some(wins) = window_pick.clone() {
                    ui.add_space(6.0);
                    Frame::new()
                        .fill(CHIP_BG)
                        .stroke(Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(10.0)
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.label(RichText::new("Fenêtres ouvertes maintenant — cliquez sur celle de votre jeu :").size(11.5).color(TEXT_SOFT));
                            ui.add_space(4.0);
                            ScrollArea::vertical()
                                .max_height(170.0)
                                .auto_shrink([false, true])
                                .id_salt("rgb_window_pick")
                                .show(ui, |ui| {
                                    if window_row(ui, "Aucun (à la main)", "pas de jeu associé") {
                                        e.exe.clear();
                                        window_pick = None;
                                    }
                                    for (title, exe) in &wins {
                                        if window_row(ui, title, exe) {
                                            e.exe = exe.clone();
                                            window_pick = None;
                                        }
                                    }
                                });
                        });
                }

                ui.add_space(10.0);
                // Palette + outils de peinture.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    ui.add_sized([132.0, 24.0], egui::Label::new(RichText::new("Couleur du pinceau").size(12.5).color(TEXT_SOFT)));
                    let current = (e.color[0], e.color[1], e.color[2]);
                    for c in SWATCHES {
                        let selected = !e.eraser && current == c;
                        if swatch(ui, c, selected) {
                            e.color = [c.0, c.1, c.2];
                            e.eraser = false;
                        }
                    }
                    if egui::color_picker::color_edit_button_srgb(ui, &mut e.color).changed() {
                        e.eraser = false;
                    }
                    let gomme = egui::Button::new(
                        RichText::new("Gomme").size(12.5).color(if e.eraser { BG } else { TEXT_SOFT }).strong(),
                    )
                    .fill(if e.eraser { ACCENT } else { CHIP_BG })
                    .stroke(if e.eraser { Stroke::NONE } else { Stroke::new(1.0, CARD_BORDER) })
                    .corner_radius(10.0)
                    .min_size(Vec2::new(0.0, 28.0));
                    if ui.add(gomme).on_hover_text("Un clic sur une touche retire sa couleur").clicked() {
                        e.eraser = !e.eraser;
                    }
                    let clear = egui::Button::new(RichText::new("Tout effacer").size(12.5).color(TEXT_SOFT))
                        .fill(CHIP_BG)
                        .stroke(Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(10.0)
                        .min_size(Vec2::new(0.0, 28.0));
                    if ui.add(clear).clicked() {
                        e.keys.clear();
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(if e.eraser {
                        "Gomme active : cliquez (ou glissez) sur les touches pour retirer leur couleur."
                    } else {
                        "Cliquez ou glissez sur les touches ci-dessous pour les peindre avec la couleur choisie ; un clic droit (ou la gomme) retire la couleur. Les touches non peintes restent éteintes."
                    })
                    .size(11.5)
                    .color(if e.eraser { ACCENT } else { MUTED }),
                );
                ui.add_space(8.0);

                // Mini-clavier cliquable (positions réelles des touches du Huntsman Mini, lettres de
                // la disposition du PC). Un seul widget pour tout le clavier : le clic et le glissé
                // peignent la touche qui se trouve sous le pointeur.
                let avail = ui.available_width().clamp(280.0, 720.0);
                let unit = avail / 15.0;
                let pitch = unit * 1.14;
                let h = pitch * 4.0 + unit + 4.0;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(avail, h), Sense::click_and_drag());
                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                let p = ui.painter_at(rect);
                let primary_down = ui.input(|i| i.pointer.primary_down());
                let secondary_click = ui.input(|i| i.pointer.secondary_clicked());
                let pointer = ui.ctx().pointer_hover_pos().filter(|pos| rect.contains(*pos));
                let painting = pointer.is_some()
                    && primary_down
                    && (resp.is_pointer_button_down_on() || resp.clicked() || resp.dragged());
                let erasing = pointer.is_some() && !painting && secondary_click && resp.hovered();
                let paint_pos = if painting || erasing { pointer } else { None };
                let key_rect = |r: usize, k: f32, span: f32| -> egui::Rect {
                    let x = rect.left() + k * unit + 1.5;
                    let y = rect.top() + pitch * r as f32 + 1.5;
                    egui::Rect::from_min_size(Pos2::new(x, y), Vec2::new((span * unit - 3.0).max(6.0), unit - 3.0))
                };
                for r in 0..ROWS {
                    for c in 0..COLS {
                        let Some((k, span)) = kb_geometry(r, c) else { continue };
                        let label = info.labels.get(r).and_then(|row| row.get(c)).map(|s| s.as_str()).unwrap_or("");
                        if label.is_empty() {
                            continue;
                        }
                        let kr = key_rect(r, k, span);
                        let hovered = pointer.map(|pos| kr.contains(pos)).unwrap_or(false);
                        let scan = crate::reactive::scan_of_cell(r, c);
                        // Peinture (ou gomme) de la touche sous le pointeur.
                        if let (Some(s), Some(pos)) = (scan, paint_pos) {
                            if kr.contains(pos) {
                                if painting {
                                    if e.eraser {
                                        e.keys.retain(|kc| kc.scan != s);
                                    } else {
                                        set_key_color(&mut e.keys, s, e.color);
                                    }
                                } else if erasing {
                                    e.keys.retain(|kc| kc.scan != s);
                                }
                            }
                        }
                        let cur = scan.and_then(|s| e.keys.iter().find(|kc| kc.scan == s).map(|kc| kc.rgb));
                        let (fill, stroke, tcol) = match cur {
                            Some([rr, gg, bb]) => {
                                let lum = 0.299 * rr as f32 + 0.587 * gg as f32 + 0.114 * bb as f32;
                                (
                                    Color32::from_rgb(rr, gg, bb),
                                    Stroke::new(
                                        1.0,
                                        if hovered {
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 140)
                                        } else {
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 60)
                                        },
                                    ),
                                    if lum > 120.0 { BG } else { TEXT },
                                )
                            }
                            None => (
                                Color32::from_rgba_unmultiplied(10, 13, 17, 230),
                                Stroke::new(
                                    1.0,
                                    if hovered {
                                        ACCENT_BORDER
                                    } else {
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 22)
                                    },
                                ),
                                TEXT_SOFT,
                            ),
                        };
                        p.rect(kr, CornerRadius::same(6), fill, stroke, StrokeKind::Inside);
                        let n = label.chars().count();
                        let fs = if n >= 5 {
                            (unit * 0.215).clamp(7.0, 11.5)
                        } else if n >= 3 {
                            (unit * 0.27).clamp(8.0, 13.0)
                        } else {
                            (unit * 0.36).clamp(9.0, 16.0)
                        };
                        p.text(kr.center(), Align2::CENTER_CENTER, label, FontId::proportional(fs), tcol);
                    }
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Aperçu du clavier avec la disposition de votre PC ; les touches colorées s'allument sur le clavier avec la couleur choisie.")
                        .size(10.5)
                        .color(MUTED),
                );

                if let Some(err) = &e.error {
                    ui.add_space(6.0);
                    error_line(ui, err);
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if action_button(ui, "Enregistrer", true) {
                        match rgbprofiles::valid_name(&e.name) {
                            Ok(clean) => {
                                let dup = profiles.iter().any(|q| {
                                    q.name.eq_ignore_ascii_case(&clean) && e.original.as_deref() != Some(q.name.as_str())
                                });
                                if dup {
                                    e.error = Some(format!("Un profil s'appelle déjà « {clean} » : choisissez un autre nom."));
                                } else {
                                    e.name = clean;
                                    e.error = None;
                                    save_now = true;
                                }
                            }
                            Err(msg) => e.error = Some(msg),
                        }
                    }
                    if action_button(ui, "Annuler", false) {
                        cancel_edit = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{} touche(s) colorée(s)", e.keys.len())).size(11.0).color(MUTED));
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Tant que vous modifiez un profil, c'est l'effet d'éclairage choisi ci-dessus qui reste affiché sur le clavier. Un clic sur « Appliquer » (ou le retour du jeu au premier plan) montre le profil tel qu'il est enregistré.")
                        .size(11.0)
                        .color(MUTED),
                );
            }
        });

        // ---- Application des actions (hors de la carte pour ne pas emprunter self deux fois) ----
        if open_new {
            edit = Some(RgbEdit::blank());
            window_pick = None;
        } else if let Some(name) = open_edit {
            edit = profiles.iter().find(|p| p.name == name).map(RgbEdit::from_profile);
            window_pick = None;
        } else if save_now {
            if let Some(e) = edit.take() {
                let raw = e.exe.trim().trim_matches('"');
                let exe = raw.rsplit(['\\', '/']).next().unwrap_or(raw).trim().to_string();
                let p = RgbProfile { name: e.name.clone(), exe, keys: e.keys };
                let mut list = self.rgb_profiles.clone();
                match e.original.as_ref().and_then(|o| list.iter().position(|q| &q.name == o)) {
                    Some(i) => list[i] = p,
                    None => {
                        if list.len() < rgbprofiles::MAX_PROFILES {
                            list.push(p);
                        }
                    }
                }
                self.rgb_profiles = list;
                self.send(Command::SaveRgbProfiles { auto: self.rgb_auto, profiles: self.rgb_profiles.clone() });
                window_pick = None;
            }
        } else if cancel_edit {
            edit = None;
            window_pick = None;
        }
        self.rgb_edit = edit;
        self.rgb_window_pick = window_pick;
        if auto_val != auto {
            self.rgb_auto = auto_val;
            self.send(Command::SaveRgbProfiles { auto: self.rgb_auto, profiles: self.rgb_profiles.clone() });
        }
        if let Some(name) = apply {
            self.send(Command::ApplyRgbProfile { name });
        }
        if let Some(name) = ask_delete {
            self.confirm_rgb_delete = Some(name);
        }
        if cancel_del {
            self.confirm_rgb_delete = None;
        }
        if let Some(name) = confirm_del {
            self.confirm_rgb_delete = None;
            self.rgb_profiles.retain(|p| p.name != name);
            // Un profil supprimé ne peut plus être modifié : on ferme l'éditeur s'il était ouvert.
            if self.rgb_edit.as_ref().and_then(|e| e.original.as_deref()) == Some(name.as_str()) {
                self.rgb_edit = None;
                self.rgb_window_pick = None;
            }
            self.send(Command::SaveRgbProfiles { auto: self.rgb_auto, profiles: self.rgb_profiles.clone() });
        }
    }
    // -- Réactif logiciel (clavier) --
    fn reactive_card(&mut self, ui: &mut Ui, state: &DeviceState, def: &DeviceDef) {
        let pid = def.pid;
        let active = state.reactive;
        let mut edit = self.edit(pid).clone();
        edit.reactive_speed = edit.reactive_speed.clamp(1, 4);
        edit.reactive_bloom = edit.reactive_bloom.min(100);
        let restore = (edit.effect, (edit.color[0], edit.color[1], edit.color[2]), edit.speed);
        let mut toggle = false;
        let mut changed = false;

        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_label(ui, "RÉACTIF LOGICIEL");
                // Hauteur bornée : le bouton est dessiné ET cliquable au même endroit, sur la ligne du titre.
                let row_w = ui.available_width();
                ui.allocate_ui_with_layout(Vec2::new(row_w, 34.0), Layout::right_to_left(Align::Center), |ui| {
                    if active {
                        if action_button(ui, "Désactiver", false) {
                            toggle = true;
                        }
                    } else if action_button(ui, "Activer", true) {
                        toggle = true;
                    }
                });
            });
            ui.add_space(2.0);
            if active {
                ui.label(
                    RichText::new("Activé : tapez sur le clavier. Chaque appui allume la touche d'une couleur (aléatoire par défaut, ou fixe) ; la montée est progressive (environ 24 % par appui : 4 à 5 appuis rapides, ou une touche tenue un moment, pour atteindre 100 %), puis la couleur se diffuse sur les touches voisines et tout s'éteint doucement.")
                        .size(12.5)
                        .color(TEXT_SOFT),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Choisir un autre effet ci-dessus ou « Désactiver » remet l'effet précédent. La frappe n'est jamais bloquée ni modifiée.")
                        .size(11.5)
                        .color(MUTED),
                );
            } else {
                ui.label(
                    RichText::new("Chaque appui allume la touche avec une couleur aléatoire (ou une couleur fixe au choix). La montée est progressive : environ 24 % par appui, 4 à 5 appuis rapides (ou une touche tenue un moment) pour atteindre 100 % et diffuser la couleur en halo sur les touches voisines, puis tout s'éteint doucement. Remplace l'effet choisi ci-dessus pendant l'activation et s'affiche en direct dans le schéma.")
                        .size(12.5)
                        .color(MUTED),
                );
            }
            ui.add_space(10.0);

            // Vitesse de réaction (1 = lente, 4 = très rapide).
            let speed_labels = ["", "Lente", "Douce", "Rapide", "Très rapide"];
            ui.horizontal(|ui| {
                ui.add_sized(
                    [150.0, 24.0],
                    egui::Label::new(RichText::new("Vitesse").size(12.5).color(TEXT_SOFT)),
                );
                let r = ui.add(
                    egui::Slider::new(&mut edit.reactive_speed, 1..=4)
                        .show_value(false)
                        .trailing_fill(true),
                );
                ui.add_sized(
                    [96.0, 24.0],
                    egui::Label::new(
                        RichText::new(speed_labels[edit.reactive_speed as usize])
                            .size(12.0)
                            .color(MUTED),
                    ),
                );
                if r.changed() {
                    changed = true;
                }
            });
            // Intensité du halo qui se diffuse sur les touches voisines.
            ui.horizontal(|ui| {
                ui.add_sized(
                    [150.0, 24.0],
                    egui::Label::new(RichText::new("Halo sur les voisines").size(12.5).color(TEXT_SOFT)),
                );
                let r = ui.add(
                    egui::Slider::new(&mut edit.reactive_bloom, 0..=100)
                        .show_value(false)
                        .trailing_fill(true),
                );
                ui.add_sized(
                    [96.0, 24.0],
                    egui::Label::new(
                        RichText::new(format!("{} %", edit.reactive_bloom))
                            .size(12.0)
                            .color(MUTED),
                    ),
                );
                if r.changed() {
                    changed = true;
                }
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new("Le halo suit la couleur de la touche frappée ; à 0 %, seule la touche appuyée s'allume.")
                    .size(11.0)
                    .color(MUTED),
            );
            ui.add_space(10.0);
            let sep = ui.available_rect_before_wrap();
            ui.painter().hline(sep.x_range(), sep.top(), Stroke::new(1.0, CARD_BORDER));
            ui.add_space(10.0);

            // Couleur des touches : aléatoire à chaque appui (par défaut) ou couleur fixe au choix.
            let r = ui.checkbox(&mut edit.reactive_random, RichText::new("Couleurs aléatoires à chaque appui").size(12.5).color(TEXT_SOFT));
            if r.changed() {
                changed = true;
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                ui.add_sized(
                    [150.0, 24.0],
                    egui::Label::new(RichText::new("Couleur fixe").size(12.5).color(if edit.reactive_random { MUTED } else { TEXT_SOFT })),
                );
                let current = (edit.color[0], edit.color[1], edit.color[2]);
                for c in SWATCHES {
                    let selected = !edit.reactive_random && current == c;
                    if swatch(ui, c, selected) {
                        edit.color = [c.0, c.1, c.2];
                        edit.reactive_random = false;
                        changed = true;
                    }
                }
                // Sélecteur libre : ouvrir la palette et choisir une teinte bascule en couleur fixe.
                let was_random = edit.reactive_random;
                let pick = egui::color_picker::color_edit_button_srgb(ui, &mut edit.color);
                if pick.changed() || (pick.clicked() && was_random) {
                    edit.color_dirty = false;
                    edit.reactive_random = false;
                    changed = true;
                }
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new(if edit.reactive_random {
                    "Chaque touche frappée reçoit une nouvelle couleur vive ; le halo reprend la couleur de la touche."
                } else {
                    "Toutes les touches s'allument avec la couleur fixe choisie ; le halo reprend cette couleur."
                })
                .size(11.0)
                .color(MUTED),
            );
        });

        let new_tune = edit.reactive_tune();
        self.edits.insert(pid, edit);
        if changed && active {
            // Appliqué tout de suite : le prochain aperçu en direct utilise les nouveaux réglages.
            self.send(Command::SetReactiveTune { tune: new_tune });
        }
        if toggle {
            self.send(Command::SetReactive {
                pid,
                on: !active,
                restore: restore.0,
                rgb: restore.1,
                speed: restore.2,
                tune: new_tune,
            });
        }
    }

    // -- Produits Razer génériques (détectés automatiquement, non détaillés) --
    /// Carte de présentation d'un produit non détaillé : schéma vectoriel générique, nom et
    /// fonctions reconnues à la détection.
    fn generic_overview_card(&mut self, ui: &mut Ui, def: &DeviceDef) {
        let mut feats: Vec<&str> = Vec::new();
        if def.battery { feats.push("batterie"); }
        if def.dpi { feats.push("sensibilité (DPI)"); }
        if def.lighting { feats.push("éclairage"); }
        if def.polling { feats.push("taux de sondage"); }
        let feats_text = if feats.is_empty() {
            "Aucune fonction réglable n'a été reconnue pour ce modèle.".to_string()
        } else {
            format!("Fonctions reconnues : {}.", feats.join(", "))
        };
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_label(ui, "PRODUIT RAZER DÉTECTÉ");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("PID {:04X}", def.pid)).size(11.0).color(MUTED));
                });
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                generic_schema(ui, def.kind);
                ui.add_space(14.0);
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 6.0).clamp(200.0, 360.0));
                    ui.label(RichText::new(def.name).size(15.0).strong().color(TEXT));
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Détecté automatiquement par Razer-Rust. Ce modèle n'est pas détaillé (ni photo, ni plan des boutons) : le dessin est un schéma générique.")
                            .size(12.0)
                            .color(MUTED),
                    );
                    ui.add_space(8.0);
                    ui.label(RichText::new(feats_text).size(12.5).color(TEXT_SOFT));
                });
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new("Schéma vectoriel générique (produit non détaillé) · dessiné par Razer-Rust.")
                    .size(10.5)
                    .color(MUTED),
            );
        });
    }

    /// Vue d'un produit Razer détecté mais non détaillé (casque, clavier, souris, tapis…) : schéma
    /// vectoriel générique et uniquement les fonctions réellement reconnues à la détection.
    fn other_view(&mut self, ui: &mut Ui, state: &DeviceState, def: &DeviceDef) {
        self.generic_overview_card(ui, def);
        ui.add_space(10.0);
        let has_battery = def.battery;
        let has_dpi = def.dpi;
        if has_battery && has_dpi {
            self.battery_dpi_row(ui, state, def);
            ui.add_space(10.0);
        } else if has_battery {
            self.battery_card(ui, state, 0.0);
            ui.add_space(10.0);
        } else if has_dpi {
            self.dpi_card(ui, state, def, 0.0);
            ui.add_space(10.0);
        }
        if def.lighting {
            self.lighting_card(ui, state, def);
            ui.add_space(10.0);
        }
        if !has_battery && !has_dpi && !def.lighting {
            card(ui, |ui| {
                ui.label(
                    RichText::new("Razer-Rust a bien reconnu ce produit, mais son firmware n'expose aucune fonction réglable connue (ni batterie, ni DPI, ni éclairage). Il reste visible dans la liste pour vous rappeler qu'il est branché.")
                        .size(12.5)
                        .color(MUTED),
                );
            });
        }
    }

    // -- Macros (pseudo-appareil « Macros ») --
    /// Panneau principal de la vue « Macros » : titre, état, puis la liste et le formulaire.
    fn macros_panel(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Macros").size(22.0).strong().color(TEXT));
            ui.add_space(4.0);
            pill(ui, "CLAVIER", TEXT_SOFT, CHIP_BG, CARD_BORDER);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Actualiser").size(12.5).color(TEXT_SOFT))
                            .fill(CHIP_BG)
                            .stroke(Stroke::new(1.0, CARD_BORDER))
                            .corner_radius(10.0),
                    )
                    .on_hover_text("Relire les macros enregistrées")
                    .clicked()
                {
                    self.send(Command::Refresh);
                }
                ui.add_space(4.0);
                if self.macro_recording {
                    pill(ui, "Enregistrement…", WARN, Color32::from_rgb(0x2A, 0x22, 0x10), Color32::from_rgb(0x6B, 0x56, 0x29));
                } else if self.macros.is_empty() {
                    pill(ui, "Aucune macro", MUTED, CHIP_BG, CARD_BORDER);
                } else {
                    pill(ui, &format!("{} macro(s)", self.macros.len()), ACCENT, ACCENT_DARK, ACCENT_BORDER);
                }
            });
        });
        ui.add_space(14.0);
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            self.macros_view(ui);
        });
    }

    /// Vue « Macros » : enregistrer une suite de touches, la rejouer, lui donner un raccourci F6–F12.
    fn macros_view(&mut self, ui: &mut Ui) {
        let recording = self.macro_recording;
        let macros = self.macros.clone();

        // -- Enregistrement d'une nouvelle macro --
        card(ui, |ui| {
            section_label(ui, "ENREGISTRER UNE MACRO");
            ui.add_space(4.0);
            ui.label(
                RichText::new("Une macro rejoue une suite de touches (frapper une phrase, un raccourci répétitif…) avec les mêmes délais. Pendant l'enregistrement, les touches sont avalées : rien ne s'écrit dans les autres fenêtres. La souris reste utilisable pour cliquer sur « Arrêter ».")
                    .size(12.5)
                    .color(MUTED),
            );
            ui.add_space(10.0);
            if recording {
                ui.horizontal_wrapped(|ui| {
                    // Pastille rouge clignotante (dessinée, la police par défaut n'a pas le caractère « ● »).
                    let t = ui.input(|i| i.time);
                    let a = (0.55 + 0.45 * (t * 4.0).sin().abs()) as f32;
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.0, Color32::from_rgba_unmultiplied(0xF0, 0x5A, 0x4A, (a * 255.0) as u8));
                    ui.ctx().request_repaint_after(Duration::from_millis(80));
                    ui.label(RichText::new("Enregistrement en cours : tapez maintenant la suite de touches à mémoriser.").size(13.0).color(TEXT).strong());
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if action_button(ui, "Arrêter et enregistrer", true) {
                        self.send(Command::MacroRecordStop { save: true });
                    }
                    if action_button(ui, "Abandonner", false) {
                        self.send(Command::MacroRecordStop { save: false });
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Nom").size(12.5).color(TEXT_SOFT));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_macro_name)
                            .hint_text("Ex. Bonjour, Coller, Recharger…")
                            .desired_width(230.0)
                            .char_limit(32),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new("Raccourci de lecture").size(12.5).color(TEXT_SOFT));
                    let mut hk = self.new_macro_hotkey;
                    egui::ComboBox::from_id_salt("new_macro_hotkey")
                        .selected_text(macro_hotkey_text(hk))
                        .width(92.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut hk, 0, "Aucun");
                            for (scan, label) in macros::HOTKEYS {
                                ui.selectable_value(&mut hk, scan, label);
                            }
                        });
                    self.new_macro_hotkey = hk;
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if action_button(ui, "Commencer l'enregistrement", true) {
                        self.send(Command::MacroRecordStart {
                            name: self.new_macro_name.clone(),
                            hotkey: self.new_macro_hotkey,
                        });
                    }
                    ui.label(
                        RichText::new("Durée maximale : 60 secondes ou 600 événements (arrêt et enregistrement automatiques).")
                            .size(11.0)
                            .color(MUTED),
                    );
                });
            }
        });
        ui.add_space(10.0);

        // -- Liste des macros enregistrées --
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_label(ui, "MES MACROS");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("{} · {}\\macros.json", macros.len(), "%APPDATA%\\RazerRust")).size(11.0).color(MUTED));
                });
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("Les raccourcis F6 à F12 fonctionnent partout, même quand une autre fenêtre est active : la touche est alors réservée à la macro. Un raccourci n'appartient qu'à une seule macro.")
                    .size(12.0)
                    .color(MUTED),
            );
            ui.add_space(8.0);
            if macros.is_empty() {
                ui.label(RichText::new("Aucune macro pour l'instant. Enregistrez-en une ci-dessus : elle apparaîtra ici, prête à être lue d'un clic ou d'un raccourci.").size(12.5).color(MUTED));
            }
            for m in &macros {
                let dur_ms: u64 = m.events.iter().map(|e| e.dt as u64).sum();
                let dur = if dur_ms >= 1000 { format!("{:.1} s", dur_ms as f32 / 1000.0) } else { format!("{dur_ms} ms") };
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&m.name).size(13.5).color(TEXT).strong());
                        ui.label(RichText::new(format!("{} événements · durée {dur}", m.events.len())).size(11.0).color(MUTED));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if action_button(ui, "Supprimer", false) {
                            self.confirm_macro_delete = Some(m.name.clone());
                        }
                        if action_button(ui, "Lire", true) {
                            self.send(Command::MacroPlay { name: m.name.clone() });
                        }
                        let mut hk = m.hotkey;
                        let before = hk;
                        egui::ComboBox::from_id_salt(format!("hk_{}", m.name))
                            .selected_text(macro_hotkey_text(hk))
                            .width(92.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut hk, 0, "Sans raccourci");
                                for (scan, label) in macros::HOTKEYS {
                                    ui.selectable_value(&mut hk, scan, label);
                                }
                            });
                        if hk != before {
                            self.send(Command::MacroSetHotkey { name: m.name.clone(), hotkey: hk });
                        }
                        ui.label(RichText::new("Raccourci").size(11.5).color(MUTED));
                    });
                });
                ui.add_space(6.0);
            }
        });
    }

    /// Petite fenêtre de confirmation avant de supprimer une macro.
    fn confirm_macro_delete_modal(&mut self, ctx: &egui::Context) {
        let Some(name) = self.confirm_macro_delete.clone() else { return };
        let mut close = false;
        let mut confirmed = false;
        egui::Window::new("Supprimer la macro")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(Frame::new().fill(CARD).stroke(Stroke::new(1.0, CARD_BORDER)).corner_radius(16.0).inner_margin(Margin::same(18)))
            .show(ctx, |ui| {
                ui.set_width(330.0);
                ui.label(RichText::new(format!("Supprimer définitivement la macro « {name} » ?")).size(13.5).color(TEXT));
                ui.add_space(4.0);
                ui.label(RichText::new("Son raccourci est libéré et ne lancera plus rien.").size(12.0).color(MUTED));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if action_button(ui, "Supprimer", true) {
                        confirmed = true;
                        close = true;
                    }
                    if action_button(ui, "Annuler", false) {
                        close = true;
                    }
                });
            });
        if confirmed {
            self.send(Command::MacroDelete { name });
        }
        if close {
            self.confirm_macro_delete = None;
        }
    }

    // -- Toast flottant --
    fn toast_layer(&mut self, ctx: &egui::Context) {
        let Some(toast) = &self.toast else { return };
        let elapsed = toast.at.elapsed();
        let fade_from = TOAST_DURATION - TOAST_FADE;
        let alpha = if elapsed > fade_from {
            (1.0 - (elapsed - fade_from).as_secs_f32() / TOAST_FADE.as_secs_f32()).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let (bar, bg, border) = if toast.ok {
            (ACCENT, Color32::from_rgb(0x11, 0x22, 0x14), ACCENT_BORDER)
        } else {
            (DANGER, Color32::from_rgb(0x2A, 0x14, 0x14), Color32::from_rgb(0x7A, 0x2E, 0x2E))
        };
        egui::Area::new(egui::Id::new("toast"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-26.0, -22.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                Frame::new()
                    .fill(bg)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(12.0)
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                            ui.painter().circle_filled(rect.center(), 4.0, bar);
                            ui.label(RichText::new(&toast.text).size(13.0).color(TEXT));
                        });
                    });
            });
    }
}


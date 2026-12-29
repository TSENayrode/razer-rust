//! Thread de fond : possède les handles HID, exécute les lectures/écritures
//! et communique avec l'interface par canaux mpsc.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crate::audio::{self, AudioState};
use crate::devices::{self, by_pid, DeviceDef, DeviceKind};
use crate::hid::enumerate_hid;
use crate::macros::{self, Macro, MacroEvent};
use crate::mousehold::{self, HoldAction, HoldCfg};
use crate::piles::{self, PileBook, PileCfg};
use crate::profiles::{self, Profile};
use crate::razer::{ButtonMap, DpiStage, Effect, RazerDevice};
use crate::rgbprofiles::{self, RgbFile, RgbProfile};
use crate::reactive::{self, Frame, KeyEvent, Reactive, ReactiveTune, FRAME_INTERVAL};
use crate::tray;

/// Délai entre deux rafraîchissements automatiques (batterie, présence).
const AUTO_REFRESH: Duration = Duration::from_secs(8);
/// Sondage léger de l'étage DPI actif : le bouton DPI physique est pris en compte en moins d'une seconde.
const DPI_WATCH: Duration = Duration::from_millis(650);
/// Relecture du volume / muet du casque et du micro (pour suivre les changements faits ailleurs).
const AUDIO_POLL: Duration = Duration::from_secs(3);
/// Cadence de lecture du niveau du micro quand le vumètre est affiché (environ 14 fois par seconde).
const MIC_POLL: Duration = Duration::from_millis(70);
/// Alerte « batterie faible » : déclenchée à partir de ce niveau (%), effacée au retour à ce seuil (%).
pub const BATT_LOW: u8 = 20;
const BATT_OK: u8 = 25;
/// Éclairage d'alerte : respiration rouge lente sur la souris.
const BATT_ALERT_RGB: (u8, u8, u8) = (0xFF, 0x30, 0x30);
const BATT_ALERT_SPEED: u8 = 4;
/// Effet remis par défaut sur la souris si l'utilisateur n'a encore rien choisi (Fixe vert).
const DEFAULT_EFFECT: (Effect, (u8, u8, u8), u8) = (Effect::Static, (0x44, 0xD6, 0x2C), 2);
/// Réveil régulier pour vider la file du crochet clavier (toujours actif : Snap Tap, raccourcis, réactif).
const HOOK_POLL: Duration = Duration::from_millis(40);
/// Réveil pendant un enregistrement de macro : plus court pour noter les délais avec précision.
const RECORD_POLL: Duration = Duration::from_millis(15);
/// Consultation du jeu au premier plan (profils RGB par jeu) : environ deux fois par seconde.
const GAME_POLL: Duration = Duration::from_millis(700);
/// Période d'écriture du compteur d'utilisation des piles sur le disque.
const PILES_SAVE_EVERY: Duration = Duration::from_secs(30);
/// Écart maximal compté entre deux tours de boucle pour le compteur des piles (au-delà : machine
/// en veille ou thread bloqué, ce temps n'est pas compté comme utilisation).
const PILES_TICK_MAX: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub enum Command {
    Refresh,
    SetDpi { pid: u16, x: u16, y: u16 },
    SetDpiStages { pid: u16, active: u8, stages: Vec<DpiStage> },
    SetPolling { pid: u16, hz: u16 },
    SetEffect { pid: u16, effect: Effect, rgb: (u8, u8, u8), speed: u8 },
    SetBrightness { pid: u16, value: u8 },
    /// Souris : réaffecte un bouton sur une couche (0 = normale, 1 = HyperShift).
    SetButtonMap { pid: u16, button: u8, layer: u8, map: ButtonMap },
    /// Clavier : active / désactive l'effet réactif logiciel.
    /// restore = effet firmware à remettre quand on quitte le mode.
    SetReactive { pid: u16, on: bool, restore: Effect, rgb: (u8, u8, u8), speed: u8, tune: ReactiveTune },
    /// Réglages du réactif (vitesse, halo, couleurs aléatoires ou fixes), appliqués tout de suite.
    SetReactiveTune { tune: ReactiveTune },
    /// Active ou coupe le Snap Tap logiciel sur les touches choisies (codes scan, deux au minimum,
    /// jusqu'à SNAP_MAX) : entre ces touches, la dernière enfoncée est toujours prioritaire.
    SetSnapTap { on: bool, scans: Vec<u16> },
    /// Choix d'une touche du Snap Tap : Some(i) attend la prochaine touche physique pour remplacer
    /// la touche de position i (i = nombre de touches actuelles : en ajouter une nouvelle) et la
    /// renvoie par l'événement SnapKey ; None annule l'attente.
    SnapTapCapture { index: Option<usize> },
    /// Calculateur de piles : capacité des piles (mAh) ; l'autonomie d'une charge en est déduite.
    PileConfig { pid: u16, capacity_mah: u32 },
    /// « J'ai changé les piles » : remet le compteur d'utilisation à zéro.
    PileChanged { pid: u16 },
    /// Souris : raccourcis sur appui long. Seuil en millisecondes et, pour chaque bouton
    /// (3, 4 ou 5), le nouveau raccourci (None = appui normal, aucun raccourci).
    SetMouseHold { threshold_ms: u16, bindings: Vec<(u8, Option<HoldAction>)> },
    /// Enregistre les profils RGB par jeu et le réglage du changement automatique.
    SaveRgbProfiles { auto: bool, profiles: Vec<RgbProfile> },
    /// Applique tout de suite un profil RGB par jeu sur le clavier (même sans jeu au premier plan).
    ApplyRgbProfile { name: String },
    /// Commence l'enregistrement d'une macro (nom, raccourci de lecture 0 ou F6–F12).
    MacroRecordStart { name: String, hotkey: u16 },
    /// Arrête l'enregistrement de macro ; save = vrai pour l'enregistrer, faux pour l'abandonner.
    MacroRecordStop { save: bool },
    /// Rejoue une macro enregistrée.
    MacroPlay { name: String },
    /// Supprime une macro enregistrée.
    MacroDelete { name: String },
    /// Change le raccourci de lecture d'une macro (0 = aucun).
    MacroSetHotkey { name: String, hotkey: u16 },
    /// Casque / micro : volume (0 à 1) ou sourdine du périphérique audio par défaut de Windows.
    SetVolume { input: bool, volume: f32 },
    SetMute { input: bool, mute: bool },
    /// Casque : choisit la sortie audio par défaut de Windows (id d'un périphérique de sortie).
    SetOutput { id: String },
    /// Casque : balance gauche / droite de la sortie par défaut (-1 à +1, 0 = centré).
    SetBalance { balance: f32 },
    /// Vrai quand l'interface affiche le vumètre du micro : son niveau est alors lu en continu.
    WatchMic { on: bool },
    /// Applique un profil enregistré à un appareil.
    ApplyProfile { pid: u16, profile: Profile },
    /// Demande l'état gardé par le worker (réactif, Snap Tap) : renvoyé par `Event::UiSync`.
    SyncUi,
}

#[derive(Debug, Clone)]
pub enum Event {
    Presence(Vec<u16>),
    Snapshot(DeviceState),
    Toast { ok: bool, text: String },
    /// Image actuellement affichée par le clavier en mode réactif (aperçu en direct du schéma).
    ReactiveFrame(Frame),
    /// État du casque (sortie) et du micro (entrée).
    Audio(AudioState),
    /// Niveau instantané du micro par défaut (0 à 1), envoyé seulement quand le vumètre est affiché.
    MicLevel(f32),
    /// Liste complète des macros enregistrées (après chargement ou modification).
    Macros(Vec<Macro>),
    /// Vrai quand un enregistrement de macro est en cours.
    MacroRecording(bool),
    /// Touche choisie pour le Snap Tap : position `index` (égale au nombre de touches avant
    /// l'ajout) et code scan retenu (`None` = choix annulé avec Échap).
    SnapKey { index: usize, scan: Option<u16> },
    /// Réglages gardés par le worker qui ne dépendent d'aucun appareil (réactif, Snap Tap).
    /// Envoyé en réponse à `Command::SyncUi` : une fenêtre rouverte après un passage près de
    /// l'horloge retrouve ainsi exactement l'état de ce qui tourne en arrière-plan.
    UiSync(UiSync),
}

/// Ce que l'interface doit connaître de l'état gardé par le worker (voir `Event::UiSync`).
#[derive(Debug, Clone)]
pub struct UiSync {
    /// Clavier en mode réactif logiciel : (pid, effet à restaurer, couleur, vitesse de l'effet).
    pub reactive: Option<(u16, Effect, (u8, u8, u8), u8)>,
    /// Réglages du réactif (vitesse, halo, aléatoire ou couleur fixe).
    pub tune: ReactiveTune,
    /// Snap Tap : actif ou non, touches surveillées, position en attente de choix d'une touche.
    pub snap_on: bool,
    pub snap_scans: Vec<u16>,
    pub snap_capture: Option<usize>,
    /// Souris : réglages de l'appui long (seuil et raccourci de chaque bouton).
    pub mouse_hold: HoldCfg,
}

/// Bouton de souris : son action sur la couche normale et sur la couche HyperShift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonSlot {
    pub id: u8,
    pub normal: ButtonMap,
    pub hyper: ButtonMap,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeviceState {
    pub pid: u16,
    /// Définition de l'appareil (produit connu ou produit générique détecté).
    pub def: DeviceDef,
    pub connected: bool,
    pub battery: Option<Result<u8, String>>,
    pub charging: Option<Result<bool, String>>,
    pub dpi: Option<Result<(u16, u16), String>>,
    pub stages: Option<Result<(u8, Vec<DpiStage>), String>>,
    pub polling: Option<Result<u16, String>>,
    pub brightness: Option<Result<u8, String>>,
    /// Souris : boutons (couche normale + HyperShift).
    pub buttons: Option<Result<Vec<ButtonSlot>, String>>,
    /// Clavier : vrai quand l'effet réactif logiciel est en cours.
    pub reactive: bool,
    /// Souris : réglages et compteur du calculateur de piles rechargeables.
    pub piles: Option<PileCfg>,
}

impl DeviceState {
    /// État vide (avant la première lecture).
    pub fn initial(def: DeviceDef) -> Self {
        Self::empty(def, false)
    }

    fn empty(def: DeviceDef, connected: bool) -> Self {
        Self {
            pid: def.pid,
            def,
            connected,
            battery: None,
            charging: None,
            dpi: None,
            stages: None,
            polling: None,
            brightness: None,
            buttons: None,
            reactive: false,
            piles: None,
        }
    }
}

/// Boutons remappables : molette (3), pouce arrière (4), pouce avant (5), gâchette multifonction (57),
/// bouton DPI (96) et crans de molette haut / bas (9, 10). Les clics gauche / droit ne sont pas touchés.
const READ_BUTTONS: [u8; 7] = [3, 4, 5, 57, 96, 9, 10];

fn read_buttons(dev: &RazerDevice) -> Result<Vec<ButtonSlot>, String> {
    let ids = dev.get_button_ids()?;
    let mut out = Vec::new();
    for id in READ_BUTTONS {
        if ids.contains(&id) {
            let normal = dev.get_button_map(1, id, 0)?;
            let hyper = dev.get_button_map(1, id, 1)?;
            out.push(ButtonSlot { id, normal, hyper });
        }
    }
    Ok(out)
}

/// Session d'effet réactif logiciel en cours (clavier).
struct ActiveReactive {
    pid: u16,
    session: Reactive,
    /// Effet firmware à remettre en quittant le mode.
    restore: (Effect, (u8, u8, u8), u8),
    last_tick: Instant,
}

/// Enregistrement de macro en cours.
struct Recording {
    name: String,
    hotkey: u16,
    events: Vec<MacroEvent>,
    /// Instant du dernier événement noté (pour calculer le délai suivant).
    last: Instant,
    /// Instant du début (limite de durée).
    started: Instant,
}

/// Lissage de la lecture de batterie, appareil par appareil.
///
/// La Basilisk V3 X HyperSpeed renvoie un pourcentage (0 à 255) calibré pour des piles
/// alcalines. Avec des piles rechargeables (NiMH, 1,2 V au lieu de 1,5 V), la tension
/// remonte dès que la souris se repose : le pourcentage affiché fait alors des bonds
/// incohérents (par exemple 40 % → 85 % → 35 %). On ne peut pas lire la tension brute ni
/// corriger le calcul du firmware ; on filtre donc les sauts :
/// - une petite baisse (≤ 3 points) est acceptée tout de suite : la jauge descend normalement ;
/// - une hausse ou une grosse baisse isolée n'est affichée que si la lecture suivante la
///   confirme (à 1 point près) ; sinon on garde la valeur précédente ;
/// - en charge, la valeur est acceptée telle quelle (elle monte vraiment).
#[derive(Debug, Clone, Copy, Default)]
struct BattSmooth {
    /// Dernière valeur affichée.
    shown: Option<u8>,
    /// Valeur en attente de confirmation par la lecture suivante.
    pending: Option<u8>,
}

impl BattSmooth {
    /// Intègre une lecture brute (0 à 100) et renvoie la valeur à afficher.
    fn push(&mut self, raw: u8, charging: bool) -> u8 {
        let raw = raw.min(100);
        let Some(shown) = self.shown else {
            self.shown = Some(raw);
            return raw;
        };
        if charging || raw == shown {
            self.shown = Some(raw);
            self.pending = None;
            return raw;
        }
        // Hausse, ou baisse de plus de 3 points : il faut une deuxième lecture concordante.
        if raw > shown || shown - raw > 3 {
            match self.pending {
                Some(v) if v.abs_diff(raw) <= 1 => {
                    self.shown = Some(raw);
                    self.pending = None;
                    raw
                }
                _ => {
                    self.pending = Some(raw);
                    shown
                }
            }
        } else {
            // Petite baisse : acceptée immédiatement.
            self.shown = Some(raw);
            self.pending = None;
            raw
        }
    }
}

/// État de l'alerte « batterie faible » d'une souris.
#[derive(Debug, Clone, Copy, Default)]
struct BattAlert {
    /// Alerte en cours : la souris clignote en rouge et l'effet choisi par l'utilisateur est masqué.
    active: bool,
    /// L'utilisateur a choisi lui-même un autre éclairage pendant l'alerte : on ne la réaffiche
    /// plus avant que la batterie ne soit remontée (ou remise en charge).
    muted: bool,
}

struct Worker {
    tx: Sender<Event>,
    handles: HashMap<u16, RazerDevice>,
    states: HashMap<u16, DeviceState>,
    reactive: Option<ActiveReactive>,
    tune: ReactiveTune,
    /// Snap Tap : état demandé, touches surveillées (codes scan, Vec pour pouvoir en ajouter) et
    /// position en attente de capture (égale au nombre de touches = ajout d'une nouvelle touche).
    snap_on: bool,
    snap_scans: Vec<u16>,
    snap_capture: Option<usize>,
    hook_rx: Option<Receiver<KeyEvent>>,
    macros: Vec<Macro>,
    recording: Option<Recording>,
    /// Vrai tant que la touche de raccourci (F6–F12) est tenue : anti-répétition.
    hotkey_down: bool,
    audio_ready: bool,
    last_audio: Instant,
    /// Dernière balance gauche / droite appliquée à la sortie (0 = centré), réappliquée après
    /// chaque changement de volume car Windows remet alors les deux canaux au même niveau.
    balance: f32,
    /// Vrai quand l'interface affiche le vumètre du micro : le niveau est lu à cadence rapide.
    mic_watch: bool,
    last_mic: Instant,
    last_watch: Instant,
    watch_interval: Duration,
    /// Lissage de la batterie, par appareil.
    batt_smooth: HashMap<u16, BattSmooth>,
    /// Alerte batterie faible, par appareil.
    batt_alert: HashMap<u16, BattAlert>,
    /// Dernier effet d'éclairage choisi par l'utilisateur, par appareil : remis à la fin d'une
    /// alerte batterie faible.
    last_effect: HashMap<u16, (Effect, (u8, u8, u8), u8)>,
    /// Calculateur de piles : réglages et temps d'utilisation cumulé, par souris.
    piles: PileBook,
    /// Vrai quand le compteur des piles a changé depuis la dernière écriture sur le disque.
    piles_dirty: bool,
    last_piles_tick: Instant,
    last_piles_save: Instant,
    /// Profils RGB par jeu (clavier) : liste enregistrée et réglage du changement automatique.
    rgb: RgbFile,
    /// Nom du profil RGB actuellement affiché sur le clavier (notre image personnalisée).
    rgb_shown: Option<String>,
    /// Profil affiché volontairement à la main : on le garde même sans jeu au premier plan.
    rgb_manual: bool,
    /// L'utilisateur vient de choisir un effet à la main pendant qu'un profil de jeu s'appliquait :
    /// on respecte son choix jusqu'à ce que le jeu au premier plan change.
    rgb_muted: bool,
    /// Dernier profil de jeu correspondant au premier plan (pour détecter un changement de jeu).
    rgb_target: Option<String>,
    last_game: Instant,
    /// Appui long sur les boutons de la souris : réglages et file des raccourcis déclenchés.
    hold: HoldCfg,
    hold_rx: Option<Receiver<(u8, HoldAction)>>,
    /// Dernier état audio et dernière liste de présence *envoyés* à l'interface : on ne réveille la
    /// fenêtre que si quelque chose change vraiment (volume, périphérique branché…), pas à chaque sondage.
    audio_shown: Option<AudioState>,
    shown_present: Option<Vec<u16>>,
}

impl Worker {
    fn emit(&self, event: Event) {
        let _ = self.tx.send(event);
        // Réveille la fenêtre si elle est ouverte ; sans fenêtre (application réduite à l'icône
        // près de l'horloge), l'événement attend sagement dans la file.
        crate::tray::wake();
    }

    fn toast(&self, ok: bool, text: impl Into<String>) {
        self.emit(Event::Toast { ok, text: text.into() });
    }

    fn device(&mut self, pid: u16) -> Result<&RazerDevice, String> {
        let def = by_pid(pid).ok_or_else(|| "appareil inconnu".to_string())?;
        if !self.handles.contains_key(&pid) {
            let dev = RazerDevice::open(pid, def.wait_ms)?;
            if def.normal_mode {
                // Un appareil laissé en « mode driver » (Synapse, ancien essai...) perd ses boutons gérés
                // par le firmware : couche Fn du clavier, bouton DPI de la souris. On remet le mode normal.
                let _ = dev.ensure_normal_mode();
            }
            self.handles.insert(pid, dev);
        }
        Ok(self.handles.get(&pid).unwrap())
    }

    fn drop_handle(&mut self, pid: u16) {
        self.handles.remove(&pid);
    }

    /// Relit tout l'état d'un appareil (lectures uniquement).
    fn read_device(&mut self, pid: u16, connected: bool) -> DeviceState {
        let Some(def) = by_pid(pid) else {
            // Appareil retiré du registre entre-temps : état minimal.
            let fallback = DeviceDef {
                pid,
                name: "Razer",
                kind: DeviceKind::Other,
                wait_ms: 4,
                tx: 0x1F,
                led: 0,
                dpi_max: 0,
                battery: false,
                dpi: false,
                lighting: false,
                polling: false,
                normal_mode: true,
            };
            return DeviceState::empty(fallback, false);
        };
        let mut state = DeviceState::empty(def, connected);
        if def.battery {
            state.piles = Some(self.piles.get(pid));
        }
        if !connected {
            self.drop_handle(pid);
            // Clavier débranché : la session réactive n'a plus de raison d'être.
            if self.reactive.as_ref().map(|r| r.pid) == Some(pid) {
                self.reactive = None;
            }
            // Batterie : au prochain branchement, la première lecture sera reprise telle quelle.
            self.batt_smooth.remove(&pid);
            return state;
        }
        if let Err(e) = self.device(pid) {
            // Appareil injoignable (souris sans fil endormie…) : on garde la dernière batterie connue.
            let last = self.batt_smooth.get(&pid).and_then(|b| b.shown);
            if def.battery {
                state.battery = Some(match last {
                    Some(s) => Ok(s),
                    None => Err(e.clone()),
                });
                state.charging = Some(Err(e.clone()));
            }
            if def.dpi {
                state.dpi = Some(Err(e.clone()));
                state.stages = Some(Err(e.clone()));
                state.polling = Some(Err(e.clone()));
            }
            if def.lighting {
                state.brightness = Some(Err(e));
            }
            return state;
        }
        let dev = self.handles.get(&pid).unwrap();
        if def.dpi {
            state.dpi = Some(dev.get_dpi());
            state.stages = Some(dev.get_dpi_stages());
            state.polling = Some(dev.get_polling());
            state.buttons = Some(read_buttons(dev));
        }
        if def.lighting {
            state.brightness = Some(dev.get_brightness(def.led));
        }
        // Batterie lue en dernier : les commandes précédentes (DPI, luminosité…) réveillent la
        // souris sans fil endormie. Une lecture ratée est retentée une fois, et si elle échoue
        // encore on garde la dernière valeur connue plutôt que « Lecture impossible ».
        let mut batt_level: Option<u8> = None;
        if def.battery {
            let charging = dev.get_charging();
            let is_charging = matches!(charging, Ok(true));
            let mut raw = dev.get_battery();
            if raw.is_err() {
                raw = dev.get_battery();
            }
            let smooth = self.batt_smooth.entry(pid).or_default();
            state.battery = Some(match raw {
                Ok(v) => {
                    // Pourcentage lissé : les bonds dus aux piles rechargeables sont filtrés.
                    let shown = smooth.push(v, is_charging);
                    batt_level = Some(shown);
                    Ok(shown)
                }
                Err(e) => match smooth.shown {
                    Some(shown) => Ok(shown),
                    None => Err(e),
                },
            });
            state.charging = Some(charging);
        }        // Batterie faible (souris) : éclairage rouge clignotant + notifications.
        if let Some(level) = batt_level {
            let charging = matches!(state.charging, Some(Ok(true)));
            self.check_battery_alert(pid, level, charging);
        }
        state.reactive = self.reactive.as_ref().map(|r| r.pid) == Some(pid);
        state
    }

    /// Alerte « batterie faible » d'une souris :
    /// - au premier passage sous 20 % (hors charge), la souris clignote en rouge, un message
    ///   s'affiche dans l'application et une notification Windows est envoyée ;
    /// - dès que la batterie remonte à 25 % ou que la souris est en charge, l'effet d'éclairage
    ///   choisi par l'utilisateur est remis ;
    /// - si l'utilisateur choisit lui-même un autre effet pendant l'alerte, elle s'arrête et ne
    ///   revient qu'après être repassée par le seuil de retour à la normale.
    fn check_battery_alert(&mut self, pid: u16, level: u8, charging: bool) {
        let Some(def) = by_pid(pid) else { return };
        if !(def.battery && def.lighting) {
            return;
        }
        let alert = *self.batt_alert.entry(pid).or_default();
        if charging || level >= BATT_OK {
            if alert.muted {
                if let Some(a) = self.batt_alert.get_mut(&pid) {
                    a.muted = false;
                }
            }
            if alert.active && self.restore_effect(pid) {
                // L'effet d'origine est revenu : l'alerte est terminée.
                if let Some(a) = self.batt_alert.get_mut(&pid) {
                    a.active = false;
                }
            }
            return;
        }
        if level > BATT_LOW || alert.active || alert.muted {
            return;
        }
        let Ok(dev) = self.device(pid) else { return };
        if dev.set_effect(def.led, Effect::Breathing, BATT_ALERT_RGB, BATT_ALERT_SPEED).is_err() {
            return;
        }
        if let Some(a) = self.batt_alert.get_mut(&pid) {
            a.active = true;
        }
        self.toast(
            false,
            format!(
                "Batterie faible ({level} %) : rechargez ou remplacez les piles. L'éclairage de la souris clignote en rouge jusqu'au retour au-dessus de {BATT_OK} %."
            ),
        );
        tray::notify(
            "Razer-Rust · batterie faible",
            &format!("{} : batterie à {level} %. Rechargez ou remplacez les piles.", def.name),
        );
    }

    /// Remet sur l'appareil l'effet d'éclairage choisi par l'utilisateur (ou le vert par défaut).
    /// Renvoie vrai si l'écriture a réussi.
    fn restore_effect(&mut self, pid: u16) -> bool {
        let Some(def) = by_pid(pid) else { return false };
        let (effect, rgb, speed) = self.last_effect.get(&pid).copied().unwrap_or(DEFAULT_EFFECT);
        match self.device(pid) {
            Ok(dev) => dev.set_effect(def.led, effect, rgb, speed).is_ok(),
            Err(_) => false,
        }
    }

    /// Prévient l'interface que les réglages ou le compteur des piles d'une souris ont changé.
    fn push_piles(&mut self, pid: u16) {
        let cfg = self.piles.get(pid);
        if let Some(state) = self.states.get_mut(&pid) {
            state.piles = Some(cfg);
            let snapshot = state.clone();
            self.emit(Event::Snapshot(snapshot));
        }
    }

    /// Affiche un profil RGB de jeu sur le clavier (image personnalisée : une couleur par touche).
    /// Renvoie vrai si le clavier a accepté l'image.
    fn apply_rgb_frame(&mut self, p: &RgbProfile) -> bool {
        let pid = devices::HUNTSMAN.pid;
        let frame = reactive::frame_from_keys(&p.as_pairs());
        let ok = match self.device(pid) {
            Ok(dev) => dev.arm_custom_frame().is_ok() && dev.set_custom_frame(&frame).is_ok(),
            Err(_) => false,
        };
        if !ok {
            // Poignée peut-être morte (clavier débranché, veille) : elle sera rouverte au prochain essai.
            self.handles.remove(&pid);
        }
        ok
    }

    /// Profils RGB par jeu : regarde quel programme est au premier plan et affiche le profil
    /// associé sur le clavier, ou remet l'effet choisi quand on quitte le jeu.
    fn check_game_profile(&mut self) {
        let exe = rgbprofiles::foreground_exe();
        let target = if self.rgb.auto {
            self.rgb.profiles.iter().find(|p| p.matches_exe(&exe)).cloned()
        } else {
            None
        };
        let target_name = target.as_ref().map(|p| p.name.clone());
        if target_name != self.rgb_target {
            // Changement de jeu (ou plus aucun jeu associé) : un choix manuel redevient possible.
            self.rgb_target = target_name;
            self.rgb_muted = false;
        }
        // Pendant le mode réactif, c'est lui qui éclaire le clavier : le profil attendra la fin.
        if self.reactive.is_some() {
            return;
        }
        let pid = devices::HUNTSMAN.pid;
        if let Some(p) = target {
            if self.rgb_muted {
                return;
            }
            let already = self.rgb_shown.as_deref() == Some(p.name.as_str());
            if !already && self.apply_rgb_frame(&p) {
                self.rgb_shown = Some(p.name.clone());
            }
            if self.rgb_shown.as_deref() == Some(p.name.as_str()) {
                self.rgb_manual = false;
            }
            return;
        }
        // Aucun jeu associé au premier plan.
        if self.rgb_manual {
            return; // profil appliqué volontairement à la main : on le laisse affiché
        }
        if self.rgb_shown.take().is_some() {
            // On quitte le jeu : l'effet d'éclairage choisi revient sur le clavier.
            self.restore_effect(pid);
        }
    }

    /// Compteur des piles : ajoute le temps écoulé depuis le tour précédent pour chaque souris
    /// connectée, et écrit le fichier de temps en temps.
    fn tick_piles(&mut self, now: Instant) {
        let dt = now.duration_since(self.last_piles_tick);
        self.last_piles_tick = now;
        if dt.is_zero() || dt > PILES_TICK_MAX {
            return;
        }
        let pids: Vec<u16> = self.states.values().filter(|s| s.connected && s.def.battery).map(|s| s.pid).collect();
        let mut changed = false;
        for &pid in &pids {
            changed |= piles::add_use(&mut self.piles, pid, dt.as_secs_f64());
        }
        if changed {
            self.piles_dirty = true;
        }
        if self.piles_dirty && now.duration_since(self.last_piles_save) >= PILES_SAVE_EVERY {
            let _ = self.piles.save();
            self.piles_dirty = false;
            self.last_piles_save = now;
            // L'interface voit le compteur avancer (une fois toutes les 30 secondes environ).
            for pid in pids {
                self.push_piles(pid);
            }
        }
    }

    /// Vérifie la présence (énumération HID, avec découverte des nouveaux produits Razer) puis
    /// relit chaque appareil présent.
    fn refresh(&mut self) {
        let present = devices::discover(&enumerate_hid());
        // Oublie les handles des appareils débranchés.
        let gone: Vec<u16> = self
            .handles
            .keys()
            .copied()
            .filter(|pid| !present.contains(pid))
            .collect();
        for pid in gone {
            self.handles.remove(&pid);
        }
        // N'émettre que ce qui a changé : au repos (souris endormie, rien de neuf), la fenêtre n'est
        // pas réveillée toutes les 8 secondes pour redessiner exactement le même écran.
        if self.shown_present.as_ref() != Some(&present) {
            self.shown_present = Some(present.clone());
            self.emit(Event::Presence(present.clone()));
        }
        for def in devices::all() {
            let connected = present.contains(&def.pid);
            if !connected && !self.states.contains_key(&def.pid) {
                // Un appareil découvert puis débranché avant sa première lecture : inutile de l'annoncer.
                continue;
            }
            let state = self.read_device(def.pid, connected);
            let unchanged = self.states.get(&def.pid) == Some(&state);
            self.states.insert(def.pid, state.clone());
            if !unchanged {
                self.emit(Event::Snapshot(state));
            }
        }
        // On repart en sondage rapide de l'étage DPI.
        self.watch_interval = DPI_WATCH;
        self.last_watch = Instant::now();
    }

    fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::Refresh => {
                self.refresh();
                // Le bouton « Actualiser » de la vue Casque relit aussi le volume et la sourdine.
                self.poll_audio();
            }
            Command::SetDpi { pid, x, y } => {
                let Some(def) = by_pid(pid) else { return };
                let result = match self.device(pid) {
                    Ok(dev) => dev.set_dpi(x, y, def.dpi_max),
                    Err(e) => Err(e),
                };
                self.after_write(pid, result, format!("DPI réglé sur {x}"));
            }
            Command::SetDpiStages { pid, active, stages } => {
                let Some(def) = by_pid(pid) else { return };
                let result = match self.device(pid) {
                    Ok(dev) => dev.set_dpi_stages(active, &stages, def.dpi_max),
                    Err(e) => Err(e),
                };
                self.after_write(pid, result, "Étages DPI enregistrés".to_string());
            }
            Command::SetPolling { pid, hz } => {
                let result = match self.device(pid) {
                    Ok(dev) => dev.set_polling(hz),
                    Err(e) => Err(e),
                };
                self.after_write(pid, result, format!("Taux de sondage : {hz} Hz"));
            }
            Command::SetEffect { pid, effect, rgb, speed } => {
                // Choisir un effet firmware remplace le mode réactif logiciel.
                self.stop_reactive(false);
                let Some(def) = by_pid(pid) else { return };
                let result = match self.device(pid) {
                    Ok(dev) => dev.set_effect(def.led, effect, rgb, speed),
                    Err(e) => Err(e),
                };
                if result.is_ok() {
                    // Effet retenu : c'est lui qui sera remis après une alerte de batterie faible.
                    self.last_effect.insert(pid, (effect, rgb, speed));
                    // Clavier : un choix manuel remplace un éventuel profil RGB de jeu ; on respecte
                    // ce choix tant que le jeu au premier plan ne change pas.
                    if pid == devices::HUNTSMAN.pid {
                        self.rgb_shown = None;
                        self.rgb_manual = false;
                        self.rgb_muted = true;
                    }
                    // Choix fait pendant une alerte : on laisse le choix de l'utilisateur et on ne
                    // réaffiche plus le rouge avant que la batterie ne soit remontée au-dessus du seuil.
                    if let Some(alert) = self.batt_alert.get_mut(&pid) {
                        if alert.active {
                            alert.active = false;
                            alert.muted = true;
                        }
                    }
                }
                self.after_write(pid, result, format!("Effet « {} » appliqué", effect.label()));
            }
            Command::SetButtonMap { pid, button, layer, map } => {
                let result = match self.device(pid) {
                    Ok(dev) => dev.set_button_map(1, button, layer, &map).and_then(|_| {
                        let got = dev.get_button_map(1, button, layer)?;
                        if got.same_action(&map) {
                            Ok(())
                        } else {
                            Err(format!("la souris a relu une autre action (fonction {}, données {:?})", got.id, &got.data[..got.len as usize]))
                        }
                    }),
                    Err(e) => Err(e),
                };
                let ok_text = match (button, layer) {
                    (57, _) => "Gâchette enregistrée".to_string(),
                    (_, 1) => "Action HyperShift enregistrée".to_string(),
                    _ => "Bouton enregistré".to_string(),
                };
                self.after_write(pid, result, ok_text);
            }
            Command::SetBrightness { pid, value } => {
                let Some(def) = by_pid(pid) else { return };
                let result = match self.device(pid) {
                    Ok(dev) => dev.set_brightness(def.led, value),
                    Err(e) => Err(e),
                };
                let pct = (value as u32 * 100 + 127) / 255;
                self.after_write(pid, result, format!("Luminosité : {pct} %"));
            }
            Command::SetReactive { pid, on, restore, rgb, speed, tune } => {
                self.tune = norm_tune(tune);
                if !on {
                    if self.reactive.is_some() {
                        self.stop_reactive(true);
                        self.toast(true, "Mode réactif logiciel désactivé : effet précédent restauré".to_string());
                    }
                    return;
                }
                let Some(def) = by_pid(pid) else { return };
                if def.kind != DeviceKind::Keyboard {
                    return;
                }
                self.stop_reactive(true);
                if !self.wait_hook() {
                    self.toast(false, "Le crochet clavier n'a pas pu être installé : le mode réactif ne peut pas fonctionner".to_string());
                    return;
                }
                // Les appuis qui précèdent l'activation ne comptent pas.
                self.flush_hook();
                // Le mode réactif remplace l'éclairage du clavier (et donc un éventuel profil RGB de
                // jeu) ; le profil sera remis automatiquement à la fin du mode réactif.
                self.rgb_shown = None;
                self.rgb_manual = false;
                match self.device(pid) {
                    Ok(_) => {
                        self.reactive = Some(ActiveReactive {
                            pid,
                            session: Reactive::new(),
                            restore: (restore, rgb, speed),
                            last_tick: Instant::now(),
                        });
                        self.toast(true, "Mode réactif logiciel activé : tapez sur le clavier".to_string());
                        self.finish_reactive(pid);
                    }
                    Err(e) => self.toast(false, format!("Échec : {e}")),
                }
            }
            Command::SetReactiveTune { tune } => {
                self.tune = norm_tune(tune);
            }
            Command::SetSnapTap { on, scans } => {
                // Un choix de touche en cours est abandonné : l'état demandé le remplace.
                self.snap_capture = None;
                self.snap_on = on;
                self.snap_scans = norm_snap_scans(&scans);
                reactive::set_snap_tap(on, &self.snap_scans);
                let ok = !on || self.wait_hook();
                if ok {
                    self.toast(
                        true,
                        if on {
                            "Snap Tap activé : la dernière touche enfoncée est prioritaire ; si tu relâches l'autre, elle reprend la main".to_string()
                        } else {
                            "Snap Tap désactivé".to_string()
                        },
                    );
                } else {
                    self.snap_on = false;
                    reactive::set_snap_tap(false, &self.snap_scans);
                    self.toast(false, "Le crochet clavier n'a pas pu être installé : Snap Tap indisponible".to_string());
                }
            }
            Command::SnapTapCapture { index } => match index {
                // Choix possible pour une touche existante, ou pour en ajouter une (index = nombre actuel).
                Some(i) if i <= self.snap_scans.len() && i < reactive::SNAP_MAX => {
                    if self.wait_hook() {
                        // Pendant le choix, le crochet laisse passer les touches sans les intercepter.
                        self.snap_capture = Some(i);
                        reactive::set_snap_tap(false, &self.snap_scans);
                    } else {
                        self.snap_capture = None;
                        self.toast(false, "Le crochet clavier n'a pas pu être installé : choix de touche impossible".to_string());
                    }
                }
                _ => {
                    self.snap_capture = None;
                    reactive::set_snap_tap(self.snap_on, &self.snap_scans);
                }
            },
            Command::PileConfig { pid, capacity_mah } => {
                // L'autonomie d'une charge est déduite de la capacité (piles::autonomy_hours) :
                // changer la capacité recalcule donc aussitôt le niveau restant estimé.
                let entry = self.piles.get_mut(pid);
                entry.capacity_mah = capacity_mah.clamp(piles::MIN_CAPACITY_MAH, piles::MAX_CAPACITY_MAH);
                let _ = self.piles.save();
                self.push_piles(pid);
            }
            Command::SetMouseHold { threshold_ms, bindings } => {
                let bindings_changed = !bindings.is_empty();
                let mut cfg = self.hold.clone();
                cfg.threshold_ms = threshold_ms;
                for (button, action) in bindings {
                    cfg.set(button, action);
                }
                let cfg = cfg.sanitized();
                // Rien n'a changé (valeur revenue au même réglage…) : ni écriture ni toast.
                if cfg == self.hold {
                    return;
                }
                let has_bindings = cfg.has_bindings();
                if has_bindings && !self.wait_mouse_hook() {
                    self.toast(false, "Le crochet souris n'a pas pu être installé : l'appui long ne peut pas fonctionner".to_string());
                    return;
                }
                match mousehold::save(&cfg) {
                    Ok(()) => {
                        self.apply_mouse_hold(cfg);
                        // Toast seulement quand un raccourci change : pendant le glissé du seuil, la
                        // valeur s'affiche déjà dans le champ et un toast à chaque pas serait du bruit.
                        if bindings_changed {
                            self.toast(true, if has_bindings { "Appui long enregistré".to_string() } else { "Appui long désactivé".to_string() });
                        }
                    }
                    Err(e) => self.toast(false, format!("Appui long non enregistré : {e}")),
                }
            }
            Command::PileChanged { pid } => {
                let entry = self.piles.get_mut(pid);
                entry.used_secs = 0.0;
                entry.changed_at = piles::now_secs();
                let _ = self.piles.save();
                self.piles_dirty = false;
                self.push_piles(pid);
                self.toast(true, "Piles changées : le compteur d'utilisation repart de zéro".to_string());
            }
            Command::SaveRgbProfiles { auto, profiles } => {
                let profiles: Vec<RgbProfile> = profiles.into_iter().take(rgbprofiles::MAX_PROFILES).collect();
                self.rgb = RgbFile { auto, profiles };
                match rgbprofiles::save(&self.rgb) {
                    Ok(()) => self.toast(true, "Profils RGB enregistrés".to_string()),
                    Err(e) => self.toast(false, format!("Profils RGB non enregistrés : {e}")),
                }
                // Le jeu au premier plan est recontrôlé tout de suite.
                self.rgb_muted = false;
                self.last_game = Instant::now();
                self.check_game_profile();
            }
            Command::ApplyRgbProfile { name } => match self.rgb.profiles.iter().find(|p| p.name == name).cloned() {
                Some(p) => {
                    if self.apply_rgb_frame(&p) {
                        self.rgb_shown = Some(p.name.clone());
                        self.rgb_manual = true;
                        self.rgb_muted = false;
                        self.toast(true, format!("Profil RGB « {} » affiché sur le clavier", p.name));
                    } else {
                        self.toast(false, format!("Profil RGB « {} » : le clavier n'a pas répondu", p.name));
                    }
                }
                None => self.toast(false, format!("Profil RGB « {name} » introuvable")),
            },
            Command::MacroRecordStart { name, hotkey } => self.start_recording(name, hotkey),
            Command::MacroRecordStop { save } => self.finish_recording(save, false),
            Command::MacroPlay { name } => match self.macros.iter().find(|m| m.name == name).cloned() {
                Some(m) => self.start_play(&m),
                None => self.toast(false, format!("Macro « {name} » introuvable")),
            },
            Command::MacroDelete { name } => {
                let before = self.macros.len();
                self.macros.retain(|m| !m.name.eq_ignore_ascii_case(&name));
                if self.macros.len() != before {
                    self.save_macros();
                    self.toast(true, format!("Macro « {name} » supprimée"));
                }
            }
            Command::MacroSetHotkey { name, hotkey } => self.set_macro_hotkey(&name, hotkey),
            Command::SetVolume { input, volume } => {
                let flow = if input { audio::INPUT } else { audio::OUTPUT };
                let r = if self.audio_ready {
                    audio::set_volume(flow, volume).and_then(|()| {
                        // Changer le volume maître remet les deux canaux au même niveau : on réapplique la balance.
                        if input { Ok(()) } else { audio::apply_balance(audio::OUTPUT, self.balance) }
                    })
                } else {
                    Err("audio Windows indisponible".to_string())
                };
                match r {
                    Ok(()) => self.poll_audio(),
                    Err(e) => self.toast(false, format!("Échec : {e}")),
                }
            }
            Command::SetMute { input, mute } => {
                let flow = if input { audio::INPUT } else { audio::OUTPUT };
                let r = if self.audio_ready { audio::set_mute(flow, mute) } else { Err("audio Windows indisponible".to_string()) };
                match r {
                    Ok(()) => self.poll_audio(),
                    Err(e) => self.toast(false, format!("Échec : {e}")),
                }
            }
            Command::SetBalance { balance } => {
                let b = balance.clamp(-1.0, 1.0);
                self.balance = b;
                let r = if self.audio_ready { audio::apply_balance(audio::OUTPUT, b) } else { Err("audio Windows indisponible".to_string()) };
                match r {
                    Ok(()) => self.poll_audio(),
                    Err(e) => self.toast(false, format!("Échec : {e}")),
                }
            }
            Command::SetOutput { id } => {
                let r = if self.audio_ready { audio::set_default_output(&id) } else { Err("audio Windows indisponible".to_string()) };
                match r {
                    Ok(()) => {
                        // La nouvelle sortie a sa propre balance : poll_audio la relit et la retient.
                        let name = audio::read(audio::OUTPUT).map(|e| e.name).unwrap_or_else(|_| "nouvelle sortie".to_string());
                        self.poll_audio();
                        self.toast(true, format!("Sortie audio : {name}"));
                    }
                    Err(e) => self.toast(false, format!("Échec : {e}")),
                }
            }
            Command::WatchMic { on } => {
                self.mic_watch = on;
                self.last_mic = Instant::now();
                if !on {
                    self.emit(Event::MicLevel(0.0));
                } else if self.audio_ready {
                    if let Ok(p) = audio::input_peak() {
                        self.emit(Event::MicLevel(p));
                    }
                }
            }
            Command::ApplyProfile { pid, profile } => self.apply_profile(pid, profile),
            Command::SyncUi => {
                let sync = UiSync {
                    reactive: self.reactive.as_ref().map(|a| (a.pid, a.restore.0, a.restore.1, a.restore.2)),
                    tune: self.tune,
                    snap_on: self.snap_on,
                    snap_scans: self.snap_scans.clone(),
                    snap_capture: self.snap_capture,
                    mouse_hold: self.hold.clone(),
                };
                self.emit(Event::UiSync(sync));
                // La liste des macros et l'enregistrement en cours ne dépendent pas non plus d'un appareil.
                self.emit(Event::Macros(self.macros.clone()));
                self.emit(Event::MacroRecording(self.recording.is_some()));
            }
        }
    }

    /// Applique toutes les valeurs d'un profil à un appareil, puis relit son état réel.
    fn apply_profile(&mut self, pid: u16, profile: Profile) {
        let Some(def) = by_pid(pid) else { return };
        let mut results: Vec<Result<(), String>> = Vec::new();

        // 1) Éclairage (remplace le réactif logiciel s'il tournait) et luminosité.
        if let Some(eff) = profile.effect() {
            self.stop_reactive(false);
            let c = profile.color.unwrap_or([0x44, 0xD6, 0x2C]);
            let rgb = (c[0], c[1], c[2]);
            let speed = profile.speed.unwrap_or(2);
            let r = match self.device(pid) {
                Ok(dev) => dev.set_effect(def.led, eff, rgb, speed),
                Err(e) => Err(e),
            };
            results.push(r);
        }
        if let Some(b) = profile.brightness {
            let r = match self.device(pid) {
                Ok(dev) => dev.set_brightness(def.led, b),
                Err(e) => Err(e),
            };
            results.push(r);
        }

        // 2) Souris : sensibilité, étages, sondage, boutons (couches normale et HyperShift).
        if def.dpi {
            if let Some(x) = profile.dpi_x {
                let y = profile.dpi_y.unwrap_or(x);
                let r = match self.device(pid) {
                    Ok(dev) => dev.set_dpi(x, y, def.dpi_max),
                    Err(e) => Err(e),
                };
                results.push(r);
            }
            if let Some(cfgs) = &profile.stages {
                if !cfgs.is_empty() {
                    let stages: Vec<DpiStage> = cfgs
                        .iter()
                        .enumerate()
                        .take(5)
                        .map(|(i, s)| DpiStage { index: i as u8 + 1, x: s.x, y: s.y })
                        .collect();
                    let active = profile.active_stage.unwrap_or(1).clamp(1, stages.len() as u8);
                    let r = match self.device(pid) {
                        Ok(dev) => dev.set_dpi_stages(active, &stages, def.dpi_max),
                        Err(e) => Err(e),
                    };
                    results.push(r);
                }
            }
            if let Some(hz) = profile.poll_hz {
                let r = match self.device(pid) {
                    Ok(dev) => dev.set_polling(hz),
                    Err(e) => Err(e),
                };
                results.push(r);
            }
            for b in &profile.buttons {
                let map = b.to_map();
                let r = match self.device(pid) {
                    Ok(dev) => dev.set_button_map(1, b.button, b.layer, &map).and_then(|_| {
                        let got = dev.get_button_map(1, b.button, b.layer)?;
                        if got.same_action(&map) {
                            Ok(())
                        } else {
                            Err(format!("bouton #{}, couche {} : action relue différente", b.button, b.layer))
                        }
                    }),
                    Err(e) => Err(e),
                };
                results.push(r);
            }
        }

        // 3) Réglages du réactif logiciel (couleur fixe : inchangée).
        self.tune = norm_tune(ReactiveTune {
            speed: profile.reactive_speed.unwrap_or(self.tune.speed),
            bloom: profile.reactive_bloom.unwrap_or(self.tune.bloom),
            random: profile.reactive_random.unwrap_or(self.tune.random),
            rgb: self.tune.rgb,
        });

        let first_err = results.into_iter().find_map(|r| r.err());
        match first_err {
            Some(e) => {
                self.drop_handle(pid);
                self.toast(false, format!("Profil « {} » : échec ({e})", profile.name));
            }
            None => {
                let _ = profiles::set_last(pid, &profile.name);
                self.toast(true, format!("Profil « {} » appliqué", profile.name));
            }
        }
        if self.handles.contains_key(&pid) || devices::discover(&enumerate_hid()).contains(&pid) {
            let state = self.read_device(pid, true);
            self.states.insert(pid, state.clone());
            self.emit(Event::Snapshot(state));
        }
    }

    /// Quitte le mode réactif logiciel ; restore remet l'effet firmware mémorisé dans le clavier.
    fn stop_reactive(&mut self, restore: bool) {
        let Some(active) = self.reactive.take() else { return };
        let pid = active.pid;
        if restore && active.session.custom_sent {
            if let Some(def) = by_pid(pid) {
                let (effect, rgb, speed) = active.restore;
                if let Ok(dev) = self.device(pid) {
                    let _ = dev.set_effect(def.led, effect, rgb, speed);
                }
            }
        }
        self.finish_reactive(pid);
    }

    /// Publie l'état à jour d'un appareil (après changement du mode réactif).
    fn finish_reactive(&mut self, pid: u16) {
        if self.handles.contains_key(&pid) {
            let state = self.read_device(pid, true);
            self.states.insert(pid, state.clone());
            self.emit(Event::Snapshot(state));
        }
    }

    /// Une image d'animation : n'écrit au clavier que si l'image change.
    fn tick_reactive(&mut self) {
        let tune = self.tune;
        let Some(active) = self.reactive.as_mut() else { return };
        let Some(frame) = active.session.tick(Instant::now(), tune) else { return };
        let pid = active.pid;
        let need_custom = !active.session.custom_sent;
        let Some(def) = by_pid(pid) else { return };
        let mut result: Result<(), String> = Ok(());
        let mut armed_now = false;
        match self.device(pid) {
            Ok(dev) => {
                if need_custom {
                    match dev.arm_custom_frame() {
                        Ok(()) => armed_now = true,
                        Err(e) => result = Err(e),
                    }
                }
                if result.is_ok() {
                    if let Err(e) = dev.set_custom_frame(&frame) {
                        result = Err(e);
                    }
                }
            }
            Err(e) => result = Err(e),
        }
        if armed_now {
            if let Some(active) = self.reactive.as_mut() {
                active.session.custom_sent = true;
            }
        }
        if let Err(e) = result {
            // Interruption propre : on oublie la session et on remet l'effet précédent.
            if let Some(active) = self.reactive.take() {
                if active.session.custom_sent {
                    let (effect, rgb, speed) = active.restore;
                    if let Ok(dev) = self.device(pid) {
                        let _ = dev.set_effect(def.led, effect, rgb, speed);
                    }
                }
            }
            self.toast(false, format!("Mode réactif interrompu : {e}"));
            self.finish_reactive(pid);
        } else {
            // Aperçu en direct dans le schéma du clavier.
            self.emit(Event::ReactiveFrame(frame));
        }
    }

    /// Sondage léger : relit uniquement l'étage DPI actif de la souris et prévient l'interface s'il a changé.
    fn watch_stages(&mut self) {
        let mut any_ok = false;
        let pids: Vec<u16> = self
            .states
            .values()
            .filter(|s| s.connected && s.def.dpi)
            .filter(|s| self.handles.contains_key(&s.pid))
            .map(|s| s.pid)
            .collect();
        for pid in pids {
            let read = match self.handles.get(&pid) {
                Some(dev) => dev.get_dpi_stages(),
                None => continue,
            };
            let Ok((active, stages)) = read else { continue };
            any_ok = true;
            let changed = match self.states.get(&pid).and_then(|s| s.stages.clone()) {
                Some(Ok((a, old))) => a != active || old.len() != stages.len() || old.iter().zip(stages.iter()).any(|(x, y)| x != y),
                _ => false,
            };
            if changed {
                let mut snapshot = None;
                if let Some(state) = self.states.get_mut(&pid) {
                    state.stages = Some(Ok((active, stages)));
                    snapshot = Some(state.clone());
                }
                if let Some(s) = snapshot {
                    self.emit(Event::Snapshot(s));
                }
            }
        }
        // Souris endormie ou absente : on ralentit progressivement pour ne pas la réveiller sans cesse.
        self.watch_interval = if any_ok { DPI_WATCH } else { (self.watch_interval * 2).min(AUTO_REFRESH) };
    }

    /// Relit le volume / muet du casque et du micro, la liste des sorties, et prévient l'interface.
    fn poll_audio(&mut self) {
        if !self.audio_ready {
            return;
        }
        let output = audio::read(audio::OUTPUT);
        if let Ok(ep) = &output {
            // La balance retenue suit toujours celle de la sortie par défaut (qui change de périphérique).
            self.balance = ep.balance;
        }
        let state = AudioState {
            output: Some(output),
            input: Some(audio::read(audio::INPUT)),
            outputs: audio::list_outputs(),
        };
        // Rien n'a bougé depuis le dernier envoi (cas courant au repos) : inutile de réveiller
        // l'interface et de la redessiner pour rien.
        if self.audio_shown.as_ref() == Some(&state) {
            return;
        }
        self.audio_shown = Some(state.clone());
        self.emit(Event::Audio(state));
    }

    /// Après une écriture : toast + relecture de l'appareil concerné.
    fn after_write(&mut self, pid: u16, result: Result<(), String>, ok_text: String) {
        match result {
            Ok(()) => {
                self.toast(true, ok_text);
                let state = self.read_device(pid, true);
                self.states.insert(pid, state.clone());
                self.emit(Event::Snapshot(state));
            }
            Err(e) => {
                // Une poignée morte (veille, débranchement) sera rouverte au prochain essai.
                self.drop_handle(pid);
                self.toast(false, format!("Échec : {e}"));
            }
        }
    }

    // ---- Crochet clavier, Snap Tap, raccourcis et macros ----

    /// S'assure que le crochet clavier est installé (il l'est dès le démarrage du worker).
    fn wait_hook(&mut self) -> bool {
        reactive::start_hook();
        if self.hook_rx.is_none() {
            self.hook_rx = reactive::take_receiver();
        }
        for _ in 0..40 {
            if reactive::hook_installed() {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        reactive::hook_installed()
    }

    /// Jette les appuis en attente (ils ne doivent pas compter pour la suite).
    fn flush_hook(&mut self) {
        if let Some(rx) = &self.hook_rx {
            while rx.try_recv().is_ok() {}
        }
    }

    /// Traite tous les appuis en attente dans la file du crochet.
    fn drain_hook(&mut self) {
        loop {
            let ev = match &self.hook_rx {
                Some(rx) => match rx.try_recv() {
                    Ok(ev) => ev,
                    Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
                },
                None => break,
            };
            self.on_key_event(ev);
        }
    }

    // ---- Appui long sur les boutons de la souris ----

    /// Applique les réglages d'appui long au crochet souris et les garde pour l'interface.
    fn apply_mouse_hold(&mut self, cfg: HoldCfg) {
        reactive::set_mouse_hold(cfg.threshold_ms, &cfg.pairs());
        self.hold = cfg;
    }

    /// S'assure que le crochet souris est installé (il l'est dès le démarrage du worker).
    fn wait_mouse_hook(&mut self) -> bool {
        reactive::start_hook();
        if self.hold_rx.is_none() {
            self.hold_rx = reactive::take_hold_receiver();
        }
        for _ in 0..40 {
            if reactive::mouse_hook_installed() {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        reactive::mouse_hook_installed()
    }

    /// Traite les raccourcis d'appui long déclenchés par le crochet souris.
    fn drain_hold(&mut self) {
        let mut events: Vec<(u8, HoldAction)> = Vec::new();
        if let Some(rx) = &self.hold_rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for (button, action) in events {
            self.exec_hold(button, action);
        }
    }

    /// Exécute le raccourci d'un appui long : touche multimédia simulée, ou lecture d'une macro.
    fn exec_hold(&mut self, button: u8, action: HoldAction) {
        if let Some(vk) = action.media_vk() {
            reactive::inject_vk(vk);
            self.toast(true, format!("Appui long sur le bouton {button} : {}", action.label()));
        } else if let Some(name) = action.macro_name() {
            match self.macros.iter().find(|m| m.name == name).cloned() {
                Some(m) => self.start_play(&m),
                None => self.toast(false, format!("Appui long (bouton {button}) : la macro « {name} » n'existe plus")),
            }
        }
    }

    /// Un appui ou un relâchement arrive du crochet : enregistrement de macro, raccourci ou réactif.
    fn on_key_event(&mut self, ev: KeyEvent) {
        if ev.injected {
            return;
        }
        // 0) Choix d'une touche du Snap Tap : la prochaine touche physique non étendue est retenue.
        //    Échap annule ; une touche déjà utilisée par l'autre côté est ignorée (on reste en attente).
        //    L'application applique ensuite le choix par SetSnapTap, ce qui réarme le Snap Tap.
        if let Some(index) = self.snap_capture {
            if ev.down && !ev.extended && ev.scan != 0 {
                let scan = ev.scan as u16;
                if scan == 0x01 {
                    // Échap : choix annulé.
                    self.snap_capture = None;
                    self.emit(Event::SnapKey { index, scan: None });
                } else {
                    // Même touche que celle déjà à cette position : rien à changer (choix réarmé).
                    let same = index < self.snap_scans.len() && self.snap_scans[index] == scan;
                    // Touche déjà utilisée par une autre position : ignorée, on reste en attente.
                    let used = self.snap_scans.iter().enumerate().any(|(j, &s)| s == scan && j != index);
                    if !used {
                        self.snap_capture = None;
                        self.emit(Event::SnapKey { index, scan: if same { None } else { Some(scan) } });
                    }
                }
            }
            return;
        }
        // 1) Enregistrement de macro : chaque appui / relâchement est noté avec son délai.
        if let Some(rec) = self.recording.as_mut() {
            let now = Instant::now();
            let dt = now.duration_since(rec.last).as_millis().min(60_000) as u32;
            rec.last = now;
            if rec.events.len() < macros::MAX_EVENTS {
                rec.events.push(MacroEvent { dt, scan: ev.scan as u16, ext: ev.extended, down: ev.down });
            }
            // Durée maximale atteinte : on arrête et on enregistre automatiquement.
            if now.duration_since(rec.started).as_millis() as u64 >= macros::MAX_SPAN_MS as u64 {
                self.finish_recording(true, true);
            }
            return;
        }
        // 2) Raccourci de lecture d'une macro (F6–F12), avalé par le crochet pour ne pas fuir.
        if !ev.extended && ev.scan <= 0xFF && macros::is_hotkey(ev.scan as u16) {
            let scan = ev.scan as u16;
            if ev.down {
                if !self.hotkey_down {
                    self.hotkey_down = true;
                    if let Some(m) = self.macros.iter().find(|m| m.hotkey == scan).cloned() {
                        self.start_play(&m);
                    }
                }
            } else {
                self.hotkey_down = false;
            }
            return;
        }
        // 3) Mode réactif : la touche s'allume.
        if let Some(active) = &mut self.reactive {
            active.session.on_key(ev, self.tune);
        }
    }

    /// Lance la lecture d'une macro dans son thread dédié.
    fn start_play(&mut self, m: &Macro) {
        match macros::play(m) {
            Ok(()) => self.toast(true, format!("Macro « {} » en lecture", m.name)),
            Err(e) => self.toast(false, format!("Macro « {} » : {e}", m.name)),
        }
    }

    /// Démarre l'enregistrement d'une macro (les touches sont alors avalées, rien ne s'écrit ailleurs).
    fn start_recording(&mut self, name: String, hotkey: u16) {
        if self.recording.is_some() {
            self.toast(false, "Un enregistrement est déjà en cours".to_string());
            return;
        }
        let name = match macros::valid_name(&name) {
            Ok(n) => n,
            Err(e) => {
                self.toast(false, e);
                return;
            }
        };
        if self.macros.iter().any(|m| m.name.eq_ignore_ascii_case(&name)) {
            self.toast(false, format!("Une macro « {name} » existe déjà : choisissez un autre nom ou supprimez-la d'abord"));
            return;
        }
        let hotkey = if macros::is_hotkey(hotkey) { hotkey } else { 0 };
        if hotkey != 0 && self.macros.iter().any(|m| m.hotkey == hotkey) {
            self.toast(
                false,
                format!("Le raccourci {} est déjà utilisé par une autre macro", macros::hotkey_label(hotkey)),
            );
            return;
        }
        if !self.wait_hook() {
            self.toast(false, "Le crochet clavier n'a pas pu être installé : impossible d'enregistrer une macro".to_string());
            return;
        }
        // Les appuis qui précèdent le début de l'enregistrement ne comptent pas.
        self.flush_hook();
        reactive::set_recording(true);
        let now = Instant::now();
        self.recording = Some(Recording { name, hotkey, events: Vec::new(), last: now, started: now });
        self.emit(Event::MacroRecording(true));
        self.toast(
            true,
            "Enregistrement en cours : tapez votre séquence, puis cliquez sur « Arrêter et enregistrer »".to_string(),
        );
    }

    /// Termine l'enregistrement en cours : l'enregistre (save) ou l'abandonne.
    fn finish_recording(&mut self, save: bool, auto: bool) {
        let Some(rec) = self.recording.take() else { return };
        reactive::set_recording(false);
        self.emit(Event::MacroRecording(false));
        if !save {
            self.toast(true, "Enregistrement abandonné : aucune macro créée".to_string());
            return;
        }
        if rec.events.is_empty() {
            self.toast(false, "Aucune touche enregistrée : macro abandonnée".to_string());
            return;
        }
        let count = rec.events.len();
        let limit = if count >= macros::MAX_EVENTS {
            " — nombre maximal d'événements atteint"
        } else if auto {
            " — durée maximale atteinte"
        } else {
            ""
        };
        let m = Macro { name: rec.name.clone(), hotkey: rec.hotkey, events: rec.events };
        match self.macros.iter_mut().find(|x| x.name.eq_ignore_ascii_case(&m.name)) {
            Some(slot) => *slot = m,
            None => self.macros.push(m),
        }
        self.macros.sort_by_key(|m| m.name.to_lowercase());
        self.save_macros();
        let shortcut = if rec.hotkey != 0 {
            format!(" · lecture avec {}", macros::hotkey_label(rec.hotkey))
        } else {
            String::new()
        };
        self.toast(true, format!("Macro « {} » enregistrée ({count} événements{limit}){shortcut}", rec.name));
    }

    /// Écrit les macros sur le disque, réarme les raccourcis et prévient l'interface.
    fn save_macros(&mut self) {
        if let Err(e) = macros::save_all(&self.macros) {
            self.toast(false, format!("Macros non sauvegardées : {e}"));
        }
        reactive::set_macro_hotkeys(macros::hotkey_mask(self.macros.iter()));
        self.emit(Event::Macros(self.macros.clone()));
    }

    /// Attribue (ou retire, avec 0) le raccourci de lecture d'une macro. Un raccourci n'est utilisé que par une macro.
    fn set_macro_hotkey(&mut self, name: &str, hotkey: u16) {
        let hotkey = if macros::is_hotkey(hotkey) { hotkey } else { 0 };
        let Some(pos) = self.macros.iter().position(|m| m.name == name) else { return };
        if hotkey != 0 {
            for (i, m) in self.macros.iter_mut().enumerate() {
                if i != pos && m.hotkey == hotkey {
                    m.hotkey = 0;
                }
            }
        }
        self.macros[pos].hotkey = hotkey;
        self.save_macros();
        if hotkey == 0 {
            self.toast(true, format!("Raccourci retiré de « {name} »"));
        } else {
            self.toast(true, format!("« {name} » se lance désormais avec {}", macros::hotkey_label(hotkey)));
        }
    }
}

/// Nettoie la liste des touches du Snap Tap : ni doublon, ni code nul, au plus SNAP_MAX.
fn norm_snap_scans(scans: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    for &s in scans {
        if s != 0 && !out.contains(&s) && out.len() < reactive::SNAP_MAX {
            out.push(s);
        }
    }
    out
}

/// Borne les réglages du réactif à des valeurs valides.
fn norm_tune(t: ReactiveTune) -> ReactiveTune {
    ReactiveTune { speed: t.speed.clamp(1, 4), bloom: t.bloom.min(100), random: t.random, rgb: t.rgb }
}

/// Lance le thread de fond. Il vit tant que le canal des commandes est ouvert : la fenêtre peut
/// être détruite et recréée (passage près de l'horloge) sans l'interrompre.
pub fn spawn(cmd_rx: Receiver<Command>, event_tx: Sender<Event>) {
    thread::Builder::new()
        .name("razer-worker".into())
        .spawn(move || {
            // Core Audio (casque / micro) : initialisé sur ce thread, qui en est le seul utilisateur.
            let audio_ready = audio::init();
            // Le crochet clavier est installé une fois pour toutes : Snap Tap, raccourcis de macros et
            // mode réactif partagent la même file d'appuis, vidée à chaque tour de la boucle.
            reactive::start_hook();
            let loaded = macros::load();
            reactive::set_macro_hotkeys(macros::hotkey_mask(loaded.iter()));
            let mut worker = Worker {
                tx: event_tx,
                handles: HashMap::new(),
                states: HashMap::new(),
                reactive: None,
                tune: ReactiveTune::default(),
                snap_on: false,
                snap_scans: reactive::SNAP_SCANS_DEFAULT.to_vec(),
                snap_capture: None,
                hook_rx: reactive::take_receiver(),
                macros: loaded,
                recording: None,
                hotkey_down: false,
                audio_ready,
                last_audio: Instant::now(),
                balance: 0.0,
                mic_watch: false,
                last_mic: Instant::now(),
                last_watch: Instant::now(),
                watch_interval: DPI_WATCH,
                batt_smooth: HashMap::new(),
                batt_alert: HashMap::new(),
                last_effect: HashMap::new(),
                piles: PileBook::load(),
                piles_dirty: false,
                last_piles_tick: Instant::now(),
                last_piles_save: Instant::now(),
                rgb: rgbprofiles::load(),
                rgb_shown: None,
                rgb_manual: false,
                rgb_muted: false,
                rgb_target: None,
                last_game: Instant::now(),
                hold: mousehold::load(),
                hold_rx: reactive::take_hold_receiver(),
                audio_shown: None,
                shown_present: None,
            };
            // Les raccourcis d'appui long enregistrés sont actifs dès le démarrage (même sans fenêtre).
            let hold_cfg = worker.hold.clone();
            worker.apply_mouse_hold(hold_cfg);
            worker.emit(Event::Macros(worker.macros.clone()));
            worker.poll_audio();
            worker.refresh();
            let mut last_refresh = Instant::now();
            loop {
                let reactive_on = worker.reactive.is_some();
                // En mode réactif, on se réveille à la cadence des images (~25 par seconde) et on
                // ne touche PAS à la souris : ses lectures HID sont lentes quand elle dort, c'était
                // la cause des retards entre un appui et son affichage sur le clavier.
                let mut timeout = if reactive_on {
                    FRAME_INTERVAL
                } else {
                    AUTO_REFRESH.saturating_sub(last_refresh.elapsed())
                };
                if let Some(active) = &worker.reactive {
                    timeout = timeout.min(FRAME_INTERVAL.saturating_sub(active.last_tick.elapsed()));
                }
                if worker.recording.is_some() {
                    // Enregistrement de macro : réveil rapproché pour noter les délais avec précision.
                    timeout = timeout.min(RECORD_POLL);
                } else if worker.hook_rx.is_some() {
                    // Le crochet est permanent : on vide sa file régulièrement, même sans réactif ni macro.
                    timeout = timeout.min(HOOK_POLL);
                }
                if !reactive_on {
                    timeout = timeout.min(worker.watch_interval.saturating_sub(worker.last_watch.elapsed()));
                }
                if worker.audio_ready {
                    timeout = timeout.min(AUDIO_POLL.saturating_sub(worker.last_audio.elapsed()));
                }
                if worker.mic_watch {
                    // Vumètre affiché : le niveau du micro est relu souvent, sinon on ne se réveille pas pour lui.
                    timeout = timeout.min(MIC_POLL.saturating_sub(worker.last_mic.elapsed()));
                }
                timeout = timeout.min(GAME_POLL.saturating_sub(worker.last_game.elapsed()));
                let mut quit = false;
                match cmd_rx.recv_timeout(timeout.max(Duration::from_millis(5))) {
                    Ok(cmd) => worker.handle(cmd),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        // L'interface se ferme : on arrête l'enregistrement et on remet l'effet firmware du clavier.
                        reactive::set_recording(false);
                        worker.stop_reactive(true);
                        quit = true;
                    }
                }
                if quit {
                    break;
                }
                // Les appuis arrivés pendant le traitement d'une commande sont traités tout de suite.
                worker.drain_hook();
                worker.drain_hold();
                if let Some(active) = &worker.reactive {
                    if active.last_tick.elapsed() >= FRAME_INTERVAL {
                        worker.tick_reactive();
                        if let Some(active) = &mut worker.reactive {
                            active.last_tick = Instant::now();
                        }
                    }
                }
                // Sondage de l'étage DPI différé pendant le mode réactif (il interroge la souris).
                if worker.reactive.is_none() && worker.last_watch.elapsed() >= worker.watch_interval {
                    worker.last_watch = Instant::now();
                    worker.watch_stages();
                }
                let now = Instant::now();
                worker.tick_piles(now);
                if worker.last_game.elapsed() >= GAME_POLL {
                    worker.last_game = now;
                    worker.check_game_profile();
                }
                if worker.audio_ready && worker.last_audio.elapsed() >= AUDIO_POLL {
                    worker.last_audio = Instant::now();
                    worker.poll_audio();
                }
                if worker.audio_ready && worker.mic_watch && worker.last_mic.elapsed() >= MIC_POLL {
                    worker.last_mic = Instant::now();
                    if let Ok(peak) = audio::input_peak() {
                        worker.emit(Event::MicLevel(peak));
                    }
                }
                // Relecture complète (batterie, présence…) différée pendant le mode réactif.
                if worker.reactive.is_none() && last_refresh.elapsed() >= AUTO_REFRESH {
                    worker.refresh();
                    last_refresh = Instant::now();
                }
            }
            // Dernière écriture du compteur des piles avant de quitter.
            if worker.piles_dirty {
                let _ = worker.piles.save();
            }
            if audio_ready {
                audio::uninit();
            }
        })
        .expect("impossible de lancer le thread de fond");
}

#[cfg(test)]
mod batt_tests {
    use super::BattSmooth;

    #[test]
    fn lissage_piles_rechargeables() {
        let mut s = BattSmooth::default();
        // Première lecture reprise telle quelle.
        assert_eq!(s.push(60, false), 60);
        assert_eq!(s.push(60, false), 60);
        // Petite baisse : acceptée tout de suite (la jauge descend normalement).
        assert_eq!(s.push(58, false), 58);
        assert_eq!(s.push(55, false), 55);
        // Hausse isolée (la tension remonte quand la souris se repose) : ignorée.
        assert_eq!(s.push(85, false), 55);
        // Grosse baisse isolée : ignorée aussi.
        assert_eq!(s.push(20, false), 55);
        // Retour à une valeur normale : la candidate aberrante est oubliée.
        assert_eq!(s.push(55, false), 55);
        assert_eq!(s.push(54, false), 54);
        // Grosse baisse confirmée par deux lectures : acceptée à la deuxième.
        assert_eq!(s.push(20, false), 54);
        assert_eq!(s.push(19, false), 19);
        // Hausse confirmée par deux lectures concordantes : acceptée à la deuxième.
        assert_eq!(s.push(40, false), 19);
        assert_eq!(s.push(41, false), 41);
        // Petite baisse de 1 point : acceptée tout de suite.
        assert_eq!(s.push(40, false), 40);
        // Hausse isolée (90) : ignorée tant qu'elle n'est pas confirmée.
        assert_eq!(s.push(90, false), 40);
        assert_eq!(s.push(90, false), 90);
        // En charge, toute valeur est acceptée immédiatement (la batterie monte vraiment).
        assert_eq!(s.push(30, true), 30);
        assert_eq!(s.push(100, true), 100);
        // Valeurs bornées à 100.
        assert_eq!(s.push(250, true), 100);
    }
}

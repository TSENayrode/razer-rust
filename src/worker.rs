//! Thread de fond : possède les handles HID, exécute les lectures/écritures
//! et communique avec l'interface par canaux mpsc.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::backup;
use crate::desired::{self, Desired};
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
/// Après une veille de l'ordinateur (ou le retour d'un appareil), durée pendant laquelle les
/// réglages sont retentés tant que l'appareil ne répond pas encore.
const REVEIL_FENETRE: Duration = Duration::from_secs(25);
/// Délai entre deux tentatives de remise des réglages après un réveil.
const REVEIL_ESSAI: Duration = Duration::from_millis(400);
/// Mode réactif : durée pendant laquelle on retente l'écriture sur le clavier (poignée rouverte,
/// image complète renvoyée) après un échec — réveil, clavier qui se réinitialise — avant d'abandonner.
const REACTIF_ECHEC_MAX: Duration = Duration::from_secs(4);
/// Écart entre l'attente demandée et l'attente réelle au-delà duquel l'ordinateur s'est endormi.
const VEILLE_ECART: Duration = Duration::from_secs(3);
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
    /// Enregistre les profils RGB par jeu, l'interrupteur général et le réglage du changement
    /// automatique.
    SaveRgbProfiles { enabled: bool, auto: bool, profiles: Vec<RgbProfile> },
    /// Applique tout de suite un profil RGB par jeu sur le clavier (même sans jeu au premier plan).
    ApplyRgbProfile { name: String },
    /// Retire le profil RGB actuellement affiché sur le clavier : le réactif logiciel ou l'effet
    /// d'éclairage choisi reprennent la main tout de suite, sans attendre de quitter le jeu.
    ClearRgbProfile,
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
    /// Applique un profil enregistré à un appareil.
    ApplyProfile { pid: u16, profile: Profile },
    /// Exporte toutes les données de Razer-Rust (profils, réglages, piles, macros, profils RGB,
    /// appui long) dans un seul fichier, transférable sur un autre ordinateur.
    ExportBackup { path: String },
    /// Importe une sauvegarde choisie dans l'interface : chaque fichier qu'elle contient remplace
    /// celui de cet ordinateur, puis tout est rechargé (réglages, piles, appui long, macros, RGB).
    ImportBackup { path: String },
    /// Demande l'état gardé par le worker (réactif, Snap Tap), la liste des macros, la présence et
    /// l'état connu des appareils : renvoyé par `Event::UiSync`, `Macros`, `Presence` et `Snapshot`.
    SyncUi,
}

#[derive(Debug, Clone)]
pub enum Event {
    Presence(Vec<u16>),
    Snapshot(DeviceState),
    Toast { ok: bool, text: String },
    /// Image actuellement affichée par le clavier en mode réactif (aperçu en direct du schéma).
    ReactiveFrame(Frame),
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
    /// Les données de l'ordinateur viennent d'être remplacées par une importation : l'interface
    /// doit relire les profils, les piles et les profils RGB par jeu.
    DataReloaded,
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
    /// Clavier : nom du profil RGB de jeu actuellement affiché sur ses touches (il passe avant le
    /// réactif logiciel et l'effet d'éclairage choisi tant qu'il est affiché).
    pub rgb_shown: Option<String>,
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
            rgb_shown: None,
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
    /// Instant du premier échec d'écriture consécutif (veille, clavier qui se réinitialise) :
    /// la session est retentée avec une poignée neuve tant que ça dure moins de REACTIF_ECHEC_MAX.
    echec_depuis: Option<Instant>,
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
    /// Dernière liste de présence *envoyée* à l'interface : on ne réveille la fenêtre que si un
    /// appareil est branché ou débranché, pas à chaque sondage.
    shown_present: Option<Vec<u16>>,
    /// Réglages choisis par l'utilisateur pour chaque appareil (relus de settings.json au
    /// démarrage) : ce sont eux qui sont remis après une veille.
    desired: HashMap<u16, Desired>,
    /// Appareils dont les réglages restent à remettre après un réveil : PID -> date limite des essais.
    a_remettre: HashMap<u16, Instant>,
    /// Instant du prochain essai de remise des réglages.
    prochain_essai: Instant,
    /// Dernier dialogue connu avec chaque appareil : vrai s'il a répondu, faux s'il était absent ou
    /// endormi. Le passage de faux à vrai déclenche la remise des réglages : la souris sans fil ou
    /// le clavier qui revient après un sommeil les retrouve ainsi tout de suite.
    joignable: HashMap<u16, bool>,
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
            self.joignable.insert(pid, false);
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
            self.note_joignable(pid, false, Instant::now());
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
        // L'appareil a-t-il répondu ? (Souris : lecture DPI ; clavier : lecture de la luminosité.)
        let joignable = if def.dpi {
            matches!(state.dpi, Some(Ok(_)))
        } else if def.lighting {
            matches!(state.brightness, Some(Ok(_)))
        } else {
            true
        };
        // Premier dialogue réussi avec cet appareil : on retient ce qu'il contient déjà (luminosité,
        // sensibilité, étages, sondage, boutons) pour pouvoir le remettre tel quel après une veille,
        // même si l'utilisateur n'a encore rien changé depuis le lancement.
        if joignable && self.joignable.get(&pid) != Some(&true) && !self.desired.contains_key(&pid) {
            self.semer_reglages(pid, &def, &state);
        }
        self.note_joignable(pid, joignable, Instant::now());
        state.reactive = self.reactive.as_ref().map(|r| r.pid) == Some(pid);
        if def.kind == DeviceKind::Keyboard {
            state.rgb_shown = self.rgb_shown.clone();
        }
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

    /// Effet d'éclairage choisi par l'utilisateur pour cet appareil : le réglage enregistré
    /// (settings.json), sinon le dernier effet appliqué pendant la session, sinon le vert par défaut.
    fn effet_voulu(&self, pid: u16) -> (Effect, (u8, u8, u8), u8) {
        if let Some(e) = self.desired.get(&pid).and_then(|d| d.effect_rgb()) {
            return e;
        }
        self.last_effect.get(&pid).copied().unwrap_or(DEFAULT_EFFECT)
    }

    /// Remet sur l'appareil l'effet d'éclairage choisi par l'utilisateur (ou le vert par défaut).
    /// Renvoie vrai si l'écriture a réussi.
    fn restore_effect(&mut self, pid: u16) -> bool {
        let Some(def) = by_pid(pid) else { return false };
        let (effect, rgb, speed) = self.effet_voulu(pid);
        match self.device(pid) {
            Ok(dev) => dev.set_effect(def.led, effect, rgb, speed).is_ok(),
            Err(_) => false,
        }
    }

    /// Note un réglage qui vient d'être accepté par l'appareil et l'enregistre sur disque : c'est
    /// lui qui sera remis après une veille de l'ordinateur ou un réveil de l'appareil.
    fn noter_reglage(&mut self, pid: u16, maj: impl FnOnce(&mut Desired)) {
        let d = self.desired.entry(pid).or_default();
        maj(d);
        desired::save(&self.desired);
    }

    // ---- Réveil après une veille : remise des réglages ----

    /// Au premier contact avec un appareil qui n'a encore aucun réglage enregistré : reprend son
    /// état actuel (réglages retenus dans l'appareil lui-même) comme réglages souhaités. Ainsi une
    /// installation neuve ou une mise à jour remet dès la première veille ce que l'appareil avait.
    fn semer_reglages(&mut self, pid: u16, def: &DeviceDef, state: &DeviceState) {
        let mut d = Desired::default();
        if def.lighting {
            if let Some(Ok(b)) = state.brightness {
                d.brightness = Some(b);
            }
        }
        if def.dpi {
            if let Some(Ok((x, y))) = state.dpi {
                d.dpi = Some([x, y]);
            }
            if let Some(Ok((active, stages))) = &state.stages {
                if !stages.is_empty() {
                    d.set_stages(*active, stages);
                }
            }
            if let Some(Ok(hz)) = state.polling {
                if matches!(hz, 125 | 500 | 1000) {
                    d.poll_hz = Some(hz);
                }
            }
            if let Some(Ok(slots)) = &state.buttons {
                for b in slots {
                    d.set_button(b.id, 0, &b.normal);
                    d.set_button(b.id, 1, &b.hyper);
                }
            }
        }
        if !d.is_empty() {
            self.desired.insert(pid, d);
            desired::save(&self.desired);
        }
    }

    /// Note le résultat d'un dialogue avec un appareil. Quand un appareil qui ne répondait plus
    /// (absent, souris sans fil endormie, ordinateur en veille) répond de nouveau, ses réglages
    /// sont programmés pour être remis tout de suite.
    fn note_joignable(&mut self, pid: u16, joignable: bool, now: Instant) {
        let avant = self.joignable.insert(pid, joignable);
        if joignable && avant == Some(false) {
            self.remettre_plus_tard(pid, now);
        }
    }

    /// Programme la remise des réglages d'un appareil : elle sera retentée jusqu'à la date limite.
    fn remettre_plus_tard(&mut self, pid: u16, now: Instant) {
        let limite = now + REVEIL_FENETRE;
        let slot = self.a_remettre.entry(pid).or_insert(limite);
        if *slot < limite {
            *slot = limite;
        }
    }

    /// Programme la remise des réglages de tous les appareils connus, présents ou non (un appareil
    /// USB met parfois quelques secondes à revenir) : au démarrage de l'application, après un arrêt
    /// complet de l'ordinateur (la souris et le clavier repartent alors sur leur éclairage
    /// d'usine), comme au sortir d'une veille ou d'une hibernation. Le clavier en mode réactif
    /// renverra tout de suite une image complète.
    fn programmer_remise_totale(&mut self, now: Instant) {
        let mut pids: Vec<u16> = devices::all().into_iter().map(|d| d.pid).collect();
        for &pid in self.desired.keys().chain(self.states.keys()) {
            if !pids.contains(&pid) {
                pids.push(pid);
            }
        }
        for pid in pids {
            self.remettre_plus_tard(pid, now);
        }
        if let Some(active) = self.reactive.as_mut() {
            active.session.custom_sent = false;
            // Les touches tenues pendant la veille sont oubliées : image complète renvoyée au réveil.
            active.session.release_all();
            active.last_tick = now.checked_sub(FRAME_INTERVAL).unwrap_or(now);
        }
    }

    /// Délai avant le prochain essai de remise des réglages (None si rien n'est en attente).
    fn delai_reveil(&self, now: Instant) -> Option<Duration> {
        if self.a_remettre.is_empty() {
            None
        } else {
            Some(self.prochain_essai.saturating_duration_since(now))
        }
    }

    /// Avance la remise des réglages après un réveil : un essai par appareil toutes les
    /// REVEIL_ESSAI, jusqu'à ce que l'appareil réponde (ou que la date limite soit passée).
    fn tick_reveil(&mut self, now: Instant) {
        if self.a_remettre.is_empty() || now < self.prochain_essai {
            return;
        }
        self.prochain_essai = now + REVEIL_ESSAI;
        let pids: Vec<u16> = self.a_remettre.keys().copied().collect();
        for pid in pids {
            let Some(&limite) = self.a_remettre.get(&pid) else { continue };
            let connecte = self.states.get(&pid).map(|s| s.connected).unwrap_or(false);
            if !connecte {
                // Appareil absent pour l'instant : son retour (refresh) le remettra en attente
                // avec une nouvelle date limite ; on abandonne seulement si elle est dépassée.
                if now >= limite {
                    self.a_remettre.remove(&pid);
                }
                continue;
            }
            if self.remettre_reglages(pid) || now >= limite {
                self.a_remettre.remove(&pid);
            }
        }
    }

    /// Remet sur un appareil les réglages que l'utilisateur lui avait appliqués, sans aucun message
    /// à l'écran. Ne réécrit que ce qui a changé sur l'appareil (l'éclairage, illisible, est
    /// toujours renvoyé). Renvoie vrai quand l'appareil a répondu et qu'il est à jour ; faux si
    /// une écriture a échoué ou si l'appareil n'a pas répondu (nouvel essai plus tard).
    fn remettre_reglages(&mut self, pid: u16) -> bool {
        let Some(def) = by_pid(pid) else { return true };
        let des = self.desired.get(&pid).cloned().unwrap_or_default();
        let eclaire_par_mode = pid == devices::HUNTSMAN.pid && (self.reactive.is_some() || self.rgb_shown.is_some());
        if des.is_empty() && !eclaire_par_mode {
            return true; // rien n'a jamais été réglé ici : on ne touche à rien
        }
        let mut ok = true;

        // 1) Éclairage : remis si l'effet choisi est connu, ou si le clavier doit retrouver le
        // réactif logiciel ou son profil RGB ; jamais pendant une alerte « batterie faible ».
        let alerte = self.batt_alert.get(&pid).map(|a| a.active).unwrap_or(false);
        let eclairage_connu = des.effect_rgb().is_some()
            || self.last_effect.contains_key(&pid)
            || (pid == devices::HUNTSMAN.pid && (self.reactive.is_some() || self.rgb_shown.is_some()));
        if def.lighting && eclairage_connu && !alerte && !self.remettre_eclairage(pid) {
            ok = false;
        }

        // 2) Luminosité : renvoyée si elle diffère de celle enregistrée, ou si elle est illisible.
        if let (true, Some(b)) = (def.lighting, des.brightness) {
            match self.device(pid).and_then(|d| d.get_brightness(def.led)) {
                Ok(v) if v == b => {}
                _ => {
                    if self.device(pid).and_then(|d| d.set_brightness(def.led, b)).is_err() {
                        ok = false;
                    }
                }
            }
        }

        // 3) Souris : sensibilité, étages, taux de sondage, boutons.
        if def.dpi {
            let clamp = |v: u16| v.clamp(100, def.dpi_max.max(100));
            let etages = des.stages_dpi();
            if let Some([x, y]) = des.dpi {
                match self.device(pid).and_then(|d| d.get_dpi()) {
                    Ok((cx, cy)) => {
                        // La sensibilité lue doit correspondre au réglage choisi ou à l'un des
                        // étages enregistrés : l'utilisateur a pu changer d'étage avec le bouton
                        // physique de la souris, ce choix-là est respecté.
                        let connu = (cx == clamp(x) && cy == clamp(y))
                            || etages
                                .as_ref()
                                .map(|(_, st)| st.iter().any(|s| clamp(s.x) == cx && clamp(s.y) == cy))
                                .unwrap_or(false);
                        if !connu && self.device(pid).and_then(|d| d.set_dpi(x, y, def.dpi_max)).is_err() {
                            ok = false;
                        }
                    }
                    Err(_) => ok = false,
                }
            }
            if let Some((active, stages)) = etages {
                match self.device(pid).and_then(|d| d.get_dpi_stages()) {
                    Ok((_, lus)) => {
                        let attendus: Vec<(u16, u16)> = stages.iter().map(|s| (clamp(s.x), clamp(s.y))).collect();
                        let actuels: Vec<(u16, u16)> = lus.iter().map(|s| (s.x, s.y)).collect();
                        if actuels != attendus {
                            // Étages perdus (réveil) : on les réécrit avec l'étage actif choisi.
                            if self.device(pid).and_then(|d| d.set_dpi_stages(active, &stages, def.dpi_max)).is_err() {
                                ok = false;
                            }
                        }
                        // Sinon les étages sont toujours en place : seul l'étage actif a pu être
                        // changé avec le bouton physique de la souris, on n'y touche pas.
                    }
                    Err(_) => ok = false,
                }
            }
            if let Some(hz) = des.poll_hz {
                match self.device(pid).and_then(|d| d.get_polling()) {
                    Ok(v) if v == hz => {}
                    _ => {
                        if self.device(pid).and_then(|d| d.set_polling(hz)).is_err() {
                            ok = false;
                        }
                    }
                }
            }
            for b in &des.buttons {
                let map = b.to_map();
                match self.device(pid).and_then(|d| d.get_button_map(1, b.button, b.layer)) {
                    Ok(got) if got.same_action(&map) => {}
                    _ => {
                        if self
                            .device(pid)
                            .and_then(|d| d.set_button_map(1, b.button, b.layer, &map))
                            .is_err()
                        {
                            ok = false;
                        }
                    }
                }
            }
        }
        if !ok {
            // Poignée peut-être morte (appareil encore endormi) : le prochain essai la rouvrira.
            self.drop_handle(pid);
        }
        ok
    }

    /// Remet l'éclairage choisi sur un appareil : image du réactif logiciel (clavier), profil RGB
    /// de jeu affiché, ou effet d'éclairage enregistré. Renvoie vrai si l'appareil a répondu.
    fn remettre_eclairage(&mut self, pid: u16) -> bool {
        let Some(def) = by_pid(pid) else { return true };
        if !def.lighting {
            return true;
        }
        if pid == devices::HUNTSMAN.pid {
            // Clavier : un profil RGB affiché (jeu au premier plan ou choisi à la main) passe avant tout.
            if let Some(name) = self.rgb_shown.clone() {
                match self.rgb.profiles.iter().find(|p| p.name == name).cloned() {
                    Some(p) => {
                        if !self.apply_rgb_frame(&p) {
                            return false;
                        }
                        // Le réactif, en veille sous le profil, redemandera une image complète.
                        if let Some(active) = self.reactive.as_mut() {
                            active.session.custom_sent = false;
                            active.session.release_all();
                        }
                        return true;
                    }
                    // Profil supprimé entre-temps : on l'oublie et on remet le reste.
                    None => {
                        self.rgb_shown = None;
                        self.rgb_manual = false;
                    }
                }
            }
            if let Some(active) = self.reactive.as_mut() {
                if active.pid == pid {
                    // L'image complète du réactif repart au prochain tour de la boucle, touches
                    // tenues pendant la veille oubliées.
                    active.session.custom_sent = false;
                    active.session.release_all();
                    active.last_tick = Instant::now().checked_sub(FRAME_INTERVAL).unwrap_or_else(Instant::now);
                    return true;
                }
            }
        }
        self.restore_effect(pid)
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

    /// Prévient l'interface quand le profil RGB de jeu affiché sur le clavier change (affiché,
    /// retiré, remplacé) : la carte Réactif et la carte Profils RGB en ont besoin tout de suite.
    fn push_rgb_state(&mut self) {
        let Some(state) = self.states.get_mut(&devices::HUNTSMAN.pid) else { return };
        if state.rgb_shown == self.rgb_shown {
            return;
        }
        state.rgb_shown = self.rgb_shown.clone();
        let snapshot = state.clone();
        self.emit(Event::Snapshot(snapshot));
    }

    /// Retire le profil RGB de jeu affiché sur le clavier (interrupteur général décoché ou bouton
    /// « Retirer ») : le réactif logiciel reprend l'éclairage tout de suite s'il est actif, sinon
    /// l'effet d'éclairage choisi revient.
    fn withdraw_rgb_profile(&mut self) {
        self.rgb_manual = false;
        if self.rgb_shown.take().is_some() {
            if self.reactive.is_some() {
                if let Some(active) = self.reactive.as_mut() {
                    active.session.invalidate();
                    active.last_tick = Instant::now();
                }
            } else {
                self.restore_effect(devices::HUNTSMAN.pid);
            }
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
    ///
    /// Le profil du jeu passe avant le réactif logiciel : tant qu'il est affiché (`rgb_shown`),
    /// `tick_reactive` n'écrit rien sur le clavier. Le réactif reste activé, continue de suivre les
    /// appuis et reprend l'éclairage dès qu'on quitte le jeu.
    ///
    /// Interrupteur général décoché (`rgb.enabled` faux) : aucun profil n'est jamais affiché, le
    /// réactif logiciel ou l'effet d'éclairage choisi gardent le clavier même en jeu.
    fn check_game_profile(&mut self) {
        if !self.rgb.enabled {
            self.rgb_target = None;
            self.withdraw_rgb_profile();
            return;
        }
        let (exe, path) = rgbprofiles::foreground_process();
        let target = if self.rgb.auto {
            self.rgb.profiles.iter().find(|p| p.matches(&exe, &path)).cloned()
        } else {
            None
        };
        let target_name = target.as_ref().map(|p| p.name.clone());
        if target_name != self.rgb_target {
            // Changement de jeu (ou plus aucun jeu associé) : un choix manuel redevient possible.
            self.rgb_target = target_name;
            self.rgb_muted = false;
        }
        if let Some(p) = target {
            // Un effet d'éclairage choisi à la main pendant ce jeu est respecté jusqu'au jeu suivant.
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
        // On quitte le jeu : le réactif logiciel reprend l'éclairage du clavier (sans repasser par
        // l'effet firmware), avec une image complète tout de suite ; sinon l'effet choisi revient.
        self.withdraw_rgb_profile();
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
            Command::Refresh => self.refresh(),
            Command::SetDpi { pid, x, y } => {
                let Some(def) = by_pid(pid) else { return };
                let result = match self.device(pid) {
                    Ok(dev) => dev.set_dpi(x, y, def.dpi_max),
                    Err(e) => Err(e),
                };
                if result.is_ok() {
                    self.noter_reglage(pid, |d| d.dpi = Some([x, y]));
                }
                self.after_write(pid, result, format!("DPI réglé sur {x}"));
            }
            Command::SetDpiStages { pid, active, stages } => {
                let Some(def) = by_pid(pid) else { return };
                let result = match self.device(pid) {
                    Ok(dev) => dev.set_dpi_stages(active, &stages, def.dpi_max),
                    Err(e) => Err(e),
                };
                if result.is_ok() {
                    self.noter_reglage(pid, |d| d.set_stages(active, &stages));
                }
                self.after_write(pid, result, "Étages DPI enregistrés".to_string());
            }
            Command::SetPolling { pid, hz } => {
                let result = match self.device(pid) {
                    Ok(dev) => dev.set_polling(hz),
                    Err(e) => Err(e),
                };
                if result.is_ok() {
                    self.noter_reglage(pid, |d| d.poll_hz = Some(hz));
                }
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
                if result.is_ok() {
                    self.noter_reglage(pid, |d| d.set_effect(effect, rgb, speed));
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
                if result.is_ok() {
                    self.noter_reglage(pid, |d| d.set_button(button, layer, &map));
                }
                self.after_write(pid, result, ok_text);
            }
            Command::SetBrightness { pid, value } => {
                let Some(def) = by_pid(pid) else { return };
                let result = match self.device(pid) {
                    Ok(dev) => dev.set_brightness(def.led, value),
                    Err(e) => Err(e),
                };
                let pct = (value as u32 * 100 + 127) / 255;
                if result.is_ok() {
                    self.noter_reglage(pid, |d| d.brightness = Some(value));
                }
                self.after_write(pid, result, format!("Luminosité : {pct} %"));
            }
            Command::SetReactive { pid, on, restore, rgb, speed, tune } => {
                self.tune = norm_tune(tune);
                if !on {
                    if self.reactive.is_some() {
                        self.stop_reactive(true);
                        // L'effet d'éclairage restauré est celui que l'utilisateur avait choisi :
                        // il est enregistré pour être remis après une veille.
                        self.noter_reglage(pid, |d| d.set_effect(restore, rgb, speed));
                        // Un profil de jeu était peut-être affiché sous le réactif : il reprend le
                        // clavier tout de suite (sinon l'effet d'éclairage choisi revient).
                        self.check_game_profile();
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
                // Un profil RGB de jeu au premier plan garde le clavier : le réactif s'active quand
                // même, reste en veille et prendra le relais dès qu'on quittera le jeu. Un profil
                // appliqué à la main (sans jeu au premier plan) cède la place au réactif demandé.
                self.check_game_profile();
                if self.rgb_target.is_none() || self.rgb_muted {
                    self.rgb_shown = None;
                    self.rgb_manual = false;
                }
                match self.device(pid) {
                    Ok(_) => {
                        self.reactive = Some(ActiveReactive {
                            pid,
                            session: Reactive::new(),
                            restore: (restore, rgb, speed),
                            last_tick: Instant::now(),
                            echec_depuis: None,
                        });
                        let text = if self.rgb_shown.is_some() {
                            "Mode réactif logiciel activé : le profil du jeu reste affiché tant que vous êtes dans le jeu".to_string()
                        } else {
                            "Mode réactif logiciel activé : tapez sur le clavier".to_string()
                        };
                        self.toast(true, text);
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
                match mousehold::save(&cfg) {
                    Ok(()) => {
                        // Le crochet souris est installé (ou retiré) par ce réglage lui-même : sans
                        // aucun raccourci, il n'y a pas de crochet et la souris passe en direct.
                        self.apply_mouse_hold(cfg);
                        if has_bindings && !self.wait_mouse_hook() {
                            self.toast(false, "Le crochet souris n'a pas pu être installé : l'appui long ne peut pas fonctionner".to_string());
                            return;
                        }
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
            Command::SaveRgbProfiles { enabled, auto, profiles } => {
                let profiles: Vec<RgbProfile> = profiles.into_iter().take(rgbprofiles::MAX_PROFILES).collect();
                self.rgb = RgbFile { enabled, auto, profiles };
                match rgbprofiles::save(&self.rgb) {
                    Ok(()) => self.toast(true, "Profils RGB enregistrés".to_string()),
                    Err(e) => self.toast(false, format!("Profils RGB non enregistrés : {e}")),
                }
                // Le jeu au premier plan est recontrôlé tout de suite ; un profil affiché est
                // réappliqué pour que des couleurs ou un dossier de jeu modifiés soient pris en compte.
                self.rgb_muted = false;
                if !self.rgb.enabled {
                    // Interrupteur général décoché : le profil affiché est retiré tout de suite et
                    // le réactif logiciel (ou l'effet choisi) reprend le clavier, même en jeu.
                    self.rgb_target = None;
                    self.withdraw_rgb_profile();
                } else if self.rgb_shown.is_some() && !self.rgb_manual {
                    self.rgb_shown = None;
                }
                self.last_game = Instant::now();
                self.check_game_profile();
            }
            Command::ApplyRgbProfile { name } => {
                if !self.rgb.enabled {
                    self.toast(false, "Profils de jeu désactivés : cochez « Activer les profils de jeu » pour en appliquer un".to_string());
                    return;
                }
                match self.rgb.profiles.iter().find(|p| p.name == name).cloned() {
                    Some(p) => {
                        if self.apply_rgb_frame(&p) {
                            self.rgb_shown = Some(p.name.clone());
                            self.rgb_manual = true;
                            self.rgb_muted = false;
                            let text = if self.reactive.is_some() {
                                format!("Profil RGB « {} » affiché : le réactif reprendra la main dès que vous le retirerez (bouton « Retirer »)", p.name)
                            } else {
                                format!("Profil RGB « {} » affiché sur le clavier", p.name)
                            };
                            self.toast(true, text);
                        } else {
                            self.toast(false, format!("Profil RGB « {} » : le clavier n'a pas répondu", p.name));
                        }
                    }
                    None => self.toast(false, format!("Profil RGB « {name} » introuvable")),
                }
            }
            Command::ClearRgbProfile => {
                if self.rgb_shown.is_some() {
                    // Le retrait vaut pour le jeu en cours : son profil ne se réaffiche pas tout
                    // seul tant qu'il reste au premier plan (il revient au jeu suivant).
                    if self.rgb_target.is_some() {
                        self.rgb_muted = true;
                    }
                    let reactive_on = self.reactive.is_some();
                    self.withdraw_rgb_profile();
                    let text = if reactive_on {
                        "Profil RGB retiré : le mode réactif logiciel reprend le clavier"
                    } else {
                        "Profil RGB retiré : l'effet d'éclairage choisi revient"
                    };
                    self.toast(true, text.to_string());
                } else {
                    self.toast(false, "Aucun profil RGB n'est affiché sur le clavier".to_string());
                }
            }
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
            Command::ApplyProfile { pid, profile } => self.apply_profile(pid, profile),
            Command::ExportBackup { path } => self.export_backup(&path),
            Command::ImportBackup { path } => self.import_backup(&path),
            Command::SyncUi => {
                self.emit_ui_sync();
                // La liste des macros et l'enregistrement en cours ne dépendent pas non plus d'un appareil.
                self.emit(Event::Macros(self.macros.clone()));
                self.emit(Event::MacroRecording(self.recording.is_some()));
                // Fenêtre rouverte après un passage près de l'horloge : une toute nouvelle interface
                // démarre sans appareil. Comme la présence et les états n'ont pas changé pendant
                // l'absence de fenêtre, `refresh` ne les a pas réémis : on les renvoie ici, sinon la
                // fenêtre resterait bloquée sur « Recherche de connexion ».
                if let Some(present) = &self.shown_present {
                    self.emit(Event::Presence(present.clone()));
                }
                for state in self.states.values() {
                    self.emit(Event::Snapshot(state.clone()));
                }
            }
        }
    }

    /// Applique toutes les valeurs d'un profil à un appareil, puis relit son état réel.
    /// Envoie à l'interface l'état gardé par le worker qui ne dépend d'aucun appareil (réactif,
    /// Snap Tap, appui long de la souris).
    fn emit_ui_sync(&mut self) {
        let sync = UiSync {
            reactive: self.reactive.as_ref().map(|a| (a.pid, a.restore.0, a.restore.1, a.restore.2)),
            tune: self.tune,
            snap_on: self.snap_on,
            snap_scans: self.snap_scans.clone(),
            snap_capture: self.snap_capture,
            mouse_hold: self.hold.clone(),
        };
        self.emit(Event::UiSync(sync));
    }

    /// Exporte toutes les données de Razer-Rust dans un seul fichier. Le compteur des piles en
    /// attente d'écriture est d'abord enregistré pour que la sauvegarde soit tout à fait à jour.
    fn export_backup(&mut self, path: &str) {
        if self.piles_dirty {
            match self.piles.save() {
                Ok(()) => {
                    self.piles_dirty = false;
                    self.last_piles_save = Instant::now();
                }
                Err(e) => {
                    self.toast(false, format!("Export impossible : {e}"));
                    return;
                }
            }
        }
        match backup::exporter(std::path::Path::new(path)) {
            Ok(_) => self.toast(true, format!("Sauvegarde exportée : {}", backup::nom_fichier(path))),
            Err(e) => self.toast(false, format!("Export impossible : {e}")),
        }
    }

    /// Importe une sauvegarde : chaque fichier qu'elle contient remplace celui de cet ordinateur,
    /// puis tout ce que le worker garde en mémoire est rechargé (réglages, piles, appui long,
    /// macros, profils RGB). Aucun réglage matériel n'est envoyé aux appareils : les réglages
    /// importés s'appliquent au prochain réveil ou quand un profil est appliqué.
    fn import_backup(&mut self, path: &str) {
        let (_, bundle) = match backup::lire(std::path::Path::new(path)) {
            Ok(v) => v,
            Err(e) => {
                self.toast(false, format!("Import impossible : {e}"));
                return;
            }
        };
        if let Err(e) = backup::appliquer(&bundle) {
            self.toast(false, format!("Import impossible : {e}"));
            return;
        }
        // Réglages remis après une veille : relus du fichier importé (aucun envoi à l'appareil).
        self.desired = desired::load();
        // Calculateur de piles : nouveau compteur, sans que l'ancien n'écrase le fichier importé.
        self.piles = PileBook::load();
        self.piles_dirty = false;
        self.last_piles_tick = Instant::now();
        self.last_piles_save = Instant::now();
        // Appui long de la souris : enregistré et actif tout de suite.
        let hold = mousehold::load();
        self.apply_mouse_hold(hold);
        // Macros : liste et raccourcis F6-F12 rechargés.
        self.macros = macros::load();
        reactive::set_macro_hotkeys(macros::hotkey_mask(self.macros.iter()));
        self.emit(Event::Macros(self.macros.clone()));
        // Profils RGB par jeu : le profil affiché est retiré (le réactif ou l'effet choisi
        // reprennent le clavier) puis le jeu au premier plan est réévalué d'après la nouvelle liste.
        self.rgb = rgbprofiles::load();
        self.rgb_muted = false;
        self.withdraw_rgb_profile();
        self.rgb_target = None;
        self.last_game = Instant::now();
        self.check_game_profile();
        // L'interface relit l'appui long, les piles, les profils et les profils RGB.
        self.emit_ui_sync();
        for pid in self.states.keys().copied().collect::<Vec<_>>() {
            self.push_piles(pid);
        }
        self.emit(Event::DataReloaded);
        self.refresh();
        self.push_rgb_state();
        self.toast(true, format!("Importation terminée : {}", backup::nom_fichier(path)));
    }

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
        let succes = match first_err {
            Some(e) => {
                self.drop_handle(pid);
                self.toast(false, format!("Profil « {} » : échec ({e})", profile.name));
                false
            }
            None => {
                let _ = profiles::set_last(pid, &profile.name);
                self.toast(true, format!("Profil « {} » appliqué", profile.name));
                true
            }
        };
        if succes {
            // Réglages retenus pour être remis après une veille.
            self.noter_reglage(pid, |d| d.appliquer_profil(&profile));
        }
        if self.handles.contains_key(&pid) || devices::discover(&enumerate_hid()).contains(&pid) {
            let state = self.read_device(pid, true);
            self.states.insert(pid, state.clone());
            self.emit(Event::Snapshot(state));
        }
    }

    /// Quitte le mode réactif logiciel ; restore remet l'effet firmware mémorisé dans le clavier,
    /// sauf si un profil RGB de jeu occupait le clavier : c'est alors le profil qui prime, et il
    /// est réaffiché par `check_game_profile` (l'effet d'avant le réactif n'est pas remis par-dessus).
    fn stop_reactive(&mut self, restore: bool) {
        let Some(active) = self.reactive.take() else { return };
        let pid = active.pid;
        if restore && active.session.custom_sent {
            if self.rgb_shown.is_some() {
                // On oublie le profil affiché pour que `check_game_profile` le réapplique s'il
                // correspond encore au jeu au premier plan.
                self.rgb_shown = None;
            } else if let Some(def) = by_pid(pid) {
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
        let now = Instant::now();
        // Un profil RGB affiché sur le clavier (jeu au premier plan ou profil appliqué à la main)
        // passe avant le réactif : la session continue de suivre les appuis, mais n'écrit rien et
        // redemandera une image complète dès que le clavier lui sera rendu.
        if self.rgb_shown.is_some() {
            active.session.invalidate();
            active.last_tick = now;
            return;
        }
        let Some(frame) = active.session.tick(now, tune) else { return };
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
            // Poignée peut-être morte (réveil après une veille, clavier qui se réinitialise) : on
            // la jette et on retente avec une image complète pendant quelques secondes avant
            // d'abandonner. Un simple réveil ne coupe donc plus le mode réactif.
            self.drop_handle(pid);
            if let Some(active) = self.reactive.as_mut() {
                let depuis = *active.echec_depuis.get_or_insert_with(Instant::now);
                if depuis.elapsed() < REACTIF_ECHEC_MAX {
                    active.session.custom_sent = false;
                    active.session.invalidate();
                    return;
                }
            }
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
            if let Some(active) = self.reactive.as_mut() {
                active.echec_depuis = None;
            }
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

    /// Attend que le crochet souris demandé par `apply_mouse_hold` soit bien installé.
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

/// Vrai si l'attente d'une commande a duré bien plus longtemps que demandé : l'ordinateur s'est
/// endormi (ou hiberné) pendant celle-ci. `mono` est le temps mesuré par l'horloge monotone,
/// `murale` celui de l'horloge murale ; l'une des deux au moins avance pendant la veille.
fn veille_detectee(attente: Duration, mono: Duration, murale: Duration) -> bool {
    mono >= attente + VEILLE_ECART || murale >= mono + VEILLE_ECART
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
                shown_present: None,
                desired: desired::load(),
                a_remettre: HashMap::new(),
                prochain_essai: Instant::now(),
                joignable: HashMap::new(),
            };
            // Les raccourcis d'appui long enregistrés sont actifs dès le démarrage (même sans fenêtre).
            let hold_cfg = worker.hold.clone();
            worker.apply_mouse_hold(hold_cfg);
            worker.emit(Event::Macros(worker.macros.clone()));
            worker.refresh();
            // Au démarrage aussi, comme au sortir d'une veille : les réglages enregistrés sont
            // programmés pour être remis. Après un arrêt complet de l'ordinateur, c'est surtout
            // l'éclairage qui est perdu (le RGB n'est pas gardé par l'appareil quand il est
            // éteint) ; les autres réglages ne sont réécrits que s'ils ont changé sur l'appareil.
            worker.programmer_remise_totale(Instant::now());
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
                timeout = timeout.min(GAME_POLL.saturating_sub(worker.last_game.elapsed()));
                if let Some(d) = worker.delai_reveil(Instant::now()) {
                    // Réglages à remettre après un réveil : on se réveille à l'heure du prochain essai.
                    timeout = timeout.min(d);
                }
                // Réveil après une veille : on mesure le temps réellement passé à attendre une
                // commande. Une veille (ou une hibernation) se reconnaît à une attente bien plus
                // longue que demandée, ou à l'horloge murale qui avance plus vite que l'horloge
                // monotone (celle-ci peut s'arrêter pendant la veille selon la machine).
                let attente = timeout.max(Duration::from_millis(5));
                let t_monotone = Instant::now();
                let t_murale = SystemTime::now();
                let recu = cmd_rx.recv_timeout(attente);
                if veille_detectee(attente, t_monotone.elapsed(), t_murale.elapsed().unwrap_or_default()) {
                    worker.programmer_remise_totale(Instant::now());
                }
                let mut quit = false;
                match recu {
                    Ok(cmd) => worker.handle(cmd),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        // L'interface se ferme : on arrête l'enregistrement et on remet l'effet firmware du clavier.
                        reactive::set_recording(false);
                        worker.stop_reactive(false);
                        // On quitte pour de bon : l'effet d'éclairage choisi revient sur le clavier,
                        // qu'un réactif ou un profil de jeu l'aient remplacé.
                        worker.restore_effect(devices::HUNTSMAN.pid);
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
                // Le profil RGB affiché (ou retiré) est annoncé à l'interface sans attendre la
                // prochaine relecture complète : la carte Réactif et la carte Profils RGB le montrent.
                worker.push_rgb_state();
                // Réveil : remise des réglages en attente (un essai par appareil toutes les 400 ms).
                worker.tick_reveil(Instant::now());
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
        })
        .expect("impossible de lancer le thread de fond");
}

#[cfg(test)]
mod rgb_tests {
    use super::*;

    /// Worker sans matériel ni fichier : seuls les états internes des profils RGB sont manipulés.
    fn worker_vide() -> (Worker, Receiver<Event>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let w = Worker {
            tx,
            handles: HashMap::new(),
            states: HashMap::new(),
            reactive: None,
            tune: ReactiveTune::default(),
            snap_on: false,
            snap_scans: Vec::new(),
            snap_capture: None,
            hook_rx: None,
            macros: Vec::new(),
            recording: None,
            hotkey_down: false,
            last_watch: Instant::now(),
            watch_interval: DPI_WATCH,
            batt_smooth: HashMap::new(),
            batt_alert: HashMap::new(),
            last_effect: HashMap::new(),
            piles: PileBook::default(),
            piles_dirty: false,
            last_piles_tick: Instant::now(),
            last_piles_save: Instant::now(),
            rgb: RgbFile::default(),
            rgb_shown: None,
            rgb_manual: false,
            rgb_muted: false,
            rgb_target: None,
            last_game: Instant::now(),
            hold: HoldCfg::default(),
            hold_rx: None,
            shown_present: None,
            desired: HashMap::new(),
            a_remettre: HashMap::new(),
            prochain_essai: Instant::now(),
            joignable: HashMap::new(),
        };
        (w, rx)
    }

    fn reactive_actif() -> ActiveReactive {
        let mut session = Reactive::new();
        // Comme après un premier rendu : la session a déjà envoyé une image personnalisée.
        session.custom_sent = true;
        ActiveReactive {
            pid: devices::HUNTSMAN.pid,
            session,
            restore: (Effect::Static, (0x44, 0xD6, 0x2C), 128),
            last_tick: Instant::now(),
            echec_depuis: None,
        }
    }

    #[test]
    fn retirer_le_profil_rend_le_clavier_au_reactif() {
        let (mut w, _rx) = worker_vide();
        w.rgb_shown = Some("Valorant".into());
        w.rgb_manual = true;
        w.rgb_target = Some("Valorant".into());
        w.reactive = Some(reactive_actif());
        // Bouton « Retirer » (même chemin que l'interrupteur décoché) : le profil affiché disparaît,
        // le choix manuel est oublié et la session réactive redemande une image complète tout de suite.
        w.withdraw_rgb_profile();
        assert_eq!(w.rgb_shown, None);
        assert!(!w.rgb_manual);
        let active = w.reactive.as_ref().expect("le réactif reste actif");
        assert!(active.session.full_frame_pending(), "la prochaine image réactive doit être complète");
        // Rien à retirer : sans effet, et le réactif n'est pas perturbé.
        let (mut w2, _rx2) = worker_vide();
        w2.reactive = Some(reactive_actif());
        w2.withdraw_rgb_profile();
        assert!(!w2.reactive.as_ref().unwrap().session.full_frame_pending());
    }

    #[test]
    fn interrupteur_general_retire_le_profil_et_bloque_le_jeu() {
        let (mut w, _rx) = worker_vide();
        w.rgb.enabled = false;
        w.rgb_shown = Some("Valorant".into());
        w.rgb_manual = true;
        w.rgb_target = Some("Valorant".into());
        w.rgb_muted = false;
        w.reactive = Some(reactive_actif());
        // Interrupteur décoché : même avec un profil correspondant au premier plan, rien n'est
        // affiché, le profil en cours est retiré et le réactif reprend le clavier.
        w.check_game_profile();
        assert_eq!(w.rgb_shown, None);
        assert_eq!(w.rgb_target, None);
        assert!(!w.rgb_manual);
        assert!(w.reactive.is_some());
        assert!(w.reactive.as_ref().unwrap().session.full_frame_pending());
        // Réactif éteint et rien d'affiché : le contrôle ne touche à rien.
        w.reactive = None;
        w.check_game_profile();
        assert_eq!(w.rgb_shown, None);
        assert_eq!(w.rgb_target, None);
    }

    #[test]
    fn etat_du_clavier_expose_le_profil_affiche() {
        // Un état de clavier porte le nom du profil affiché ; les autres appareils restent à None.
        // (Réactif actif pour que le retrait ne touche pas au vrai clavier : pas d'écriture HID en test.)
        let (mut w, _rx) = worker_vide();
        let mut st = DeviceState::initial(devices::HUNTSMAN);
        assert_eq!(st.rgb_shown, None);
        st.rgb_shown = Some("valorant".into());
        assert_eq!(st.rgb_shown.as_deref(), Some("valorant"));
        assert_eq!(DeviceState::initial(devices::BASILISK).rgb_shown, None);
        w.rgb.enabled = false;
        w.rgb_shown = Some("valorant".into());
        w.rgb_target = Some("valorant".into());
        w.reactive = Some(reactive_actif());
        w.check_game_profile();
        assert_eq!(w.rgb_shown, None);
        assert_eq!(w.rgb_target, None);
        w.rgb_shown = Some("autre".into());
        w.check_game_profile();
        assert_eq!(w.rgb_shown, None);
    }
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

#[cfg(test)]
mod reveil_tests {
    use super::*;

    /// Worker sans matériel ni fichier (les essais ci-dessous n'écrivent rien sur le disque).
    fn worker_vide() -> (Worker, Receiver<Event>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let w = Worker {
            tx,
            handles: HashMap::new(),
            states: HashMap::new(),
            reactive: None,
            tune: ReactiveTune::default(),
            snap_on: false,
            snap_scans: Vec::new(),
            snap_capture: None,
            hook_rx: None,
            macros: Vec::new(),
            recording: None,
            hotkey_down: false,
            last_watch: Instant::now(),
            watch_interval: DPI_WATCH,
            batt_smooth: HashMap::new(),
            batt_alert: HashMap::new(),
            last_effect: HashMap::new(),
            piles: PileBook::default(),
            piles_dirty: false,
            last_piles_tick: Instant::now(),
            last_piles_save: Instant::now(),
            rgb: RgbFile::default(),
            rgb_shown: None,
            rgb_manual: false,
            rgb_muted: false,
            rgb_target: None,
            last_game: Instant::now(),
            hold: HoldCfg::default(),
            hold_rx: None,
            shown_present: None,
            desired: HashMap::new(),
            a_remettre: HashMap::new(),
            prochain_essai: Instant::now(),
            joignable: HashMap::new(),
        };
        (w, rx)
    }

    /// Appareil fictif (PID 7777, jamais branché) : les essais ne touchent aucun vrai matériel.
    fn appareil_fictif() -> u16 {
        let def = DeviceDef {
            pid: 0x7777,
            name: "Razer fictif",
            kind: DeviceKind::Other,
            wait_ms: 1,
            tx: 0x1F,
            led: 0,
            dpi_max: 0,
            battery: false,
            dpi: false,
            lighting: true,
            polling: false,
            normal_mode: false,
        };
        devices::register(def);
        def.pid
    }

    #[test]
    fn une_attente_bien_plus_longue_que_prevue_signale_une_veille() {
        let attente = Duration::from_millis(700);
        // Attente normale, même un peu en retard : rien.
        assert!(!veille_detectee(attente, Duration::from_millis(705), Duration::from_millis(706)));
        assert!(!veille_detectee(attente, Duration::from_millis(2500), Duration::from_millis(2500)));
        // Horloge monotone qui avance pendant la veille : 10 minutes d'attente pour 700 ms demandées.
        assert!(veille_detectee(attente, Duration::from_secs(600), Duration::from_secs(600)));
        // Horloge monotone arrêtée pendant la veille, horloge murale qui avance : même conclusion.
        assert!(veille_detectee(attente, Duration::from_millis(700), Duration::from_secs(600)));
        // Même court réveil entre deux images du réactif (40 ms demandées).
        assert!(veille_detectee(Duration::from_millis(40), Duration::from_millis(40), Duration::from_secs(5)));
    }

    #[test]
    fn un_appareil_qui_repond_de_nouveau_programme_la_remise_des_reglages() {
        let (mut w, _rx) = worker_vide();
        let t = Instant::now();
        // Premier contact : rien à programmer.
        w.note_joignable(0x00B9, true, t);
        assert!(w.a_remettre.is_empty());
        // Dialogue normal : rien non plus.
        w.note_joignable(0x00B9, true, t);
        assert!(w.a_remettre.is_empty());
        // Souris endormie (lecture impossible) : rien tout de suite…
        w.note_joignable(0x00B9, false, t);
        assert!(w.a_remettre.is_empty(), "un appareil qui s'endort ne déclenche rien");
        // … puis elle répond de nouveau : ses réglages sont programmés, pour elle seule.
        w.note_joignable(0x00B9, true, t);
        assert!(w.a_remettre.contains_key(&0x00B9));
        assert!(!w.a_remettre.contains_key(&0x0257));
        // La date limite est repoussée à chaque nouveau retour de l'appareil.
        let d1 = w.a_remettre[&0x00B9];
        w.note_joignable(0x00B9, false, t);
        w.note_joignable(0x00B9, true, t + Duration::from_secs(1));
        assert!(w.a_remettre[&0x00B9] > d1);
    }

    #[test]
    fn la_remise_totale_programme_tous_les_appareils_et_relance_le_reactif() {
        let (mut w, _rx) = worker_vide();
        let mut session = Reactive::new();
        session.custom_sent = true;
        w.reactive = Some(ActiveReactive {
            pid: devices::HUNTSMAN.pid,
            session,
            restore: (Effect::Static, (0x44, 0xD6, 0x2C), 128),
            last_tick: Instant::now(),
            echec_depuis: None,
        });
        let t = Instant::now();
        assert!(!w.delai_reveil(t - Duration::from_millis(1)).is_some());
        w.programmer_remise_totale(t);
        // Le clavier et la souris sont programmés, même sans réglage enregistré : c'est le retour
        // de chaque appareil qui décidera s'il y a quelque chose à remettre.
        assert!(w.a_remettre.contains_key(&devices::HUNTSMAN.pid));
        assert!(w.a_remettre.contains_key(&devices::BASILISK.pid));
        assert!(w.delai_reveil(t).is_some());
        // Le clavier en mode réactif redemandera tout de suite une image complète.
        let active = w.reactive.as_ref().unwrap();
        assert!(!active.session.custom_sent);
        assert!(active.session.full_frame_pending());
        assert!(active.last_tick <= t, "l'image suivante part sans attendre");
    }

    #[test]
    fn le_demarrage_programme_la_remise_des_reglages_enregistres() {
        let (mut w, _rx) = worker_vide();
        let t = Instant::now();
        // Réglages relus de settings.json au lancement : éclairage vert fixe sur les deux appareils.
        w.desired.entry(devices::BASILISK.pid).or_default().set_effect(Effect::Static, (0x44, 0xD6, 0x2C), 2);
        w.desired.entry(devices::HUNTSMAN.pid).or_default().set_effect(Effect::Static, (0x44, 0xD6, 0x2C), 2);
        // Aucun appareil n'a encore été interrogé (joignable vide) : sans programmation explicite,
        // le premier contact — normal — ne déclencherait aucune remise.
        assert!(w.joignable.is_empty());
        assert!(w.a_remettre.is_empty());
        w.programmer_remise_totale(t);
        for pid in [devices::BASILISK.pid, devices::HUNTSMAN.pid] {
            assert_eq!(w.a_remettre.get(&pid), Some(&(t + REVEIL_FENETRE)), "PID {pid:04x} programmé");
        }
        assert!(w.delai_reveil(t).is_some(), "la boucle se réveille pour appliquer la remise");
    }

    #[test]
    fn un_appareil_muet_reste_en_attente_puis_est_abandonne_sans_message() {
        let (mut w, rx) = worker_vide();
        let pid = appareil_fictif();
        let t = Instant::now();
        // Un réglage enregistré pour cet appareil, déclaré présent mais il ne répond pas.
        w.desired.entry(pid).or_default().brightness = Some(128);
        let mut st = DeviceState::initial(by_pid(pid).unwrap());
        st.connected = true;
        w.states.insert(pid, st);
        w.remettre_plus_tard(pid, t);
        w.prochain_essai = t;
        // Premier essai : pas de réponse, l'appareil reste en attente.
        w.tick_reveil(t);
        assert!(w.a_remettre.contains_key(&pid));
        // Essai trop rapproché : ignoré (on ne martèle pas un appareil qui dort).
        let apres_premier = w.prochain_essai;
        w.tick_reveil(t + Duration::from_millis(10));
        assert_eq!(w.prochain_essai, apres_premier);
        // Date limite dépassée : on abandonne, sans aucun message d'échec à l'écran.
        w.tick_reveil(t + REVEIL_FENETRE + Duration::from_secs(1));
        assert!(w.a_remettre.is_empty());
        assert!(!rx.try_iter().any(|e| matches!(e, Event::Toast { .. })), "aucun toast pendant la remise silencieuse");
    }

    #[test]
    fn un_appareil_absent_ne_bloque_pas_les_autres_et_rien_ne_est_tente_sans_reglage() {
        let (mut w, _rx) = worker_vide();
        let pid = appareil_fictif();
        let t = Instant::now();
        w.remettre_plus_tard(pid, t);
        // Appareil absent (connected faux) : on attend son retour, sans essai inutile.
        w.prochain_essai = t;
        w.tick_reveil(t);
        assert!(w.a_remettre.contains_key(&pid));
        assert_eq!(w.prochain_essai, t + REVEIL_ESSAI);
        // À la fin de la fenêtre, il est oublié ; son retour éventuel le remettra en attente.
        w.tick_reveil(t + REVEIL_FENETRE + Duration::from_secs(1));
        assert!(w.a_remettre.is_empty());
        // Appareil présent mais aucun réglage enregistré : rien à faire, il est soldé tout de suite.
        let mut st = DeviceState::initial(by_pid(pid).unwrap());
        st.connected = true;
        w.states.insert(pid, st);
        w.remettre_plus_tard(pid, t);
        w.prochain_essai = t;
        w.tick_reveil(t);
        assert!(w.a_remettre.is_empty());
    }
}

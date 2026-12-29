//! Thread de fond : possède les handles HID, exécute les lectures/écritures
//! et communique avec l'interface par canaux mpsc.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::audio::{self, AudioState};
use crate::devices::{by_pid, DeviceDef, DeviceKind, KNOWN};
use crate::hid::{enumerate_hid, RAZER_VID};
use crate::profiles::{self, Profile};
use crate::razer::{ButtonMap, DpiStage, Effect, RazerDevice, HID_BUF_SIZE};
use crate::reactive::{self, Frame, KeyEvent, Reactive, ReactiveTune, FRAME_INTERVAL};

/// Délai entre deux rafraîchissements automatiques (batterie, présence).
const AUTO_REFRESH: Duration = Duration::from_secs(8);
/// Sondage léger de l'étage DPI actif : le bouton DPI physique est pris en compte en moins d'une seconde.
const DPI_WATCH: Duration = Duration::from_millis(650);
/// Relecture du volume / muet du casque et du micro (pour suivre les changements faits ailleurs).
const AUDIO_POLL: Duration = Duration::from_secs(3);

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
    /// Réglages du réactif (vitesse, halo), appliqués tout de suite s'il tourne.
    SetReactiveTune { tune: ReactiveTune },
    /// Casque / micro : volume (0 à 1) ou sourdine du périphérique audio par défaut de Windows.
    SetVolume { input: bool, volume: f32 },
    SetMute { input: bool, mute: bool },
    /// Applique un profil enregistré à un appareil.
    ApplyProfile { pid: u16, profile: Profile },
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
}

/// Bouton de souris : son action sur la couche normale et sur la couche HyperShift.
#[derive(Debug, Clone, Copy)]
pub struct ButtonSlot {
    pub id: u8,
    pub normal: ButtonMap,
    pub hyper: ButtonMap,
}

#[derive(Debug, Clone)]
pub struct DeviceState {
    pub pid: u16,
    pub def: &'static DeviceDef,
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
}

impl DeviceState {
    /// État vide (avant la première lecture).
    pub fn initial(def: &'static DeviceDef) -> Self {
        Self::empty(def, false)
    }

    fn empty(def: &'static DeviceDef, connected: bool) -> Self {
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
        }
    }
}

/// PID des appareils connus branchés, avec une interface de contrôle Razer (91 octets).
pub fn scan_presence() -> Vec<u16> {
    let all = enumerate_hid();
    let mut out = Vec::new();
    for d in KNOWN.iter() {
        let present = all
            .iter()
            .any(|i| i.vid == RAZER_VID && i.pid == d.pid && i.feature_len == HID_BUF_SIZE as u16);
        if present {
            out.push(d.pid);
        }
    }
    out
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

struct Worker {
    tx: Sender<Event>,
    ctx: egui::Context,
    handles: HashMap<u16, RazerDevice>,
    states: HashMap<u16, DeviceState>,
    reactive: Option<ActiveReactive>,
    tune: ReactiveTune,
    hook_rx: Option<Receiver<KeyEvent>>,
    audio_ready: bool,
    last_audio: Instant,
    last_watch: Instant,
    watch_interval: Duration,
}

impl Worker {
    fn emit(&self, event: Event) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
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
        let def = match by_pid(pid) {
            Some(d) => d,
            None => unreachable!(),
        };
        let mut state = DeviceState::empty(def, connected);
        if !connected {
            self.drop_handle(pid);
            // Clavier débranché : la session réactive n'a plus de raison d'être.
            if self.reactive.as_ref().map(|r| r.pid) == Some(pid) {
                self.reactive = None;
            }
            return state;
        }
        if let Err(e) = self.device(pid) {
            if def.battery {
                state.battery = Some(Err(e.clone()));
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
        if def.battery {
            state.battery = Some(dev.get_battery());
            state.charging = Some(dev.get_charging());
        }
        if def.dpi {
            state.dpi = Some(dev.get_dpi());
            state.stages = Some(dev.get_dpi_stages());
            state.polling = Some(dev.get_polling());
            state.buttons = Some(read_buttons(dev));
        }
        if def.lighting {
            state.brightness = Some(dev.get_brightness(def.led));
        }
        state.reactive = self.reactive.as_ref().map(|r| r.pid) == Some(pid);
        state
    }

    /// Vérifie la présence (énumération HID) puis relit chaque appareil présent.
    fn refresh(&mut self) {
        let present = scan_presence();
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
        self.emit(Event::Presence(present.clone()));
        for def in KNOWN.iter() {
            let connected = present.contains(&def.pid);
            let state = self.read_device(def.pid, connected);
            self.states.insert(def.pid, state.clone());
            self.emit(Event::Snapshot(state));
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
                self.tune = ReactiveTune { speed: tune.speed.clamp(1, 4), bloom: tune.bloom.min(100) };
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
                reactive::start_hook();
                if self.hook_rx.is_none() {
                    self.hook_rx = reactive::take_receiver();
                }
                // Les appuis qui précèdent l'activation ne comptent pas.
                if let Some(rx) = &self.hook_rx {
                    while rx.try_recv().is_ok() {}
                }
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
                self.tune = ReactiveTune { speed: tune.speed.clamp(1, 4), bloom: tune.bloom.min(100) };
            }
            Command::SetVolume { input, volume } => {
                let flow = if input { audio::INPUT } else { audio::OUTPUT };
                let r = if self.audio_ready { audio::set_volume(flow, volume) } else { Err("audio Windows indisponible".to_string()) };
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
            Command::ApplyProfile { pid, profile } => self.apply_profile(pid, profile),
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

        // 3) Réglages du réactif logiciel.
        self.tune = ReactiveTune {
            speed: profile.reactive_speed.unwrap_or(self.tune.speed).clamp(1, 4),
            bloom: profile.reactive_bloom.unwrap_or(self.tune.bloom).min(100),
        };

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
        if self.handles.contains_key(&pid) || scan_presence().contains(&pid) {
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

    /// Une image d'animation : consomme les appuis en attente puis n'écrit au clavier que si l'image change.
    fn tick_reactive(&mut self) {
        if let Some(rx) = &self.hook_rx {
            loop {
                match rx.try_recv() {
                    Ok(ev) => {
                        if let Some(active) = &mut self.reactive {
                            active.session.on_key(ev);
                        }
                    }
                    Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
                }
            }
        }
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
                    match dev.set_custom_effect(def.led) {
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
        for def in KNOWN.iter() {
            if !def.dpi || !self.handles.contains_key(&def.pid) {
                continue;
            }
            let connected = self.states.get(&def.pid).map(|s| s.connected).unwrap_or(false);
            if !connected {
                continue;
            }
            let read = match self.handles.get(&def.pid) {
                Some(dev) => dev.get_dpi_stages(),
                None => continue,
            };
            let Ok((active, stages)) = read else { continue };
            any_ok = true;
            let changed = match self.states.get(&def.pid).and_then(|s| s.stages.clone()) {
                Some(Ok((a, old))) => a != active || old.len() != stages.len() || old.iter().zip(stages.iter()).any(|(x, y)| x != y),
                _ => false,
            };
            if changed {
                let mut snapshot = None;
                if let Some(state) = self.states.get_mut(&def.pid) {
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

    /// Relit le volume / muet du casque et du micro, et prévient l'interface.
    fn poll_audio(&mut self) {
        if !self.audio_ready {
            return;
        }
        let state = AudioState {
            output: Some(audio::read(audio::OUTPUT)),
            input: Some(audio::read(audio::INPUT)),
        };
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
}

/// Lance le thread de fond ; le contexte egui sert à réveiller l'interface.
pub fn spawn(cmd_rx: Receiver<Command>, event_tx: Sender<Event>, ctx: egui::Context) {
    thread::Builder::new()
        .name("razer-worker".into())
        .spawn(move || {
            // Core Audio (casque / micro) : initialisé sur ce thread, qui en est le seul utilisateur.
            let audio_ready = audio::init();
            let mut worker = Worker {
                tx: event_tx,
                ctx,
                handles: HashMap::new(),
                states: HashMap::new(),
                reactive: None,
                tune: ReactiveTune::default(),
                hook_rx: None,
                audio_ready,
                last_audio: Instant::now(),
                last_watch: Instant::now(),
                watch_interval: DPI_WATCH,
            };
            worker.poll_audio();
            worker.refresh();
            let mut last_refresh = Instant::now();
            loop {
                let mut timeout = AUTO_REFRESH.saturating_sub(last_refresh.elapsed());
                if let Some(active) = &worker.reactive {
                    // En mode réactif, on se réveille à la cadence des images (~25 par seconde).
                    timeout = timeout.min(FRAME_INTERVAL.saturating_sub(active.last_tick.elapsed()));
                }
                timeout = timeout.min(worker.watch_interval.saturating_sub(worker.last_watch.elapsed()));
                if worker.audio_ready {
                    timeout = timeout.min(AUDIO_POLL.saturating_sub(worker.last_audio.elapsed()));
                }
                match cmd_rx.recv_timeout(timeout.max(Duration::from_millis(5))) {
                    Ok(cmd) => worker.handle(cmd),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        // L'interface se ferme : on remet l'effet firmware du clavier.
                        worker.stop_reactive(true);
                        break;
                    }
                }
                if let Some(active) = &worker.reactive {
                    if active.last_tick.elapsed() >= FRAME_INTERVAL {
                        worker.tick_reactive();
                        if let Some(active) = &mut worker.reactive {
                            active.last_tick = Instant::now();
                        }
                    }
                }
                if worker.last_watch.elapsed() >= worker.watch_interval {
                    worker.last_watch = Instant::now();
                    worker.watch_stages();
                }
                if worker.audio_ready && worker.last_audio.elapsed() >= AUDIO_POLL {
                    worker.last_audio = Instant::now();
                    worker.poll_audio();
                }
                if last_refresh.elapsed() >= AUTO_REFRESH {
                    worker.refresh();
                    last_refresh = Instant::now();
                }
            }
            if audio_ready {
                audio::uninit();
            }
        })
        .expect("impossible de lancer le thread de fond");
}

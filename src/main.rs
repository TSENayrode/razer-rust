#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Razer-Rust : contrôle léger des périphériques Razer (Huntsman Mini, Basilisk V3 X HyperSpeed
//! et tout autre produit Razer détecté automatiquement).
//!
//! Lancement normal : interface graphique.
//! `razer-rust --probe` : diagnostic en lecture seule dans la console (aucune fenêtre).

mod app;
mod audio;
mod devices;
mod hid;
mod layout;
mod macros;
mod mousehold;
mod piles;
mod profiles;
mod razer;
mod reactive;
mod rgbprofiles;
mod tray;
mod update;
mod worker;

use std::env;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hid::{enumerate_hid, RAZER_VID};
use razer::RazerDevice;

/// Diagnostic : énumère les interfaces Razer puis lit batterie / DPI / luminosité.
fn probe() {
    println!("== Interfaces HID Razer ==");
    let all = enumerate_hid();
    let razer: Vec<_> = all.iter().filter(|i| i.vid == RAZER_VID).collect();
    if razer.is_empty() {
        println!("aucune interface Razer trouvée");
    }
    for i in &razer {
        println!(
            "PID {:04X}  ver {:04X}  usagePage {:04X}  usage {:04X}  feature {}  input {}  output {}",
            i.pid, i.version, i.usage_page, i.usage, i.feature_len, i.input_len, i.output_len
        );
    }

    // Découvre les autres produits Razer branchés (sondés une seule fois : type, nom, fonctions).
    let present = devices::discover(&all);
    for def in devices::all() {
        println!();
        println!("== {} (PID {:04X}, {}) ==", def.name, def.pid, if def.is_featured() { "géré en détail" } else { "produit détecté" });
        if !present.contains(&def.pid) {
            println!("  absent");
            continue;
        }
        match RazerDevice::open(def.pid, def.wait_ms) {
            Ok(dev) => {
                match dev.get_device_mode() {
                    Ok((mode, _)) => println!(
                        "  mode : {} ({mode:#04x})",
                        if mode == 0x00 { "normal" } else if mode == 0x03 { "driver" } else { "?" }
                    ),
                    Err(e) => println!("  mode : erreur ({e})"),
                }
                if def.battery {
                    match dev.get_battery() {
                        Ok(p) => println!("  batterie : {p} %"),
                        Err(e) => println!("  batterie : erreur ({e})"),
                    }
                    match dev.get_charging() {
                        Ok(c) => println!("  en charge : {}", if c { "oui" } else { "non" }),
                        Err(e) => println!("  en charge : erreur ({e})"),
                    }
                }
                if def.dpi {
                    match dev.get_dpi() {
                        Ok((x, y)) => println!("  DPI : X={x} Y={y}"),
                        Err(e) => println!("  DPI : erreur ({e})"),
                    }
                    match dev.get_dpi_stages() {
                        Ok((active, stages)) => {
                            let list: Vec<String> = stages
                                .iter()
                                .map(|s| format!("#{} {}x{}", s.index, s.x, s.y))
                                .collect();
                            println!("  étages DPI (actif #{active}) : {}", list.join(", "));
                        }
                        Err(e) => println!("  étages DPI : erreur ({e})"),
                    }
                    match dev.get_polling() {
                        Ok(hz) => println!("  taux de sondage : {hz} Hz"),
                        Err(e) => println!("  taux de sondage : erreur ({e})"),
                    }
                    match dev.get_button_ids() {
                        Ok(ids) => {
                            println!("  boutons : {ids:?}");
                            for id in ids {
                                let show = |layer: u8| match dev.get_button_map(1, id, layer) {
                                    Ok(m) => format!("f{} {:?}", m.id, &m.data[..m.len as usize]),
                                    Err(e) => format!("erreur ({e})"),
                                };
                                println!("    #{id:<3} normal : {:<32} hypershift : {}", show(0), show(1));
                            }
                        }
                        Err(e) => println!("  boutons : erreur ({e})"),
                    }
                }
                if def.lighting {
                    match dev.get_brightness(def.led) {
                        Ok(b) => println!("  luminosité : {b}/255"),
                        Err(e) => println!("  luminosité : erreur ({e})"),
                    }
                }
            }
            Err(e) => println!("  ouverture impossible : {e}"),
        }
    }

    println!();
    println!("== Audio Windows (périphériques par défaut) ==");
    audio::init();
    match audio::read(audio::OUTPUT) {
        Ok(e) => println!(
            "  sortie : {} · volume {} % · {}",
            e.name,
            (e.volume * 100.0).round() as u32,
            if e.mute { "muet" } else { "son actif" }
        ),
        Err(e) => println!("  sortie : erreur ({e})"),
    }
    match audio::read(audio::INPUT) {
        Ok(e) => println!(
            "  micro  : {} · volume {} % · {}",
            e.name,
            (e.volume * 100.0).round() as u32,
            if e.mute { "muet" } else { "son actif" }
        ),
        Err(e) => println!("  micro  : erreur ({e})"),
    }
    let outputs: Vec<String> = audio::list_outputs().into_iter().map(|d| d.name).collect();
    println!("  sorties actives : {}", outputs.join(" | "));
    println!("  profils : {}", profiles::dir().display());
    println!("  macros  : {}", profiles::app_dir().join("macros.json").display());
    for def in devices::all() {
        let names = profiles::list(def.pid);
        if !names.is_empty() {
            println!("    {:04X} : {} (dernier : {:?})", def.pid, names.join(", "), profiles::last_name(def.pid));
        }
    }
    audio::uninit();
}

/// Test de bout en bout du worker (sans fenêtre) : lectures puis écritures neutres.
fn selftest() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use worker::{Command, DeviceState, Event};

    fn describe(state: &DeviceState) {
        println!("  [{}] connecté={}", state.def.name, state.connected);
        if let Some(r) = &state.battery {
            println!("    batterie : {r:?}");
        }
        if let Some(r) = &state.charging {
            println!("    en charge : {r:?}");
        }
        if let Some(r) = &state.dpi {
            println!("    dpi : {r:?}");
        }
        if let Some(r) = &state.stages {
            match r {
                Ok((active, stages)) => println!(
                    "    étages (actif {active}) : {}",
                    stages.iter().map(|s| format!("#{}=<{}>", s.index, s.x)).collect::<Vec<_>>().join(" ")
                ),
                Err(e) => println!("    étages : erreur {e}"),
            }
        }
        if let Some(r) = &state.polling {
            println!("    sondage : {r:?}");
        }
        if let Some(r) = &state.brightness {
            println!("    luminosité : {r:?}");
        }
        if let Some(Ok(list)) = &state.buttons {
            let txt: Vec<String> = list
                .iter()
                .map(|b| format!("#{}={}/{}:{}", b.id, b.normal.id, b.hyper.id, if b.hyper.is_hypershift() { "HS" } else { "-" }))
                .collect();
            println!("    boutons : {}", txt.join(" "));
        }
        if state.reactive {
            println!("    réactif logiciel : actif");
        }
    }

    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    worker::spawn(cmd_rx, ev_tx);

    #[allow(clippy::too_many_arguments)]
    fn collect(
        label: &str,
        budget: Duration,
        rx: &mpsc::Receiver<Event>,
        last_active: &mut u8,
        last_stages: &mut Vec<razer::DpiStage>,
        audio_seen: &mut Option<audio::AudioState>,
    ) {
        println!("--- {label} ---");
        let start = Instant::now();
        let mut last_event = Instant::now();
        while start.elapsed() < budget {
            match rx.recv_timeout(Duration::from_millis(150)) {
                Ok(Event::Snapshot(state)) => {
                    last_event = Instant::now();
                    if let Some(Ok((active, stages))) = &state.stages {
                        *last_active = *active;
                        *last_stages = stages.clone();
                    }
                    describe(&state);
                }
                Ok(Event::Toast { ok, text }) => {
                    last_event = Instant::now();
                    println!("  toast [{}] {text}", if ok { "ok" } else { "échec" });
                }
                Ok(Event::Presence(list)) => {
                    last_event = Instant::now();
                    let names: Vec<String> = list.iter().map(|p| format!("{p:#06x}")).collect();
                    println!("  présence : {}", names.join(", "));
                }
                Ok(Event::ReactiveFrame(_frame)) => {
                    last_event = Instant::now();
                }
                Ok(Event::Audio(a)) => {
                    last_event = Instant::now();
                    *audio_seen = Some(a);
                }
                Ok(Event::Macros(list)) => {
                    last_event = Instant::now();
                    println!("  macros : {} enregistrée(s)", list.len());
                }
                Ok(Event::MacroRecording(on)) => {
                    last_event = Instant::now();
                    println!("  enregistrement de macro : {}", if on { "en cours" } else { "arrêté" });
                }
                Ok(Event::SnapKey { .. }) | Ok(Event::UiSync(_)) => {
                    last_event = Instant::now();
                }
                Ok(Event::MicLevel(_)) => {
                    last_event = Instant::now();
                }
                Err(_) => {
                    if last_event.elapsed() > Duration::from_millis(1500) {
                        break;
                    }
                }
            }
        }
    }

    let mut last_stages: Vec<razer::DpiStage> = Vec::new();
    let mut last_active: u8 = 0;
    let mut audio_seen: Option<audio::AudioState> = None;
    collect("état initial", Duration::from_secs(8), &ev_rx, &mut last_active, &mut last_stages, &mut audio_seen);

    let mouse = devices::BASILISK.pid;
    let keyboard = devices::HUNTSMAN.pid;
    let steps: Vec<(&str, Command)> = vec![
        ("écriture DPI 800 × 800 (valeur déjà en place)", Command::SetDpi { pid: mouse, x: 800, y: 800 }),
        ("écriture taux de sondage 1000 Hz (déjà en place)", Command::SetPolling { pid: mouse, hz: 1000 }),
        ("éclairage clavier : vert fixe", Command::SetEffect { pid: keyboard, effect: razer::Effect::Static, rgb: (0x44, 0xD6, 0x2C), speed: 2 }),
        ("luminosité clavier 255 (déjà en place)", Command::SetBrightness { pid: keyboard, value: 255 }),
        ("éclairage souris : vert fixe", Command::SetEffect { pid: mouse, effect: razer::Effect::Static, rgb: (0x44, 0xD6, 0x2C), speed: 2 }),
        ("mode réactif logiciel : activation (clavier)", Command::SetReactive { pid: keyboard, on: true, restore: razer::Effect::Static, rgb: (0x44, 0xD6, 0x2C), speed: 2, tune: reactive::ReactiveTune::default() }),
        ("retour à l'effet Fixe : fin du réactif", Command::SetEffect { pid: keyboard, effect: razer::Effect::Static, rgb: (0x44, 0xD6, 0x2C), speed: 2 }),
        ("bouton 4 (couche normale) → touche F5 (essai)", Command::SetButtonMap { pid: mouse, button: 4, layer: 0, map: razer::ButtonMap::key(0, 0x3E) }),
        ("bouton 4 (couche normale) → précédent (défaut)", Command::SetButtonMap { pid: mouse, button: 4, layer: 0, map: razer::ButtonMap::mouse_button(4) }),
        ("bouton 5 (couche HyperShift) → touche F6 (essai)", Command::SetButtonMap { pid: mouse, button: 5, layer: 1, map: razer::ButtonMap::key(0, 0x3F) }),
        ("bouton 5 (couche HyperShift) → désactivé (défaut)", Command::SetButtonMap { pid: mouse, button: 5, layer: 1, map: razer::ButtonMap::off() }),
    ];
    for (label, cmd) in steps {
        let _ = cmd_tx.send(cmd);
        collect(label, Duration::from_secs(4), &ev_rx, &mut last_active, &mut last_stages, &mut audio_seen);
    }
    let current_out = audio_seen
        .as_ref()
        .and_then(|a| a.output.as_ref())
        .and_then(|r| r.as_ref().ok())
        .map(|e| e.volume);
    if let Some(vol) = current_out {
        println!("--- audio : ré-application du volume de sortie actuel ({:.0} %) ---", vol * 100.0);
        let _ = cmd_tx.send(Command::SetVolume { input: false, volume: vol });
        collect("audio volume (identique)", Duration::from_secs(3), &ev_rx, &mut last_active, &mut last_stages, &mut audio_seen);
        if let Some(Ok(a)) = audio_seen.as_ref().and_then(|a| a.output.as_ref()) {
            println!("  sortie relue : {} · {:.0} % · muet={} · inchangée={}", a.name, a.volume * 100.0, a.mute, (a.volume - vol).abs() < 0.02);
        }
    }
    // Profils : aller-retour sur disque (sans rien appliquer à l'appareil).
    println!("--- profils : enregistrer / relire / supprimer un essai ---");
    let test = profiles::Profile::new("zz-essai-selftest");
    match profiles::save(mouse, &test).and_then(|_| profiles::load(mouse, &test.name)) {
        Ok(p) => println!("  relu : {} ({} profils sur disque)", p.name, profiles::list(mouse).len()),
        Err(e) => println!("  échec : {e}"),
    }
    match profiles::delete(mouse, &test.name) {
        Ok(()) => println!("  supprimé : ok ({} profils restants, dernier : {:?})", profiles::list(mouse).len(), profiles::last_name(mouse)),
        Err(e) => println!("  suppression : échec {e}"),
    }
    if !last_stages.is_empty() {
        let _ = cmd_tx.send(Command::SetDpiStages { pid: mouse, active: last_active, stages: last_stages.clone() });
        collect("ré-application des étages DPI (identiques)", Duration::from_secs(4), &ev_rx, &mut last_active, &mut last_stages, &mut audio_seen);
    }
    // Image personnalisée envoyée directement au clavier : touche A en vert, S en bleu, pendant 1,5 s.
    println!("--- image personnalisée (touches A et S allumées) ---");
    let kbd = devices::HUNTSMAN;
    if let Ok(dev) = RazerDevice::open(keyboard, kbd.wait_ms) {
        let _ = dev.ensure_normal_mode();
        let mut frame: reactive::Frame = [[(0, 0, 0); reactive::COLS]; reactive::ROWS];
        frame[2][2] = (0x44, 0xD6, 0x2C);
        frame[2][3] = (0x2F, 0x7B, 0xFF);
        match dev.arm_custom_frame().and_then(|_| dev.set_custom_frame(&frame)) {
            Ok(()) => println!("  image envoyée : ok"),
            Err(e) => println!("  image envoyée : erreur {e}"),
        }
        std::thread::sleep(Duration::from_millis(1500));
        let _ = dev.set_effect(kbd.led, razer::Effect::Static, (0x44, 0xD6, 0x2C), 2);
        println!("  effet « Fixe » vert restauré");
    }
    reactive::start_hook();
    std::thread::sleep(Duration::from_millis(200));
    println!("  crochet clavier : {}", if reactive::hook_installed() { "installé" } else { "NON installé" });
    println!("--- fin ---");
}

/// Vérifie la dernière Release GitHub (`--check-update`, ou `--check-update --download` pour
/// récupérer le fichier de mise à jour sans l'installer).
fn check_update(download: bool) {
    println!("Razer-Rust v{} · dépôt {}", update::CURRENT, update::REPO);
    match update::latest() {
        Ok(None) => println!("aucune Release publiée pour l'instant"),
        Ok(Some(info)) => {
            println!("dernière Release : {} ({})", info.tag, info.html_url);
            if let Some((n, _)) = &info.installer {
                println!("  installateur : {n}");
            }
            if let Some((n, _)) = &info.portable {
                println!("  portable     : {n}");
            }
            if update::is_newer(&info.version, update::CURRENT) {
                println!("mise à jour DISPONIBLE : v{} -> v{}", update::CURRENT, info.version);
                if download {
                    match update::download(&info) {
                        Ok(p) => println!("téléchargé : {}", p.display()),
                        Err(e) => println!("échec du téléchargement : {e}"),
                    }
                }
            } else {
                println!("l'application est à jour");
            }
        }
        Err(e) => println!("vérification impossible : {e}"),
    }
}

/// Icône de l'application (même dessin que l'exécutable et l'installateur, voir tools/make-icon.mjs).
fn app_icon() -> Option<std::sync::Arc<eframe::egui::IconData>> {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .ok()
        .map(std::sync::Arc::new)
}

/// Raison de la fermeture de la fenêtre : réduite près de l'horloge (l'interface graphique est
/// détruite, le worker de fond continue seul) ou fermeture définitive de l'application.
pub const EXIT_HIDE: u8 = 0;
pub const EXIT_QUIT: u8 = 1;

/// Ce qui vit aussi longtemps que l'application, fenêtre ouverte ou non : le canal de commandes
/// du worker de fond (tant qu'il reste ouvert, le worker tourne), la réception de ses événements
/// et la raison de la fermeture de la dernière fenêtre.
pub struct Session {
    tx: Sender<worker::Command>,
    rx: Arc<Mutex<Receiver<worker::Event>>>,
    exit: Arc<AtomicU8>,
}

/// Ce que la fenêtre emprunte à la session pour parler au worker de fond et annoncer son départ.
#[derive(Clone)]
pub struct GuiHandles {
    pub tx: Sender<worker::Command>,
    pub rx: Arc<Mutex<Receiver<worker::Event>>>,
    pub exit: Arc<AtomicU8>,
}

impl Session {
    /// Démarre le worker de fond (une seule fois pour toute la vie de l'application).
    fn start() -> Self {
        let (tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        worker::spawn(cmd_rx, ev_tx);
        Self {
            tx,
            rx: Arc::new(Mutex::new(ev_rx)),
            exit: Arc::new(AtomicU8::new(EXIT_QUIT)),
        }
    }

    fn handles(&self) -> GuiHandles {
        GuiHandles {
            tx: self.tx.clone(),
            rx: self.rx.clone(),
            exit: self.exit.clone(),
        }
    }
}

/// Ouvre une fenêtre et l'interface graphique, et bloque jusqu'à leur fermeture complète :
/// à la sortie, fenêtre, contexte OpenGL, polices, textures et mémoire egui ont tous été libérés.
fn run_window(session: &Session) -> eframe::Result<()> {
    // Toute fermeture est définitive tant que l'interface n'a pas demandé à être réduite à l'icône.
    session.exit.store(EXIT_QUIT, Ordering::Release);
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Razer-Rust")
        .with_inner_size([1024.0, 952.0])
        .with_min_inner_size([900.0, 640.0])
        .with_app_id("razer-rust");
    if let Some(icon) = app_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    let handles = session.handles();
    eframe::run_native(
        "Razer-Rust",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, handles)))),
    )
}

/// Attend, application réduite à l'icône (aucune fenêtre, aucun contexte graphique en mémoire),
/// une demande d'afficher la fenêtre (clic sur l'icône, relance de l'exécutable, clic sur une
/// notification) ou de quitter. Les événements du worker qui arrivent pendant ce temps sont jetés
/// au fur et à mesure pour que la file ne s'accumule pas (le mode réactif en produit à chaque
/// image). Renvoie vrai pour rouvrir la fenêtre, faux pour quitter.
fn wait_in_tray(session: &Session) -> bool {
    let mut seen = tray::signal_value();
    loop {
        if let Ok(g) = session.rx.lock() {
            while g.try_recv().is_ok() {}
        }
        if tray::take_quit() {
            return false;
        }
        if tray::take_show() {
            return true;
        }
        seen = tray::wait_signal(seen, Duration::from_millis(250));
    }
}

fn launch_gui() -> eframe::Result<()> {
    // Instance unique : si Razer-Rust tourne déjà (fenêtre ouverte ou repliée près de
    // l'horloge), on réveille cette instance pour qu'elle montre sa fenêtre et on s'arrête ici.
    if !tray::claim_or_wake() {
        return Ok(());
    }
    let session = Session::start();
    tray::install();
    let result;
    loop {
        let r = run_window(&session);
        if r.is_err() || session.exit.load(Ordering::Acquire) != EXIT_HIDE {
            result = r;
            break;
        }
        // Fenêtre fermée : elle a été entièrement détruite (fenêtre, contexte graphique, textures).
        // Le worker de fond, lui, continue (réactif, Snap Tap, macros, compteur des piles, profils
        // RGB par jeu) et l'icône près de l'horloge reste en place. On attend ici sans consommer
        // de processeur qu'on nous demande de rouvrir ou de quitter.
        if !wait_in_tray(&session) {
            result = Ok(());
            break;
        }
    }
    // Fermeture définitive : on retire l'icône, puis on coupe le worker (qui remet l'effet du
    // clavier s'il le faut et enregistre le compteur des piles) et on attend qu'il ait fini.
    tray::shutdown();
    let rx = session.rx.clone();
    drop(session);
    let deadline = Instant::now() + Duration::from_millis(2500);
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.lock() {
            Ok(g) => match g.recv_timeout(left.min(Duration::from_millis(200))) {
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            Err(_) => break,
        }
    }
    result
}

/// En release, l'exe est compilé sans console : on se rattache à celle du terminal parent
/// pour que `--probe` et `--selftest` puissent afficher leurs résultats.
#[cfg(all(windows, not(debug_assertions)))]
fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(any(not(windows), debug_assertions))]
fn attach_parent_console() {}

fn main() {
    // Reprend une seule fois les profils de l'ancien nom « Razer Lite » (%APPDATA%\RazerLite).
    profiles::migrate_legacy();
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--probe") {
        attach_parent_console();
        probe();
        return;
    }
    if args.iter().any(|a| a == "--selftest") {
        attach_parent_console();
        selftest();
        return;
    }
    if args.iter().any(|a| a == "--check-update") {
        attach_parent_console();
        check_update(args.iter().any(|a| a == "--download"));
        return;
    }
    if let Err(e) = launch_gui() {
        eprintln!("Impossible de démarrer l'interface : {e}");
    }
}

//! Macros clavier : enregistrement des appuis (touche + délai), lecture fidèle et raccourcis F6–F12.
//!
//! Stockage : %APPDATA%\RazerRust\macros.json. Une macro est une suite d'événements
//! `{ dt, scan, ext, down }` : `dt` = délai en millisecondes depuis l'événement précédent.
//! La lecture rejoue les codes SCAN physiques (comme un vrai clavier) dans un thread dédié.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::profiles;
use crate::reactive;

/// Nombre maximal d'événements par macro (appuis + relâchements).
pub const MAX_EVENTS: usize = 600;
/// Durée maximale d'un enregistrement (au-delà, il s'arrête tout seul).
pub const MAX_SPAN_MS: u32 = 60_000;
/// Raccourcis possibles de lecture : touches F6 à F12 (code scan, libellé).
pub const HOTKEYS: [(u16, &str); 7] = [
    (0x40, "F6"),
    (0x41, "F7"),
    (0x42, "F8"),
    (0x43, "F9"),
    (0x44, "F10"),
    (0x57, "F11"),
    (0x58, "F12"),
];

/// Vrai pendant qu'une macro est en cours de lecture (une seule à la fois).
static PLAYING: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroEvent {
    /// Délai (ms) écoulé depuis l'événement précédent.
    pub dt: u32,
    /// Code scan physique (set 1).
    pub scan: u16,
    /// Touche étendue (Ctrl droit, AltGr, flèches…).
    #[serde(default)]
    pub ext: bool,
    /// Vrai = appui, faux = relâchement.
    pub down: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Macro {
    pub name: String,
    /// Code scan de la touche de lecture (0 = aucun raccourci).
    #[serde(default)]
    pub hotkey: u16,
    pub events: Vec<MacroEvent>,
}

#[derive(Serialize, Deserialize)]
struct MacroFile {
    #[serde(default)]
    macros: Vec<Macro>,
}

/// Libellé d'un raccourci (« F6 »…), ou « Aucun ».
pub fn hotkey_label(scan: u16) -> &'static str {
    HOTKEYS.iter().find(|(s, _)| *s == scan).map(|(_, l)| *l).unwrap_or("Aucun")
}

/// Vrai si ce code scan est un raccourci proposé (F6–F12).
pub fn is_hotkey(scan: u16) -> bool {
    HOTKEYS.iter().any(|(s, _)| *s == scan)
}

/// Masque des raccourcis utilisés (bit i = HOTKEYS[i]) pour le crochet clavier.
pub fn hotkey_mask<'a>(macros: impl IntoIterator<Item = &'a Macro>) -> u8 {
    let mut mask = 0u8;
    for m in macros {
        if let Some(i) = HOTKEYS.iter().position(|(s, _)| *s == m.hotkey) {
            mask |= 1 << i;
        }
    }
    mask
}

/// Vérifie un nom de macro : 1 à 32 caractères, sans caractère interdit.
pub fn valid_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("donnez un nom à la macro".to_string());
    }
    if trimmed.chars().count() > 32 {
        return Err("nom trop long (32 caractères au maximum)".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || "/\\:*?\"<>|".contains(c)) {
        return Err("le nom contient un caractère interdit (/ \\ : * ? \" < > |)".to_string());
    }
    Ok(trimmed.to_string())
}

fn file_path() -> std::path::PathBuf {
    profiles::app_dir().join("macros.json")
}

/// Charge les macros enregistrées (liste vide si le fichier est absent ou illisible).
pub fn load() -> Vec<Macro> {
    let Ok(text) = std::fs::read_to_string(file_path()) else { return Vec::new() };
    depuis_texte(&text).unwrap_or_default()
}

/// Lit une liste de macros depuis le texte d'un fichier `macros.json` (mêmes règles que `load` :
/// événements tronqués, noms nettoyés, raccourci inconnu retiré). None si le texte n'est pas un
/// fichier de macros valide.
pub fn depuis_texte(text: &str) -> Option<Vec<Macro>> {
    let mut file = serde_json::from_str::<MacroFile>(text).ok()?;
    for m in file.macros.iter_mut() {
        m.events.truncate(MAX_EVENTS);
        m.name = m.name.trim().chars().take(32).collect();
        if !is_hotkey(m.hotkey) {
            m.hotkey = 0;
        }
    }
    file.macros.retain(|m| !m.name.is_empty());
    Some(file.macros)
}

/// Écrit toutes les macros (écriture atomique : fichier temporaire puis renommage).
pub fn save_all(macros: &[Macro]) -> Result<(), String> {
    let dir = profiles::app_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("impossible de créer le dossier des macros ({e})"))?;
    let json = serde_json::to_string_pretty(&MacroFile { macros: macros.to_vec() })
        .map_err(|e| format!("sérialisation impossible ({e})"))?;
    let tmp = dir.join("macros.json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("écriture impossible ({e})"))?;
    std::fs::rename(&tmp, file_path()).map_err(|e| format!("enregistrement impossible ({e})"))
}

/// Lit la macro en la rejouant (codes scan physiques). Refuse si une autre lecture est en cours.
pub fn play(mac: &Macro) -> Result<(), String> {
    if mac.events.is_empty() {
        return Err("cette macro est vide".to_string());
    }
    if PLAYING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("une macro est déjà en cours de lecture".to_string());
    }
    let events = mac.events.clone();
    let spawned = thread::Builder::new()
        .name("razer-rust-macro".into())
        .spawn(move || {
            replay(&events);
            PLAYING.store(false, Ordering::SeqCst);
        });
    if spawned.is_err() {
        PLAYING.store(false, Ordering::SeqCst);
        return Err("impossible de lancer la lecture".to_string());
    }
    Ok(())
}

/// Rejoue les événements en respectant les délais. Toute touche encore enfoncée à la fin est relâchée.
/// (Fonction séparée : testable sans thread.)
pub fn replay(events: &[MacroEvent]) {
    replay_with(events, |scan, ext, down| reactive::inject_key(scan, ext, down), |ms| thread::sleep(Duration::from_millis(ms)));
}

fn replay_with(
    events: &[MacroEvent],
    mut inject: impl FnMut(u16, bool, bool),
    mut wait: impl FnMut(u64),
) {
    let mut held: Vec<(u16, bool)> = Vec::new();
    for ev in events {
        // Un délai par macro est plafonné à 5 s pour qu'une macro ne reste jamais « bloquée ».
        let dt = ev.dt.min(5_000) as u64;
        if dt > 0 {
            wait(dt);
        }
        let key = (ev.scan, ev.ext);
        if ev.down {
            if !held.contains(&key) {
                held.push(key);
            }
        } else {
            held.retain(|k| *k != key);
        }
        inject(ev.scan, ev.ext, ev.down);
    }
    // Filet de sécurité : on relâche tout ce qui est resté enfoncé (macro interrompue ou incomplète).
    for (scan, ext) in held {
        wait(15);
        inject(scan, ext, false);
    }
}

/// Vrai pendant la lecture d'une macro.
pub fn is_playing() -> bool {
    PLAYING.load(Ordering::SeqCst)
}

/// Sérialise / relit une liste de macros (utilisé par les tests et par la sauvegarde).
pub fn to_json(macros: &[Macro]) -> Result<String, String> {
    serde_json::to_string_pretty(&MacroFile { macros: macros.to_vec() }).map_err(|e| e.to_string())
}

pub fn from_json(text: &str) -> Vec<Macro> {
    serde_json::from_str::<MacroFile>(text).map(|f| f.macros).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noms_valides() {
        assert_eq!(valid_name("  Salut  ").unwrap(), "Salut");
        assert!(valid_name("").is_err());
        assert!(valid_name("   ").is_err());
        assert!(valid_name("a/b").is_err());
        assert!(valid_name(&"x".repeat(33)).is_err());
        assert!(valid_name(&"é".repeat(32)).is_ok());
    }

    #[test]
    fn raccourcis() {
        assert!(is_hotkey(0x40));
        assert!(is_hotkey(0x58));
        assert!(!is_hotkey(0x3B));
        assert_eq!(hotkey_label(0x41), "F7");
        assert_eq!(hotkey_label(0), "Aucun");
        let a = Macro { name: "a".into(), hotkey: 0x40, events: vec![] };
        let b = Macro { name: "b".into(), hotkey: 0x58, events: vec![] };
        let c = Macro { name: "c".into(), hotkey: 0, events: vec![] };
        assert_eq!(hotkey_mask([&a, &b, &c].into_iter()), 0b100_0001);
    }

    #[test]
    fn relecture_avec_delais_et_relechement() {
        let events = vec![
            MacroEvent { dt: 10, scan: 0x1E, ext: false, down: true },
            MacroEvent { dt: 50, scan: 0x1E, ext: false, down: false },
            MacroEvent { dt: 20, scan: 0x2A, ext: false, down: true }, // maj laissé enfoncé exprès
            MacroEvent { dt: 9000, scan: 0x1F, ext: false, down: true },
        ];
        let mut injected = Vec::new();
        let mut waited = Vec::new();
        replay_with(&events, |s, e, d| injected.push((s, e, d)), |ms| waited.push(ms));
        // Délais respectés, mais plafonnés à 5 s.
        assert_eq!(waited, vec![10, 50, 20, 5_000, 15, 15]);
        // Les touches restées enfoncées (0x2A et 0x1F) sont relâchées à la fin.
        assert_eq!(
            injected,
            vec![
                (0x1E, false, true),
                (0x1E, false, false),
                (0x2A, false, true),
                (0x1F, false, true),
                (0x2A, false, false),
                (0x1F, false, false),
            ]
        );
    }

    #[test]
    fn json_aller_retour() {
        let macros = vec![Macro {
            name: "Bonjour".into(),
            hotkey: 0x40,
            events: vec![
                MacroEvent { dt: 0, scan: 0x30, ext: false, down: true },
                MacroEvent { dt: 40, scan: 0x30, ext: false, down: false },
            ],
        }];
        let text = to_json(&macros).unwrap();
        assert_eq!(from_json(&text), macros);
        // Un fichier sans champ « hotkey » (ancien format) reste lisible.
        let legacy = r#"{"macros":[{"name":"x","events":[{"dt":1,"scan":2,"down":true}]}]}"#;
        let got = from_json(legacy);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].hotkey, 0);
        assert!(from_json("pas du json").is_empty());
    }
}
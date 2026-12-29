//! Appui long sur un bouton de la souris : un raccourci se déclenche quand le bouton reste
//! enfoncé au-delà d'un seuil ; un appui court garde son action normale (précédent, suivant…).
//!
//! Le crochet souris bas niveau (dans `reactive.rs`) fait le chronométrage : il retient l'appui,
//! déclenche le raccourci dès que le seuil est atteint, et rejoue un clic normal si le bouton est
//! relâché avant. Les raccourcis sont soit des touches multimédia (piste suivante, lecture/pause,
//! volume…), soit une macro enregistrée de Razer-Rust.
//!
//! Fichier : %APPDATA%\RazerRust\mouse_hold.json

use std::collections::BTreeMap;
use std::fs;

use serde::{Deserialize, Serialize};

use crate::profiles::app_dir;

/// Boutons que le crochet souris peut surveiller : 3 = clic molette, 4 = pouce arrière, 5 = pouce avant.
pub const HOLD_BUTTONS: [u8; 3] = [3, 4, 5];
/// Seuil d'appui long par défaut (millisecondes).
pub const DEFAULT_THRESHOLD_MS: u16 = 450;
pub const MIN_THRESHOLD_MS: u16 = 150;
pub const MAX_THRESHOLD_MS: u16 = 2000;

/// Libellé d'un bouton surveillé.
pub fn button_label(button: u8) -> &'static str {
    match button {
        3 => "Clic molette (bouton 3)",
        4 => "Bouton 4 (pouce arrière)",
        5 => "Bouton 5 (pouce avant)",
        _ => "Bouton",
    }
}

/// Raccourci déclenché par un appui long.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum HoldAction {
    NextTrack,
    PrevTrack,
    PlayPause,
    Stop,
    Mute,
    VolumeUp,
    VolumeDown,
    Macro(String),
}

/// Raccourcis multimédia proposés dans la liste, dans l'ordre d'affichage.
pub const MEDIA_ACTIONS: [HoldAction; 7] = [
    HoldAction::NextTrack,
    HoldAction::PrevTrack,
    HoldAction::PlayPause,
    HoldAction::Stop,
    HoldAction::Mute,
    HoldAction::VolumeUp,
    HoldAction::VolumeDown,
];

impl HoldAction {
    /// Texte affiché dans l'interface.
    pub fn label(&self) -> String {
        match self {
            HoldAction::NextTrack => "Piste suivante".to_string(),
            HoldAction::PrevTrack => "Piste précédente".to_string(),
            HoldAction::PlayPause => "Lecture / Pause".to_string(),
            HoldAction::Stop => "Arrêter la musique".to_string(),
            HoldAction::Mute => "Sourdine (muet)".to_string(),
            HoldAction::VolumeUp => "Volume +".to_string(),
            HoldAction::VolumeDown => "Volume −".to_string(),
            HoldAction::Macro(name) => format!("Macro « {name} »"),
        }
    }

    /// Touche multimédia virtuelle (Virtual-Key Windows) à simuler, ou None pour une macro.
    pub fn media_vk(&self) -> Option<u16> {
        match self {
            HoldAction::NextTrack => Some(0xB0),
            HoldAction::PrevTrack => Some(0xB1),
            HoldAction::Stop => Some(0xB2),
            HoldAction::PlayPause => Some(0xB3),
            HoldAction::Mute => Some(0xAD),
            HoldAction::VolumeDown => Some(0xAE),
            HoldAction::VolumeUp => Some(0xAF),
            HoldAction::Macro(_) => None,
        }
    }

    /// Nom de la macro à jouer, si ce raccourci est une macro.
    pub fn macro_name(&self) -> Option<&str> {
        match self {
            HoldAction::Macro(name) => Some(name),
            _ => None,
        }
    }
}

fn default_threshold() -> u16 {
    DEFAULT_THRESHOLD_MS
}

/// Réglages de l'appui long : seuil et raccourci de chaque bouton.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct HoldCfg {
    /// Durée (ms) pendant laquelle le bouton doit rester enfoncé pour déclencher le raccourci.
    #[serde(default = "default_threshold")]
    pub threshold_ms: u16,
    /// Un raccourci par bouton (clé = numéro du bouton : « 3 », « 4 », « 5 »). Absent = appui normal.
    #[serde(default)]
    pub bindings: BTreeMap<String, HoldAction>,
}

impl Default for HoldCfg {
    fn default() -> Self {
        Self { threshold_ms: DEFAULT_THRESHOLD_MS, bindings: BTreeMap::new() }
    }
}

impl HoldCfg {
    /// Borne le seuil, ne garde que les boutons surveillés et des noms de macros utilisables.
    pub fn sanitized(mut self) -> Self {
        self.threshold_ms = self.threshold_ms.clamp(MIN_THRESHOLD_MS, MAX_THRESHOLD_MS);
        let mut clean = BTreeMap::new();
        for (key, action) in std::mem::take(&mut self.bindings) {
            let Ok(button) = key.trim().parse::<u8>() else { continue };
            if !HOLD_BUTTONS.contains(&button) {
                continue;
            }
            match action {
                HoldAction::Macro(name) => {
                    let name = name.trim().to_string();
                    if name.is_empty() || name.chars().count() > 32 {
                        continue;
                    }
                    clean.insert(button.to_string(), HoldAction::Macro(name));
                }
                other => {
                    clean.insert(button.to_string(), other);
                }
            }
        }
        self.bindings = clean;
        self
    }

    /// Raccourci associé à un bouton (None = appui normal, aucun raccourci).
    pub fn get(&self, button: u8) -> Option<&HoldAction> {
        self.bindings.get(&button.to_string())
    }

    /// Associe un raccourci à un bouton (None = retire le raccourci : appui normal).
    pub fn set(&mut self, button: u8, action: Option<HoldAction>) {
        match action {
            Some(a) => {
                self.bindings.insert(button.to_string(), a);
            }
            None => {
                self.bindings.remove(&button.to_string());
            }
        }
    }

    /// Vrai si au moins un bouton a un raccourci (donc si le crochet souris doit agir).
    pub fn has_bindings(&self) -> bool {
        !self.bindings.is_empty()
    }

    /// Liste (bouton, raccourci) triée par bouton, pour le crochet souris.
    pub fn pairs(&self) -> Vec<(u8, HoldAction)> {
        self.bindings
            .iter()
            .filter_map(|(k, a)| k.parse::<u8>().ok().map(|b| (b, a.clone())))
            .collect()
    }
}

fn path() -> std::path::PathBuf {
    app_dir().join("mouse_hold.json")
}

/// Charge les réglages d'appui long (réglages par défaut si le fichier est absent ou illisible).
pub fn load() -> HoldCfg {
    fs::read_to_string(path())
        .ok()
        .and_then(|t| serde_json::from_str::<HoldCfg>(&t).ok())
        .unwrap_or_default()
        .sanitized()
}

/// Enregistre les réglages d'appui long.
pub fn save(cfg: &HoldCfg) -> Result<(), String> {
    let dir = app_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("impossible de créer le dossier des réglages ({e})"))?;
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("sérialisation impossible ({e})"))?;
    fs::write(path(), json).map_err(|e| format!("écriture impossible ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_et_touches_multimedia() {
        assert_eq!(HoldAction::NextTrack.media_vk(), Some(0xB0));
        assert_eq!(HoldAction::PrevTrack.media_vk(), Some(0xB1));
        assert_eq!(HoldAction::PlayPause.media_vk(), Some(0xB3));
        assert_eq!(HoldAction::Stop.media_vk(), Some(0xB2));
        assert_eq!(HoldAction::Mute.media_vk(), Some(0xAD));
        assert_eq!(HoldAction::VolumeUp.media_vk(), Some(0xAF));
        assert_eq!(HoldAction::VolumeDown.media_vk(), Some(0xAE));
        assert_eq!(HoldAction::Macro("Salut".into()).media_vk(), None);
        assert_eq!(HoldAction::Macro("Salut".into()).macro_name(), Some("Salut"));
        assert_eq!(HoldAction::NextTrack.macro_name(), None);
        // Chaque raccourci multimédia a un libellé non vide, et une touche virtuelle distincte.
        let mut vks: Vec<u16> = MEDIA_ACTIONS.iter().filter_map(|a| a.media_vk()).collect();
        assert_eq!(vks.len(), MEDIA_ACTIONS.len());
        vks.sort_unstable();
        vks.dedup();
        assert_eq!(vks.len(), MEDIA_ACTIONS.len());
        for a in MEDIA_ACTIONS {
            assert!(!a.label().is_empty());
        }
        assert_eq!(HoldAction::Macro("Salut".into()).label(), "Macro « Salut »");
    }

    #[test]
    fn reglages_et_json() {
        let mut cfg = HoldCfg::default();
        assert_eq!(cfg.threshold_ms, DEFAULT_THRESHOLD_MS);
        assert!(!cfg.has_bindings());
        assert_eq!(cfg.get(5), None);
        cfg.set(5, Some(HoldAction::NextTrack));
        cfg.set(4, Some(HoldAction::Macro("Salut".into())));
        cfg.set(3, Some(HoldAction::PlayPause));
        assert!(cfg.has_bindings());
        assert_eq!(cfg.get(5), Some(&HoldAction::NextTrack));
        assert_eq!(cfg.pairs().len(), 3);
        assert_eq!(cfg.pairs()[0].0, 3);

        // Aller-retour JSON.
        let text = serde_json::to_string(&cfg).unwrap();
        let back: HoldCfg = serde_json::from_str(&text).unwrap();
        assert_eq!(back, cfg);

        // Retirer un raccourci : le bouton retrouve son appui normal.
        cfg.set(3, None);
        assert_eq!(cfg.get(3), None);
        assert_eq!(cfg.pairs().len(), 2);

        // Fichier vide ou sans champ « bindings » : valeurs par défaut.
        let partial: HoldCfg = serde_json::from_str("{}").unwrap();
        assert_eq!(partial, HoldCfg::default());
        let partial: HoldCfg = serde_json::from_str(r#"{"threshold_ms":600,"bindings":{"5":{"type":"mute"}}}"#).unwrap();
        assert_eq!(partial.threshold_ms, 600);
        assert_eq!(partial.get(5), Some(&HoldAction::Mute));
        assert!(serde_json::from_str::<HoldCfg>("pas du json").is_err());
    }

    #[test]
    fn nettoyage_des_valeurs() {
        // Seuil trop petit ou trop grand : ramené dans les bornes.
        assert_eq!(HoldCfg { threshold_ms: 1, ..Default::default() }.sanitized().threshold_ms, MIN_THRESHOLD_MS);
        assert_eq!(HoldCfg { threshold_ms: 60_000, ..Default::default() }.sanitized().threshold_ms, MAX_THRESHOLD_MS);
        // Fichier trafiqué : boutons inconnus (clic gauche 1, clavier 2, 57, 99…), clés illisibles
        // et noms de macros vides ou trop longs sont écartés ; le reste est conservé.
        let raw = r#"{
            "threshold_ms": 500,
            "bindings": {
                "1": {"type":"next_track"},
                "2": {"type":"mute"},
                "3": {"type":"play_pause"},
                "4": {"type":"macro","value":"  Salut  "},
                "5": {"type":"macro","value":"   "},
                "57": {"type":"volume_up"},
                "abc": {"type":"stop"},
                "96": {"type":"macro","value":"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"}
            }
        }"#;
        let cfg: HoldCfg = serde_json::from_str(raw).unwrap();
        let clean = cfg.sanitized();
        assert_eq!(clean.threshold_ms, 500);
        let mut buttons: Vec<u8> = clean.pairs().into_iter().map(|(b, _)| b).collect();
        buttons.sort_unstable();
        assert_eq!(buttons, vec![3, 4]);
        assert_eq!(clean.get(4), Some(&HoldAction::Macro("Salut".into())));
        // Une action inconnue rend le fichier illisible (réglages par défaut) plutôt qu'un mauvais raccourci.
        assert!(serde_json::from_str::<HoldCfg>(r#"{"bindings":{"5":{"type":"explosion"}}}"#).is_err());
        // Les libellés des boutons surveillés sont tous définis.
        for b in HOLD_BUTTONS {
            assert!(!button_label(b).is_empty());
            assert!(button_label(b).contains(&b.to_string()));
        }
    }
}

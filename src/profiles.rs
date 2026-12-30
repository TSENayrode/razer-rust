//! Profils JSON : un dossier par utilisateur, un fichier par appareil et par profil.
//! Emplacement : %APPDATA%\RazerRust\profiles\<pid>.json
//! (les profils de l'ancien nom « Razer Lite », dans %APPDATA%\RazerLite, sont repris automatiquement)
//! Chaque fichier est lisible et modifiable à la main : {"profiles": [...], "last": "nom"}.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::razer::{ButtonMap, DpiStage, Effect};

/// Longueur maximale d'un nom de profil (l'interface compte les caractères affichés).
pub const MAX_NAME: usize = 24;

/// Un étage DPI tel qu'enregistré dans le profil.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct StageCfg {
    pub x: u16,
    pub y: u16,
}

/// Action d'un bouton de souris (fonction OBM + données), pour une couche donnée.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ButtonCfg {
    pub button: u8,
    /// 0 = couche normale, 1 = couche HyperShift.
    pub layer: u8,
    /// Fonction OBM : 0 rien, 1 bouton de souris, 2 touche clavier, 6 DPI, 12 HyperShift…
    pub func: u8,
    #[serde(default)]
    pub data: Vec<u8>,
}

impl ButtonCfg {
    pub fn to_map(&self) -> ButtonMap {
        ButtonMap::raw(self.func, &self.data)
    }

    pub fn from_map(button: u8, layer: u8, map: &ButtonMap) -> Self {
        let n = (map.len as usize).min(5);
        Self { button, layer, func: map.id, data: map.data[..n].to_vec() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Profile {
    pub name: String,
    /// Sensibilité courante (X et Y séparés).
    #[serde(default)]
    pub dpi_x: Option<u16>,
    #[serde(default)]
    pub dpi_y: Option<u16>,
    /// Les 5 étages DPI, dans l'ordre.
    #[serde(default)]
    pub stages: Option<Vec<StageCfg>>,
    /// Numéro (1 à 5) de l'étage actif.
    #[serde(default)]
    pub active_stage: Option<u8>,
    /// Taux de sondage en Hz (125, 500, 1000).
    #[serde(default)]
    pub poll_hz: Option<u16>,
    /// Luminosité 0 à 255.
    #[serde(default)]
    pub brightness: Option<u8>,
    /// Effet d'éclairage : static, breathing, spectrum, wave, reactive, none.
    #[serde(default)]
    pub effect: Option<String>,
    #[serde(default)]
    pub color: Option<[u8; 3]>,
    #[serde(default)]
    pub speed: Option<u8>,
    /// Boutons de la souris (couche normale et couche HyperShift).
    #[serde(default)]
    pub buttons: Vec<ButtonCfg>,
    /// Réglages du mode réactif logiciel (clavier) : vitesse 1 à 4, halo 0 à 100,
    /// couleur aléatoire à chaque appui (vrai) ou couleur fixe (faux).
    #[serde(default)]
    pub reactive_speed: Option<u8>,
    #[serde(default)]
    pub reactive_bloom: Option<u8>,
    #[serde(default)]
    pub reactive_random: Option<bool>,
}

impl Profile {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            dpi_x: None,
            dpi_y: None,
            stages: None,
            active_stage: None,
            poll_hz: None,
            brightness: None,
            effect: None,
            color: None,
            speed: None,
            buttons: Vec::new(),
            reactive_speed: None,
            reactive_bloom: None,
            reactive_random: None,
        }
    }

    pub fn effect(&self) -> Option<Effect> {
        self.effect.as_deref().and_then(Effect::from_key)
    }
}

/// Contenu du fichier d'un appareil.
#[derive(Serialize, Deserialize, Default)]
struct FileData {
    #[serde(default)]
    profiles: Vec<Profile>,
    #[serde(default)]
    last: Option<String>,
}

pub fn stages_to_cfg(stages: &[DpiStage]) -> Vec<StageCfg> {
    stages.iter().map(|s| StageCfg { x: s.x, y: s.y }).collect()
}

/// Dossier des données de l'application (%APPDATA%\RazerRust).
pub fn app_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("RazerRust")
}

/// Dossier des profils (créé à la demande).
pub fn dir() -> PathBuf {
    app_dir().join("profiles")
}

/// Emplacement des profils tel qu'affiché dans l'interface (raccourci lisible sous Windows).
pub fn dir_display() -> String {
    let dir = dir();
    let app = app_dir();
    match (app.file_name(), dir.file_name()) {
        (Some(root), Some(sub)) => format!("%APPDATA%\\{}\\{}", root.to_string_lossy(), sub.to_string_lossy()),
        _ => dir.display().to_string(),
    }
}

/// Reprend une seule fois les données de l'ancien nom « Razer Lite » si le nouveau dossier n'existe pas.
pub fn migrate_legacy() {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let old = base.join("RazerLite");
    let new = app_dir();
    if !new.exists() && old.is_dir() {
        let _ = fs::rename(&old, &new);
    }
}

fn file_path(pid: u16) -> PathBuf {
    dir().join(format!("{pid:04x}.json"))
}

/// Vérifie qu'un nom de profil est utilisable comme nom de fichier sous Windows.
pub fn valid_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Donnez un nom au profil.".to_string());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("Nom trop long ({MAX_NAME} caractères maximum)."));
    }
    if name.starts_with('.') || name.ends_with('.') || name.ends_with(' ') {
        return Err("Le nom ne peut pas commencer ou finir par un point.".to_string());
    }
    if name.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')) {
        return Err("Le nom contient un caractère interdit (<>:\"/\\|?*).".to_string());
    }
    Ok(name.to_string())
}

/// Lit les profils depuis le texte d'un fichier `<pid>.json`. None si le texte n'est pas un
/// fichier de profils valide.
pub fn depuis_texte(text: &str) -> Option<Vec<Profile>> {
    serde_json::from_str::<FileData>(text).ok().map(|d| d.profiles)
}

fn read_file(pid: u16) -> FileData {
    fs::read_to_string(file_path(pid))
        .ok()
        .and_then(|t| serde_json::from_str::<FileData>(&t).ok())
        .unwrap_or_default()
}

fn write_file(pid: u16, data: &FileData) -> Result<(), String> {
    let dir = dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Impossible de créer {} : {e}", dir.display()))?;
    let text = serde_json::to_string_pretty(data).map_err(|e| format!("Écriture du profil impossible : {e}"))?;
    fs::write(file_path(pid), text).map_err(|e| format!("Écriture du profil impossible : {e}"))
}

/// Noms des profils enregistrés pour un appareil, triés (insensible à la casse).
pub fn list(pid: u16) -> Vec<String> {
    let mut names: Vec<String> = read_file(pid).profiles.into_iter().map(|p| p.name).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Nom du dernier profil appliqué pour cet appareil (s'il existe encore).
pub fn last_name(pid: u16) -> Option<String> {
    let data = read_file(pid);
    let last = data.last?;
    if data.profiles.iter().any(|p| p.name.eq_ignore_ascii_case(&last)) {
        Some(last)
    } else {
        None
    }
}

/// Enregistre (ou remplace) un profil et le marque comme dernier profil appliqué.
pub fn save(pid: u16, profile: &Profile) -> Result<(), String> {
    if profile.name.chars().count() > MAX_NAME {
        return Err(format!("Nom trop long ({MAX_NAME} caractères maximum)."));
    }
    let mut data = read_file(pid);
    match data.profiles.iter_mut().find(|p| p.name.eq_ignore_ascii_case(&profile.name)) {
        Some(slot) => *slot = profile.clone(),
        None => data.profiles.push(profile.clone()),
    }
    data.last = Some(profile.name.clone());
    write_file(pid, &data)
}

/// Charge un profil par son nom.
pub fn load(pid: u16, name: &str) -> Result<Profile, String> {
    let data = read_file(pid);
    data.profiles
        .into_iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("Profil « {name} » introuvable."))
}

/// Retire un profil ; s'il était le dernier appliqué, le plus proche alphabétiquement devient le dernier.
pub fn delete(pid: u16, name: &str) -> Result<(), String> {
    let mut data = read_file(pid);
    data.profiles.retain(|p| !p.name.eq_ignore_ascii_case(name));
    if data.last.as_deref().map(|l| l.eq_ignore_ascii_case(name)).unwrap_or(false) {
        let mut names: Vec<String> = data.profiles.iter().map(|p| p.name.clone()).collect();
        names.sort_by_key(|n| n.to_lowercase());
        data.last = names.first().cloned();
    }
    write_file(pid, &data)
}

/// Note un profil comme dernier appliqué (sans le modifier).
pub fn set_last(pid: u16, name: &str) -> Result<(), String> {
    let mut data = read_file(pid);
    data.last = Some(name.to_string());
    write_file(pid, &data)
}

/// Vrai si au moins un nom de profil contient un caractère chinois, japonais ou coréen
/// (l'interface charge alors une police système qui couvre ces caractères).
pub fn needs_cjk() -> bool {
    let Ok(entries) = fs::read_dir(dir()) else { return false };
    for entry in entries.flatten() {
        if entry.path().extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path()) else { continue };
        let Ok(data) = serde_json::from_str::<FileData>(&text) else { continue };
        if data.profiles.iter().any(|p| p.name.chars().any(is_cjk)) {
            return true;
        }
    }
    false
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FA1F)
}

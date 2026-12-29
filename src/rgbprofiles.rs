//! Profils RGB par jeu : une couleur par touche, appliquée quand le jeu est au premier plan.
//!
//! Razer-Rust ne lit pas les raccourcis des jeux (chaque jeu a son propre format, souvent fermé) :
//! les couleurs se choisissent à la main dans l'interface, touche par touche. Le profil est
//! ensuite affiché automatiquement sur le clavier dès que l'exécutable du jeu est au premier plan,
//! et l'effet d'éclairage choisi revient quand on quitte le jeu.
//!
//! Fichier : %APPDATA%\RazerRust\rgb_profiles.json

use std::fs;

use serde::{Deserialize, Serialize};

use crate::profiles::app_dir;

/// Nombre maximal de profils RGB par jeu.
pub const MAX_PROFILES: usize = 24;
/// Longueur maximale d'un nom de profil.
pub const MAX_NAME: usize = 24;
/// Nombre maximal de touches colorées dans un profil.
pub const MAX_KEYS: usize = crate::reactive::ROWS * crate::reactive::COLS;

/// Couleur d'une touche du clavier (code scan non étendu).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct KeyColor {
    pub scan: u16,
    pub rgb: [u8; 3],
}

/// Profil RGB d'un jeu : un nom, l'exécutable du jeu (facultatif) et une couleur par touche.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RgbProfile {
    pub name: String,
    /// Exécutable du jeu, sans chemin (par exemple `VALORANT-Win64-Shipping.exe`). Vide = profil
    /// appliqué seulement à la main.
    #[serde(default)]
    pub exe: String,
    /// Couleurs par touche (codes scan non étendus).
    #[serde(default)]
    pub keys: Vec<KeyColor>,
}

impl RgbProfile {
    pub fn new(name: &str) -> Self {
        Self { name: name.to_string(), exe: String::new(), keys: Vec::new() }
    }

    pub fn color_of(&self, scan: u16) -> Option<[u8; 3]> {
        self.keys.iter().find(|k| k.scan == scan).map(|k| k.rgb)
    }

    pub fn set_color(&mut self, scan: u16, rgb: [u8; 3]) {
        match self.keys.iter_mut().find(|k| k.scan == scan) {
            Some(k) => k.rgb = rgb,
            None => {
                if self.keys.len() < MAX_KEYS {
                    self.keys.push(KeyColor { scan, rgb });
                }
            }
        }
    }

    pub fn remove_key(&mut self, scan: u16) {
        self.keys.retain(|k| k.scan != scan);
    }

    /// Couleurs au format attendu par `reactive::frame_from_keys`.
    pub fn as_pairs(&self) -> Vec<(u16, [u8; 3])> {
        self.keys.iter().map(|k| (k.scan, k.rgb)).collect()
    }

    /// Vrai si l'exécutable donné (nom seul ou chemin complet) est celui du jeu de ce profil.
    pub fn matches_exe(&self, exe: &str) -> bool {
        let want = exe_key(&self.exe);
        !want.is_empty() && want == exe_key(exe)
    }
}

/// Nom d'exécutable normalisé pour la comparaison : minuscules, sans chemin, sans « .exe ».
pub fn exe_key(s: &str) -> String {
    let t = s.trim().trim_matches('"');
    let base = t.rsplit(['\\', '/']).next().unwrap_or(t).trim();
    let lower = base.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

/// Vérifie qu'un nom de profil est utilisable.
pub fn valid_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Donnez un nom au profil.".to_string());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("Nom trop long ({MAX_NAME} caractères maximum)."));
    }
    Ok(name.to_string())
}

/// Profils enregistrés et réglage du changement automatique.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RgbFile {
    /// Changer automatiquement de profil quand le jeu associé est au premier plan.
    #[serde(default = "default_auto")]
    pub auto: bool,
    #[serde(default)]
    pub profiles: Vec<RgbProfile>,
}

fn default_auto() -> bool {
    true
}

impl Default for RgbFile {
    fn default() -> Self {
        Self { auto: true, profiles: Vec::new() }
    }
}

fn path() -> std::path::PathBuf {
    app_dir().join("rgb_profiles.json")
}

pub fn load() -> RgbFile {
    fs::read_to_string(path())
        .ok()
        .and_then(|t| serde_json::from_str::<RgbFile>(&t).ok())
        .unwrap_or_default()
}

pub fn save(file: &RgbFile) -> Result<(), String> {
    let dir = app_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Impossible de créer {} : {e}", dir.display()))?;
    let text = serde_json::to_string_pretty(file).map_err(|e| format!("Écriture impossible : {e}"))?;
    fs::write(path(), text).map_err(|e| format!("Écriture impossible : {e}"))
}

/// Nom (minuscules, sans chemin) de l'exécutable de la fenêtre au premier plan ; vide si inconnu.
#[cfg(windows)]
pub fn foreground_exe() -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return String::new();
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        exe_of_pid(pid)
    }
}

#[cfg(not(windows))]
pub fn foreground_exe() -> String {
    String::new()
}

/// Nom (minuscules, sans chemin) de l'exécutable d'un processus, ou chaîne vide si inaccessible.
#[cfg(windows)]
fn exe_of_pid(pid: u32) -> String {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok == 0 || len == 0 {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let t = path.rsplit(['\\', '/']).next().unwrap_or(&path);
        t.to_ascii_lowercase()
    }
}

/// Fenêtres visibles ayant un titre, avec le nom de leur exécutable : (titre, exécutable).
/// Sert au choix du jeu dans l'interface (« Choisir parmi les fenêtres ouvertes »).
#[cfg(windows)]
pub fn visible_windows() -> Vec<(String, String)> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::core::BOOL;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = unsafe { &mut *(lparam as *mut Vec<(String, String)>) };
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let n = GetWindowTextLengthW(hwnd);
            if n <= 0 {
                return 1;
            }
            let mut buf = vec![0u16; (n as usize + 1).min(256)];
            let got = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if got <= 0 {
                return 1;
            }
            let title = String::from_utf16_lossy(&buf[..got as usize]).trim().to_string();
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let exe = exe_of_pid(pid);
            if !title.is_empty() && !exe.is_empty() && !out.iter().any(|(_, e)| *e == exe) {
                out.push((title, exe));
            }
        }
        1
    }
    let mut out: Vec<(String, String)> = Vec::new();
    unsafe {
        EnumWindows(Some(cb), &mut out as *mut _ as LPARAM);
    }
    out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    out
}

#[cfg(not(windows))]
pub fn visible_windows() -> Vec<(String, String)> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparaison_executables() {
        assert_eq!(exe_key("VALORANT-Win64-Shipping.exe"), "valorant-win64-shipping");
        assert_eq!(exe_key("  \"C:\\Riot Games\\VALORANT\\live\\VALORANT-Win64-Shipping.EXE\" "), "valorant-win64-shipping");
        assert_eq!(exe_key("cs2"), "cs2");
        assert_eq!(exe_key("   "), "");
        let p = RgbProfile { name: "Valorant".into(), exe: "VALORANT-Win64-Shipping.exe".into(), keys: vec![] };
        assert!(p.matches_exe("VALORANT-Win64-Shipping.exe"));
        assert!(p.matches_exe("C:\\Jeux\\VALORANT-Win64-Shipping.exe"));
        assert!(!p.matches_exe("cs2.exe"));
        // Un profil sans exécutable ne correspond à aucun jeu (application manuelle seulement).
        let q = RgbProfile::new("Sans jeu");
        assert!(!q.matches_exe(""));
        assert!(!q.matches_exe("cs2.exe"));
        // Couleurs par touche : ajout, remplacement, retrait.
        let mut p = RgbProfile::new("Essai");
        p.set_color(0x1E, [255, 0, 0]);
        p.set_color(0x20, [0, 255, 0]);
        p.set_color(0x1E, [0, 0, 255]);
        assert_eq!(p.keys.len(), 2);
        assert_eq!(p.color_of(0x1E), Some([0, 0, 255]));
        p.remove_key(0x1E);
        assert_eq!(p.color_of(0x1E), None);
        assert_eq!(p.color_of(0x20), Some([0, 255, 0]));
    }
}
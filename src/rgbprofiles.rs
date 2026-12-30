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
    /// Dossier du jeu (facultatif, par exemple `C:\Riot Games\VALORANT\live`), renseigné en
    /// choisissant l'exécutable du jeu (« Parcourir… »). Le profil s'affiche dès qu'un programme
    /// lancé depuis ce dossier (ou un de ses sous-dossiers) est au premier plan : la détection
    /// résiste aux lanceurs et aux vrais noms d'exécutables différents du nom du jeu.
    #[serde(default)]
    pub dir: String,
    /// Couleurs par touche (codes scan non étendus).
    #[serde(default)]
    pub keys: Vec<KeyColor>,
}

impl RgbProfile {
    pub fn new(name: &str) -> Self {
        Self { name: name.to_string(), exe: String::new(), dir: String::new(), keys: Vec::new() }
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

    /// Vrai si le programme au premier plan (nom `exe`, chemin complet `path`) correspond à ce
    /// profil : lancé depuis le dossier du jeu (`dir`), ou à défaut exécutable associé (`exe`).
    pub fn matches(&self, exe: &str, path: &str) -> bool {
        self.matches_dir(path) || self.matches_exe(exe)
    }

    /// Vrai si le chemin complet donné se trouve dans le dossier du jeu (ou un sous-dossier).
    pub fn matches_dir(&self, path: &str) -> bool {
        let dir = dir_prefix(&self.dir);
        if dir.is_empty() {
            return false;
        }
        let p = path.trim().trim_matches('"').replace('/', "\\").to_ascii_lowercase();
        !p.is_empty() && p.starts_with(&dir)
    }
}

/// Dossier normalisé pour la comparaison : minuscules, séparateurs `\`, terminé par `\`.
fn dir_prefix(s: &str) -> String {
    let mut t = s.trim().trim_matches('"').replace('/', "\\").to_ascii_lowercase();
    while t.ends_with('\\') {
        t.pop();
    }
    if t.is_empty() {
        return t;
    }
    t.push('\\');
    t
}

/// Dossier nettoyé pour l'affichage et l'enregistrement (sans guillemets ni `\` final inutile).
pub fn clean_dir(s: &str) -> String {
    let t = s.trim().trim_matches('"').replace('/', "\\");
    let mut t = t.trim_end_matches('\\').to_string();
    if t.len() == 2 && t.ends_with(':') {
        t.push('\\'); // racine d'un lecteur : « C:\ »
    }
    t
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

/// Profils enregistrés, interrupteur général et réglage du changement automatique.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RgbFile {
    /// Interrupteur général des profils de jeu : décoché, aucun profil n'est affiché sur le
    /// clavier (ni automatiquement, ni à la main) et le réactif ou l'effet choisi reprennent la main.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Changer automatiquement de profil quand le jeu associé est au premier plan.
    #[serde(default = "default_auto")]
    pub auto: bool,
    #[serde(default)]
    pub profiles: Vec<RgbProfile>,
}

fn default_enabled() -> bool {
    true
}

fn default_auto() -> bool {
    true
}

impl Default for RgbFile {
    fn default() -> Self {
        Self { enabled: true, auto: true, profiles: Vec::new() }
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

/// Programme au premier plan : nom de l'exécutable (minuscules, sans chemin) et chemin complet
/// (tel quel). Les deux sont vides si le programme est inconnu.
#[cfg(windows)]
pub fn foreground_process() -> (String, String) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return (String::new(), String::new());
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let path = path_of_pid(pid);
        let exe = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_ascii_lowercase();
        (exe, path)
    }
}

#[cfg(not(windows))]
pub fn foreground_process() -> (String, String) {
    (String::new(), String::new())
}

/// Chemin complet de l'exécutable d'un processus, ou chaîne vide si inaccessible.
#[cfg(windows)]
fn path_of_pid(pid: u32) -> String {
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
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

/// Nom (minuscules, sans chemin) de l'exécutable d'un processus, ou chaîne vide si inaccessible.
#[cfg(windows)]
fn exe_of_pid(pid: u32) -> String {
    let path = path_of_pid(pid);
    path.rsplit(['\\', '/']).next().unwrap_or(&path).to_ascii_lowercase()
}

/// Ouvre la boîte de dialogue Windows « Ouvrir » pour choisir l'exécutable d'un jeu.
/// Renvoie le chemin complet choisi, ou None si l'utilisateur annule.
#[cfg(windows)]
pub fn pick_game_exe() -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_NODEREFERENCELINKS,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    // Filtre doublement terminé par zéro : « Programmes (*.exe) » puis « Tous les fichiers ».
    let filter: Vec<u16> = "Programmes (*.exe)\0*.exe\0Tous les fichiers (*.*)\0*.*\0\0".encode_utf16().collect();
    let title: Vec<u16> = "Choisir l'exécutable du jeu\0".encode_utf16().collect();
    let mut buf = vec![0u16; 4096];
    unsafe {
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = std::ptr::null_mut();
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_NODEREFERENCELINKS;
        if GetOpenFileNameW(&mut ofn) == 0 {
            return None;
        }
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = String::from_utf16_lossy(&buf[..len]);
    if path.trim().is_empty() {
        None
    } else {
        Some(path)
    }
}

#[cfg(not(windows))]
pub fn pick_game_exe() -> Option<String> {
    None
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
        let p = RgbProfile { name: "Valorant".into(), exe: "VALORANT-Win64-Shipping.exe".into(), dir: String::new(), keys: vec![] };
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

    #[test]
    fn correspondance_par_dossier() {
        // Dossier choisi avec « Parcourir… » : le jeu est reconnu même si son exécutable réel porte
        // un autre nom, tant qu'il tourne depuis ce dossier ou un sous-dossier.
        let mut p = RgbProfile::new("Valorant");
        p.dir = clean_dir("  \"C:/Riot Games/VALORANT/live/\" ");
        p.exe = "Riot Client.exe".into();
        assert_eq!(p.dir, "C:\\Riot Games\\VALORANT\\live");
        assert!(p.matches("valorant-win64-shipping.exe", "C:\\Riot Games\\VALORANT\\live\\ShooterGame\\Binaries\\Win64\\VALORANT-Win64-Shipping.exe"));
        assert!(p.matches("riot client.exe", "c:\\riot games\\valorant\\live\\riot client.exe"));
        // Un dossier qui commence pareil mais n'est pas le bon ne correspond pas.
        assert!(!p.matches_dir("C:\\Riot Games\\VALORANT\\live2\\jeu.exe"));
        assert!(!p.matches_dir("D:\\Autre\\jeu.exe"));
        assert!(!p.matches_dir(""));
        // Hors dossier : l'exécutable associé reste accepté ; un autre programme ne correspond pas.
        assert!(p.matches("Riot Client.exe", "C:\\Program Files\\Riot Games\\Riot Client.exe"));
        assert!(!p.matches("cs2.exe", "C:\\Jeux\\CS2\\cs2.exe"));
        // Dossier seul, sans exécutable : tout programme du dossier correspond, rien d'autre.
        let q = RgbProfile { name: "Dossier".into(), exe: String::new(), dir: "C:\\Jeux\\MonJeu".into(), keys: vec![] };
        assert!(q.matches("nimporte.exe", "C:\\Jeux\\MonJeu\\bin\\nimporte.exe"));
        assert!(!q.matches("nimporte.exe", "C:\\Jeux\\MonJeu2\\bin\\nimporte.exe"));
        assert!(!q.matches("nimporte.exe", ""));
        // Nettoyage des dossiers : racine d'un lecteur conservée, séparateurs unifiés.
        assert_eq!(clean_dir("D:/Jeux/MonJeu///"), "D:\\Jeux\\MonJeu");
        assert_eq!(clean_dir("E:\\"), "E:\\");
        assert_eq!(clean_dir("   "), "");
        // Un profil sans dossier ni exécutable ne correspond à rien.
        let v = RgbProfile::new("Vide");
        assert!(!v.matches("", ""));
        assert!(!v.matches("cs2.exe", "C:\\Jeux\\cs2.exe"));
    }

    #[test]
    fn interrupteur_general_par_defaut() {
        // Ancien fichier sans « enabled » : les profils de jeu restent actifs, comme avant.
        let ancien = r#"{"auto":false,"profiles":[]}"#;
        let f: RgbFile = serde_json::from_str(ancien).unwrap();
        assert!(f.enabled);
        assert!(!f.auto);
        assert!(f.profiles.is_empty());
        // Interrupteur décoché : enregistré, relu, et le reste (auto, profils) est conservé.
        let mut g = RgbFile::default();
        g.enabled = false;
        g.profiles.push(RgbProfile::new("Essai"));
        let texte = serde_json::to_string(&g).unwrap();
        let relu: RgbFile = serde_json::from_str(&texte).unwrap();
        assert!(!relu.enabled);
        assert!(relu.auto);
        assert_eq!(relu.profiles.len(), 1);
        assert_eq!(relu.profiles[0].name, "Essai");
        // Un fichier ne contenant que l'interrupteur garde le changement automatique actif.
        let seul: RgbFile = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert!(!seul.enabled);
        assert!(seul.auto);
        assert!(seul.profiles.is_empty());
        // Le fichier par défaut est actif.
        assert!(RgbFile::default().enabled);
    }
}
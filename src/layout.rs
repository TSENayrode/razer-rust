//! Libellés du clavier dérivés de la disposition Windows active.
//!
//! L'éclairage réactif repère les touches par leur CODE SCAN (position physique, identique sur
//! tous les claviers) : il fonctionne donc quelle que soit la langue. Seuls les textes affichés
//! dans l'aperçu (et le nom de la disposition) doivent suivre la langue du clavier du PC :
//! ils sont lus auprès de Windows (ToUnicodeEx / MapVirtualKeyExW) puis remis à jour
//! automatiquement si la disposition change (Alt+Maj, barre de langue…).

use std::sync::{Arc, Mutex, OnceLock};

use crate::reactive::{COLS, ROWS};

/// Disposition active et libellés des touches (même matrice 5 × 15 que le rétroéclairage).
pub struct LayoutInfo {
    /// Nom lisible (ex. « Français · AZERTY »).
    pub name: String,
    /// Type court (AZERTY, QWERTY, QWERTZ, …) ou « CLAVIER » si inconnu.
    pub kind: String,
    /// Identifiant Windows de la disposition (ex. « 0000040C »).
    pub id: String,
    /// Étiquette de chaque LED (vide = touche absente de cette disposition).
    pub labels: [[String; COLS]; ROWS],
}

static CACHE: OnceLock<Mutex<Option<(isize, Arc<LayoutInfo>)>>> = OnceLock::new();

/// Disposition active du clavier du PC (recalculée seulement si elle change).
pub fn current() -> Arc<LayoutInfo> {
    #[cfg(windows)]
    let hkl = win::active_layout();
    #[cfg(not(windows))]
    let hkl = 0isize;
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached, info)) = guard.as_ref() {
        if *cached == hkl {
            return info.clone();
        }
    }
    let info = Arc::new(build(hkl));
    *guard = Some((hkl, info.clone()));
    info
}

fn empty_labels() -> [[String; COLS]; ROWS] {
    std::array::from_fn(|_| std::array::from_fn(|_| String::new()))
}

fn build(hkl: isize) -> LayoutInfo {
    #[cfg(windows)]
    {
        win::build(hkl)
    }
    #[cfg(not(windows))]
    {
        let _ = hkl;
        fallback_azerty()
    }
}

/// Repli AZERTY (utilisé hors Windows ou si la lecture échoue).
pub fn fallback_azerty() -> LayoutInfo {
    let rows: [[&str; COLS]; ROWS] = [
        ["", "Échap", "&", "é", "\"", "'", "(", "-", "è", "_", "ç", "à", ")", "=", "Retour"],
        ["", "Tab", "A", "Z", "E", "R", "T", "Y", "U", "I", "O", "P", "^", "$", "*"],
        ["", "Caps", "Q", "S", "D", "F", "G", "H", "J", "K", "L", "M", "ù", "²", "Entrée"],
        ["", "Maj", "<>", "W", "X", "C", "V", "B", "N", ",", ";", ":", "!", "", "Maj"],
        ["", "Ctrl", "Win", "Alt", "", "", "", "Espace", "", "", "", "Alt Gr", "Fn", "Menu", "Ctrl"],
    ];
    let labels: [[String; COLS]; ROWS] = std::array::from_fn(|r| std::array::from_fn(|c| rows[r][c].to_string()));
    LayoutInfo { name: "Français · AZERTY".into(), kind: "AZERTY".into(), id: "0000040C".into(), labels }
}

/// Famille de langue (regroupée pour les noms de touches spéciales).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Fr,
    De,
    En,
}

/// Langue principale (10 bits de poids faible du LANGID Windows).
fn lang_of(langid: u16) -> Lang {
    match langid & 0x03FF {
        0x0C => Lang::Fr,
        0x07 => Lang::De,
        _ => Lang::En,
    }
}

/// Nom lisible et type de clavier d'après le LANGID Windows.
fn name_of(langid: u16) -> (String, &'static str) {
    let (name, kind): (&str, &str) = match langid {
        0x040C => ("Français", "AZERTY"),
        0x080C => ("Français (Belgique)", "AZERTY"),
        0x0C0C => ("Français (Canada)", "QWERTY"),
        0x100C => ("Français (Suisse)", "QWERTZ"),
        0x140C => ("Français (Luxembourg)", "AZERTY"),
        0x180C => ("Français (Monaco)", "AZERTY"),
        0x0409 => ("English (États-Unis)", "QWERTY"),
        0x0809 => ("English (Royaume-Uni)", "QWERTY"),
        0x0C09 => ("English (Australie)", "QWERTY"),
        0x1009 => ("English (Canada)", "QWERTY"),
        0x1409 => ("English (Nouvelle-Zélande)", "QWERTY"),
        0x1809 => ("English (Irlande)", "QWERTY"),
        0x0407 => ("Deutsch", "QWERTZ"),
        0x0807 => ("Deutsch (Schweiz)", "QWERTZ"),
        0x0C07 => ("Deutsch (Österreich)", "QWERTZ"),
        0x1007 => ("Deutsch (Luxemburg)", "QWERTZ"),
        0x0410 => ("Italiano", "QWERTY"),
        0x0810 => ("Italiano (Svizzera)", "QWERTZ"),
        0x040A | 0x0C0A | 0x080A | 0x2C0A | 0x440A | 0x4C0A => ("Español", "QWERTY"),
        0x0413 => ("Nederlands", "QWERTY"),
        0x0813 => ("Nederlands (België)", "AZERTY"),
        0x0816 => ("Português (Portugal)", "QWERTY"),
        0x0416 => ("Português (Brasil)", "QWERTY"),
        0x041D => ("Svenska", "QWERTY"),
        0x0414 | 0x0814 => ("Norsk", "QWERTY"),
        0x0406 => ("Dansk", "QWERTY"),
        0x040B => ("Suomi", "QWERTY"),
        0x0415 => ("Polski", "QWERTY"),
        0x0405 | 0x041B | 0x0424 | 0x041C => ("Čeština / Slovenčina", "QWERTZ"),
        0x040E => ("Magyar", "QWERTZ"),
        0x0418 => ("Română", "QWERTY"),
        0x0425 => ("Eesti", "QWERTY"),
        0x0426 => ("Latviešu", "QWERTY"),
        0x0427 => ("Lietuvių", "QWERTY"),
        0x0419 => ("Русский", "ЙЦУКЕН"),
        0x0422 => ("Українська", "ЙЦУКЕН"),
        0x041F => ("Türkçe", "QWERTY"),
        0x040D => ("עברית", "Hébreu"),
        0x0401 | 0x0801 => ("العربية", "Arabe"),
        0x0411 => ("日本語", "JIS"),
        0x0412 => ("한국어", "Coréen"),
        0x0804 | 0x1004 => ("中文 (简体)", "QWERTY"),
        0x0404 | 0x0C04 | 0x1404 => ("中文 (繁體)", "QWERTY"),
        0x041E => ("ไทย", "Kedmanee"),
        0x042A => ("Tiếng Việt", "QWERTY"),
        0x0439 => ("हिन्दी", "QWERTY"),
        0x0402 => ("Български", "QWERTY"),
        _ => return (format!("Langue {:04X}", langid), "CLAVIER"),
    };
    (format!("{name} · {kind}"), kind)
}

/// Vrai si la disposition utilise une touche « Alt Gr » à droite de la barre d'espace.
fn uses_altgr(langid: u16) -> bool {
    matches!(
        langid,
        0x040C | 0x080C | 0x100C | 0x140C | 0x180C | 0x0407 | 0x0807 | 0x0C07 | 0x1007 | 0x0410 | 0x0810
            | 0x040A | 0x0C0A | 0x080A | 0x2C0A | 0x0416 | 0x0816 | 0x0813 | 0x0415 | 0x0405 | 0x041B | 0x0424
            | 0x040E | 0x0418 | 0x0402 | 0x0425 | 0x0426 | 0x0427 | 0x041D | 0x0414 | 0x0814 | 0x040B | 0x0406
            | 0x041F | 0x042A
    )
}

/// Nom des touches spéciales dans la langue de la disposition.
fn special_label(scan: u8, lang: Lang) -> Option<&'static str> {
    Some(match (scan, lang) {
        (0x01, Lang::Fr) => "Échap",
        (0x01, _) => "Esc",
        (0x0E, Lang::Fr) => "Retour",
        (0x0E, Lang::De) => "Rück",
        (0x0E, _) => "Bksp",
        (0x0F, _) => "Tab",
        (0x3A, Lang::De) => "Fest",
        (0x3A, _) => "Caps",
        (0x2A, Lang::Fr) | (0x36, Lang::Fr) => "Maj",
        (0x2A, Lang::De) | (0x36, Lang::De) => "Umsch",
        (0x2A, _) | (0x36, _) => "Shift",
        (0x1C, Lang::Fr) => "Entrée",
        (0x1C, Lang::De) => "Eing",
        (0x1C, _) => "Enter",
        (0x39, Lang::Fr) => "Espace",
        (0x39, Lang::De) => "Leer",
        (0x39, _) => "Space",
        (0x1D, Lang::De) => "Strg",
        (0x1D, _) => "Ctrl",
        (0x38, _) => "Alt",
        _ => return None,
    })
}

#[cfg(windows)]
mod win {
    use super::{empty_labels, lang_of, name_of, special_label, uses_altgr, Lang, LayoutInfo};
    use crate::reactive::cell_of;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, GetKeyboardLayoutNameW, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW, ToUnicodeEx,
    };

    /// Disposition clavier active (HKL) du thread appelant (l'interface).
    pub fn active_layout() -> isize {
        unsafe { GetKeyboardLayout(0) as isize }
    }

    /// Caractère imprimé par une touche (majuscules/minuscules et symboles de la disposition).
    /// Une touche morte (accent circonflexe, tréma…) est relue une seconde fois pour obtenir son
    /// symbole seul et laisser l'état clavier propre.
    fn char_of(hkl: isize, scan: u32, vk: u32) -> String {
        let ks = [0u8; 256];
        let h = hkl as _;
        let mut buf = [0u16; 8];
        let mut n = unsafe { ToUnicodeEx(vk, scan, ks.as_ptr(), buf.as_mut_ptr(), 8, 0, h) };
        if n < 0 {
            n = unsafe { ToUnicodeEx(vk, scan, ks.as_ptr(), buf.as_mut_ptr(), 8, 0, h) };
        }
        if n <= 0 {
            return String::new();
        }
        let s = String::from_utf16_lossy(&buf[..n as usize]);
        s.trim().chars().take(2).collect()
    }

    /// Construit les libellés à partir de la disposition Windows (HKL).
    pub fn build(hkl: isize) -> LayoutInfo {
        let mut id_buf = [0u16; 16];
        let id = if unsafe { GetKeyboardLayoutNameW(id_buf.as_mut_ptr()) } != 0 {
            let end = id_buf.iter().position(|&c| c == 0).unwrap_or(id_buf.len());
            String::from_utf16_lossy(&id_buf[..end])
        } else {
            String::new()
        };
        let langid = (hkl as u32 & 0xFFFF) as u16;
        let (name, kind) = name_of(langid);
        let lang = lang_of(langid);
        let mut labels = empty_labels();

        // Touches de la matrice portées par un code scan simple (Set 1).
        for scan in 0u32..=0x5Du32 {
            let Some((r, c)) = cell_of(scan, false) else { continue };
            let sc = scan as u8;
            let label = match special_label(sc, lang) {
                Some(s) => s.to_string(),
                None => {
                    let vk = unsafe { MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK_EX, hkl as _) };
                    if vk == 0 {
                        continue;
                    }
                    let mut s = if vk == 0x32 {
                        // Touche « ² » isolée (AZERTY) : sans intérêt sur l'aperçu.
                        String::new()
                    } else {
                        char_of(hkl, scan, vk)
                    };
                    if (0x41..=0x5A).contains(&vk) {
                        s = s.to_uppercase();
                    }
                    s
                }
            };
            labels[r][c] = label;
        }
        // Touches étendues (Ctrl droit, Alt Gr, Windows, Menu).
        labels[4][2] = "Win".to_string();
        labels[4][13] = "Menu".to_string();
        labels[4][14] = if lang == Lang::De { "Strg" } else { "Ctrl" }.to_string();
        labels[4][11] = if uses_altgr(langid) { "Alt Gr" } else { "Alt" }.to_string();
        LayoutInfo { name, kind: kind.to_string(), id, labels }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition_lisible() {
        let info = current();
        // La touche « S » (colonne 3 de la rangée 2) existe sur toutes les dispositions latines.
        let s = &info.labels[2][3];
        assert!(!s.is_empty(), "libellé vide pour la touche S ({})", info.name);
        assert!(s.chars().count() <= 2);
        // Barre d'espace et Ctrl gauche toujours présents.
        assert!(!info.labels[4][7].is_empty());
        assert!(!info.labels[4][1].is_empty());
    }

    #[test]
    fn noms_de_dispositions() {
        assert_eq!(name_of(0x040C).1, "AZERTY");
        assert_eq!(name_of(0x0409).1, "QWERTY");
        assert_eq!(name_of(0x0407).1, "QWERTZ");
        assert!(name_of(0x040C).0.contains("Français"));
        assert!(uses_altgr(0x040C));
        assert!(!uses_altgr(0x0409));
    }
}
//! Sauvegarde de toutes les données de Razer-Rust dans un seul fichier, transférable d'un
//! ordinateur à l'autre : profils de réglages des appareils, réglages remis au démarrage et après une veille
//! (settings.json), calculateur de piles des souris, raccourcis d'appui long, profils RGB par jeu
//! et macros.
//!
//! Fichier écrit (JSON lisible) :
//! ```text
//! {
//!   "application": "razer-rust",
//!   "type": "sauvegarde",
//!   "version": 1,
//!   "date": "2026-12-30 19:45 UTC",
//!   "fichiers": {
//!     "settings.json": { "devices": { ... } },
//!     "piles.json": { "mice": { "00b9": { ... } } },
//!     "mouse_hold.json": { ... },
//!     "rgb_profiles.json": { ... },
//!     "macros.json": { ... },
//!     "profiles/00b9.json": { "profiles": [ ... ], "last": "..." }
//!   }
//! }
//! ```
//!
//! À l'import, chaque fichier présent dans la sauvegarde est vérifié (structure connue, noms de
//! profils et de macros utilisables) puis réécrit à l'identique dans %APPDATA%\RazerRust. Les
//! fichiers absents de la sauvegarde ne sont pas touchés ; ceux qui y sont sont remplacés en
//! entier. Aucun réglage matériel n'est envoyé aux appareils : les réglages importés s'appliquent
//! au prochain réveil (remise automatique) ou quand un profil est appliqué.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::devices;
use crate::mousehold::HoldCfg;
use crate::piles::PileBook;
use crate::rgbprofiles::RgbFile;
use crate::{desired, macros, profiles};

/// Nom de l'application écrit dans le fichier de sauvegarde.
pub const APPLICATION: &str = "razer-rust";
/// Type de document : un fichier Razer-Rust qui n'est pas une sauvegarde est refusé.
pub const TYPE: &str = "sauvegarde";
/// Version du format de sauvegarde.
pub const VERSION: u32 = 1;
/// Taille maximale d'un fichier de sauvegarde (4 Mo) : au-delà, il est refusé sans être lu.
pub const MAX_SIZE: u64 = 4 * 1024 * 1024;

/// Fichiers simples (à la racine de %APPDATA%\RazerRust) repris dans une sauvegarde.
const FICHIERS: [&str; 5] = ["settings.json", "piles.json", "mouse_hold.json", "rgb_profiles.json", "macros.json"];

/// Document de sauvegarde tel qu'il est écrit dans le fichier.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    application: String,
    #[serde(rename = "type")]
    kind: String,
    version: u32,
    #[serde(default)]
    date: String,
    /// Contenu des fichiers : clé = chemin relatif dans %APPDATA%\RazerRust (par exemple `piles.json`
    /// ou `profiles/00b9.json`), valeur = contenu JSON du fichier.
    fichiers: BTreeMap<String, Value>,
}

/// Ce que contient une sauvegarde (ou ce qui est enregistré sur cet ordinateur), en clair pour
/// l'interface : sert à l'aperçu avant import et au résumé de la page « Sauvegarde ».
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contenu {
    /// Profils de réglages par appareil : (PID, nombre de profils).
    pub profils: Vec<(u16, usize)>,
    /// Nombre de macros.
    pub macros: usize,
    /// Nombre de profils RGB par jeu.
    pub profils_rgb: usize,
    /// Piles configurées, par souris : (PID, capacité en mAh).
    pub piles: Vec<(u16, u32)>,
    /// Nombre d'appareils dont les réglages (remis au démarrage et après une veille) sont enregistrés.
    pub reglages: usize,
    /// Nombre de raccourcis d'appui long de la souris.
    pub appui_long: usize,
}

impl Contenu {
    /// Vrai si rien n'est enregistré (ni profil, ni macro, ni réglage...).
    pub fn est_vide(&self) -> bool {
        self.profils.iter().all(|(_, n)| *n == 0)
            && self.macros == 0
            && self.profils_rgb == 0
            && self.piles.is_empty()
            && self.reglages == 0
            && self.appui_long == 0
    }

    /// Résumé lisible, une ligne par catégorie de données (aucune ligne s'il n'y a rien).
    pub fn resume(&self) -> Vec<String> {
        let mut lignes = Vec::new();
        let total: usize = self.profils.iter().map(|(_, n)| *n).sum();
        if total > 0 {
            let details: Vec<String> = self
                .profils
                .iter()
                .filter(|(_, n)| *n > 0)
                .map(|(pid, n)| format!("{} : {n}", nom_appareil(*pid)))
                .collect();
            lignes.push(format!("{total} profil{} de réglages ({})", pluriel(total), details.join(", ")));
        }
        if self.profils_rgb > 0 {
            lignes.push(format!("{} profil{} RGB par jeu", self.profils_rgb, pluriel(self.profils_rgb)));
        }
        if self.macros > 0 {
            lignes.push(format!("{} macro{}", self.macros, if self.macros > 1 { "s" } else { "" }));
        }
        if !self.piles.is_empty() {
            let details: Vec<String> = self
                .piles
                .iter()
                .map(|(pid, cap)| format!("{} ({cap} mAh)", nom_appareil(*pid)))
                .collect();
            lignes.push(format!("Piles : {}", details.join(", ")));
        }
        if self.reglages > 0 {
            lignes.push(format!(
                "Réglages remis au démarrage et après une veille : {} appareil{}",
                self.reglages,
                pluriel(self.reglages)
            ));
        }
        if self.appui_long > 0 {
            lignes.push(format!("Appui long de la souris : {} raccourci{}", self.appui_long, pluriel(self.appui_long)));
        }
        lignes
    }
}

fn pluriel(n: usize) -> &'static str {
    if n > 1 { "s" } else { "" }
}

/// Nom lisible d'un appareil d'après son PID (son nom de produit s'il est connu).
fn nom_appareil(pid: u16) -> String {
    match devices::by_pid(pid) {
        Some(def) => def.name.to_string(),
        None => format!("Appareil {pid:04X}"),
    }
}

/// Nom de fichier proposé à l'export : `razer-rust-sauvegarde-AAAAMMJJ.json` (date du jour, UTC).
pub fn nom_propose() -> String {
    format!("razer-rust-sauvegarde-{}.json", maintenant_utc().1)
}

/// Nom du fichier seul (sans dossier), pour les messages.
pub fn nom_fichier(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

/// Date et heure UTC du moment : (« AAAA-MM-JJ HH:MM UTC », « AAAAMMJJ »).
fn maintenant_utc() -> (String, String) {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    date_depuis_secs(secs)
}

/// Convertit des secondes depuis le 1er janvier 1970 en date UTC lisible (algorithme de
/// Howard Hinnant, sans dépendance ni appel système).
fn date_depuis_secs(secs: u64) -> (String, String) {
    let jours = (secs / 86_400) as i64;
    let reste = secs % 86_400;
    let (h, m) = (reste / 3600, (reste % 3600) / 60);
    let z = jours + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y0 = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mois = if mp < 10 { mp + 3 } else { mp - 9 };
    let an = if mois <= 2 { y0 + 1 } else { y0 };
    (format!("{an:04}-{mois:02}-{d:02} {h:02}:{m:02} UTC"), format!("{an:04}{mois:02}{d:02}"))
}

/// Dossier des données de l'application (%APPDATA%\RazerRust, lu à chaque appel).
fn dossier_donnees() -> PathBuf {
    profiles::app_dir()
}

// ---- Lecture et vérification d'un fichier de sauvegarde ----

/// Lit et vérifie un fichier de sauvegarde. Renvoie son résumé et son contenu prêt à être appliqué.
pub fn lire(path: &Path) -> Result<(Contenu, Bundle), String> {
    let meta = fs::metadata(path).map_err(|e| format!("impossible de lire le fichier ({e})"))?;
    if !meta.is_file() {
        return Err("ce n'est pas un fichier.".to_string());
    }
    if meta.len() > MAX_SIZE {
        return Err(format!(
            "fichier trop volumineux ({} Mo maximum) : ce n'est pas une sauvegarde Razer-Rust.",
            MAX_SIZE / (1024 * 1024)
        ));
    }
    let texte = fs::read_to_string(path).map_err(|e| format!("impossible de lire le fichier ({e})"))?;
    let bundle: Bundle = serde_json::from_str(&texte)
        .map_err(|_| "ce fichier n'est pas une sauvegarde Razer-Rust valide.".to_string())?;
    valider(&bundle)
}

/// Vérifie l'en-tête et chaque fichier d'une sauvegarde ; renvoie le résumé et la sauvegarde.
fn valider(bundle: &Bundle) -> Result<(Contenu, Bundle), String> {
    if bundle.application != APPLICATION || bundle.kind != TYPE {
        return Err("ce fichier n'est pas une sauvegarde Razer-Rust.".to_string());
    }
    if bundle.version == 0 {
        return Err("sauvegarde invalide (version 0).".to_string());
    }
    if bundle.version > VERSION {
        return Err(format!(
            "cette sauvegarde vient d'une version plus récente de Razer-Rust (format {}, cette version lit le format {VERSION}) : mettez Razer-Rust à jour.",
            bundle.version
        ));
    }
    if bundle.fichiers.is_empty() {
        return Err("cette sauvegarde est vide.".to_string());
    }
    let mut contenu = Contenu::default();
    for (nom, valeur) in &bundle.fichiers {
        compter_fichier(nom, valeur, &mut contenu)?;
    }
    if contenu.est_vide() {
        return Err("cette sauvegarde ne contient aucune donnée.".to_string());
    }
    Ok((contenu, bundle.clone()))
}

/// Vérifie un fichier de la sauvegarde et ajoute ce qu'il contient au résumé.
fn compter_fichier(nom: &str, valeur: &Value, contenu: &mut Contenu) -> Result<(), String> {
    if !valeur.is_object() {
        return Err(format!("« {nom} » n'est pas valide (objet JSON attendu)."));
    }
    let texte = valeur.to_string();
    match nom {
        "settings.json" => {
            let devices = desired::depuis_texte(&texte).ok_or_else(|| "« settings.json » n'est pas valide.".to_string())?;
            contenu.reglages = devices.len();
        }
        "piles.json" => {
            let book: PileBook =
                serde_json::from_str(&texte).map_err(|_| "« piles.json » n'est pas valide.".to_string())?;
            contenu.piles = book.capacites();
        }
        "mouse_hold.json" => {
            let hold: HoldCfg =
                serde_json::from_str(&texte).map_err(|_| "« mouse_hold.json » n'est pas valide.".to_string())?;
            contenu.appui_long = hold.bindings.len();
        }
        "rgb_profiles.json" => {
            let rgb: RgbFile =
                serde_json::from_str(&texte).map_err(|_| "« rgb_profiles.json » n'est pas valide.".to_string())?;
            contenu.profils_rgb = rgb.profiles.len();
        }
        "macros.json" => {
            let liste = macros::depuis_texte(&texte).ok_or_else(|| "« macros.json » n'est pas valide.".to_string())?;
            // Les noms doivent être utilisables tels quels par l'application.
            if liste.iter().any(|m| macros::valid_name(&m.name).is_err()) {
                return Err("« macros.json » contient un nom de macro interdit.".to_string());
            }
            contenu.macros = liste.len();
        }
        _ => match pid_de_profil(nom) {
            Some(pid) => {
                let liste = profiles::depuis_texte(&texte)
                    .ok_or_else(|| format!("« {nom} » n'est pas valide (profils illisibles)."))?;
                if liste.iter().any(|p| profiles::valid_name(&p.name).is_err() || p.name != p.name.trim()) {
                    return Err(format!("« {nom} » contient un nom de profil interdit."));
                }
                contenu.profils.push((pid, liste.len()));
            }
            None => return Err(format!("fichier inconnu dans la sauvegarde : « {nom} ».")),
        },
    }
    Ok(())
}

/// PID d'un fichier `profiles/<pid en hexadécimal, 4 chiffres>.json`, ou None pour tout autre nom.
fn pid_de_profil(nom: &str) -> Option<u16> {
    let base = nom.strip_prefix("profiles/")?.strip_suffix(".json")?;
    if base.len() != 4 || !base.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(base, 16).ok()
}

// ---- Export ----

/// Rassemble les fichiers présents dans `depuis` (ceux qui existent et sont valides ; un fichier
/// absent ou abîmé est simplement ignoré, comme au démarrage de l'application).
fn collecter_depuis(depuis: &Path) -> (BTreeMap<String, Value>, Contenu) {
    let mut fichiers = BTreeMap::new();
    let mut contenu = Contenu::default();
    for nom in FICHIERS {
        let Ok(texte) = fs::read_to_string(depuis.join(nom)) else { continue };
        let Ok(valeur) = serde_json::from_str::<Value>(&texte) else { continue };
        if compter_fichier(nom, &valeur, &mut contenu).is_ok() {
            fichiers.insert(nom.to_string(), valeur);
        }
    }
    // Profils de réglages : un fichier par appareil, liste dynamique du dossier « profiles ».
    if let Ok(entries) = fs::read_dir(depuis.join("profiles")) {
        for entry in entries.flatten() {
            let nom_fichier = entry.file_name();
            let Some(nom_fichier) = nom_fichier.to_str() else { continue };
            let cle = format!("profiles/{nom_fichier}");
            if pid_de_profil(&cle).is_none() {
                continue;
            }
            let Ok(texte) = fs::read_to_string(entry.path()) else { continue };
            let Ok(valeur) = serde_json::from_str::<Value>(&texte) else { continue };
            if compter_fichier(&cle, &valeur, &mut contenu).is_ok() {
                fichiers.insert(cle, valeur);
            }
        }
    }
    (fichiers, contenu)
}

/// Ce qui est enregistré sur cet ordinateur, pour le résumé de la page « Sauvegarde » (lecture seule).
pub fn resume_local() -> Contenu {
    collecter_depuis(&dossier_donnees()).1
}

/// Écrit toutes les données de Razer-Rust dans un seul fichier de sauvegarde.
/// Renvoie le résumé de ce qui a été exporté ; refuse s'il n'y a rien à exporter.
pub fn exporter(path: &Path) -> Result<Contenu, String> {
    exporter_depuis(&dossier_donnees(), path)
}

fn exporter_depuis(depuis: &Path, path: &Path) -> Result<Contenu, String> {
    let (fichiers, contenu) = collecter_depuis(depuis);
    if contenu.est_vide() {
        return Err("rien n'est encore enregistré (ni profil, ni réglage, ni macro).".to_string());
    }
    let (date, _) = maintenant_utc();
    let bundle = Bundle {
        application: APPLICATION.to_string(),
        kind: TYPE.to_string(),
        version: VERSION,
        date,
        fichiers,
    };
    let texte = serde_json::to_string_pretty(&bundle).map_err(|e| format!("écriture impossible ({e})"))?;
    fs::write(path, texte).map_err(|e| format!("impossible d'écrire {} ({e})", path.display()))?;
    Ok(contenu)
}

// ---- Import ----

/// Applique une sauvegarde vérifiée : chaque fichier qu'elle contient remplace celui de cet
/// ordinateur ; les fichiers absents de la sauvegarde ne sont pas modifiés.
pub fn appliquer(bundle: &Bundle) -> Result<(), String> {
    appliquer_dans(&dossier_donnees(), bundle)
}

fn appliquer_dans(dossier: &Path, bundle: &Bundle) -> Result<(), String> {
    fs::create_dir_all(dossier).map_err(|e| format!("impossible de créer {} ({e})", dossier.display()))?;
    for (nom, valeur) in &bundle.fichiers {
        // Le nom a déjà été vérifié par `valider` : fichier connu ou « profiles/<4 chiffres>.json ».
        let (sous_dossier, fichier) = match nom.strip_prefix("profiles/") {
            Some(f) if pid_de_profil(nom).is_some() => (Some("profiles"), f),
            _ if FICHIERS.contains(&nom.as_str()) => (None, nom.as_str()),
            _ => return Err(format!("fichier inconnu dans la sauvegarde : « {nom} ».")),
        };
        let cible = match sous_dossier {
            Some(sd) => {
                let d = dossier.join(sd);
                fs::create_dir_all(&d).map_err(|e| format!("impossible de créer {} ({e})", d.display()))?;
                d.join(fichier)
            }
            None => dossier.join(fichier),
        };
        let texte = serde_json::to_string_pretty(valeur).map_err(|e| format!("écriture impossible ({e})"))?;
        fs::write(&cible, texte).map_err(|e| format!("impossible d'écrire {} ({e})", cible.display()))?;
    }
    Ok(())
}

// ---- Dialogues Windows (choisir le fichier) ----

/// Ouvre la boîte de dialogue Windows « Enregistrer sous » pour choisir où exporter la
/// sauvegarde (nom proposé : razer-rust-sauvegarde-AAAAMMJJ.json). None si l'utilisateur annule.
#[cfg(windows)]
pub fn pick_export_path() -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetSaveFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_NODEREFERENCELINKS, OFN_OVERWRITEPROMPT,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let filter: Vec<u16> = "Sauvegarde Razer-Rust (*.json)\0*.json\0Tous les fichiers (*.*)\0*.*\0\0".encode_utf16().collect();
    let title: Vec<u16> = "Exporter les réglages de Razer-Rust\0".encode_utf16().collect();
    let def_ext: Vec<u16> = "json\0".encode_utf16().collect();
    let mut buf = vec![0u16; 4096];
    let propose = nom_propose();
    for (i, c) in propose.encode_utf16().enumerate() {
        if i + 1 < buf.len() {
            buf[i] = c;
        }
    }
    unsafe {
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = std::ptr::null_mut();
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.lpstrDefExt = def_ext.as_ptr();
        ofn.Flags = OFN_EXPLORER
            | OFN_OVERWRITEPROMPT
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_NODEREFERENCELINKS;
        if GetSaveFileNameW(&mut ofn) == 0 {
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
pub fn pick_export_path() -> Option<String> {
    None
}

/// Ouvre la boîte de dialogue Windows « Ouvrir » pour choisir un fichier de sauvegarde à importer.
/// None si l'utilisateur annule.
#[cfg(windows)]
pub fn pick_import_path() -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_NODEREFERENCELINKS,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let filter: Vec<u16> = "Sauvegarde Razer-Rust (*.json)\0*.json\0Tous les fichiers (*.*)\0*.*\0\0".encode_utf16().collect();
    let title: Vec<u16> = "Importer une sauvegarde Razer-Rust\0".encode_utf16().collect();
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
pub fn pick_import_path() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dossier temporaire propre au test (sous %TEMP%, supprimé à la fin).
    fn dossier_test(nom: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("razer-rust-test-backup-{}-{nom}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Jeu de données complet, tel que l'application l'écrit sur le disque.
    fn ecrire_donnees(d: &Path) {
        fs::create_dir_all(d.join("profiles")).unwrap();
        fs::write(
            d.join("settings.json"),
            r#"{"devices":{"00b9":{"brightness":127,"dpi":[800,800]},"0257":{"brightness":255}}}"#,
        )
        .unwrap();
        fs::write(
            d.join("piles.json"),
            r#"{"mice":{"00b9":{"capacity_mah":2450,"changed_at":1700000000,"used_secs":3600.0}}}"#,
        )
        .unwrap();
        fs::write(
            d.join("mouse_hold.json"),
            r#"{"threshold_ms":450,"bindings":{"4":{"type":"next_track"},"5":{"type":"macro","value":"bonjour"}}}"#,
        )
        .unwrap();
        fs::write(
            d.join("rgb_profiles.json"),
            r#"{"enabled":true,"auto":true,"profiles":[{"name":"valorant","exe":"VALORANT.exe","dir":"","keys":[{"scan":29,"rgb":[255,0,0]}]},{"name":"lol","exe":"LeagueClientUx.exe","dir":"","keys":[]}]}"#,
        )
        .unwrap();
        fs::write(
            d.join("macros.json"),
            r#"{"macros":[{"name":"bonjour","hotkey":64,"events":[{"dt":0,"scan":48,"ext":false,"down":true},{"dt":50,"scan":48,"ext":false,"down":false}]}]}"#,
        )
        .unwrap();
        fs::write(
            d.join("profiles").join("00b9.json"),
            r#"{"profiles":[{"name":"Bureau","dpi_x":800,"dpi_y":800},{"name":"Jeu","dpi_x":1600,"dpi_y":1600}],"last":"Bureau"}"#,
        )
        .unwrap();
        fs::write(d.join("profiles").join("0257.json"), r#"{"profiles":[],"last":null}"#).unwrap();
    }

    #[test]
    fn date_utc_lisible() {
        assert_eq!(date_depuis_secs(0), ("1970-01-01 00:00 UTC".to_string(), "19700101".to_string()));
        // 30 décembre 2026, 19:45 UTC.
        let secs = 20_817 * 86_400 + 19 * 3600 + 45 * 60;
        assert_eq!(date_depuis_secs(secs), ("2026-12-30 19:45 UTC".to_string(), "20261230".to_string()));
        // 29 février d'une année bissextile (2024-02-29 = 19 782 jours après 1970-01-01).
        assert_eq!(date_depuis_secs(19_782 * 86_400).0, "2024-02-29 00:00 UTC");
    }

    #[test]
    fn noms_de_fichiers_de_profils() {
        assert_eq!(pid_de_profil("profiles/00b9.json"), Some(0x00B9));
        assert_eq!(pid_de_profil("profiles/0257.json"), Some(0x0257));
        assert_eq!(pid_de_profil("profiles/7777.json"), Some(0x7777));
        assert_eq!(pid_de_profil("profiles/../evil.json"), None);
        assert_eq!(pid_de_profil("profiles/00b9.JSON"), None);
        assert_eq!(pid_de_profil("profiles/00b.json"), None);
        assert_eq!(pid_de_profil("profiles/00b9.json.bak"), None);
        assert_eq!(pid_de_profil("profiles\\00b9.json"), None);
        assert_eq!(pid_de_profil("piles.json"), None);
        assert!(nom_propose().starts_with("razer-rust-sauvegarde-") && nom_propose().ends_with(".json"));
    }

    #[test]
    fn export_puis_import_restaure_tout_et_remplace_seulement_ce_qui_est_present() {
        let src = dossier_test("src");
        let dst = dossier_test("dst");
        let fichier = src.join("sauvegarde.json");
        ecrire_donnees(&src);
        // Un fichier sans rapport dans le dossier source n'est pas repris.
        fs::write(src.join("autre.txt"), "x").unwrap();

        let contenu = exporter_depuis(&src, &fichier).expect("export");
        assert_eq!(contenu.profils, vec![(0x00B9, 2), (0x0257, 0)]);
        assert_eq!(contenu.macros, 1);
        assert_eq!(contenu.profils_rgb, 2);
        assert_eq!(contenu.piles, vec![(0x00B9, 2450)]);
        assert_eq!(contenu.reglages, 2);
        assert_eq!(contenu.appui_long, 2);
        assert!(!contenu.est_vide());
        let resume = contenu.resume().join(" | ");
        assert!(resume.contains("2 profils de réglages"), "{resume}");
        assert!(resume.contains("2450 mAh"), "{resume}");
        assert!(resume.contains("2 raccourcis"), "{resume}");

        // Le fichier est du JSON lisible, signé et versionné.
        let texte = fs::read_to_string(&fichier).unwrap();
        let brut: Value = serde_json::from_str(&texte).unwrap();
        assert_eq!(brut["application"], "razer-rust");
        assert_eq!(brut["type"], "sauvegarde");
        assert_eq!(brut["version"], 1);
        assert!(brut["date"].as_str().unwrap().ends_with(" UTC"));
        assert!(!brut["fichiers"].as_object().unwrap().contains_key("autre.txt"));

        // Sur l'ordinateur d'arrivée : un fichier d'un autre appareil et une donnée sans rapport.
        fs::create_dir_all(dst.join("profiles")).unwrap();
        fs::write(dst.join("profiles").join("1234.json"), r#"{"profiles":[{"name":"Autre"}],"last":"Autre"}"#).unwrap();
        fs::write(dst.join("settings.json"), r#"{"devices":{"00b9":{"brightness":1}}}"#).unwrap();

        let (relu, bundle) = lire(&fichier).expect("lecture");
        assert_eq!(relu, contenu);
        appliquer_dans(&dst, &bundle).expect("application");

        // Tout ce qui est dans la sauvegarde a remplacé les fichiers de l'ordinateur.
        let meme = |nom: &str| {
            let a: Value = serde_json::from_str(&fs::read_to_string(src.join(nom)).unwrap()).unwrap();
            let b: Value = serde_json::from_str(&fs::read_to_string(dst.join(nom)).unwrap()).unwrap();
            assert_eq!(a, b, "{nom}");
        };
        for nom in FICHIERS {
            meme(nom);
        }
        meme("profiles/00b9.json");
        meme("profiles/0257.json");
        // Ce qui n'est pas dans la sauvegarde reste intact.
        assert!(fs::read_to_string(dst.join("profiles").join("1234.json")).unwrap().contains("Autre"));
        // Une deuxième application ne change rien (idempotent).
        let (_, relu2) = lire(&fichier).unwrap();
        appliquer_dans(&dst, &relu2).unwrap();
        meme("piles.json");
        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn export_refuse_quand_rien_n_est_enregistre() {
        let vide = dossier_test("vide");
        let err = exporter_depuis(&vide, &vide.join("x.json")).unwrap_err();
        assert!(err.contains("rien n'est encore enregistré"), "{err}");
        assert!(!vide.join("x.json").exists());
        let _ = fs::remove_dir_all(&vide);
    }

    #[test]
    fn un_fichier_qui_n_est_pas_une_sauvegarde_est_refuse() {
        let d = dossier_test("refus");
        let ecrire = |nom: &str, texte: &str| {
            let p = d.join(nom);
            fs::write(&p, texte).unwrap();
            p
        };
        // Pas du JSON, JSON quelconque, autre application, autre type.
        assert!(lire(&ecrire("a.json", "pas du json")).is_err());
        assert!(lire(&ecrire("b.json", "{\"bonjour\": 1}")).is_err());
        assert!(lire(&ecrire("c.json", r#"{"application":"autre","type":"sauvegarde","version":1,"fichiers":{"piles.json":{}}}"#)).is_err());
        assert!(lire(&ecrire("d.json", r#"{"application":"razer-rust","type":"profil","version":1,"fichiers":{"piles.json":{}}}"#)).is_err());
        // Clé inconnue à la racine.
        assert!(lire(&ecrire("e.json", r#"{"application":"razer-rust","type":"sauvegarde","version":1,"fichiers":{"piles.json":{}},"extra":1}"#)).is_err());
        // Version future, version nulle.
        let futur = r#"{"application":"razer-rust","type":"sauvegarde","version":2,"fichiers":{"piles.json":{}}}"#;
        assert!(lire(&ecrire("f.json", futur)).unwrap_err().contains("plus récente"));
        assert!(lire(&ecrire("g.json", r#"{"application":"razer-rust","type":"sauvegarde","version":0,"fichiers":{"piles.json":{}}}"#)).is_err());
        // Sauvegarde vide, ou sans aucune donnée.
        assert!(lire(&ecrire("h.json", r#"{"application":"razer-rust","type":"sauvegarde","version":1,"fichiers":{}}"#)).unwrap_err().contains("vide"));
        assert!(lire(&ecrire("i.json", r#"{"application":"razer-rust","type":"sauvegarde","version":1,"fichiers":{"piles.json":{},"profiles/00b9.json":{"profiles":[]}}}"#)).unwrap_err().contains("aucune donnée"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn fichiers_inconnus_ou_invalides_refuses() {
        let d = dossier_test("invalide");
        let lire_texte = |texte: &str| {
            let p = d.join("s.json");
            fs::write(&p, texte).unwrap();
            lire(&p)
        };
        let enveloppe = |fichiers: &str| {
            format!(r#"{{"application":"razer-rust","type":"sauvegarde","version":1,"fichiers":{{{fichiers}}}}}"#)
        };
        // Fichier inconnu, chemin détourné, profil hors du dossier profiles.
        for nom in ["inconnu.json", "profiles/../../evil.json", "profiles/00b9.txt", "profiles/12345.json", "autre/00b9.json"] {
            let t = enveloppe(&format!(r#""{nom}":{{"a":1}},"piles.json":{{"mice":{{"00b9":{{"capacity_mah":2000}}}}}}"#));
            assert!(lire_texte(&t).unwrap_err().contains("inconnu"), "{nom}");
        }
        // Mauvais type de valeur ou structure invalide pour un fichier connu.
        assert!(lire_texte(&enveloppe(r#""piles.json":[]"#)).is_err());
        assert!(lire_texte(&enveloppe(r#""piles.json":{"mice":42}"#)).is_err());
        assert!(lire_texte(&enveloppe(r#""settings.json":{"devices":42}"#)).is_err());
        assert!(lire_texte(&enveloppe(r#""mouse_hold.json":{"bindings":{"4":{"type":"inconnu"}}}"#)).is_err());
        assert!(lire_texte(&enveloppe(r#""macros.json":{"macros":[{"name":"","events":[]}]}"#)).is_err());
        assert!(lire_texte(&enveloppe(r#""profiles/00b9.json":{"profiles":[{"name":"a/b"}]}"#)).is_err());
        assert!(lire_texte(&enveloppe(r#""profiles/00b9.json":{"profiles":"non"}"#)).is_err());
        // Un fichier trop volumineux est refusé sans être interprété.
        let gros = d.join("gros.json");
        fs::write(&gros, vec![b' '; (MAX_SIZE + 1) as usize]).unwrap();
        assert!(lire(&gros).unwrap_err().contains("trop volumineux"));
        let _ = fs::remove_dir_all(&d);
    }
}
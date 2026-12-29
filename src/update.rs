//! Mise à jour depuis l'application : interroge la dernière Release GitHub du dépôt
//! (`releases/latest`), compare la version à celle de l'exécutable et télécharge l'installateur
//! (ou, à défaut, l'exécutable portable) avec WinHTTP. Aucune dépendance externe.

use std::path::{Path, PathBuf};

/// Dépôt GitHub qui héberge les Releases.
pub const REPO: &str = "TSENayrode/razer-rust";
/// Version de l'exécutable en cours d'exécution (lue dans Cargo.toml à la compilation).
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Informations utiles d'une Release GitHub.
#[derive(Clone, Debug)]
pub struct ReleaseInfo {
    /// Version sans le « v » initial (ex. « 0.2.1 »).
    pub version: String,
    /// Étiquette de la Release (ex. « v0.2.1 »).
    pub tag: String,
    /// Page web de la Release.
    pub html_url: String,
    /// Notes de version (Markdown brut).
    pub notes: String,
    /// Installateur Windows (préféré pour la mise à jour).
    pub installer: Option<(String, String)>,
    /// Exécutable portable, archive .zip (utilisé si aucun installateur n'est publié).
    pub portable: Option<(String, String)>,
}

impl ReleaseInfo {
    /// Fichier à télécharger pour se mettre à jour : l'installateur d'abord, sinon le portable.
    pub fn preferred(&self) -> Option<&(String, String)> {
        self.installer.as_ref().or(self.portable.as_ref())
    }
}

/// Résultat d'une vérification réussie.
#[derive(Clone, Debug)]
pub enum CheckOutcome {
    /// Une version strictement plus récente est publiée.
    Newer(ReleaseInfo),
    /// L'application est à jour ; contient l'étiquette de la dernière Release (ex. « v0.4.0 »).
    UpToDate(String),
}

/// État de la vérification / du téléchargement, affiché dans le pied de la barre latérale.
#[derive(Clone, Debug)]
pub enum UpdateState {
    /// Vérification automatique du démarrage échouée (hors ligne…) : rien d'alarmant, le bouton
    /// « Vérifier les mises à jour » reste disponible.
    Idle,
    /// Vérification en cours (au démarrage ou demandée à la main).
    Checking,
    /// L'application est à jour (étiquette de la dernière Release).
    UpToDate(String),
    /// Une version plus récente est publiée.
    Available(ReleaseInfo),
    /// Le fichier est en cours de téléchargement.
    Downloading(ReleaseInfo),
    /// Le fichier a été lancé et l'application se ferme pour laisser l'installateur la remplacer.
    Launched(PathBuf),
    /// Échec de la vérification manuelle ou du téléchargement (message court).
    Failed(String),
}

fn parse_version(v: &str) -> (u32, u32, u32) {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let mut it = v
        .split(['.', '-', '+'])
        .map(|s| s.trim().parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// Vrai si `remote` est une version strictement plus récente que `local` (comparaison X.Y.Z).
pub fn is_newer(remote: &str, local: &str) -> bool {
    parse_version(remote) > parse_version(local)
}

// ---- WinHTTP ----

#[cfg(windows)]
mod http {
    use std::ffi::c_void;
    use std::ptr;
    use windows_sys::Win32::Networking::WinHttp::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Requête GET HTTPS simple ; renvoie (code HTTP, corps). `max` borne la taille lue.
    pub fn get(url: &str, headers: &str, max: usize) -> Result<(u32, Vec<u8>), String> {
        let rest = url
            .strip_prefix("https://")
            .ok_or_else(|| "adresse non sécurisée refusée".to_string())?;
        let (host, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let agent = wide("razer-rust");
        let host_w = wide(host);
        let path_w = wide(path);
        let verb_w = wide("GET");
        let headers_w = wide(headers);
        unsafe {
            let session = WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            );
            if session.is_null() {
                return Err("WinHTTP indisponible".into());
            }
            // Échec rapide quand le PC est hors ligne : la vérification ne doit jamais bloquer.
            WinHttpSetTimeouts(session, 4000, 5000, 8000, 12000);
            let result = (|| -> Result<(u32, Vec<u8>), String> {
                let conn = WinHttpConnect(session, host_w.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0);
                if conn.is_null() {
                    return Err("connexion impossible".into());
                }
                let req = WinHttpOpenRequest(
                    conn,
                    verb_w.as_ptr(),
                    path_w.as_ptr(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    WINHTTP_FLAG_SECURE,
                );
                let out = (|| -> Result<(u32, Vec<u8>), String> {
                    if req.is_null() {
                        return Err("requête impossible".into());
                    }
                    // GitHub redirige les fichiers de Release vers un autre domaine : suivre.
                    let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
                    WinHttpSetOption(
                        req as *const c_void,
                        WINHTTP_OPTION_REDIRECT_POLICY,
                        &policy as *const u32 as *const c_void,
                        std::mem::size_of::<u32>() as u32,
                    );
                    let ok = WinHttpSendRequest(req, headers_w.as_ptr(), u32::MAX, ptr::null(), 0, 0, 0);
                    if ok == 0 {
                        return Err("envoi de la requête impossible".into());
                    }
                    if WinHttpReceiveResponse(req, ptr::null_mut()) == 0 {
                        return Err("pas de réponse du serveur".into());
                    }
                    let mut status: u32 = 0;
                    let mut len = std::mem::size_of::<u32>() as u32;
                    WinHttpQueryHeaders(
                        req,
                        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                        ptr::null(),
                        &mut status as *mut u32 as *mut c_void,
                        &mut len,
                        ptr::null_mut(),
                    );
                    let mut body: Vec<u8> = Vec::new();
                    loop {
                        let mut avail: u32 = 0;
                        if WinHttpQueryDataAvailable(req, &mut avail) == 0 {
                            return Err("lecture interrompue".into());
                        }
                        if avail == 0 {
                            break;
                        }
                        let take = (avail as usize).min(64 * 1024);
                        let start = body.len();
                        body.resize(start + take, 0);
                        let mut read: u32 = 0;
                        if WinHttpReadData(req, body[start..].as_mut_ptr() as *mut c_void, take as u32, &mut read) == 0 {
                            return Err("lecture interrompue".into());
                        }
                        body.truncate(start + read as usize);
                        if body.len() > max {
                            return Err("fichier trop volumineux".into());
                        }
                    }
                    Ok((status, body))
                })();
                WinHttpCloseHandle(req);
                WinHttpCloseHandle(conn);
                out
            })();
            WinHttpCloseHandle(session);
            result
        }
    }
}

/// Requête GET HTTPS ; renvoie le code HTTP et le corps.
fn http_get(url: &str, accept: &str, max: usize) -> Result<(u32, Vec<u8>), String> {
    let headers = format!(
        "User-Agent: razer-rust/{CURRENT}\r\nAccept: {accept}\r\nX-GitHub-Api-Version: 2022-11-28\r\n"
    );
    #[cfg(windows)]
    {
        http::get(url, &headers, max)
    }
    #[cfg(not(windows))]
    {
        let _ = (url, headers, max);
        Err("mise à jour disponible uniquement sous Windows".into())
    }
}

/// Interroge la dernière Release publiée. `Ok(None)` s'il n'existe encore aucune Release.
pub fn latest() -> Result<Option<ReleaseInfo>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let (status, body) = http_get(&url, "application/vnd.github+json", 2 * 1024 * 1024)?;
    if status == 404 {
        return Ok(None);
    }
    if status != 200 {
        return Err(format!("GitHub a répondu HTTP {status}"));
    }
    let v: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("réponse GitHub illisible ({e})"))?;
    let tag = v.get("tag_name").and_then(|t| t.as_str()).unwrap_or("").to_string();
    if tag.is_empty() {
        return Ok(None);
    }
    let mut info = ReleaseInfo {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        tag,
        html_url: v.get("html_url").and_then(|t| t.as_str()).unwrap_or("").to_string(),
        notes: v.get("body").and_then(|t| t.as_str()).unwrap_or("").to_string(),
        installer: None,
        portable: None,
    };
    if let Some(assets) = v.get("assets").and_then(|a| a.as_array()) {
        for a in assets {
            let name = a.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            let url = a.get("browser_download_url").and_then(|n| n.as_str()).unwrap_or("").to_string();
            if name.is_empty() || url.is_empty() {
                continue;
            }
            let lower = name.to_lowercase();
            if lower.ends_with("-setup.exe") || lower.ends_with("installer.exe") || lower.ends_with("_setup.exe") {
                info.installer.get_or_insert((name, url));
            } else if lower.contains("portable") && (lower.ends_with(".zip") || lower.ends_with(".exe")) {
                info.portable.get_or_insert((name, url));
            }
        }
    }
    Ok(Some(info))
}

/// Dossier où sont déposés les fichiers téléchargés.
pub fn download_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("RazerRust").join("updates")
}

/// Télécharge le fichier choisi de la Release dans [`download_dir`].
pub fn download(info: &ReleaseInfo) -> Result<PathBuf, String> {
    let (name, url) = info
        .preferred()
        .ok_or_else(|| "aucun fichier à télécharger dans la Release".to_string())?;
    // Nom de fichier sûr : on ne garde que le dernier segment.
    let safe: String = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("razer-rust-update.exe")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let dir = download_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("dossier de téléchargement inaccessible ({e})"))?;
    let path = dir.join(&safe);
    let (status, body) = http_get(url, "application/octet-stream", 160 * 1024 * 1024)?;
    if status != 200 {
        return Err(format!("téléchargement refusé (HTTP {status})"));
    }
    if body.len() < 10_000 {
        return Err("fichier téléchargé incomplet".into());
    }
    std::fs::write(&path, &body).map_err(|e| format!("écriture impossible ({e})"))?;
    // Ménage : les installateurs des mises à jour précédentes n'ont plus lieu d'être.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let old = e.path();
            if old.is_file() && old != path {
                let _ = std::fs::remove_file(&old);
            }
        }
    }
    Ok(path)
}

/// Lance l'installateur téléchargé en mode silencieux : il remplace l'ancienne version et
/// relance Razer-Rust. `Err` si le lancement échoue ou si l'installation est refusée/annulée.
pub fn run(path: &Path) -> Result<(), String> {
    // Installation silencieuse : l'installateur remplace l'ancienne version dans son dossier
    // (même identifiant d'application), sans assistant ni question, puis relance Razer-Rust
    // (voir [Run] « skipifnotsilent » dans installer\razer-rust.iss). Seule la demande
    // d'autorisation de Windows (UAC) peut s'afficher.
    let mut child = std::process::Command::new(path)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .spawn()
        .map_err(|e| format!("lancement impossible ({e})"))?;
    // Si l'utilisateur refuse l'autorisation administrateur, l'installateur s'arrête presque
    // aussitôt sans rien changer : on le détecte pour garder Razer-Rust ouvert et expliquer.
    for _ in 0..18 {
        std::thread::sleep(std::time::Duration::from_millis(150));
        match child.try_wait() {
            Ok(Some(_)) => {
                return Err("installation refusée ou annulée (autorisation administrateur nécessaire)".into());
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }
    Ok(())
}

/// Vérification complète : nouvelle version disponible, ou application déjà à jour.
pub fn check() -> Result<CheckOutcome, String> {
    match latest()? {
        Some(info) if is_newer(&info.version, CURRENT) => Ok(CheckOutcome::Newer(info)),
        Some(info) => Ok(CheckOutcome::UpToDate(info.tag)),
        // Dépôt sans aucune Release : rien de plus récent que l'application en cours.
        None => Ok(CheckOutcome::UpToDate(format!("v{CURRENT}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("0.2.1", "0.2.0"));
        assert!(is_newer("v0.3.0", "0.2.9"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("v0.1.9", "0.2.0"));
        assert_eq!(parse_version("v0.2.10"), (0, 2, 10));
    }

    /// Test réseau, ignoré par défaut : interroge la vraie Release du dépôt et télécharge
    /// l'installateur (puis l'efface). À lancer avec : `cargo test --release -- --ignored --nocapture`
    #[test]
    #[ignore = "accès réseau vers GitHub"]
    fn release_reelle_et_telechargement() {
        let info = latest().expect("Release introuvable").expect("aucune Release publiée");
        assert!(!info.version.is_empty());
        assert!(info.installer.is_some(), "installateur absent de la Release");
        assert!(info.portable.is_some(), "archive portable absente de la Release");
        let path = download(&info).expect("téléchargement de l'installateur");
        let len = std::fs::metadata(&path).expect("fichier téléchargé").len();
        assert!(len > 1_000_000, "installateur trop petit ({len} octets)");
        eprintln!("installateur téléchargé : {} ({len} octets)", path.display());
        let _ = std::fs::remove_file(&path);
    }
}
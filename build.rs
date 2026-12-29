//! Incorpore l'icône de l'application dans l'exécutable Windows (Explorateur, barre des tâches, raccourcis).
//!
//! - toolchain GNU : `windres` (fourni avec MinGW) transforme `icon.rc` en objet COFF lié à l'exe ;
//! - toolchain MSVC : `rc.exe` produit un `.res` que le linker accepte directement. Il n'est pas
//!   toujours dans le PATH (hors « Invite de commandes développeur ») : on essaie aussi celui des
//!   Windows SDK installés.
//! Si aucun outil ne fonctionne, la compilation continue simplement sans icône de ressource :
//! la fenêtre et l'installateur ont toujours la leur.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let ico = manifest.join("assets").join("icon.ico");
    if !ico.is_file() {
        return;
    }
    // Fichier de ressources minimal : une icône, identifiée par 1 (la première de l'exe).
    let rc = out.join("icon.rc");
    // Les antislashs d'un chemin Windows doivent être doublés dans un fichier .rc.
    let rc_path = ico.display().to_string().replace('\\', "\\\\");
    let rc_text = format!("1 ICON \"{rc_path}\"\n");
    if std::fs::write(&rc, rc_text).is_err() {
        return;
    }
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let linked = if env == "msvc" {
        let res = out.join("icon.res");
        let done = rc_candidates().into_iter().any(|exe| {
            run(Command::new(&exe).args(["/nologo", "/fo"]).arg(&res).arg(&rc)) && res.is_file()
        });
        if done { Some(res) } else { None }
    } else {
        let obj = out.join("icon.o");
        let done = run(
            Command::new("windres")
                .arg("--input")
                .arg(&rc)
                .arg("--output")
                .arg(&obj)
                .arg("--output-format=coff"),
        );
        if done { Some(obj) } else { None }
    };
    match linked {
        Some(obj) => println!("cargo:rustc-link-arg={}", obj.display()),
        None => println!(
            "cargo:warning=outil de ressources (rc.exe / windres) introuvable ou en échec : l'exécutable sera compilé sans icône de ressource"
        ),
    }
}

/// Outils de ressources à essayer, dans l'ordre : `rc.exe` du PATH (toolchain MSVC), puis
/// `rc.exe` des Windows SDK installés (versions les plus récentes d'abord).
fn rc_candidates() -> Vec<PathBuf> {
    let mut found = vec![PathBuf::from("rc.exe")];
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        let Ok(pf) = std::env::var(var) else { continue };
        let bin = Path::new(&pf).join("Windows Kits").join("10").join("bin");
        let Ok(entries) = std::fs::read_dir(&bin) else { continue };
        let mut sdks: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path().join("x64").join("rc.exe"))
            .filter(|p| p.is_file())
            .collect();
        // Les noms de dossier sont des versions (10.0.26100.0…) : tri puis ordre décroissant.
        sdks.sort();
        sdks.reverse();
        found.extend(sdks);
    }
    found
}

/// Lance un outil de ressources ; renvoie vrai s'il a réussi.
fn run(cmd: &mut Command) -> bool {
    match cmd.status() {
        Ok(s) => s.success(),
        Err(_) => false,
    }
}
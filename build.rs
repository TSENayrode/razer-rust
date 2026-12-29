//! Incorpore l'icône de l'application dans l'exécutable Windows (Explorateur, barre des tâches, raccourcis).
//!
//! - toolchain GNU : `windres` (fourni avec MinGW) transforme `build/icon.rc` en objet COFF lié à l'exe ;
//! - toolchain MSVC : `rc.exe` (Windows SDK) produit un `.res` que le linker accepte directement.
//! Si l'outil est introuvable, la compilation continue simplement sans icône de ressource :
//! la fenêtre et l'installateur ont toujours la leur.

use std::path::PathBuf;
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
    if env == "msvc" {
        let res = out.join("icon.res");
        if run(Command::new("rc").args(["/nologo", "/fo"]).arg(&res).arg(&rc)) {
            println!("cargo:rustc-link-arg={}", res.display());
        } else {
            println!("cargo:warning=rc.exe indisponible : l'exécutable sera compilé sans icône de ressource");
        }
    } else {
        let obj = out.join("icon.o");
        if run(Command::new("windres").arg("--input").arg(&rc).arg("--output").arg(&obj).arg("--output-format=coff")) {
            println!("cargo:rustc-link-arg={}", obj.display());
        } else {
            println!("cargo:warning=windres indisponible : l'exécutable sera compilé sans icône de ressource");
        }
    }
}

/// Lance un outil de ressources ; renvoie vrai s'il a réussi.
fn run(cmd: &mut Command) -> bool {
    match cmd.status() {
        Ok(s) => s.success(),
        Err(_) => false,
    }
}
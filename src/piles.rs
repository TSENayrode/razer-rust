//! Calculateur de piles rechargeables (souris) : réglages par souris et temps d'utilisation cumulé.
//!
//! La souris ne donne qu'un pourcentage approximatif (calibré pour des piles alcalines). Ce
//! calculateur estime le niveau restant autrement : à partir du temps pendant lequel les piles
//! ont été utilisées dans la souris allumée (compté quand Razer-Rust tourne et que la souris est
//! connectée) et de l'autonomie d'une charge complète indiquée par l'utilisateur.
//!
//! Fichier : %APPDATA%\RazerRust\piles.json

use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::profiles::app_dir;

pub const DEFAULT_CAPACITY_MAH: u32 = 2000;
pub const DEFAULT_AUTONOMY_H: f32 = 450.0;
pub const MIN_CAPACITY_MAH: u32 = 100;
pub const MAX_CAPACITY_MAH: u32 = 20000;
pub const MIN_AUTONOMY_H: f32 = 5.0;
pub const MAX_AUTONOMY_H: f32 = 3000.0;

fn default_capacity() -> u32 {
    DEFAULT_CAPACITY_MAH
}
fn default_autonomy() -> f32 {
    DEFAULT_AUTONOMY_H
}

/// Réglages et compteur d'une souris.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PileCfg {
    /// Capacité des piles rechargeables, en mAh (information : sert à se souvenir du modèle de piles).
    #[serde(default = "default_capacity")]
    pub capacity_mah: u32,
    /// Autonomie estimée d'une charge complète, en heures (base de l'estimation).
    #[serde(default = "default_autonomy")]
    pub autonomy_h: f32,
    /// Date du dernier changement de piles (secondes depuis 1970 ; 0 = pas encore indiquée).
    #[serde(default)]
    pub changed_at: u64,
    /// Temps d'utilisation cumulé depuis ce changement (secondes), souris connectée et Razer-Rust ouvert.
    #[serde(default)]
    pub used_secs: f64,
}

impl Default for PileCfg {
    fn default() -> Self {
        Self {
            capacity_mah: DEFAULT_CAPACITY_MAH,
            autonomy_h: DEFAULT_AUTONOMY_H,
            changed_at: 0,
            used_secs: 0.0,
        }
    }
}

impl PileCfg {
    /// Niveau restant estimé (0 à 100) d'après le temps d'utilisation et l'autonomie d'une charge.
    pub fn estimate(&self) -> f32 {
        let total = self.autonomy_h.max(0.0) as f64 * 3600.0;
        if total <= 0.0 {
            return 0.0;
        }
        (100.0 * (1.0 - self.used_secs / total)).clamp(0.0, 100.0) as f32
    }

    /// Temps restant estimé (secondes) avant la fin de la charge.
    pub fn remaining_secs(&self) -> f64 {
        (self.autonomy_h.max(0.0) as f64 * 3600.0 - self.used_secs).max(0.0)
    }
}

/// Réglages des piles, souris par souris (clé = PID en hexadécimal, par exemple « 00b9 »).
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct PileBook {
    #[serde(default)]
    mice: BTreeMap<String, PileCfg>,
}

fn key(pid: u16) -> String {
    format!("{pid:04x}")
}

fn path() -> std::path::PathBuf {
    app_dir().join("piles.json")
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl PileBook {
    pub fn load() -> Self {
        fs::read_to_string(path())
            .ok()
            .and_then(|t| serde_json::from_str::<PileBook>(&t).ok())
            .unwrap_or_default()
    }

    pub fn get(&self, pid: u16) -> PileCfg {
        self.mice.get(&key(pid)).cloned().unwrap_or_default()
    }

    pub fn get_mut(&mut self, pid: u16) -> &mut PileCfg {
        self.mice.entry(key(pid)).or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = app_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("Impossible de créer {} : {e}", dir.display()))?;
        let text = serde_json::to_string_pretty(self).map_err(|e| format!("Écriture impossible : {e}"))?;
        fs::write(path(), text).map_err(|e| format!("Écriture impossible : {e}"))
    }
}

/// Ajoute `secs` secondes d'utilisation aux piles d'une souris (si la date de changement n'est
/// pas encore connue, le comptage démarre maintenant). Renvoie vrai si la valeur a changé.
pub fn add_use(book: &mut PileBook, pid: u16, secs: f64) -> bool {
    if !(secs.is_finite() && secs > 0.0) {
        return false;
    }
    let entry = book.get_mut(pid);
    if entry.changed_at == 0 {
        entry.changed_at = now_secs();
    }
    entry.used_secs += secs;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimation_lineaire() {
        let mut c = PileCfg { capacity_mah: 2000, autonomy_h: 100.0, changed_at: 1, used_secs: 0.0 };
        assert_eq!(c.estimate(), 100.0);
        // La moitié de l'autonomie : 50 %.
        c.used_secs = 50.0 * 3600.0;
        assert!((c.estimate() - 50.0).abs() < 0.01);
        assert!((c.remaining_secs() - 50.0 * 3600.0).abs() < 1.0);
        // Autonomie dépassée : 0 % et 0 seconde restante (jamais de valeur négative).
        c.used_secs = 150.0 * 3600.0;
        assert_eq!(c.estimate(), 0.0);
        assert_eq!(c.remaining_secs(), 0.0);
        // Le compteur d'utilisation démarre tout seul si aucune date de changement n'est connue.
        let mut book = PileBook::default();
        assert!(add_use(&mut book, 0x00B9, 60.0));
        assert_eq!(book.get(0x00B9).used_secs, 60.0);
        assert!(book.get(0x00B9).changed_at > 0);
        assert!(!add_use(&mut book, 0x00B9, -5.0));
        assert!(!add_use(&mut book, 0x00B9, f64::NAN));
        assert_eq!(book.get(0x00B9).used_secs, 60.0);
        // Valeurs par défaut pour une souris encore inconnue.
        assert_eq!(book.get(0x0257), PileCfg::default());
    }
}
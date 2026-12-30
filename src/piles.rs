//! Calculateur de piles rechargeables (souris) : réglages par souris et temps d'utilisation cumulé.
//!
//! La souris ne donne qu'un pourcentage approximatif (calibré pour des piles alcalines). Ce
//! calculateur estime le niveau restant autrement : à partir du temps pendant lequel les piles
//! ont été utilisées dans la souris allumée (compté quand Razer-Rust tourne et que la souris est
//! connectée) et de l'autonomie d'une charge complète, déduite de la capacité des piles indiquée
//! par l'utilisateur.
//!
//! L'autonomie suit une loi simple : à consommation moyenne constante, elle est proportionnelle
//! à la capacité. Référence : 2000 mAh ≈ 450 h (autonomie annoncée de la Basilisk V3 X
//! HyperSpeed), soit à peu près 4,4 mA de consommation moyenne. C'est une hypothèse : la
//! consommation réelle dépend du taux de sondage, de l'éclairage, de la distance sans fil…
//!
//! Fichier : %APPDATA%\RazerRust\piles.json

use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::profiles::app_dir;

pub const DEFAULT_CAPACITY_MAH: u32 = 2000;
/// Autonomie de référence pour une capacité de 2000 mAh (heures).
pub const DEFAULT_AUTONOMY_H: f32 = 450.0;
/// Heures d'autonomie par mAh de capacité (450 h / 2000 mAh = 0,225 h/mAh).
pub const AUTONOMY_PER_MAH: f32 = DEFAULT_AUTONOMY_H / DEFAULT_CAPACITY_MAH as f32;
/// Consommation moyenne supposée (mA) : 2000 mAh / 450 h ≈ 4,44 mA.
pub const AVG_CURRENT_MA: f32 = DEFAULT_CAPACITY_MAH as f32 / DEFAULT_AUTONOMY_H;
pub const MIN_CAPACITY_MAH: u32 = 100;
pub const MAX_CAPACITY_MAH: u32 = 20000;
pub const MIN_AUTONOMY_H: f32 = 5.0;
pub const MAX_AUTONOMY_H: f32 = 3000.0;

/// Autonomie estimée d'une charge complète (heures) d'après la capacité des piles (mAh) :
/// proportionnelle à la capacité, à consommation moyenne supposée constante (≈ 4,4 mA).
pub fn autonomy_hours(capacity_mah: u32) -> f32 {
    let cap = capacity_mah.clamp(MIN_CAPACITY_MAH, MAX_CAPACITY_MAH) as f32;
    (cap * AUTONOMY_PER_MAH).clamp(MIN_AUTONOMY_H, MAX_AUTONOMY_H)
}

fn default_capacity() -> u32 {
    DEFAULT_CAPACITY_MAH
}

/// Réglages et compteur d'une souris.
///
/// Les versions précédentes enregistraient aussi une autonomie saisie à la main (`autonomy_h\)) :
/// ce champ n'existe plus, il est simplement ignoré à la lecture et l'autonomie est recalculée
/// à partir de la capacité.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PileCfg {
    /// Capacité des piles rechargeables, en mAh : c'est elle qui fixe l'autonomie estimée.
    #[serde(default = "default_capacity")]
    pub capacity_mah: u32,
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
            changed_at: 0,
            used_secs: 0.0,
        }
    }
}

impl PileCfg {
    /// Autonomie estimée d'une charge complète (heures), calculée d'après la capacité des piles.
    pub fn autonomy_h(&self) -> f32 {
        autonomy_hours(self.capacity_mah)
    }

    /// Niveau restant estimé (0 à 100) d'après le temps d'utilisation et l'autonomie calculée.
    pub fn estimate(&self) -> f32 {
        let total = self.autonomy_h() as f64 * 3600.0;
        if total <= 0.0 {
            return 0.0;
        }
        (100.0 * (1.0 - self.used_secs / total)).clamp(0.0, 100.0) as f32
    }

    /// Temps restant estimé (secondes) avant la fin de la charge.
    pub fn remaining_secs(&self) -> f64 {
        (self.autonomy_h() as f64 * 3600.0 - self.used_secs).max(0.0)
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

    /// Souris dont les piles sont configurées, avec la capacité enregistrée (PID, mAh), triées par PID.
    pub fn capacites(&self) -> Vec<(u16, u32)> {
        self.mice
            .iter()
            .filter_map(|(k, v)| u16::from_str_radix(k, 16).ok().map(|pid| (pid, v.capacity_mah)))
            .collect()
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
    fn autonomie_derivee_de_la_capacite() {
        // Référence : 2000 mAh ≈ 450 h (≈ 4,44 mA de consommation moyenne supposée).
        assert_eq!(autonomy_hours(2000), 450.0);
        assert!((AVG_CURRENT_MA - 4.444).abs() < 0.01);
        // Loi linéaire : deux fois plus de capacité, deux fois plus d'autonomie.
        assert_eq!(autonomy_hours(1000), 225.0);
        assert_eq!(autonomy_hours(1500), 337.5);
        assert_eq!(autonomy_hours(3000), 675.0);
        // Capacité hors bornes : ramenée dans les limites (100 à 20 000 mAh, 5 à 3000 h).
        assert_eq!(autonomy_hours(0), 22.5);
        assert_eq!(autonomy_hours(10), 22.5);
        assert_eq!(autonomy_hours(50_000), 3000.0);
        // La valeur par défaut correspond bien à la référence.
        assert_eq!(PileCfg::default().autonomy_h(), DEFAULT_AUTONOMY_H);
    }

    #[test]
    fn estimation_lineaire() {
        let mut c = PileCfg { capacity_mah: 2000, changed_at: 1, used_secs: 0.0 };
        // 2000 mAh → 450 h d'autonomie estimée.
        assert_eq!(c.autonomy_h(), 450.0);
        assert_eq!(c.estimate(), 100.0);
        // La moitié de l'autonomie (225 h) : 50 %.
        c.used_secs = 225.0 * 3600.0;
        assert!((c.estimate() - 50.0).abs() < 0.01);
        assert!((c.remaining_secs() - 225.0 * 3600.0).abs() < 1.0);
        // Autonomie dépassée : 0 % et 0 seconde restante (jamais de valeur négative).
        c.used_secs = 700.0 * 3600.0;
        assert_eq!(c.estimate(), 0.0);
        assert_eq!(c.remaining_secs(), 0.0);
        // Changer la capacité change l'autonomie et donc le niveau estimé pour le même temps d'utilisation.
        c.used_secs = 225.0 * 3600.0;
        c.capacity_mah = 3000; // 675 h : 225 h utilisées = un tiers.
        assert!((c.estimate() - 200.0 / 3.0).abs() < 0.01);
        c.capacity_mah = 1000; // 225 h : tout est consommé.
        assert_eq!(c.estimate(), 0.0);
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

    #[test]
    fn ancien_fichier_avec_autonomie_manuelle() {
        // Ancien format : l'autonomie saisie à la main (100 h) est ignorée et recalculée.
        let old = r#"{"mice":{"00b9":{"capacity_mah":3000,"autonomy_h":100.0,"changed_at":5,"used_secs":3600.0}}}"#;
        let book: PileBook = serde_json::from_str(old).unwrap();
        let cfg = book.get(0x00B9);
        assert_eq!(cfg.capacity_mah, 3000);
        assert_eq!(cfg.autonomy_h(), 675.0);
        assert!((cfg.estimate() - (100.0 - 100.0 / 675.0)).abs() < 0.01);
        // Format encore plus ancien, sans capacité : valeurs par défaut (2000 mAh → 450 h).
        let older = r#"{"mice":{"00b9":{"autonomy_h":100.0,"changed_at":5,"used_secs":3600.0}}}"#;
        let book: PileBook = serde_json::from_str(older).unwrap();
        let cfg = book.get(0x00B9);
        assert_eq!(cfg.capacity_mah, DEFAULT_CAPACITY_MAH);
        assert_eq!(cfg.autonomy_h(), DEFAULT_AUTONOMY_H);
        assert_eq!(cfg.used_secs, 3600.0);
        // Le fichier réécrit ne contient plus d'autonomie fixe : seulement la capacité.
        let text = serde_json::to_string(&book).unwrap();
        assert!(!text.contains("autonomy_h"));
        assert!(text.contains("capacity_mah"));
    }
}

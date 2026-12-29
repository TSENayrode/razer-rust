//! Registre des appareils Razer.
//!
//! Deux produits sont gérés en détail (photo réelle et toutes les fonctions) : la souris
//! Basilisk V3 X HyperSpeed et le clavier Huntsman Mini. Tout autre produit Razer équipé de
//! l'interface de contrôle (feature report de 91 octets) est détecté automatiquement : son type
//! (souris, clavier, autre), son nom et les fonctions auxquelles il répond sont sondés une seule
//! fois, puis il apparaît dans l'application avec un schéma vectoriel générique.

use std::sync::{Mutex, OnceLock};

use crate::hid::{product_name, HidInterface, RAZER_VID};
use crate::razer::{RazerDevice, DEFAULT_TX_ID, HID_BUF_SIZE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Mouse,
    Keyboard,
    /// Autre produit (casque, tapis, support, accessoire…) ou type inconnu.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceDef {
    pub pid: u16,
    pub name: &'static str,
    pub kind: DeviceKind,
    pub wait_ms: u64,
    pub tx: u8,
    pub led: u8,
    pub dpi_max: u16,
    pub battery: bool,
    pub dpi: bool,
    pub lighting: bool,
    pub polling: bool,
    /// Doit rester en mode normal (0x00) : c'est le firmware qui gère alors la couche Fn du clavier
    /// et le bouton DPI de la souris. En mode « driver » (0x03), ces boutons ne font plus rien seuls.
    pub normal_mode: bool,
}

impl DeviceDef {
    /// Vrai pour les deux produits gérés en détail (photo réelle, toutes les fonctions).
    pub fn is_featured(&self) -> bool {
        self.pid == BASILISK.pid || self.pid == HUNTSMAN.pid
    }

    /// Vrai si l'appareil expose au moins une fonction réglable.
    pub fn has_controls(&self) -> bool {
        self.battery || self.dpi || self.lighting || self.polling
    }
}

pub const BASILISK: DeviceDef = DeviceDef {
    pid: 0x00B9,
    name: "Razer Basilisk V3 X HyperSpeed",
    kind: DeviceKind::Mouse,
    wait_ms: 31,
    tx: DEFAULT_TX_ID,
    led: 0x01, // molette
    dpi_max: 18000,
    battery: true,
    dpi: true,
    lighting: true,
    polling: true,
    normal_mode: true,
};

pub const HUNTSMAN: DeviceDef = DeviceDef {
    pid: 0x0257,
    name: "Razer Huntsman Mini",
    kind: DeviceKind::Keyboard,
    wait_ms: 1,
    tx: DEFAULT_TX_ID,
    led: 0x05, // rétroéclairage
    dpi_max: 0,
    battery: false,
    dpi: false,
    lighting: true,
    polling: false,
    normal_mode: true,
};

static REGISTRY: OnceLock<Mutex<Vec<DeviceDef>>> = OnceLock::new();

fn registry() -> &'static Mutex<Vec<DeviceDef>> {
    REGISTRY.get_or_init(|| Mutex::new(vec![BASILISK, HUNTSMAN]))
}

/// Tous les appareils connus : les deux produits détaillés, puis les produits détectés.
pub fn all() -> Vec<DeviceDef> {
    registry().lock().map(|r| r.clone()).unwrap_or_default()
}

/// Définition d'un appareil par son PID.
pub fn by_pid(pid: u16) -> Option<DeviceDef> {
    registry().lock().ok().and_then(|r| r.iter().find(|d| d.pid == pid).copied())
}

/// Ajoute un appareil au registre (sans doublon).
pub fn register(def: DeviceDef) {
    if let Ok(mut r) = registry().lock() {
        if !r.iter().any(|d| d.pid == def.pid) {
            r.push(def);
        }
    }
}

/// Énumère les appareils présents et découvre les nouveaux produits Razer.
///
/// Renvoie les PID présents (dans l'ordre du registre). Un produit inconnu n'est sondé qu'une
/// seule fois, au premier branchement ; ensuite son type et ses fonctions sont mémorisés.
pub fn discover(all: &[HidInterface]) -> Vec<u16> {
    // PID Razer dotés de l'interface de contrôle (feature report de 91 octets).
    let mut present: Vec<u16> = Vec::new();
    for iface in all {
        if iface.vid != RAZER_VID || iface.feature_len != HID_BUF_SIZE as u16 {
            continue;
        }
        if present.contains(&iface.pid) {
            continue;
        }
        present.push(iface.pid);
        if by_pid(iface.pid).is_none() {
            if let Some(def) = probe(iface.pid, all) {
                register(def);
            }
        }
    }
    let ordered: Vec<u16> = registry()
        .lock()
        .map(|r| r.iter().map(|d| d.pid).filter(|pid| present.contains(pid)).collect())
        .unwrap_or_default();
    ordered
}

/// Sondage d'un produit inconnu : type d'après ses collections HID, puis fonctions auxquelles il répond.
fn probe(pid: u16, all: &[HidInterface]) -> Option<DeviceDef> {
    let mut has_keyboard = false;
    let mut has_mouse = false;
    for i in all.iter().filter(|i| i.vid == RAZER_VID && i.pid == pid) {
        if i.usage_page == 0x01 && i.usage == 0x06 {
            has_keyboard = true;
        }
        if i.usage_page == 0x01 && i.usage == 0x02 {
            has_mouse = true;
        }
    }
    // Un clavier expose souvent aussi une collection « souris » (rollover, touches multimédia) :
    // le clavier est donc prioritaire.
    let kind = if has_keyboard {
        DeviceKind::Keyboard
    } else if has_mouse {
        DeviceKind::Mouse
    } else {
        DeviceKind::Other
    };
    let wait_ms = match kind {
        DeviceKind::Keyboard => 2,
        DeviceKind::Mouse => 6,
        DeviceKind::Other => 4,
    };

    let mut battery = false;
    let mut dpi = false;
    let mut polling = false;
    let mut lighting = false;
    let mut led = 0u8;

    if let Ok(dev) = RazerDevice::open(pid, wait_ms) {
        battery = dev.get_battery().is_ok();
        dpi = dev.get_dpi().is_ok();
        polling = dpi && dev.get_polling().is_ok();
        // Rétroéclairage : on essaie les zones les plus courantes (clavier, molette, toutes zones, logo).
        // Une zone qui répond avec une luminosité non nulle est retenue en priorité.
        let mut fallback: Option<u8> = None;
        for cand in [0x05u8, 0x04, 0x00, 0x01, 0x0A] {
            if let Ok(value) = dev.get_brightness(cand) {
                if value > 0 {
                    led = cand;
                    lighting = true;
                    break;
                }
                if fallback.is_none() {
                    fallback = Some(cand);
                }
            }
        }
        if !lighting {
            if let Some(cand) = fallback {
                led = cand;
                lighting = true;
            }
        }
    }

    // Nom : celui déclaré par Windows pour ce produit, sinon « Razer (PID XXXX) ».
    let path_iface = all
        .iter()
        .find(|i| i.vid == RAZER_VID && i.pid == pid && i.feature_len == HID_BUF_SIZE as u16);
    let name = path_iface
        .and_then(product_name)
        .map(|s| s.chars().filter(|c| !c.is_control()).take(64).collect::<String>())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("Razer (PID {:04X})", pid));
    let name: &'static str = Box::leak(name.into_boxed_str());

    Some(DeviceDef {
        pid,
        name,
        kind,
        wait_ms,
        tx: DEFAULT_TX_ID,
        led,
        dpi_max: 18000,
        battery,
        dpi,
        lighting,
        polling,
        normal_mode: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registre_de_base() {
        let all = all();
        assert!(all.iter().any(|d| d.pid == BASILISK.pid && d.kind == DeviceKind::Mouse));
        assert!(all.iter().any(|d| d.pid == HUNTSMAN.pid && d.kind == DeviceKind::Keyboard));
        assert!(by_pid(BASILISK.pid).unwrap().is_featured());
        assert!(by_pid(HUNTSMAN.pid).unwrap().is_featured());
        assert!(by_pid(0x1234).is_none());
    }
}
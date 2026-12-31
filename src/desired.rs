//! Réglages appliqués à chaque appareil, conservés sur disque (`%APPDATA%\RazerRust\settings.json`)
//! pour être remis tels quels au démarrage de l'application, quand l'ordinateur sort de veille, ou
//! quand un appareil se rendort puis se réveille (souris sans fil, clavier rebranché…).
//!
//! Un réglage n'est noté qu'après avoir été accepté par l'appareil : ce fichier décrit donc ce que
//! l'utilisateur a réellement choisi, pas ce qu'il a essayé d'appliquer.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::profiles::{self, ButtonCfg, Profile, StageCfg};
use crate::razer::{ButtonMap, DpiStage, Effect};

/// Effet d'éclairage choisi : effet, couleur et vitesse.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct EffectCfg {
    pub effect: String,
    pub rgb: [u8; 3],
    pub speed: u8,
}

/// Étages DPI enregistrés : numéro de l'étage actif et valeurs (x, y) dans l'ordre.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct StagesCfg {
    pub active: u8,
    pub stages: Vec<StageCfg>,
}

/// Réglages souhaités pour un appareil. Chaque champ est facultatif : un champ absent n'a jamais
/// été réglé et n'est donc jamais touché au réveil.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Desired {
    #[serde(default)]
    pub effect: Option<EffectCfg>,
    #[serde(default)]
    pub brightness: Option<u8>,
    #[serde(default)]
    pub dpi: Option<[u16; 2]>,
    #[serde(default)]
    pub stages: Option<StagesCfg>,
    #[serde(default)]
    pub poll_hz: Option<u16>,
    #[serde(default)]
    pub buttons: Vec<ButtonCfg>,
}

impl Desired {
    /// Vrai si aucun réglage n'a jamais été appliqué à cet appareil.
    pub fn is_empty(&self) -> bool {
        self.effect.is_none()
            && self.brightness.is_none()
            && self.dpi.is_none()
            && self.stages.is_none()
            && self.poll_hz.is_none()
            && self.buttons.is_empty()
    }

    pub fn set_effect(&mut self, effect: Effect, rgb: (u8, u8, u8), speed: u8) {
        self.effect = Some(EffectCfg { effect: effect.key().to_string(), rgb: [rgb.0, rgb.1, rgb.2], speed });
    }

    /// Effet d'éclairage enregistré, prêt à être renvoyé à l'appareil.
    pub fn effect_rgb(&self) -> Option<(Effect, (u8, u8, u8), u8)> {
        let e = self.effect.as_ref()?;
        let effect = Effect::from_key(&e.effect)?;
        Some((effect, (e.rgb[0], e.rgb[1], e.rgb[2]), e.speed))
    }

    pub fn set_stages(&mut self, active: u8, stages: &[DpiStage]) {
        self.stages = Some(StagesCfg { active, stages: profiles::stages_to_cfg(&stages[..stages.len().min(5)]) });
    }

    /// Étages DPI enregistrés : étage actif et valeurs, avec leurs numéros 1 à 5.
    pub fn stages_dpi(&self) -> Option<(u8, Vec<DpiStage>)> {
        let st = self.stages.as_ref()?;
        let stages: Vec<DpiStage> = st
            .stages
            .iter()
            .take(5)
            .enumerate()
            .map(|(i, s)| DpiStage { index: i as u8 + 1, x: s.x, y: s.y })
            .collect();
        if stages.is_empty() {
            return None;
        }
        let active = st.active.clamp(1, stages.len() as u8);
        Some((active, stages))
    }

    /// Note (ou remplace) l'action affectée à un bouton sur une couche.
    pub fn set_button(&mut self, button: u8, layer: u8, map: &ButtonMap) {
        let cfg = ButtonCfg::from_map(button, layer, map);
        match self.buttons.iter_mut().find(|b| b.button == button && b.layer == layer) {
            Some(slot) => *slot = cfg,
            None => self.buttons.push(cfg),
        }
    }

    /// Reprend les réglages d'un profil, avec les mêmes règles que son application : seuls les
    /// champs présents dans le profil sont repris.
    pub fn appliquer_profil(&mut self, p: &Profile) {
        if let Some(e) = p.effect() {
            let c = p.color.unwrap_or([0x44, 0xD6, 0x2C]);
            self.set_effect(e, (c[0], c[1], c[2]), p.speed.unwrap_or(2));
        }
        if let Some(b) = p.brightness {
            self.brightness = Some(b);
        }
        if let Some(x) = p.dpi_x {
            self.dpi = Some([x, p.dpi_y.unwrap_or(x)]);
        }
        if let Some(cfgs) = &p.stages {
            if !cfgs.is_empty() {
                let stages: Vec<DpiStage> = cfgs
                    .iter()
                    .enumerate()
                    .take(5)
                    .map(|(i, s)| DpiStage { index: i as u8 + 1, x: s.x, y: s.y })
                    .collect();
                let active = p.active_stage.unwrap_or(1).clamp(1, stages.len() as u8);
                self.set_stages(active, &stages);
            }
        }
        if let Some(hz) = p.poll_hz {
            self.poll_hz = Some(hz);
        }
        for b in &p.buttons {
            self.set_button(b.button, b.layer, &b.to_map());
        }
    }
}

/// Contenu du fichier : un bloc par appareil, clé = PID en hexadécimal (comme les profils).
#[derive(Serialize, Deserialize, Default)]
struct FileData {
    #[serde(default)]
    devices: HashMap<String, Desired>,
}

fn key_of(pid: u16) -> String {
    format!("{pid:04x}")
}

fn pid_of(key: &str) -> Option<u16> {
    u16::from_str_radix(key.trim(), 16).ok()
}

fn file_path() -> PathBuf {
    profiles::app_dir().join("settings.json")
}

/// Lit les réglages enregistrés (fichier absent ou illisible : aucun réglage connu).
pub fn load() -> HashMap<u16, Desired> {
    let Ok(text) = fs::read_to_string(file_path()) else { return HashMap::new() };
    parse(&text)
}

/// Lit les réglages depuis le texte d'un fichier `settings.json`. None si le texte n'est pas un
/// fichier de réglages valide (une sauvegarde abîmée est alors refusée au lieu d'être importée vide).
pub fn depuis_texte(text: &str) -> Option<HashMap<u16, Desired>> {
    let data = serde_json::from_str::<FileData>(text).ok()?;
    Some(
        data.devices
            .into_iter()
            .filter_map(|(k, v)| pid_of(&k).map(|pid| (pid, v)))
            .filter(|(_, v)| !v.is_empty())
            .collect(),
    )
}

fn parse(text: &str) -> HashMap<u16, Desired> {
    depuis_texte(text).unwrap_or_default()
}

fn to_text(devices: &HashMap<u16, Desired>) -> String {
    let mut data = FileData::default();
    for (pid, d) in devices {
        if !d.is_empty() {
            data.devices.insert(key_of(*pid), d.clone());
        }
    }
    serde_json::to_string_pretty(&data).unwrap_or_else(|_| "{}".to_string())
}

/// Enregistre les réglages (échec d'écriture ignoré : ils restent valables en mémoire).
pub fn save(devices: &HashMap<u16, Desired>) {
    let path = file_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(path, to_text(devices));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fichier_json_lisible_et_recharge() {
        let mut devices = HashMap::new();
        let mut d = Desired::default();
        d.set_effect(Effect::Static, (0x44, 0xD6, 0x2C), 2);
        d.brightness = Some(128);
        d.dpi = Some([800, 800]);
        d.set_stages(2, &[DpiStage { index: 1, x: 800, y: 800 }, DpiStage { index: 2, x: 1600, y: 1600 }]);
        d.poll_hz = Some(1000);
        d.set_button(4, 0, &ButtonMap::mouse_button(3));
        d.set_button(4, 0, &ButtonMap::key(0, 0x07)); // remplace la ligne existante
        devices.insert(0x00B9, d);

        let text = to_text(&devices);
        assert!(text.contains("\"00b9\""), "PID en hexadécimal : {text}");
        let relu = parse(&text);
        let b = relu.get(&0x00B9).expect("souris relue");
        assert_eq!(b.effect_rgb(), Some((Effect::Static, (0x44, 0xD6, 0x2C), 2)));
        assert_eq!(b.brightness, Some(128));
        assert_eq!(b.dpi, Some([800, 800]));
        assert_eq!(b.poll_hz, Some(1000));
        let (active, stages) = b.stages_dpi().expect("étages relus");
        assert_eq!(active, 2);
        assert_eq!(stages, vec![DpiStage { index: 1, x: 800, y: 800 }, DpiStage { index: 2, x: 1600, y: 1600 }]);
        assert_eq!(b.buttons.len(), 1, "un seul réglage par bouton et par couche");
        assert_eq!(b.buttons[0].func, 2);
        assert_eq!(b.buttons[0].data, vec![0, 0x07]);
    }

    #[test]
    fn fichier_absent_ou_abime_ne_donne_aucun_reglage() {
        assert!(parse("").is_empty());
        assert!(parse("{ pas du json").is_empty());
        assert!(parse("{}").is_empty());
        // Un appareil sans aucun réglage n'est pas conservé.
        assert!(parse("{\"devices\":{\"0257\":{}}}").is_empty());
        // Clé illisible : ignorée sans perdre les autres appareils.
        let relu = parse("{\"devices\":{\"zz\":{\"brightness\":10},\"0257\":{\"brightness\":128}}}");
        assert_eq!(relu.len(), 1);
        assert_eq!(relu.get(&0x0257).and_then(|d| d.brightness), Some(128));
    }

    #[test]
    fn un_profil_reprend_les_memes_reglages_que_son_application() {
        let mut p = Profile::new("test");
        p.effect = Some("breathing".into());
        p.color = Some([10, 20, 30]);
        p.speed = Some(3);
        p.brightness = Some(64);
        p.dpi_x = Some(1600);
        p.poll_hz = Some(500);
        p.stages = Some(vec![StageCfg { x: 400, y: 400 }, StageCfg { x: 1600, y: 1600 }]);
        p.active_stage = Some(2);
        p.buttons = vec![ButtonCfg { button: 5, layer: 1, func: 1, data: vec![2] }];

        let mut d = Desired::default();
        d.appliquer_profil(&p);
        assert_eq!(d.effect_rgb(), Some((Effect::Breathing, (10, 20, 30), 3)));
        assert_eq!(d.brightness, Some(64));
        assert_eq!(d.dpi, Some([1600, 1600]), "Y reprend X quand il n'est pas précisé");
        assert_eq!(d.poll_hz, Some(500));
        let (active, stages) = d.stages_dpi().unwrap();
        assert_eq!((active, stages.len()), (2, 2));
        assert_eq!(d.buttons.len(), 1);
        assert!(!d.is_empty());

        // Un profil qui ne règle qu'un champ ne touche pas aux autres.
        let mut p2 = Profile::new("partiel");
        p2.brightness = Some(200);
        d.appliquer_profil(&p2);
        assert_eq!(d.brightness, Some(200));
        assert_eq!(d.poll_hz, Some(500));
        assert_eq!(d.stages_dpi().unwrap().0, 2);
    }

    #[test]
    fn effet_inconnu_est_ignore() {
        let d = Desired { effect: Some(EffectCfg { effect: "inconnu".into(), rgb: [1, 2, 3], speed: 1 }), ..Default::default() };
        assert_eq!(d.effect_rgb(), None);
    }
}

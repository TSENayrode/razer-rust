//! Protocole Razer : rapports de 90 octets, CRC XOR (octets 2..=87), feature reports HID.

use std::thread;
use std::time::Duration;

use crate::hid::{enumerate_hid, HidHandle, HidInterface, RAZER_VID};

pub const REPORT_SIZE: usize = 90;
pub const HID_BUF_SIZE: usize = REPORT_SIZE + 1;
pub const DEFAULT_TX_ID: u8 = 0x1F;
/// Identifiant de transaction des images personnalisées du clavier (Huntsman Mini) : la
/// documentation communautaire (OpenRazer, OpenRGB) utilise 0x3F pour ce modèle.
pub const TX_EXTENDED_KBD: u8 = 0x3F;

pub const NOSTORE: u8 = 0x00;
pub const VARSTORE: u8 = 0x01;

pub mod status {
    pub const BUSY: u8 = 0x01;
    pub const SUCCESS: u8 = 0x02;
}

#[derive(Debug, Clone)]
pub struct Report {
    pub status: u8,
    pub transaction_id: u8,
    pub remaining_packets: [u8; 2],
    pub protocol_type: u8,
    pub data_size: u8,
    pub command_class: u8,
    pub command_id: u8,
    pub arguments: [u8; 80],
    pub crc: u8,
    pub reserved: u8,
}

impl Report {
    pub fn new(transaction_id: u8, command_class: u8, command_id: u8, args: &[u8]) -> Self {
        let n = args.len().min(80) as u8;
        Self::sized(transaction_id, command_class, command_id, args, n)
    }

    /// Comme `new`, mais avec un champ « taille des données » imposé (0x50 pour les commandes de keymap).
    pub fn sized(transaction_id: u8, command_class: u8, command_id: u8, args: &[u8], data_size: u8) -> Self {
        let mut arguments = [0u8; 80];
        let n = args.len().min(80);
        arguments[..n].copy_from_slice(&args[..n]);
        let mut report = Self {
            status: 0,
            transaction_id,
            remaining_packets: [0, 0],
            protocol_type: 0,
            data_size,
            command_class,
            command_id,
            arguments,
            crc: 0,
            reserved: 0,
        };
        report.crc = report.compute_crc();
        report
    }

    pub fn to_bytes(&self) -> [u8; REPORT_SIZE] {
        let mut buf = [0u8; REPORT_SIZE];
        buf[0] = self.status;
        buf[1] = self.transaction_id;
        buf[2..4].copy_from_slice(&self.remaining_packets);
        buf[4] = self.protocol_type;
        buf[5] = self.data_size;
        buf[6] = self.command_class;
        buf[7] = self.command_id;
        buf[8..88].copy_from_slice(&self.arguments);
        buf[88] = self.crc;
        buf[89] = self.reserved;
        buf
    }

    pub fn from_bytes(buf: &[u8]) -> Self {
        let mut arguments = [0u8; 80];
        arguments.copy_from_slice(&buf[8..88]);
        Self {
            status: buf[0],
            transaction_id: buf[1],
            remaining_packets: [buf[2], buf[3]],
            protocol_type: buf[4],
            data_size: buf[5],
            command_class: buf[6],
            command_id: buf[7],
            arguments,
            crc: buf[88],
            reserved: buf[89],
        }
    }

    pub fn compute_crc(&self) -> u8 {
        let bytes = self.to_bytes();
        let mut crc = 0u8;
        for &b in &bytes[2..=87] {
            crc ^= b;
        }
        crc
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    None,
    Static,
    Breathing,
    Spectrum,
    Wave,
    Reactive,
}

impl Effect {
    pub fn label(self) -> &'static str {
        match self {
            Effect::None => "Éteint",
            Effect::Static => "Fixe",
            Effect::Breathing => "Respiration",
            Effect::Spectrum => "Spectre",
            Effect::Wave => "Vague",
            Effect::Reactive => "Réactif",
        }
    }

    pub fn all() -> [Effect; 6] {
        [
            Effect::Static,
            Effect::Breathing,
            Effect::Spectrum,
            Effect::Wave,
            Effect::Reactive,
            Effect::None,
        ]
    }

    /// Nom court utilisé dans les profils JSON.
    pub fn key(self) -> &'static str {
        match self {
            Effect::None => "none",
            Effect::Static => "static",
            Effect::Breathing => "breathing",
            Effect::Spectrum => "spectrum",
            Effect::Wave => "wave",
            Effect::Reactive => "reactive",
        }
    }

    pub fn from_key(s: &str) -> Option<Effect> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "none" | "off" => Effect::None,
            "static" => Effect::Static,
            "breathing" => Effect::Breathing,
            "spectrum" => Effect::Spectrum,
            "wave" => Effect::Wave,
            "reactive" => Effect::Reactive,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DpiStage {
    pub index: u8,
    pub x: u16,
    pub y: u16,
}

pub struct RazerDevice {
    handle: HidHandle,
    tx: u8,
    wait: Duration,
}

impl RazerDevice {
    /// Ouvre l'interface de contrôle Razer (feature report de 91 octets) pour un PID donné.
    pub fn open(pid: u16, wait_ms: u64) -> Result<Self, String> {
        let all = enumerate_hid();
        let mut candidates: Vec<HidInterface> = all
            .into_iter()
            .filter(|i| i.vid == RAZER_VID && i.pid == pid && i.feature_len == HID_BUF_SIZE as u16)
            .collect();
        // Préfère les collections vendor-defined (0xFF00+).
        candidates.sort_by_key(|i| if i.usage_page >= 0xFF00 { 0 } else { 1 });
        let info = candidates
            .first()
            .ok_or_else(|| format!("interface de contrôle Razer introuvable pour PID {pid:#06x}"))?;
        let handle = HidHandle::open(info)?;
        let dev = Self {
            handle,
            tx: DEFAULT_TX_ID,
            wait: Duration::from_millis(wait_ms.max(1)),
        };
        // On ne bascule plus l'appareil en « mode driver » à l'ouverture : sur un clavier, ce mode
        // confie la couche Fn à l'hôte et la couche Fn reste morte tant que le clavier n'est pas débranché.
        Ok(dev)
    }

    /// Lit le mode de l'appareil : `(mode, paramètre)`. 0x00 = mode normal, 0x03 = mode driver.
    pub fn get_device_mode(&self) -> Result<(u8, u8), String> {
        let r = self.send_payload_read(0x00, 0x84, &[0x00, 0x00])?;
        Ok((r.arguments[0], r.arguments[1]))
    }

    pub fn set_device_mode(&self, mode: u8) -> Result<(), String> {
        self.send_payload(0x00, 0x04, &[mode, 0x00])?;
        Ok(())
    }

    /// Pour un clavier : remet le mode normal si un logiciel (nous, Synapse...) l'avait laissé en mode driver.
    pub fn ensure_normal_mode(&self) -> Result<(), String> {
        if let Ok((mode, _)) = self.get_device_mode() {
            if mode != 0x00 {
                self.set_device_mode(0x00)?;
            }
        }
        Ok(())
    }

    fn send_raw(&self, report: &Report) -> Result<(), String> {
        let mut buf = [0u8; HID_BUF_SIZE];
        buf[0] = 0x00;
        buf[1..].copy_from_slice(&report.to_bytes());
        self.handle.send_feature(&buf)
    }

    fn read_raw(&self) -> Result<Report, String> {
        let mut buf = [0u8; HID_BUF_SIZE];
        buf[0] = 0x00;
        self.handle.get_feature(&mut buf)?;
        Ok(Report::from_bytes(&buf[1..]))
    }

    /// Envoie une commande d'écriture, attend et valide la réponse (retente si occupé / réponse étrangère).
    /// Un statut « occupé » est accepté comme succès : l'appareil a bien reçu la commande.
    pub fn send_payload(&self, class: u8, cmd: u8, args: &[u8]) -> Result<Report, String> {
        self.exchange(class, cmd, args, true)
    }

    /// Lecture : exige une vraie réponse. Un statut « occupé » n'est jamais accepté comme un succès,
    /// sinon on interpréterait un rapport vide comme une valeur (étages vides, sondage 0…).
    pub fn send_payload_read(&self, class: u8, cmd: u8, args: &[u8]) -> Result<Report, String> {
        self.exchange(class, cmd, args, false)
    }

    fn exchange(&self, class: u8, cmd: u8, args: &[u8], accept_busy: bool) -> Result<Report, String> {
        self.exchange_sized(class, cmd, args, args.len().min(80) as u8, accept_busy)
    }

    /// Écriture avec un champ « taille des données » imposé (les commandes de keymap utilisent 0x50).
    pub fn send_payload_sized(&self, class: u8, cmd: u8, args: &[u8], data_size: u8) -> Result<Report, String> {
        self.exchange_sized(class, cmd, args, data_size, true)
    }

    /// Écriture avec un identifiant de transaction et une taille de données imposés.
    pub fn send_payload_tx(&self, tx: u8, class: u8, cmd: u8, args: &[u8], data_size: u8) -> Result<Report, String> {
        self.exchange_tx(tx, class, cmd, args, data_size, true)
    }

    fn exchange_sized(&self, class: u8, cmd: u8, args: &[u8], data_size: u8, accept_busy: bool) -> Result<Report, String> {
        self.exchange_tx(self.tx, class, cmd, args, data_size, accept_busy)
    }

    fn exchange_tx(&self, tx: u8, class: u8, cmd: u8, args: &[u8], data_size: u8, accept_busy: bool) -> Result<Report, String> {
        let request = Report::sized(tx, class, cmd, args, data_size);
        let mut last_err = String::from("aucune réponse");
        for _attempt in 0..3 {
            if let Err(e) = self.send_raw(&request) {
                last_err = e;
                thread::sleep(Duration::from_millis(15));
                continue;
            }
            thread::sleep(self.wait);
            let mut got_matching = false;
            for poll in 0..6 {
                let response = match self.read_raw() {
                    Ok(r) => r,
                    Err(e) => {
                        last_err = e;
                        break;
                    }
                };
                if response.command_class != class || response.command_id != cmd {
                    // Le périphérique garde la réponse d'une autre commande (Synapse, OpenRGB...).
                    last_err = "réponse inattendue (un autre logiciel parle peut-être à l'appareil)".to_string();
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                if response.status == status::SUCCESS {
                    return Ok(response);
                }
                if response.status == status::BUSY {
                    got_matching = true;
                    last_err = "appareil occupé, réessayez".to_string();
                    if poll < 5 {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    break;
                }
                if response.status == 0x05 {
                    return Err("commande non supportée par cet appareil".to_string());
                }
                if response.status == 0x04 {
                    last_err = "délai dépassé : l'appareil ne répond pas (souris sans fil en veille ?)".to_string();
                    break;
                }
                last_err = format!("l'appareil a répondu statut {:#04x}", response.status);
                break;
            }
            if got_matching && accept_busy {
                // La commande a été acceptée même si la réponse finale tarde.
                return Ok(Report::new(self.tx, class, cmd, args));
            }
            thread::sleep(Duration::from_millis(15));
        }
        Err(last_err)
    }

    // ---- Batterie ----
    pub fn get_battery(&self) -> Result<u8, String> {
        let r = self.send_payload_read(0x07, 0x80, &[0, 0])?;
        Ok(((r.arguments[1] as u32 * 100) / 255) as u8)
    }

    pub fn get_charging(&self) -> Result<bool, String> {
        let r = self.send_payload_read(0x07, 0x84, &[0, 0])?;
        Ok(r.arguments[1] != 0)
    }

    // ---- DPI ----
    pub fn get_dpi(&self) -> Result<(u16, u16), String> {
        let r = self.send_payload_read(0x04, 0x85, &[VARSTORE, 0, 0, 0, 0, 0, 0])?;
        let x = u16::from_be_bytes([r.arguments[1], r.arguments[2]]);
        let y = u16::from_be_bytes([r.arguments[3], r.arguments[4]]);
        Ok((x, y))
    }

    pub fn set_dpi(&self, x: u16, y: u16, max: u16) -> Result<(), String> {
        let clamp = |v: u16| v.clamp(100, max.max(100));
        let x = clamp(x);
        let y = clamp(y);
        self.send_payload(
            0x04,
            0x05,
            &[VARSTORE, (x >> 8) as u8, x as u8, (y >> 8) as u8, y as u8, 0, 0],
        )?;
        Ok(())
    }

    pub fn get_dpi_stages(&self) -> Result<(u8, Vec<DpiStage>), String> {
        let mut args = [0u8; 0x26];
        args[0] = VARSTORE;
        let r = self.send_payload_read(0x04, 0x86, &args)?;
        let active = r.arguments[1];
        let count = (r.arguments[2] as usize).min(5);
        let mut stages = Vec::with_capacity(count);
        let mut off = 3;
        for _ in 0..count {
            stages.push(DpiStage {
                index: r.arguments[off],
                x: u16::from_be_bytes([r.arguments[off + 1], r.arguments[off + 2]]),
                y: u16::from_be_bytes([r.arguments[off + 3], r.arguments[off + 4]]),
            });
            off += 7;
        }
        Ok((active, stages))
    }

    pub fn set_dpi_stages(&self, active: u8, stages: &[DpiStage], max: u16) -> Result<(), String> {
        let clamp = |v: u16| v.clamp(100, max.max(100));
        let mut args = [0u8; 0x26];
        args[0] = VARSTORE;
        args[1] = active;
        args[2] = stages.len().min(5) as u8;
        let mut off = 3;
        for s in stages.iter().take(5) {
            let x = clamp(s.x);
            let y = clamp(s.y);
            args[off] = s.index;
            args[off + 1] = (x >> 8) as u8;
            args[off + 2] = x as u8;
            args[off + 3] = (y >> 8) as u8;
            args[off + 4] = y as u8;
            off += 7;
        }
        self.send_payload(0x04, 0x06, &args)?;
        Ok(())
    }

    // ---- Taux de sondage (classique) ----
    pub fn get_polling(&self) -> Result<u16, String> {
        let r = self.send_payload_read(0x00, 0x85, &[0])?;
        Ok(match r.arguments[0] {
            0x01 => 1000,
            0x02 => 500,
            0x08 => 125,
            other => return Err(format!("taux de sondage inconnu ({other:#04x})")),
        })
    }

    pub fn set_polling(&self, hz: u16) -> Result<(), String> {
        let code = match hz {
            125 => 0x08,
            500 => 0x02,
            1000 => 0x01,
            _ => return Err("taux autorisé : 125, 500 ou 1000 Hz".to_string()),
        };
        self.send_payload(0x00, 0x05, &[code])?;
        Ok(())
    }

    // ---- Éclairage (matrice étendue, classe 0x0F) ----
    pub fn set_effect(&self, led: u8, effect: Effect, rgb: (u8, u8, u8), speed: u8) -> Result<(), String> {
        let (r, g, b) = rgb;
        let args: Vec<u8> = match effect {
            Effect::None => vec![NOSTORE, led, 0x00, 0, 0, 0],
            Effect::Static => vec![NOSTORE, led, 0x01, 0, 0, 0x01, r, g, b],
            Effect::Breathing => vec![NOSTORE, led, 0x02, 0x01, 0, 0x01, r, g, b],
            Effect::Spectrum => vec![NOSTORE, led, 0x03, 0, 0, 0],
            Effect::Wave => vec![NOSTORE, led, 0x04, 0x01, 0x28, 0],
            Effect::Reactive => vec![NOSTORE, led, 0x05, 0, speed.clamp(1, 4), 0x01, r, g, b],
        };
        self.send_payload(0x0F, 0x02, &args)?;
        Ok(())
    }

    pub fn set_brightness(&self, led: u8, value: u8) -> Result<(), String> {
        self.send_payload(0x0F, 0x04, &[NOSTORE, led, value])?;
        Ok(())
    }

    pub fn get_brightness(&self, led: u8) -> Result<u8, String> {
        let r = self.send_payload_read(0x0F, 0x84, &[NOSTORE, led, 0])?;
        Ok(r.arguments[2])
    }

    /// Prépare le clavier à recevoir des images personnalisées : remet le mode normal avec la
    /// transaction 0xFF (comme OpenRazer et uncoil pour ce clavier), puis active l'effet « image
    /// personnalisée ». Sans cette remise en mode normal explicite, le Huntsman Mini accepte les
    /// trames sans les afficher.
    pub fn arm_custom_frame(&self) -> Result<(), String> {
        self.send_payload_tx(0xFF, 0x00, 0x04, &[0x00, 0x00], 0x02)?;
        self.set_custom_effect()
    }

    /// Effet « image personnalisée » (custom, 0x08) : à n'envoyer qu'UNE fois, puis on pousse les
    /// lignes de l'image. Le renvoyer à chaque image fige certains claviers.
    ///
    /// Pour le Huntsman Mini, la documentation communautaire (OpenRGB, uncoil, OpenRazer) utilise
    /// l'identifiant de transaction 0x3F et la LED 0x00 pour cet effet (0x05 sert aux effets
    /// classiques « Fixe », « Respiration »…).
    pub fn set_custom_effect(&self) -> Result<(), String> {
        self.send_payload_tx(TX_EXTENDED_KBD, 0x0F, 0x02, &[NOSTORE, 0x00, 0x08, 0, 0, 0, 0, 0, 0, 0, 0, 0], 0x0C)?;
        Ok(())
    }

    /// Envoie une image complète : une commande par ligne (`0x0F/0x03`, 5 lignes × 15 LED), avec
    /// l'identifiant de transaction 0x3F du Huntsman Mini et 50 octets de données par ligne.
    pub fn set_custom_frame(&self, frame: &crate::reactive::Frame) -> Result<(), String> {
        use crate::reactive::{COLS, ROWS};
        for row in 0..ROWS {
            let mut args = [0u8; 5 + 3 * COLS];
            args[0] = 0;
            args[1] = 0;
            args[2] = row as u8;
            args[3] = 0;
            args[4] = (COLS - 1) as u8;
            for col in 0..COLS {
                let (r, g, b) = frame[row][col];
                args[5 + col * 3] = r;
                args[6 + col * 3] = g;
                args[7 + col * 3] = b;
            }
            self.send_payload_tx(TX_EXTENDED_KBD, 0x0F, 0x03, &args, 0x32)?;
        }
        Ok(())
    }

    // ---- Keymap embarquée des souris (OBM, classe 0x02) ----
    // Réponse de lecture : [profil, bouton, couche, fonction, taille, donnée…].
    // Les souris renvoient toujours la couche 0, même pour une lecture Hypershift.

    /// Liste des identifiants de boutons reconnus par la souris (ex. 1, 2, 3, 4, 5, 9, 10).
    pub fn get_button_ids(&self) -> Result<Vec<u8>, String> {
        let r = self.send_payload_sized(0x02, 0x84, &[0, 0, 0], 0x50)?;
        let count = (r.arguments[0] as usize).min(60);
        Ok(r.arguments[1..1 + count].to_vec())
    }

    /// Lit l'action d'un bouton sur une couche : 0 = normale, 1 = HyperShift.
    /// La souris renvoie toujours « couche 0 » même quand on demande la couche HyperShift :
    /// on ne compare donc pas l'octet de couche de la réponse.
    pub fn get_button_map(&self, profile: u8, button: u8, layer: u8) -> Result<ButtonMap, String> {
        let r = self.send_payload_sized(0x02, 0x8C, &[profile, button, layer], 0x50)?;
        let a = &r.arguments;
        if a[0] != profile || a[1] != button {
            return Err("réponse inattendue pour ce bouton".to_string());
        }
        let mut map = ButtonMap { id: a[3], len: a[4].min(5), data: [0u8; 5] };
        map.data.copy_from_slice(&a[5..10]);
        Ok(map)
    }

    pub fn set_button_map(&self, profile: u8, button: u8, layer: u8, f: &ButtonMap) -> Result<(), String> {
        let len = (f.len as usize).min(5);
        let mut args = vec![profile, button, layer, f.id, len as u8];
        args.extend_from_slice(&f.data[..len]);
        self.send_payload_sized(0x02, 0x0C, &args, 0x50)?;
        Ok(())
    }
}

/// Action affectée à un bouton de la souris (fonction OBM + jusqu'à 5 octets de données).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonMap {
    pub id: u8,
    pub len: u8,
    pub data: [u8; 5],
}

impl ButtonMap {
    /// Vrai si les deux actions ont le même effet (l'appareil peut recopier les octets de données
    /// différemment, par exemple `len 1` + 4 octets non nuls pour le DPI momentané).
    pub fn same_action(&self, other: &ButtonMap) -> bool {
        let n = (self.len as usize).min(5);
        self.id == other.id && self.data[..n] == other.data[..n]
    }

    pub fn raw(id: u8, data: &[u8]) -> Self {
        let mut buf = [0u8; 5];
        let n = data.len().min(5);
        buf[..n].copy_from_slice(&data[..n]);
        Self { id, len: n as u8, data: buf }
    }

    /// Bouton de souris standard (1 gauche, 2 droit, 3 milieu, 4 précédent, 5 suivant, 9/10 molette).
    pub fn mouse_button(button: u8) -> Self {
        Self::raw(1, &[button])
    }

    /// Touche clavier : usage HID (page 7) + modificateurs (1 Ctrl, 2 Maj, 4 Alt, 8 Win, 16 Ctrl D, 32 Maj D, 64 Alt D, 128 Win D).
    pub fn key(modifiers: u8, usage: u8) -> Self {
        Self::raw(2, &[modifiers, usage])
    }

    /// Rien (bouton désactivé).
    pub fn off() -> Self {
        Self::raw(0, &[])
    }

    /// DPI momentané ("clutch") : la sensibilité passe à x × y tant que le bouton est tenu.
    pub fn dpi_clutch(x: u16, y: u16) -> Self {
        Self::raw(6, &[5, (x >> 8) as u8, x as u8, (y >> 8) as u8, y as u8])
    }

    /// Touche HyperShift (gâchette) : tant qu'elle est tenue, les autres boutons suivent la couche 1.
    pub fn hypershift() -> Self {
        Self::raw(12, &[1])
    }

    pub fn is_hypershift(&self) -> bool {
        self.id == 12
    }
}

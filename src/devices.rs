use crate::razer::DEFAULT_TX_ID;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Mouse,
    Keyboard,
}

#[derive(Debug, Clone, Copy)]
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

pub const KNOWN: [DeviceDef; 2] = [BASILISK, HUNTSMAN];

pub fn by_pid(pid: u16) -> Option<&'static DeviceDef> {
    KNOWN.iter().find(|d| d.pid == pid)
}

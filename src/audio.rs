//! Audio Windows (Core Audio) : volume et sourdine de la sortie (casque) et de l'entrée (micro).
//! On interroge Windows directement en COM (pas de dépendance en plus, pas de pilote).

use std::ffi::c_void;
use std::ptr;

use windows_sys::core::{GUID, HRESULT};

type Hr = HRESULT;

/// Sortie audio par défaut (casque / enceintes).
pub const OUTPUT: u32 = 0;
/// Entrée audio par défaut (micro).
pub const INPUT: u32 = 1;

const E_CONSOLE: u32 = 0;
const CLSCTX_ALL: u32 = 23;
const STGM_READ: u32 = 0;
const COINIT_MULTITHREADED: u32 = 0;

const VT_BSTR: u16 = 8;
const VT_LPWSTR: u16 = 31;

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *const c_void, coinit: u32) -> Hr;
    fn CoUninitialize();
    fn CoCreateInstance(clsid: *const GUID, outer: *mut c_void, ctx: u32, iid: *const GUID, out: *mut *mut c_void) -> Hr;
    fn PropVariantClear(p: *mut PropVariant) -> Hr;
    fn CoTaskMemFree(p: *mut c_void);
}

const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
const IID_IMM_DEVICE_COLLECTION: GUID = GUID::from_u128(0x0BD7A1BE_7A1A_44DB_8397_CC5392387B5E);
const IID_IMM_DEVICE: GUID = GUID::from_u128(0xD666063F_1587_4E43_81F1_B948E807363F);
const IID_IAUDIO_ENDPOINT_VOLUME: GUID = GUID::from_u128(0x5CDF2C82_841E_4546_9722_0CF74078229A);
const IID_IPROPERTY_STORE: GUID = GUID::from_u128(0x886D8EEB_8CF2_4446_8D02_CDBA1DBDCF99);
const IID_IAUDIO_METER_INFORMATION: GUID = GUID::from_u128(0xC02216F6_8C67_4B5B_9D00_D008E73E0064);
/// Client COM non documenté (mais stable depuis Windows 7) pour choisir le périphérique audio par défaut.
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870AF99C_171D_4F9E_AF0D_E63DF40C2BC9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xF8679F50_850A_41CF_9C72_430F290290C8);
/// Rôles Windows d'un périphérique de sortie : général (console), multimédia, communications.
const DEFAULT_ROLES: [i32; 3] = [0, 1, 2];

/// Clé de propriété « Nom convivial » de l'appareil (PKEY_Device_FriendlyName).
const PKEY_DEVICE_FRIENDLY_NAME: PropertyKey = PropertyKey {
    fmtid: GUID::from_u128(0xA45C254E_DF1C_4EFD_8020_67D146A850E0),
    pid: 14,
};

// ---- Tables de méthodes COM (l'ordre des champs suit exactement l'ordre des méthodes Windows) ----

#[repr(C)]
struct IUnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> Hr,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct MmDeviceEnumeratorVtbl {
    base: IUnknownVtbl,
    enum_audio_endpoints: unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> Hr,
    get_default_audio_endpoint: unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> Hr,
    get_device: unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> Hr,
    register_endpoint_notification_callback: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hr,
    unregister_endpoint_notification_callback: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hr,
}

#[repr(C)]
struct MmDeviceCollectionVtbl {
    base: IUnknownVtbl,
    get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hr,
    item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Hr,
}

#[repr(C)]
struct MmDeviceVtbl {
    base: IUnknownVtbl,
    activate: unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> Hr,
    open_property_store: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Hr,
    get_id: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> Hr,
    get_state: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hr,
}

#[repr(C)]
struct AudioEndpointVolumeVtbl {
    base: IUnknownVtbl,
    register_control_change_notify: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hr,
    unregister_control_change_notify: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hr,
    get_channel_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hr,
    set_master_volume_level: unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> Hr,
    set_master_volume_level_scalar: unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> Hr,
    get_master_volume_level: unsafe extern "system" fn(*mut c_void, *mut f32) -> Hr,
    get_master_volume_level_scalar: unsafe extern "system" fn(*mut c_void, *mut f32) -> Hr,
    set_channel_volume_level: unsafe extern "system" fn(*mut c_void, u32, f32, *const GUID) -> Hr,
    set_channel_volume_level_scalar: unsafe extern "system" fn(*mut c_void, u32, f32, *const GUID) -> Hr,
    get_channel_volume_level: unsafe extern "system" fn(*mut c_void, u32, *mut f32) -> Hr,
    get_channel_volume_level_scalar: unsafe extern "system" fn(*mut c_void, u32, *mut f32) -> Hr,
    set_mute: unsafe extern "system" fn(*mut c_void, i32, *const GUID) -> Hr,
    get_mute: unsafe extern "system" fn(*mut c_void, *mut i32) -> Hr,
}

#[repr(C)]
struct AudioMeterInformationVtbl {
    base: IUnknownVtbl,
    get_peak_value: unsafe extern "system" fn(*mut c_void, *mut f32) -> Hr,
    get_metering_channel_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hr,
    get_channels_peak_values: unsafe extern "system" fn(*mut c_void, u32, *mut f32) -> Hr,
    query_hardware_support: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hr,
}

/// IPolicyConfig (interface non documentée) : seule la position des méthodes compte. On n'appelle
/// que SetDefaultEndpoint ; les emplacements précédents ne servent qu'à respecter l'ordre Windows.
#[repr(C)]
struct PolicyConfigVtbl {
    base: IUnknownVtbl,
    get_mix_format: usize,
    get_device_format: usize,
    reset_device_format: usize,
    set_device_format: usize,
    get_processing_period: usize,
    set_processing_period: usize,
    get_share_mode: usize,
    set_share_mode: usize,
    get_property_value: usize,
    set_property_value: usize,
    set_default_endpoint: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> Hr,
    set_endpoint_visibility: usize,
}

#[repr(C)]
struct PropertyStoreVtbl {
    base: IUnknownVtbl,
    get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hr,
    get_at: unsafe extern "system" fn(*mut c_void, u32, *mut PropertyKey) -> Hr,
    get_value: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariant) -> Hr,
    set_value: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *const PropVariant) -> Hr,
    commit: unsafe extern "system" fn(*mut c_void) -> Hr,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PropertyKey {
    fmtid: GUID,
    pid: u32,
}

/// PROPVARIANT minimal : en-tête (vt + réservés) suivi de l'union (2 pointeurs de large).
#[repr(C)]
struct PropVariant {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    data: [usize; 2],
}

/// Pointeur COM libéré automatiquement (Release).
struct Com(*mut c_void);

impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() {
                let vt = *(self.0 as *const *const IUnknownVtbl);
                ((*vt).release)(self.0);
            }
        }
    }
}

/// État d'un périphérique audio (sortie ou entrée).
#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    pub name: String,
    /// Identifiant Windows du périphérique (« {0.0.0.00000000}.{…} »).
    pub id: String,
    /// Volume de 0 à 1.
    pub volume: f32,
    pub mute: bool,
    /// Balance gauche/droite de -1 (tout à gauche) à +1 (tout à droite) ; 0 au centre.
    pub balance: f32,
    /// Vrai si la sortie a exactement deux canaux : la balance peut alors être réglée.
    pub stereo: bool,
}

/// Sortie audio active proposée au choix de l'utilisateur (casque, haut-parleurs, THX…).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
}

/// État audio lu par le thread de fond.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioState {
    pub output: Option<Result<Endpoint, String>>,
    pub input: Option<Result<Endpoint, String>>,
    /// Toutes les sorties actives, dans l'ordre de Windows.
    pub outputs: Vec<OutputDevice>,
}

/// À appeler une fois sur le thread qui utilisera l'audio. Renvoie vrai s'il faut appeler uninit.
pub fn init() -> bool {
    let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED) };
    hr >= 0
}

pub fn uninit() {
    unsafe { CoUninitialize() }
}

fn flow_label(flow: u32) -> (&'static str, &'static str) {
    if flow == OUTPUT { ("sortie audio", "aucune sortie audio détectée") } else { ("entrée micro", "aucun micro détecté") }
}

unsafe fn enumerator() -> Result<Com, String> {
    let mut p: *mut c_void = ptr::null_mut();
    let hr = unsafe {
        CoCreateInstance(&CLSID_MM_DEVICE_ENUMERATOR, ptr::null_mut(), CLSCTX_ALL, &IID_IMM_DEVICE_ENUMERATOR, &mut p)
    };
    if hr < 0 || p.is_null() {
        return Err(format!("audio Windows indisponible ({hr:#x})"));
    }
    Ok(Com(p))
}

/// Ouvre le périphérique par défaut (sortie ou entrée) et son contrôle de volume.
unsafe fn open_volume(flow: u32) -> Result<(Com, Com, Com), String> {
    let (_, none) = flow_label(flow);
    unsafe {
        let en = enumerator()?;
        let en_vt = &**(en.0 as *mut *const MmDeviceEnumeratorVtbl);
        let mut dev: *mut c_void = ptr::null_mut();
        let hr = (en_vt.get_default_audio_endpoint)(en.0, flow, E_CONSOLE, &mut dev);
        if hr < 0 || dev.is_null() {
            return Err(none.to_string());
        }
        let dev = Com(dev);
        let dev_vt = &**(dev.0 as *mut *const MmDeviceVtbl);
        let mut vol: *mut c_void = ptr::null_mut();
        let hr = (dev_vt.activate)(dev.0, &IID_IAUDIO_ENDPOINT_VOLUME, CLSCTX_ALL, ptr::null(), &mut vol);
        if hr < 0 || vol.is_null() {
            return Err(format!("volume non contrôlable ({hr:#x})"));
        }
        Ok((dev, Com(vol), en))
    }
}

/// Nom lisible du périphérique (« Casque (Realtek(R) Audio) »…).
unsafe fn friendly_name(dev: &Com) -> Option<String> {
    unsafe {
        let dev_vt = &**(dev.0 as *mut *const MmDeviceVtbl);
        let mut store: *mut c_void = ptr::null_mut();
        if (dev_vt.open_property_store)(dev.0, STGM_READ, &mut store) < 0 || store.is_null() {
            return None;
        }
        let store = Com(store);
        let st_vt = &**(store.0 as *mut *const PropertyStoreVtbl);
        let mut pv = PropVariant { vt: 0, r1: 0, r2: 0, r3: 0, data: [0; 2] };
        if (st_vt.get_value)(store.0, &PKEY_DEVICE_FRIENDLY_NAME, &mut pv) < 0 {
            return None;
        }
        let name = if pv.vt == VT_LPWSTR || pv.vt == VT_BSTR {
            let ptr = pv.data[0] as *const u16;
            if ptr.is_null() {
                None
            } else {
                let mut len = 0usize;
                while *ptr.add(len) != 0 && len < 512 {
                    len += 1;
                }
                Some(String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len)))
            }
        } else {
            None
        };
        let _ = PropVariantClear(&mut pv);
        name.filter(|n| !n.trim().is_empty())
    }
}

/// Identifiant Windows du périphérique (chaîne allouée par Windows, libérée aussitôt copiée).
unsafe fn device_id(dev: &Com) -> Option<String> {
    unsafe {
        let dev_vt = &**(dev.0 as *mut *const MmDeviceVtbl);
        let mut raw: *mut u16 = ptr::null_mut();
        if (dev_vt.get_id)(dev.0, &mut raw) < 0 || raw.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *raw.add(len) != 0 && len < 512 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw as *mut c_void);
        Some(s)
    }
}

/// Lit le nom, le volume, la sourdine et la balance du périphérique par défaut.
pub fn read(flow: u32) -> Result<Endpoint, String> {
    unsafe {
        let (dev, vol, _en) = open_volume(flow)?;
        let vol_vt = &**(vol.0 as *mut *const AudioEndpointVolumeVtbl);
        let mut scalar: f32 = 0.0;
        let mut mute: i32 = 0;
        let hr = (vol_vt.get_master_volume_level_scalar)(vol.0, &mut scalar);
        if hr < 0 {
            return Err(format!("lecture du volume impossible ({hr:#x})"));
        }
        let _ = (vol_vt.get_mute)(vol.0, &mut mute);
        let id = device_id(&dev).unwrap_or_default();
        let (kind, _) = flow_label(flow);
        let name = friendly_name(&dev).unwrap_or_else(|| format!("Périphérique ({kind})"));
        // Balance : seulement pour une sortie stéréo. Le volume maître est le plus fort des deux canaux.
        let mut channels = 0u32;
        let stereo = flow == OUTPUT && (vol_vt.get_channel_count)(vol.0, &mut channels) >= 0 && channels == 2;
        let mut balance = 0.0f32;
        if stereo {
            let (mut left, mut right) = (0.0f32, 0.0f32);
            let ok_l = (vol_vt.get_channel_volume_level_scalar)(vol.0, 0, &mut left) >= 0;
            let ok_r = (vol_vt.get_channel_volume_level_scalar)(vol.0, 1, &mut right) >= 0;
            let hi = left.max(right);
            if ok_l && ok_r && hi > 0.001 {
                balance = if left >= right { -(1.0 - right / hi) } else { 1.0 - left / hi };
                // Les arrondis de Windows ne doivent pas afficher une balance fantôme autour de zéro.
                if balance.abs() < 0.011 {
                    balance = 0.0;
                }
            }
        }
        Ok(Endpoint {
            name,
            id,
            volume: scalar.clamp(0.0, 1.0),
            mute: mute != 0,
            balance: balance.clamp(-1.0, 1.0),
            stereo,
        })
    }
}

/// Règle le volume (0 à 1) du périphérique par défaut.
pub fn set_volume(flow: u32, volume: f32) -> Result<(), String> {
    unsafe {
        let (_dev, vol, _en) = open_volume(flow)?;
        let vol_vt = &**(vol.0 as *mut *const AudioEndpointVolumeVtbl);
        let hr = (vol_vt.set_master_volume_level_scalar)(vol.0, volume.clamp(0.0, 1.0), ptr::null());
        if hr < 0 { Err(format!("réglage du volume refusé ({hr:#x})")) } else { Ok(()) }
    }
}

/// Applique la balance gauche/droite (-1 = tout à gauche, +1 = tout à droite) à la sortie par
/// défaut : le volume maître est conservé et chaque canal reçoit sa part. Sans effet si la
/// sortie n'a pas exactement deux canaux.
pub fn apply_balance(flow: u32, balance: f32) -> Result<(), String> {
    unsafe {
        let (_dev, vol, _en) = open_volume(flow)?;
        let vol_vt = &**(vol.0 as *mut *const AudioEndpointVolumeVtbl);
        let mut channels = 0u32;
        if (vol_vt.get_channel_count)(vol.0, &mut channels) < 0 || channels != 2 {
            return Ok(());
        }
        let mut master: f32 = 0.0;
        if (vol_vt.get_master_volume_level_scalar)(vol.0, &mut master) < 0 {
            return Err("lecture du volume impossible".to_string());
        }
        let b = balance.clamp(-1.0, 1.0);
        // Un canal ne peut pas dépasser le volume maître : on reste à master au maximum.
        let left = (master * if b > 0.0 { 1.0 - b } else { 1.0 }).min(master);
        let right = (master * if b < 0.0 { 1.0 + b } else { 1.0 }).min(master);
        let hr_l = (vol_vt.set_channel_volume_level_scalar)(vol.0, 0, left, ptr::null());
        let hr_r = (vol_vt.set_channel_volume_level_scalar)(vol.0, 1, right, ptr::null());
        if hr_l < 0 || hr_r < 0 {
            Err(format!("balance refusée ({hr_l:#x}, {hr_r:#x})"))
        } else {
            Ok(())
        }
    }
}

/// Choisit la sortie audio par défaut de Windows (id = identifiant d'un périphérique de sortie).
/// Passe par l'interface non documentée IPolicyConfig, comme les petits utilitaires de bascule
/// de sortie : rien n'est installé, seuls les rôles par défaut de Windows changent.
pub fn set_default_output(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("périphérique inconnu".to_string());
    }
    let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut p: *mut c_void = ptr::null_mut();
        let hr = CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, ptr::null_mut(), CLSCTX_ALL, &IID_IPOLICY_CONFIG, &mut p);
        if hr < 0 || p.is_null() {
            return Err(format!("sélection de sortie indisponible ({hr:#x})"));
        }
        let pc = Com(p);
        let vt = &**(pc.0 as *mut *const PolicyConfigVtbl);
        let mut first_err = 0i32;
        for role in DEFAULT_ROLES {
            let hr = (vt.set_default_endpoint)(pc.0, wide.as_ptr(), role);
            if hr < 0 && first_err == 0 {
                first_err = hr;
            }
        }
        if first_err < 0 { Err(format!("Windows a refusé ce changement ({first_err:#x})")) } else { Ok(()) }
    }
}

/// Active ou coupe la sourdine du périphérique par défaut.
pub fn set_mute(flow: u32, mute: bool) -> Result<(), String> {
    unsafe {
        let (_dev, vol, _en) = open_volume(flow)?;
        let vol_vt = &**(vol.0 as *mut *const AudioEndpointVolumeVtbl);
        let hr = (vol_vt.set_mute)(vol.0, if mute { 1 } else { 0 }, ptr::null());
        if hr < 0 { Err(format!("sourdine refusée ({hr:#x})")) } else { Ok(()) }
    }
}

/// Liste les sorties audio actives (nom + identifiant Windows), pour le choix de la sortie par défaut.
pub fn list_outputs() -> Vec<OutputDevice> {
    unsafe {
        let Ok(en) = enumerator() else { return Vec::new() };
        let en_vt = &**(en.0 as *mut *const MmDeviceEnumeratorVtbl);
        let mut coll: *mut c_void = ptr::null_mut();
        // DEVICE_STATE_ACTIVE = 0x1
        if (en_vt.enum_audio_endpoints)(en.0, OUTPUT, 0x1, &mut coll) < 0 || coll.is_null() {
            return Vec::new();
        }
        let coll = Com(coll);
        let c_vt = &**(coll.0 as *mut *const MmDeviceCollectionVtbl);
        let mut out = Vec::new();
        let mut count = 0u32;
        if (c_vt.get_count)(coll.0, &mut count) < 0 {
            return out;
        }
        for i in 0..count.min(32) {
            let mut dev: *mut c_void = ptr::null_mut();
            if (c_vt.item)(coll.0, i, &mut dev) >= 0 && !dev.is_null() {
                let dev = Com(dev);
                if let (Some(id), Some(name)) = (device_id(&dev), friendly_name(&dev)) {
                    out.push(OutputDevice { id, name });
                }
            }
        }
        out
    }
}

/// Niveau instantané du micro par défaut (0 à 1) pour le vumètre de l'application.
pub fn input_peak() -> Result<f32, String> {
    unsafe {
        let en = enumerator()?;
        let en_vt = &**(en.0 as *mut *const MmDeviceEnumeratorVtbl);
        let mut raw: *mut c_void = ptr::null_mut();
        let hr = (en_vt.get_default_audio_endpoint)(en.0, INPUT, E_CONSOLE, &mut raw);
        if hr < 0 || raw.is_null() {
            return Err(flow_label(INPUT).1.to_string());
        }
        let dev = Com(raw);
        let dev_vt = &**(dev.0 as *mut *const MmDeviceVtbl);
        let mut meter: *mut c_void = ptr::null_mut();
        let hr = (dev_vt.activate)(dev.0, &IID_IAUDIO_METER_INFORMATION, CLSCTX_ALL, ptr::null(), &mut meter);
        if hr < 0 || meter.is_null() {
            return Err(format!("niveau du micro indisponible ({hr:#x})"));
        }
        let meter = Com(meter);
        let m_vt = &**(meter.0 as *mut *const AudioMeterInformationVtbl);
        let mut peak: f32 = 0.0;
        if (m_vt.get_peak_value)(meter.0, &mut peak) < 0 {
            return Err("lecture du niveau impossible".to_string());
        }
        Ok(peak.clamp(0.0, 1.0))
    }
}

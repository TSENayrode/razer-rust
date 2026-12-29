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
}

const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
const IID_IMM_DEVICE_COLLECTION: GUID = GUID::from_u128(0x0BD7A1BE_7A1A_44DB_8397_CC5392387B5E);
const IID_IMM_DEVICE: GUID = GUID::from_u128(0xD666063F_1587_4E43_81F1_B948E807363F);
const IID_IAUDIO_ENDPOINT_VOLUME: GUID = GUID::from_u128(0x5CDF2C82_841E_4546_9722_0CF74078229A);
const IID_IPROPERTY_STORE: GUID = GUID::from_u128(0x886D8EEB_8CF2_4446_8D02_CDBA1DBDCF99);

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
#[derive(Debug, Clone)]
pub struct Endpoint {
    pub name: String,
    /// Volume de 0 à 1.
    pub volume: f32,
    pub mute: bool,
}

/// État audio lu par le thread de fond.
#[derive(Debug, Clone, Default)]
pub struct AudioState {
    pub output: Option<Result<Endpoint, String>>,
    pub input: Option<Result<Endpoint, String>>,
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

/// Lit le nom, le volume et la sourdine du périphérique par défaut.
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
        let (kind, _) = flow_label(flow);
        let name = friendly_name(&dev).unwrap_or_else(|| format!("Périphérique ({kind})"));
        Ok(Endpoint { name, volume: scalar.clamp(0.0, 1.0), mute: mute != 0 })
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

/// Active ou coupe la sourdine du périphérique par défaut.
pub fn set_mute(flow: u32, mute: bool) -> Result<(), String> {
    unsafe {
        let (_dev, vol, _en) = open_volume(flow)?;
        let vol_vt = &**(vol.0 as *mut *const AudioEndpointVolumeVtbl);
        let hr = (vol_vt.set_mute)(vol.0, if mute { 1 } else { 0 }, ptr::null());
        if hr < 0 { Err(format!("sourdine refusée ({hr:#x})")) } else { Ok(()) }
    }
}

/// Liste les sorties audio actives (pour information / diagnostic).
pub fn list_outputs() -> Vec<String> {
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
                if let Some(name) = friendly_name(&dev) {
                    out.push(name);
                }
            }
        }
        out
    }
}

//! Accès HID minimal sous Windows (sans dépendance C).
//! Énumère les interfaces HID Razer et envoie/reçoit des feature reports.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    GUID_DEVINTERFACE_HID, HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FreePreparsedData, HidD_GetAttributes,
    HidD_GetFeature, HidD_GetPreparsedData, HidD_GetProductString, HidD_SetFeature, HidP_GetCaps,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

pub const RAZER_VID: u16 = 0x1532;
const HIDP_STATUS_SUCCESS: i32 = 0x0011_0000;

#[derive(Debug, Clone)]
pub struct HidInterface {
    pub path: Vec<u16>,
    pub vid: u16,
    pub pid: u16,
    pub version: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub feature_len: u16,
    pub input_len: u16,
    pub output_len: u16,
}

fn wide_to_string(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

impl HidInterface {
    pub fn path_string(&self) -> String {
        wide_to_string(&self.path)
    }
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn open_path(path: &[u16]) -> Option<OwnedHandle> {
    // Windows réserve la lecture/écriture des collections clavier/souris au système.
    // Les IOCTL de feature reports sont FILE_ANY_ACCESS : un accès nul suffit.
    for access in [GENERIC_READ | GENERIC_WRITE, 0] {
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if handle != INVALID_HANDLE_VALUE && !handle.is_null() {
            return Some(OwnedHandle(handle));
        }
    }
    None
}

fn describe(handle: HANDLE, path: &[u16]) -> Option<HidInterface> {
    unsafe {
        let mut attrs = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            VendorID: 0,
            ProductID: 0,
            VersionNumber: 0,
        };
        if HidD_GetAttributes(handle, &mut attrs) == 0 {
            return None;
        }

        let mut preparsed: isize = 0;
        if HidD_GetPreparsedData(handle, &mut preparsed) == 0 || preparsed == 0 {
            return None;
        }
        let mut caps = HIDP_CAPS::default();
        let status = HidP_GetCaps(preparsed, &mut caps);
        HidD_FreePreparsedData(preparsed);
        if status != HIDP_STATUS_SUCCESS {
            return None;
        }

        Some(HidInterface {
            path: path.to_vec(),
            vid: attrs.VendorID,
            pid: attrs.ProductID,
            version: attrs.VersionNumber,
            usage_page: caps.UsagePage,
            usage: caps.Usage,
            feature_len: caps.FeatureReportByteLength,
            input_len: caps.InputReportByteLength,
            output_len: caps.OutputReportByteLength,
        })
    }
}

/// Énumère toutes les interfaces HID présentes.
pub fn enumerate_hid() -> Vec<HidInterface> {
    let mut out = Vec::new();
    unsafe {
        let set = SetupDiGetClassDevsW(
            &GUID_DEVINTERFACE_HID,
            ptr::null(),
            ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        // HDEVINFO est un isize dans windows-sys 0.101 (-1 = INVALID_HANDLE_VALUE).
        if set == 0 || set == -1 {
            return out;
        }

        let mut index = 0u32;
        loop {
            let mut did = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                InterfaceClassGuid: GUID_DEVINTERFACE_HID,
                Flags: 0,
                Reserved: 0,
            };
            let ok = SetupDiEnumDeviceInterfaces(set, ptr::null(), &GUID_DEVINTERFACE_HID, index, &mut did);
            if ok == 0 {
                break;
            }
            index += 1;

            let mut required = 0u32;
            SetupDiGetDeviceInterfaceDetailW(set, &did, ptr::null_mut(), 0, &mut required, ptr::null_mut());
            if required == 0 {
                continue;
            }
            let mut buf = vec![0u8; required as usize];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let ok = SetupDiGetDeviceInterfaceDetailW(
                set,
                &did,
                detail,
                required,
                &mut required,
                ptr::null_mut(),
            );
            if ok == 0 {
                continue;
            }
            let path_ptr = ptr::addr_of!((*detail).DevicePath) as *const u16;
            let mut path = Vec::new();
            let mut i = 0usize;
            loop {
                let c = *path_ptr.add(i);
                path.push(c);
                if c == 0 || i > 2048 {
                    break;
                }
                i += 1;
            }

            if let Some(handle) = open_path(&path) {
                if let Some(info) = describe(handle.0, &path) {
                    out.push(info);
                }
            }
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    out
}

pub fn last_error() -> u32 {
    unsafe { GetLastError() }
}

/// Nom du produit déclaré par Windows pour cette interface (chaîne « Product »), s'il existe.
pub fn product_name(info: &HidInterface) -> Option<String> {
    let handle = open_path(&info.path)?;
    let mut buf = [0u16; 128];
    let ok = unsafe {
        HidD_GetProductString(handle.0, buf.as_mut_ptr() as *mut c_void, (buf.len() * size_of::<u16>()) as u32)
    };
    if ok == 0 {
        return None;
    }
    let name = wide_to_string(&buf).trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// Poignée ouverte vers une interface HID.
pub struct HidHandle {
    handle: OwnedHandle,
    pub feature_len: u16,
}

impl HidHandle {
    pub fn open(info: &HidInterface) -> Result<Self, String> {
        let handle = open_path(&info.path).ok_or_else(|| format!("impossible d'ouvrir l'interface HID (erreur {})", last_error()))?;
        Ok(Self {
            handle,
            feature_len: info.feature_len,
        })
    }

    pub fn send_feature(&self, buf: &[u8]) -> Result<(), String> {
        let ok = unsafe { HidD_SetFeature(self.handle.0, buf.as_ptr() as *const c_void, buf.len() as u32) };
        if ok == 0 {
            Err(format!("SetFeature a échoué (erreur {})", last_error()))
        } else {
            Ok(())
        }
    }

    pub fn get_feature(&self, buf: &mut [u8]) -> Result<(), String> {
        let ok = unsafe { HidD_GetFeature(self.handle.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) };
        if ok == 0 {
            Err(format!("GetFeature a échoué (erreur {})", last_error()))
        } else {
            Ok(())
        }
    }
}

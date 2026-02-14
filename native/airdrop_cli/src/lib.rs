#![allow(clippy::not_unsafe_ptr_arg_deref)]

mod continuity;
mod scanner;

use std::ffi::{c_char, c_int, CString};
use std::cell::RefCell;

use scanner::Scanner;

thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::default());
}

fn set_last_error(msg: impl Into<String>) {
    let c = CString::new(msg.into()).unwrap_or_default();
    LAST_ERROR.with(|e| *e.borrow_mut() = c);
}

/// Device info returned by the scanner, laid out for C FFI.
#[repr(C)]
pub struct AirdropDevice {
    pub id: *mut c_char,
    pub name: *mut c_char,
    pub rssi: i16,
    pub is_airdrop: c_int,
    pub manufacturer_data: *mut u8,
    pub manufacturer_data_len: u32,
}

#[repr(C)]
pub struct AirdropDeviceList {
    pub devices: *mut AirdropDevice,
    pub count: u32,
}

// ---------------------------------------------------------------------------
// C ABI
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn airdrop_scanner_new() -> *mut Scanner {
    match Scanner::new() {
        Ok(s) => Box::into_raw(Box::new(s)),
        Err(e) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
pub extern "C" fn airdrop_scanner_free(scanner: *mut Scanner) {
    if scanner.is_null() {
        return;
    }
    let scanner = unsafe { Box::from_raw(scanner) };
    scanner.stop_scan();
    drop(scanner);
}

#[no_mangle]
pub extern "C" fn airdrop_start_scan(scanner: *mut Scanner) -> c_int {
    let Some(scanner) = (unsafe { scanner.as_ref() }) else {
        set_last_error("null scanner");
        return -1;
    };
    match scanner.start_scan() {
        Ok(()) => 0,
        Err(e) => {
            set_last_error(e);
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn airdrop_stop_scan(scanner: *mut Scanner) -> c_int {
    let Some(scanner) = (unsafe { scanner.as_ref() }) else {
        set_last_error("null scanner");
        return -1;
    };
    scanner.stop_scan();
    0
}

#[no_mangle]
pub extern "C" fn airdrop_get_devices(scanner: *mut Scanner) -> AirdropDeviceList {
    let Some(scanner) = (unsafe { scanner.as_ref() }) else {
        set_last_error("null scanner");
        return AirdropDeviceList {
            devices: std::ptr::null_mut(),
            count: 0,
        };
    };
    let infos = scanner.get_devices();
    let count = infos.len() as u32;
    if infos.is_empty() {
        return AirdropDeviceList {
            devices: std::ptr::null_mut(),
            count: 0,
        };
    }
    let mut devices: Vec<AirdropDevice> = Vec::with_capacity(infos.len());
    for info in infos {
        let id = CString::new(info.id).unwrap_or_default().into_raw();
        let name = match info.name {
            Some(n) => CString::new(n).unwrap_or_default().into_raw(),
            None => std::ptr::null_mut(),
        };
        let (mfr_ptr, mfr_len) = if info.manufacturer_data.is_empty() {
            (std::ptr::null_mut(), 0u32)
        } else {
            let mut data = info.manufacturer_data.into_boxed_slice();
            let ptr = data.as_mut_ptr();
            let len = data.len() as u32;
            std::mem::forget(data);
            (ptr, len)
        };
        devices.push(AirdropDevice {
            id,
            name,
            rssi: info.rssi,
            is_airdrop: if info.is_airdrop { 1 } else { 0 },
            manufacturer_data: mfr_ptr,
            manufacturer_data_len: mfr_len,
        });
    }
    let mut boxed = devices.into_boxed_slice();
    let ptr = boxed.as_mut_ptr();
    std::mem::forget(boxed);
    AirdropDeviceList {
        devices: ptr,
        count,
    }
}

#[no_mangle]
pub extern "C" fn airdrop_device_list_free(list: AirdropDeviceList) {
    if list.devices.is_null() || list.count == 0 {
        return;
    }
    let devices =
        unsafe { Vec::from_raw_parts(list.devices, list.count as usize, list.count as usize) };
    for d in devices {
        if !d.id.is_null() {
            drop(unsafe { CString::from_raw(d.id) });
        }
        if !d.name.is_null() {
            drop(unsafe { CString::from_raw(d.name) });
        }
        if !d.manufacturer_data.is_null() && d.manufacturer_data_len > 0 {
            drop(unsafe {
                Vec::from_raw_parts(
                    d.manufacturer_data,
                    d.manufacturer_data_len as usize,
                    d.manufacturer_data_len as usize,
                )
            });
        }
    }
}

/// Returns `1` if the scanner is currently scanning, `0` if not, `-1` on error.
#[no_mangle]
pub extern "C" fn airdrop_is_scanning(scanner: *mut Scanner) -> c_int {
    let Some(scanner) = (unsafe { scanner.as_ref() }) else {
        set_last_error("null scanner");
        return -1;
    };
    if scanner.is_scanning() { 1 } else { 0 }
}

/// Parses Apple Continuity manufacturer data and returns `1` if it contains an
/// AirDrop advertisement (type `0x05`), `0` otherwise, `-1` on error.
#[no_mangle]
pub unsafe extern "C" fn airdrop_parse_continuity(
    data: *const u8,
    len: u32,
) -> c_int {
    if data.is_null() {
        return -1;
    }
    let bytes = std::slice::from_raw_parts(data, len as usize);
    if continuity::contains_airdrop(bytes) { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn airdrop_last_error() -> *const c_char {
    LAST_ERROR.with(|e| e.borrow().as_ptr())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanner_lifecycle() {
        let scanner = airdrop_scanner_new();
        assert!(!scanner.is_null());
        airdrop_scanner_free(scanner);
    }

    #[test]
    fn null_scanner_is_safe() {
        assert_eq!(airdrop_start_scan(std::ptr::null_mut()), -1);
        assert_eq!(airdrop_stop_scan(std::ptr::null_mut()), -1);
        assert_eq!(airdrop_is_scanning(std::ptr::null_mut()), -1);
    }

    #[test]
    fn empty_device_list_free_is_safe() {
        let list = AirdropDeviceList {
            devices: std::ptr::null_mut(),
            count: 0,
        };
        airdrop_device_list_free(list);
    }
}

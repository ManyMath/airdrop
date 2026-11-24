#![allow(clippy::not_unsafe_ptr_arg_deref)]

#[cfg(target_os = "android")]
mod android_jni;
#[cfg(target_os = "linux")]
mod avahi_linux;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod awdl_peers_apple;
mod ble_adv;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod bonjour_apple;
mod capabilities;
mod continuity;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod darwin_awdl;
#[cfg(target_os = "linux")]
mod owly_linux;
mod scanner;
mod transfer;

pub use ble_adv::{airdrop_ble_advertiser_start, airdrop_ble_advertiser_stop};
pub use capabilities::airdrop_probe_capabilities;
pub use transfer::{
    airdrop_browse_mdns, airdrop_browse_p2p, airdrop_build_ble_advert_v3, airdrop_bytes_free,
    airdrop_discover_peer, airdrop_interface_ipv6_link_local, airdrop_interface_scope_id,
    airdrop_owly_status, airdrop_receiver_poll_events, airdrop_receiver_port,
    airdrop_receiver_respond, airdrop_receiver_start, airdrop_receiver_stop, airdrop_send_cancel,
    airdrop_send_files, airdrop_send_files_start, airdrop_send_free, airdrop_send_poll,
    airdrop_send_urls, airdrop_string_free,
};

use std::cell::RefCell;
use std::ffi::{c_char, c_int, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

use scanner::Scanner;

thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::default());
}

fn set_last_error(msg: impl Into<String>) {
    let clean: String = msg.into().chars().filter(|&c| c != '\0').collect();
    let c = CString::new(clean).unwrap_or_default();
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
    match catch_unwind(Scanner::new) {
        Ok(Ok(s)) => Box::into_raw(Box::new(s)),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_scanner_new");
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
pub extern "C" fn airdrop_scanner_free(scanner: *mut Scanner) {
    if scanner.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let scanner = unsafe { Box::from_raw(scanner) };
        scanner.stop_scan();
        drop(scanner);
    }));
}

#[no_mangle]
pub extern "C" fn airdrop_start_scan(scanner: *mut Scanner) -> c_int {
    let Some(scanner) = (unsafe { scanner.as_ref() }) else {
        set_last_error("null scanner");
        return -1;
    };
    match catch_unwind(AssertUnwindSafe(|| scanner.start_scan())) {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => {
            set_last_error(e);
            -1
        }
        Err(_) => {
            set_last_error("panic in airdrop_start_scan");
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
    match catch_unwind(AssertUnwindSafe(|| scanner.stop_scan())) {
        Ok(()) => 0,
        Err(_) => {
            set_last_error("panic in airdrop_stop_scan");
            -1
        }
    }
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
    let infos = match catch_unwind(AssertUnwindSafe(|| scanner.get_devices())) {
        Ok(v) => v,
        Err(_) => {
            set_last_error("panic in airdrop_get_devices");
            return AirdropDeviceList {
                devices: std::ptr::null_mut(),
                count: 0,
            };
        }
    };
    if infos.is_empty() {
        return AirdropDeviceList {
            devices: std::ptr::null_mut(),
            count: 0,
        };
    }
    let count = u32::try_from(infos.len()).unwrap_or(u32::MAX);
    let mut devices: Vec<AirdropDevice> = Vec::with_capacity(count as usize);
    for info in infos.into_iter().take(count as usize) {
        let id = cstring_sanitized(&info.id).into_raw();
        let name = match info.name {
            Some(ref n) => cstring_sanitized(n).into_raw(),
            None => std::ptr::null_mut(),
        };
        let (mfr_ptr, mfr_len) = if info.manufacturer_data.is_empty() {
            (std::ptr::null_mut(), 0u32)
        } else {
            let mut data = info.manufacturer_data.into_boxed_slice();
            let ptr = data.as_mut_ptr();
            let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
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

fn cstring_sanitized(s: &str) -> CString {
    if !s.contains('\0') {
        CString::new(s).unwrap_or_default()
    } else {
        let cleaned: String = s.chars().filter(|&c| c != '\0').collect();
        CString::new(cleaned).unwrap_or_default()
    }
}

#[no_mangle]
pub extern "C" fn airdrop_device_list_free(list: AirdropDeviceList) {
    if list.devices.is_null() || list.count == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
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
    }));
}

/// Returns `1` if the scanner is currently scanning, `0` if not, `-1` on error.
#[no_mangle]
pub extern "C" fn airdrop_is_scanning(scanner: *mut Scanner) -> c_int {
    let Some(scanner) = (unsafe { scanner.as_ref() }) else {
        set_last_error("null scanner");
        return -1;
    };
    match catch_unwind(AssertUnwindSafe(|| scanner.is_scanning())) {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(_) => {
            set_last_error("panic in airdrop_is_scanning");
            -1
        }
    }
}

/// Parses Apple Continuity manufacturer data and returns `1` if it contains an
/// AirDrop advertisement (type `0x05`), `0` otherwise, `-1` on error.
///
/// # Safety
///
/// When `data` is non-null, `data` must be valid for reads of `len` bytes for
/// the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn airdrop_parse_continuity(data: *const u8, len: u32) -> c_int {
    if data.is_null() {
        return -1;
    }
    let bytes = std::slice::from_raw_parts(data, len as usize);
    if continuity::contains_airdrop(bytes) {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn airdrop_last_error() -> *const c_char {
    LAST_ERROR.with(|e| e.borrow().as_ptr())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanner_lifecycle_and_double_stop_are_safe() {
        let scanner = airdrop_scanner_new();
        assert!(!scanner.is_null());
        assert_eq!(airdrop_is_scanning(scanner), 0);
        assert_eq!(airdrop_stop_scan(scanner), 0);
        assert_eq!(airdrop_stop_scan(scanner), 0);
        let list = airdrop_get_devices(scanner);
        assert_eq!(list.count, 0);
        airdrop_device_list_free(list);
        airdrop_scanner_free(scanner);
    }

    #[test]
    fn null_scanner_is_safe() {
        assert_eq!(airdrop_start_scan(std::ptr::null_mut()), -1);
        assert_eq!(airdrop_stop_scan(std::ptr::null_mut()), -1);
        assert_eq!(airdrop_is_scanning(std::ptr::null_mut()), -1);
        let list = airdrop_get_devices(std::ptr::null_mut());
        assert_eq!(list.count, 0);
        assert!(list.devices.is_null());
    }

    #[test]
    fn empty_device_list_free_is_safe() {
        let list = AirdropDeviceList {
            devices: std::ptr::null_mut(),
            count: 0,
        };
        airdrop_device_list_free(list);
    }

    #[test]
    fn parse_continuity_ffi() {
        let mut data = vec![0x05, 0x12];
        let mut payload = [0u8; 18];
        payload[8] = 1;
        data.extend_from_slice(&payload);
        assert_eq!(
            unsafe { airdrop_parse_continuity(data.as_ptr(), data.len() as u32) },
            1
        );
        assert_eq!(unsafe { airdrop_parse_continuity(std::ptr::null(), 0) }, -1);
    }
}

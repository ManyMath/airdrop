//! Cross-platform Apple AirDrop v3 BLE wake advertisement (`0x004C`, `0x05`),
//! backed by `bluetooth_core::advertise`.
//!
//! - Linux: BlueZ `org.bluez.LEAdvertisingManager1` over system D-Bus
//!   (connectable peripheral at `100 ms` intervals per `BLE-5`).
//! - Windows: WinRT `BluetoothLEAdvertisementPublisher` broadcasting
//!   manufacturer data `0x004C` (`ADV_NONCONN_IND`, non-connectable per WinRT
//!   limits), waiting for Windows to confirm startup.
//! - Android: `com.manymath.bluetooth_flutter.BleAdvertiser` over JNI
//!   (`BluetoothLeAdvertiser` in connectable low-latency legacy mode).
//! - macOS / iOS / other targets: returns a clear `Unsupported` error because
//!   Apple CoreBluetooth strips manufacturer data.

use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

use bluetooth_core::advertise::{Advertisement, Advertiser};
use owly_airdrop::proto::ble::{Advert, INTERVAL_MS};

use crate::set_last_error;

const APPLE_COMPANY_ID: u16 = 0x004C;

/// Builds the 20-byte AirDrop v3 Continuity TLV (`0x05`) payload (without company ID).
pub(crate) unsafe fn build_v3_payload_from_ptrs(
    tag_ptr: *const u8,
    hashes_ptr: *const u8,
    hash_count: u32,
) -> Vec<u8> {
    let mut tag = [0u8; 3];
    if !tag_ptr.is_null() {
        tag.copy_from_slice(std::slice::from_raw_parts(tag_ptr, 3));
    }
    let mut hashes = [[0u8; 2]; 4];
    let count = (hash_count as usize).min(4);
    if !hashes_ptr.is_null() && count > 0 {
        let raw = std::slice::from_raw_parts(hashes_ptr, count * 2);
        let (pairs, remainder) = raw.as_chunks::<2>();
        debug_assert!(remainder.is_empty());
        for (slot, chunk) in hashes.iter_mut().zip(pairs) {
            slot.copy_from_slice(chunk);
        }
    }
    Advert {
        tag,
        apple_id: hashes[0],
        phone: hashes[1],
        email: hashes[2],
        email2: hashes[3],
    }
    .manufacturer_data()
}

fn build_airdrop_advertisement(payload: Vec<u8>) -> Advertisement {
    let mut manufacturer_data = BTreeMap::new();
    manufacturer_data.insert(APPLE_COMPANY_ID, payload);
    Advertisement {
        manufacturer_data,
        interval_ms: Some(INTERVAL_MS),
        ..Advertisement::default()
    }
}

/// Opaque handle to a running AirDrop BLE wake advertisement.
pub struct AirdropBleAdvertiserHandle {
    inner: Advertiser,
}

impl AirdropBleAdvertiserHandle {
    fn start(payload: Vec<u8>) -> Result<Self, String> {
        let advert = build_airdrop_advertisement(payload);
        let inner = Advertiser::start(&advert).map_err(|e| e.to_string())?;
        Ok(Self { inner })
    }

    pub(crate) fn stop(self) {
        if let Err(e) = self.inner.stop() {
            set_last_error(e.to_string());
        }
    }
}

/// Best-effort ephemeral AirDrop v3 BLE wake broadcast (`BLE-1`) used during
/// `browseP2p`. Returns `None` if unsupported or the BLE stack cannot advertise.
#[cfg(any(target_os = "linux", windows))]
pub(crate) fn try_start_ephemeral_wake() -> Option<AirdropBleAdvertiserHandle> {
    let mut tag = [0u8; 3];
    if getrandom::fill(&mut tag).is_err() {
        return None;
    }
    let payload = Advert::anonymous(tag).manufacturer_data();
    AirdropBleAdvertiserHandle::start(payload).ok()
}

/// Starts broadcasting an Apple AirDrop v3 BLE wake advertisement (`0x004C`).
///
/// Returns `null` on failure (`airdrop_last_error()` holds the reason).
///
/// # Safety
///
/// - If `tag_ptr` is non-null, it must be valid for reads of 3 bytes.
/// - If `hashes_ptr` is non-null and `hash_count > 0`, it must be valid for
///   reads of `min(hash_count, 4) * 2` bytes.
#[no_mangle]
pub unsafe extern "C" fn airdrop_ble_advertiser_start(
    tag_ptr: *const u8,
    hashes_ptr: *const u8,
    hash_count: u32,
) -> *mut AirdropBleAdvertiserHandle {
    let res = catch_unwind(AssertUnwindSafe(
        || -> Result<AirdropBleAdvertiserHandle, String> {
            let payload = build_v3_payload_from_ptrs(tag_ptr, hashes_ptr, hash_count);
            AirdropBleAdvertiserHandle::start(payload)
        },
    ));

    match res {
        Ok(Ok(handle)) => Box::into_raw(Box::new(handle)),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_ble_advertiser_start");
            std::ptr::null_mut()
        }
    }
}

/// Stops and frees a running [`AirdropBleAdvertiserHandle`].
///
/// # Safety
///
/// `handle` must be null or a pointer previously returned by
/// `airdrop_ble_advertiser_start` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn airdrop_ble_advertiser_stop(handle: *mut AirdropBleAdvertiserHandle) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let handle = Box::from_raw(handle);
        handle.stop();
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_payload_builder_builds_expected_wire_format() {
        let tag = [0x11u8, 0x22, 0x33];
        let hashes = [0xaa, 0xbb, 0xcc, 0xdd];
        let bytes = unsafe { build_v3_payload_from_ptrs(tag.as_ptr(), hashes.as_ptr(), 2) };
        assert_eq!(bytes.len(), 20);
        assert_eq!(bytes[0..3], [0x05, 0x12, 0x40]);
        assert_eq!(bytes[3..6], tag);
        assert_eq!(bytes[10], 0x03);
        assert_eq!(bytes[11..15], hashes);
    }

    #[test]
    fn airdrop_advertisement_sets_apple_company_id_and_interval() {
        let payload = vec![0x05, 0x12, 0x00, 0x11, 0x22, 0x33];
        let advert = build_airdrop_advertisement(payload.clone());
        assert_eq!(
            advert.manufacturer_data.get(&APPLE_COMPANY_ID),
            Some(&payload)
        );
        assert_eq!(advert.interval_ms, Some(INTERVAL_MS));
        assert_eq!(advert.connectable, None);
        assert!(advert.local_name.is_none());
        assert!(!advert.include_device_name);
        assert!(advert.service_uuids.is_empty());
        assert!(advert.service_data.is_empty());
        assert!(advert.validate().is_ok());
    }

    #[test]
    fn stop_null_advertiser_is_safe() {
        unsafe { airdrop_ble_advertiser_stop(std::ptr::null_mut()) };
    }
}

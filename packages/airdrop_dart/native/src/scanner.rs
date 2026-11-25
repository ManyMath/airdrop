use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use btleplug::api::{Central, CentralEvent, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::{Adapter, Manager, Peripheral, PeripheralId};
use futures_util::StreamExt;
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::continuity;
use crate::transfer::shared_rt;

const APPLE_COMPANY_ID: u16 = 0x004C;
const DEVICE_TTL: Duration = Duration::from_secs(60);
const AIRDROP_HOLD_TTL: Duration = Duration::from_secs(10);
const MAX_DEVICES: usize = 1024;

#[cfg(target_os = "android")]
static ANDROID_SCAN_DEVICES: std::sync::OnceLock<Mutex<HashMap<String, DeviceInfo>>> =
    std::sync::OnceLock::new();

#[cfg(target_os = "android")]
fn android_scan_cache() -> &'static Mutex<HashMap<String, DeviceInfo>> {
    ANDROID_SCAN_DEVICES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Clone)]
pub struct DeviceInfo {
    pub id: String,
    pub name: Option<String>,
    pub rssi: i16,
    pub is_airdrop: bool,
    pub manufacturer_data: Vec<u8>,
    seen_at: Instant,
    airdrop_seen_at: Option<Instant>,
}

fn merge_device_info(existing: Option<&DeviceInfo>, mut incoming: DeviceInfo) -> DeviceInfo {
    if incoming.airdrop_seen_at.is_none() && incoming.is_airdrop {
        incoming.airdrop_seen_at = Some(incoming.seen_at);
    }
    if let Some(prev) = existing {
        if incoming.name.is_none() {
            incoming.name = prev.name.clone();
        }
        // Apple devices interleave Nearby Info (0x10) and AirDrop (0x05) adverts;
        // retain recent 0x05 payloads across non-0x05 frames within AIRDROP_HOLD_TTL.
        if !incoming.is_airdrop && prev.is_airdrop {
            let held_recent = prev.airdrop_seen_at.unwrap_or(prev.seen_at);
            if incoming.seen_at.saturating_duration_since(held_recent) <= AIRDROP_HOLD_TTL {
                incoming.is_airdrop = true;
                incoming.manufacturer_data = prev.manufacturer_data.clone();
                incoming.airdrop_seen_at = Some(held_recent);
            }
        } else if !incoming.is_airdrop && incoming.manufacturer_data.is_empty() {
            incoming.manufacturer_data = prev.manufacturer_data.clone();
        }
    }
    incoming
}

fn upsert_device(devices: &Mutex<HashMap<String, DeviceInfo>>, info: DeviceInfo) {
    let mut map = lock_unpoisoned(devices);
    let now = info.seen_at;
    map.retain(|_, device| now.saturating_duration_since(device.seen_at) <= DEVICE_TTL);
    if map.len() >= MAX_DEVICES && !map.contains_key(&info.id) {
        if let Some(oldest) = map
            .iter()
            .min_by_key(|(_, device)| device.seen_at)
            .map(|(id, _)| id.clone())
        {
            map.remove(&oldest);
        }
    }
    let merged = merge_device_info(map.get(&info.id), info);
    map.insert(merged.id.clone(), merged);
}

#[cfg(target_os = "android")]
pub(crate) fn record_android_scan_result(
    id: String,
    name: Option<String>,
    rssi: i16,
    manufacturer_data: Vec<u8>,
) {
    let now = Instant::now();
    let is_airdrop = continuity::contains_airdrop(&manufacturer_data);
    let info = DeviceInfo {
        id,
        name,
        rssi,
        is_airdrop,
        manufacturer_data,
        seen_at: now,
        airdrop_seen_at: is_airdrop.then_some(now),
    };
    upsert_device(android_scan_cache(), info);
}

async fn device_info_from_peripheral(peripheral: &Peripheral) -> Option<DeviceInfo> {
    let props = peripheral.properties().await.ok().flatten()?;
    let id = peripheral.id().to_string();
    let rssi = props.rssi.unwrap_or(0);
    let mut apple_data = Vec::new();
    let mut is_airdrop = false;
    if let Some(data) = props.manufacturer_data.get(&APPLE_COMPANY_ID) {
        apple_data = data.clone();
        is_airdrop = continuity::contains_airdrop(data);
    }
    let now = Instant::now();
    Some(DeviceInfo {
        id,
        name: props.local_name,
        rssi,
        is_airdrop,
        manufacturer_data: apple_data,
        seen_at: now,
        airdrop_seen_at: is_airdrop.then_some(now),
    })
}

async fn refresh_peripheral_by_id(
    central: &Adapter,
    id: &PeripheralId,
    devices: &Mutex<HashMap<String, DeviceInfo>>,
) {
    if let Ok(peripheral) = central.peripheral(id).await {
        if let Some(info) = device_info_from_peripheral(&peripheral).await {
            upsert_device(devices, info);
        }
    }
}

pub struct Scanner {
    runtime: &'static Runtime,
    manager: Option<Manager>,
    scanning: Arc<AtomicBool>,
    devices: Arc<Mutex<HashMap<String, DeviceInfo>>>,
    stop_notify: Arc<Notify>,
    scan_task: Mutex<Option<JoinHandle<()>>>,
    #[cfg(target_os = "android")]
    android_scanner: Mutex<Option<crate::android_jni::AndroidBleScanner>>,
}

#[cfg(target_os = "ios")]
mod ios_tcc_guard {
    use std::ffi::{c_char, c_void, CString};

    type CFBundleRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFTypeRef = *const c_void;
    type CFTypeID = usize;
    type CFIndex = isize;
    type CFStringEncoding = u32;

    const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFBundleGetMainBundle() -> CFBundleRef;
        fn CFBundleGetIdentifier(bundle: CFBundleRef) -> CFStringRef;
        fn CFBundleGetValueForInfoDictionaryKey(bundle: CFBundleRef, key: CFStringRef)
            -> CFTypeRef;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: CFStringEncoding,
        ) -> CFStringRef;
        fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
        fn CFStringGetTypeID() -> CFTypeID;
        fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
        fn CFRelease(cf: CFTypeRef);
    }

    struct CfRefGuard(CFTypeRef);

    impl Drop for CfRefGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    /// Ensures iOS app bundles declare a top-level `NSBluetoothAlwaysUsageDescription`
    /// before CoreBluetooth initializes `CBCentralManager` and aborts via TCC (`SIGABRT`).
    pub(super) fn ensure_ios_bluetooth_info_plist() -> Result<(), String> {
        let bundle = unsafe { CFBundleGetMainBundle() };
        if bundle.is_null() || unsafe { CFBundleGetIdentifier(bundle) }.is_null() {
            return Ok(());
        }
        let c_key = CString::new("NSBluetoothAlwaysUsageDescription").expect("static key");
        let key_cf = unsafe {
            CFStringCreateWithCString(std::ptr::null(), c_key.as_ptr(), K_CF_STRING_ENCODING_UTF8)
        };
        if key_cf.is_null() {
            return Err("failed to allocate CFString for NSBluetoothAlwaysUsageDescription".into());
        }
        let _key_guard = CfRefGuard(key_cf);
        let val = unsafe { CFBundleGetValueForInfoDictionaryKey(bundle, key_cf) };
        let valid = !val.is_null()
            && unsafe { CFGetTypeID(val) == CFStringGetTypeID() && CFStringGetLength(val) > 0 };
        if !valid {
            return Err(
                "iOS Info.plist is missing top-level NSBluetoothAlwaysUsageDescription; \
                 CoreBluetooth aborts the process without it"
                    .to_string(),
            );
        }
        Ok(())
    }
}

impl Scanner {
    pub fn new() -> Result<Scanner, String> {
        #[cfg(target_os = "ios")]
        ios_tcc_guard::ensure_ios_bluetooth_info_plist()?;
        let runtime = shared_rt()?;
        #[cfg(target_os = "android")]
        let manager = if crate::android_jni::is_bridge_ready() {
            None
        } else {
            Some(runtime.block_on(Manager::new()).map_err(|e| {
                format!(
                    "Android BLE scanner requires AirdropAndroidBridge.init(context) \
                     (or droidplug classes for btleplug fallback): {e}"
                )
            })?)
        };
        #[cfg(not(target_os = "android"))]
        let manager = Some(
            runtime
                .block_on(Manager::new())
                .map_err(|e| format!("BLE manager: {e}"))?,
        );

        Ok(Scanner {
            runtime,
            manager,
            scanning: Arc::new(AtomicBool::new(false)),
            devices: Arc::new(Mutex::new(HashMap::new())),
            stop_notify: Arc::new(Notify::new()),
            scan_task: Mutex::new(None),
            #[cfg(target_os = "android")]
            android_scanner: Mutex::new(None),
        })
    }

    pub fn start_scan(&self) -> Result<(), String> {
        if self
            .scanning
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(());
        }

        #[cfg(target_os = "android")]
        if crate::android_jni::is_bridge_ready() {
            lock_unpoisoned(android_scan_cache()).clear();
            let android_scan = match crate::android_jni::AndroidBleScanner::start() {
                Ok(s) => s,
                Err(e) => {
                    self.scanning.store(false, Ordering::SeqCst);
                    return Err(e);
                }
            };
            if let Some(prev) = lock_unpoisoned(&self.android_scanner).replace(android_scan) {
                let _ = prev.stop();
            }
            return Ok(());
        }

        let Some(manager) = self.manager.as_ref() else {
            self.scanning.store(false, Ordering::SeqCst);
            return Err("BLE manager unavailable".to_string());
        };

        let adapters = match self.runtime.block_on(manager.adapters()) {
            Ok(a) => a,
            Err(e) => {
                self.scanning.store(false, Ordering::SeqCst);
                return Err(format!("adapters: {e}"));
            }
        };
        let Some(central) = adapters.into_iter().next() else {
            self.scanning.store(false, Ordering::SeqCst);
            return Err("no Bluetooth adapter found".to_string());
        };

        let events_stream = self.runtime.block_on(central.events()).ok();

        if let Err(e) = self
            .runtime
            .block_on(central.start_scan(ScanFilter::default()))
        {
            self.scanning.store(false, Ordering::SeqCst);
            return Err(format!("scan start: {e}"));
        }

        lock_unpoisoned(&self.devices).clear();

        let scanning = self.scanning.clone();
        let devices = self.devices.clone();
        let stop_notify = self.stop_notify.clone();

        let handle = self.runtime.spawn(async move {
            let mut events = events_stream;
            let mut tick = tokio::time::interval(std::time::Duration::from_millis(500));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            while scanning.load(Ordering::SeqCst) {
                tokio::select! {
                    _ = stop_notify.notified() => break,
                    maybe_ev = async {
                        match &mut events {
                            Some(stream) => stream.next().await,
                            None => std::future::pending().await,
                        }
                    } => {
                        let Some(ev) = maybe_ev else {
                            events = None;
                            continue;
                        };
                        match ev {
                            CentralEvent::ManufacturerDataAdvertisement { id, manufacturer_data } => {
                                if let Some(apple) = manufacturer_data.get(&APPLE_COMPANY_ID) {
                                    let is_airdrop = continuity::contains_airdrop(apple);
                                    let id_str = id.to_string();
                                    let now = Instant::now();
                                    let existing_seen = {
                                        let mut map = lock_unpoisoned(&devices);
                                        if let Some(existing) = map.get_mut(&id_str) {
                                            existing.manufacturer_data = apple.clone();
                                            if is_airdrop {
                                                existing.is_airdrop = true;
                                                existing.airdrop_seen_at = Some(now);
                                            }
                                            existing.seen_at = now;
                                            true
                                        } else {
                                            false
                                        }
                                    };
                                    if !existing_seen {
                                        refresh_peripheral_by_id(&central, &id, &devices).await;
                                        let mut map = lock_unpoisoned(&devices);
                                        if let Some(existing) = map.get_mut(&id_str) {
                                            existing.manufacturer_data = apple.clone();
                                            if is_airdrop {
                                                existing.is_airdrop = true;
                                                existing.airdrop_seen_at = Some(now);
                                            }
                                            existing.seen_at = now;
                                        }
                                    }
                                }
                            }
                            CentralEvent::DeviceDiscovered(id) | CentralEvent::DeviceUpdated(id) => {
                                refresh_peripheral_by_id(&central, &id, &devices).await;
                            }
                            CentralEvent::DeviceDisconnected(id) => {
                                lock_unpoisoned(&devices).remove(&id.to_string());
                            }
                            _ => {}
                        }
                    }
                    _ = tick.tick() => {
                        if let Ok(peripherals) = central.peripherals().await {
                            for peripheral in peripherals {
                                if let Some(info) = device_info_from_peripheral(&peripheral).await {
                                    upsert_device(&devices, info);
                                }
                            }
                            let now = Instant::now();
                            lock_unpoisoned(&devices).retain(|_, device| {
                                now.saturating_duration_since(device.seen_at) <= DEVICE_TTL
                            });
                        }
                    }
                }
            }
            let _ = central.stop_scan().await;
            scanning.store(false, Ordering::SeqCst);
        });

        let mut slot = lock_unpoisoned(&self.scan_task);
        if let Some(prev) = slot.replace(handle) {
            prev.abort();
        }

        Ok(())
    }

    pub fn stop_scan(&self) {
        self.scanning.store(false, Ordering::SeqCst);
        #[cfg(target_os = "android")]
        if let Some(android_scan) = lock_unpoisoned(&self.android_scanner).take() {
            let _ = android_scan.stop();
        }
        self.stop_notify.notify_waiters();
        let handle = lock_unpoisoned(&self.scan_task).take();
        if let Some(handle) = handle {
            self.runtime.block_on(async move {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), handle).await;
            });
        }
    }

    pub fn is_scanning(&self) -> bool {
        self.scanning.load(Ordering::SeqCst)
    }

    pub fn get_devices(&self) -> Vec<DeviceInfo> {
        #[cfg(target_os = "android")]
        if crate::android_jni::is_bridge_ready() {
            let mut map = lock_unpoisoned(android_scan_cache());
            let now = Instant::now();
            map.retain(|_, device| now.saturating_duration_since(device.seen_at) <= DEVICE_TTL);
            return map.values().cloned().collect();
        }
        lock_unpoisoned(&self.devices).values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: usize, seen_at: Instant) -> DeviceInfo {
        DeviceInfo {
            id: id.to_string(),
            name: None,
            rssi: 0,
            is_airdrop: false,
            manufacturer_data: Vec::new(),
            seen_at,
            airdrop_seen_at: None,
        }
    }

    #[test]
    fn device_cache_is_bounded_and_evicts_oldest() {
        let devices = Mutex::new(HashMap::new());
        let now = Instant::now();
        for id in 0..=MAX_DEVICES {
            upsert_device(&devices, device(id, now + Duration::from_millis(id as u64)));
        }
        let map = lock_unpoisoned(&devices);
        assert_eq!(map.len(), MAX_DEVICES);
        assert!(!map.contains_key("0"));
        assert!(map.contains_key(&MAX_DEVICES.to_string()));
    }

    #[test]
    fn device_cache_prunes_expired_entries() {
        let devices = Mutex::new(HashMap::new());
        let now = Instant::now();
        let mut stale = device(1, now);
        stale.seen_at = now;
        upsert_device(&devices, stale);
        let later = now + DEVICE_TTL + Duration::from_secs(1);
        upsert_device(&devices, device(2, later));
        let map = lock_unpoisoned(&devices);
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("2"));
    }

    #[test]
    fn upsert_preserves_name_and_recent_airdrop_across_interleaved_advert() {
        let devices = Mutex::new(HashMap::new());
        let t0 = Instant::now();
        let mut airdrop_pkt = vec![0x05, 0x12];
        airdrop_pkt.extend_from_slice(&[0u8; 18]);

        upsert_device(
            &devices,
            DeviceInfo {
                id: "peer-1".to_string(),
                name: Some("ApplePeer".to_string()),
                rssi: -45,
                is_airdrop: true,
                manufacturer_data: airdrop_pkt.clone(),
                seen_at: t0,
                airdrop_seen_at: Some(t0),
            },
        );

        let nearby_only = vec![0x10, 0x05, 0x0b, 0x1c, 0x5d, 0x22, 0x08];
        upsert_device(
            &devices,
            DeviceInfo {
                id: "peer-1".to_string(),
                name: None,
                rssi: -42,
                is_airdrop: false,
                manufacturer_data: nearby_only,
                seen_at: t0 + Duration::from_secs(2),
                airdrop_seen_at: None,
            },
        );

        let entry = lock_unpoisoned(&devices).get("peer-1").unwrap().clone();
        assert_eq!(entry.name.as_deref(), Some("ApplePeer"));
        assert_eq!(entry.rssi, -42);
        assert!(entry.is_airdrop);
        assert_eq!(entry.manufacturer_data, airdrop_pkt);
    }
}

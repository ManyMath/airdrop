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
const MAX_DEVICES: usize = 1024;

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
}

fn upsert_device(devices: &Mutex<HashMap<String, DeviceInfo>>, info: DeviceInfo) {
    let mut map = lock_unpoisoned(devices);
    let now = Instant::now();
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
    map.insert(info.id.clone(), info);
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
    Some(DeviceInfo {
        id,
        name: props.local_name,
        rssi,
        is_airdrop,
        manufacturer_data: apple_data,
        seen_at: Instant::now(),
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
    manager: Manager,
    scanning: Arc<AtomicBool>,
    devices: Arc<Mutex<HashMap<String, DeviceInfo>>>,
    stop_notify: Arc<Notify>,
    scan_task: Mutex<Option<JoinHandle<()>>>,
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
        let manager = runtime
            .block_on(Manager::new())
            .map_err(|e| format!("BLE manager: {e}"))?;
        Ok(Scanner {
            runtime,
            manager,
            scanning: Arc::new(AtomicBool::new(false)),
            devices: Arc::new(Mutex::new(HashMap::new())),
            stop_notify: Arc::new(Notify::new()),
            scan_task: Mutex::new(None),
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

        let adapters = match self.runtime.block_on(self.manager.adapters()) {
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
                                    let found_existing = {
                                        let mut map = lock_unpoisoned(&devices);
                                        if let Some(existing) = map.get_mut(&id_str) {
                                            existing.manufacturer_data = apple.clone();
                                            existing.is_airdrop = is_airdrop;
                                            existing.seen_at = Instant::now();
                                            true
                                        } else {
                                            false
                                        }
                                    };
                                    if !found_existing {
                                        refresh_peripheral_by_id(&central, &id, &devices).await;
                                        let mut map = lock_unpoisoned(&devices);
                                        if let Some(existing) = map.get_mut(&id_str) {
                                            existing.manufacturer_data = apple.clone();
                                            existing.is_airdrop = is_airdrop;
                                            existing.seen_at = Instant::now();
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
        upsert_device(
            &devices,
            device(1, now - DEVICE_TTL - Duration::from_secs(1)),
        );
        upsert_device(&devices, device(2, now));
        let map = lock_unpoisoned(&devices);
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("2"));
    }
}

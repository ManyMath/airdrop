use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use btleplug::api::{Central, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::Manager;
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::continuity;

const APPLE_COMPANY_ID: u16 = 0x004C;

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
}

pub struct Scanner {
    runtime: Runtime,
    manager: Manager,
    scanning: Arc<AtomicBool>,
    devices: Arc<Mutex<HashMap<String, DeviceInfo>>>,
    stop_notify: Arc<Notify>,
    scan_task: Mutex<Option<JoinHandle<()>>>,
}

impl Scanner {
    pub fn new() -> Result<Scanner, String> {
        let runtime = Runtime::new().map_err(|e| format!("tokio runtime: {e}"))?;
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

        if let Err(e) = self.runtime.block_on(central.start_scan(ScanFilter::default())) {
            self.scanning.store(false, Ordering::SeqCst);
            return Err(format!("scan start: {e}"));
        }

        lock_unpoisoned(&self.devices).clear();

        let scanning = self.scanning.clone();
        let devices = self.devices.clone();
        let stop_notify = self.stop_notify.clone();

        let handle = self.runtime.spawn(async move {
            while scanning.load(Ordering::SeqCst) {
                if let Ok(peripherals) = central.peripherals().await {
                    for peripheral in peripherals {
                        if let Some(props) = peripheral.properties().await.ok().flatten() {
                            let id = peripheral.id().to_string();
                            let rssi = props.rssi.unwrap_or(0);

                            let mut apple_data = Vec::new();
                            let mut is_airdrop = false;
                            if let Some(data) = props.manufacturer_data.get(&APPLE_COMPANY_ID) {
                                apple_data = data.clone();
                                is_airdrop = continuity::contains_airdrop(data);
                            }

                            let info = DeviceInfo {
                                id: id.clone(),
                                name: props.local_name,
                                rssi,
                                is_airdrop,
                                manufacturer_data: apple_data,
                            };
                            lock_unpoisoned(&devices).insert(id, info);
                        }
                    }
                }
                tokio::select! {
                    _ = stop_notify.notified() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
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

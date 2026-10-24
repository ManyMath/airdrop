use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use btleplug::api::{Central, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::Manager;
use tokio::runtime::Runtime;

use crate::continuity;

const APPLE_COMPANY_ID: u16 = 0x004C;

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
        })
    }

    pub fn start_scan(&self) -> Result<(), String> {
        let adapters = self
            .runtime
            .block_on(self.manager.adapters())
            .map_err(|e| format!("adapters: {e}"))?;
        let central = adapters
            .into_iter()
            .next()
            .ok_or_else(|| "no Bluetooth adapter found".to_string())?;

        self.devices.lock().unwrap().clear();
        self.scanning.store(true, Ordering::SeqCst);

        let scanning = self.scanning.clone();
        let devices = self.devices.clone();

        self.runtime.spawn(async move {
            if let Err(e) = central.start_scan(ScanFilter::default()).await {
                eprintln!("scan start error: {e}");
                scanning.store(false, Ordering::SeqCst);
                return;
            }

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
                            devices.lock().unwrap().insert(id, info);
                        }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            let _ = central.stop_scan().await;
        });

        Ok(())
    }

    pub fn stop_scan(&self) {
        self.scanning.store(false, Ordering::SeqCst);
    }

    pub fn is_scanning(&self) -> bool {
        self.scanning.load(Ordering::SeqCst)
    }

    pub fn get_devices(&self) -> Vec<DeviceInfo> {
        self.devices
            .lock()
            .unwrap()
            .drain()
            .map(|(_, v)| v)
            .collect()
    }
}

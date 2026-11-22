// Live BLE discovery against the local radio. Scans ~20s, then summarizes
// every device, flagging Apple (0x004C) manufacturer data and AirDrop (0x05)
// Continuity records. AirDrop detection runs through this crate's own parser
// via the airdrop_parse_continuity FFI entry point.

use std::collections::HashMap;
use std::time::Duration;

use airdrop_cli::airdrop_parse_continuity;
use btleplug::api::{Central, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::Manager;

const APPLE_COMPANY_ID: u16 = 0x004C;
const SCAN_SECS: u64 = 20;

fn is_airdrop(apple_data: &[u8]) -> bool {
    // Same call the C ABI exposes; verifies the crate's continuity parser.
    let r = unsafe { airdrop_parse_continuity(apple_data.as_ptr(), apple_data.len() as u32) };
    r == 1
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manager = Manager::new().await?;
    let central = manager
        .adapters()
        .await?
        .into_iter()
        .next()
        .ok_or("no Bluetooth adapter found")?;

    println!(
        "adapter: {}",
        central.adapter_info().await.unwrap_or_default()
    );
    println!("scanning {SCAN_SECS}s...");
    central.start_scan(ScanFilter::default()).await?;

    let mut seen: HashMap<String, (i16, Option<String>, Vec<u8>)> = HashMap::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(SCAN_SECS);
    while std::time::Instant::now() < deadline {
        for p in central.peripherals().await? {
            if let Some(props) = p.properties().await.ok().flatten() {
                let apple = props
                    .manufacturer_data
                    .get(&APPLE_COMPANY_ID)
                    .cloned()
                    .unwrap_or_default();
                seen.insert(
                    p.id().to_string(),
                    (props.rssi.unwrap_or(0), props.local_name, apple),
                );
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    central.stop_scan().await?;

    let mut apple_count = 0usize;
    let mut airdrop_count = 0usize;
    println!("\n=== devices ===");
    for (id, (rssi, name, apple)) in &seen {
        let has_apple = !apple.is_empty();
        let airdrop = has_apple && is_airdrop(apple);
        if has_apple {
            apple_count += 1;
        }
        if airdrop {
            airdrop_count += 1;
        }
        println!(
            "{id}  rssi={rssi:>4}  apple={}  airdrop={}  name={}",
            if has_apple { "yes" } else { "no " },
            if airdrop { "YES" } else { "no " },
            name.as_deref().unwrap_or("-"),
        );
        if has_apple {
            println!("    0x004C: {}", hex(apple));
        }
    }

    println!("\n=== summary ===");
    println!("total devices:        {}", seen.len());
    println!("apple (0x004C):       {apple_count}");
    println!("airdrop (0x05):       {airdrop_count}");
    Ok(())
}

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02x}"))
        .collect::<Vec<_>>()
        .join("")
}

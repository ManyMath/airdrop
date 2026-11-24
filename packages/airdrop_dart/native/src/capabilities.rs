//! Runtime, hardware, and OS-boundary capability inspection for authentic AirDrop.
//!
//! Each protocol layer is probed and classified separately (`available`, `degraded`,
//! `requiresConfiguration`, `requiresExternalHardware`, `blockedByOsApi`, `unsupported`)
//! rather than collapsed into one misleading boolean.

use std::collections::BTreeMap;
use std::ffi::{c_char, c_int};
use std::panic::{catch_unwind, AssertUnwindSafe};

use serde::Serialize;

use crate::{cstring_sanitized, set_last_error};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub enum CapabilityAvailability {
    Available,
    Degraded,
    RequiresConfiguration,
    RequiresExternalHardware,
    BlockedByOsApi,
    Unsupported,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerCapability {
    pub stage: &'static str,
    pub availability: CapabilityAvailability,
    pub mechanism: String,
    pub reason: String,
    pub next_experiment: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbDongleInfo {
    pub vid_pid: String,
    pub chipset: String,
    #[serde(rename = "supports5GhzAwdl")]
    pub supports_5ghz_awdl: bool,
    pub driver_ready: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityReport {
    pub platform: &'static str,
    pub architecture: &'static str,
    pub usb_dongles: Vec<UsbDongleInfo>,
    pub layers: Vec<LayerCapability>,
    pub details: BTreeMap<String, String>,
}

fn layer(
    stage: &'static str,
    availability: CapabilityAvailability,
    mechanism: impl Into<String>,
    reason: impl Into<String>,
    next_experiment: impl Into<String>,
) -> LayerCapability {
    LayerCapability {
        stage,
        availability,
        mechanism: mechanism.into(),
        reason: reason.into(),
        next_experiment: next_experiment.into(),
    }
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(crate) fn classify_usb_id(
    vid: &str,
    pid: &str,
    detail: String,
    driver_ready: bool,
) -> Option<UsbDongleInfo> {
    let v = vid.trim().to_ascii_lowercase();
    let p = pid.trim().to_ascii_lowercase();
    match (v.as_str(), p.as_str()) {
        ("0e8d", "7612") => Some(UsbDongleInfo {
            vid_pid: "0e8d:7612".to_string(),
            chipset: "MediaTek MT7612U (mt76x2u)".to_string(),
            supports_5ghz_awdl: true,
            driver_ready,
            detail,
        }),
        ("0cf3", "9271") => Some(UsbDongleInfo {
            vid_pid: "0cf3:9271".to_string(),
            chipset: "Qualcomm Atheros AR9271 (ath9k_htc, 2.4 GHz only)".to_string(),
            supports_5ghz_awdl: false,
            driver_ready,
            detail,
        }),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn scan_linux_usb_dongles_in(root: &std::path::Path) -> Vec<UsbDongleInfo> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.contains(':') {
            continue;
        }
        let dir = entry.path();
        let Ok(vid) = std::fs::read_to_string(dir.join("idVendor")) else {
            continue;
        };
        let Ok(pid) = std::fs::read_to_string(dir.join("idProduct")) else {
            continue;
        };
        let driver_bound = std::fs::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|sub| {
                sub.file_name().to_string_lossy().contains(':')
                    && sub.path().join("driver").exists()
            });
        let detail = if driver_bound {
            format!("sysfs usb device {name_str} (kernel driver bound)")
        } else {
            format!("sysfs usb device {name_str} (no kernel driver bound)")
        };
        if let Some(info) = classify_usb_id(&vid, &pid, detail, driver_bound) {
            out.push(info);
        }
    }
    out.sort_by(|a, b| a.vid_pid.cmp(&b.vid_pid));
    out
}

#[cfg(target_os = "linux")]
fn probe_linux_bluez() -> (bool, bool, bool, String) {
    use std::collections::HashMap;
    use std::time::Duration;

    use dbus::blocking::stdintf::org_freedesktop_dbus::ObjectManager;
    use dbus::blocking::Connection;

    let Ok(conn) = Connection::new_system() else {
        return (false, false, false, "system D-Bus unavailable".to_string());
    };
    let proxy = conn.with_proxy("org.bluez", "/", Duration::from_secs(2));
    let Ok(objs) = proxy.get_managed_objects() else {
        return (
            false,
            false,
            false,
            "BlueZ org.bluez service unreachable".to_string(),
        );
    };
    let mut adapters = 0usize;
    let mut adv_managers = 0usize;
    let mut powered = false;
    for ifaces in objs.values() {
        if let Some(props) = ifaces.get("org.bluez.Adapter1") {
            adapters += 1;
            if props
                .get("Powered")
                .and_then(|v| v.0.as_u64().or_else(|| v.0.as_i64().map(|x| x as u64)))
                .is_some_and(|p| p != 0)
            {
                powered = true;
            }
        }
        if ifaces.contains_key("org.bluez.LEAdvertisingManager1") {
            adv_managers += 1;
        }
        let _: &HashMap<String, _> = ifaces;
    }
    let summary = format!("adapters={adapters}, powered={powered}, le_adv_mgrs={adv_managers}");
    (adapters > 0, powered, adv_managers > 0, summary)
}

#[cfg(target_os = "linux")]
fn probe_linux_owlyd(deep_probe: bool) -> (bool, Option<String>, Option<bool>, String) {
    use std::time::Duration;

    use dbus::arg::PropMap;
    use dbus::blocking::Connection;

    let Ok(conn) = Connection::new_system() else {
        return (false, None, None, "system D-Bus unavailable".to_string());
    };
    let proxy = conn.with_proxy(
        "io.github.t4t5.Owly",
        "/io/github/t4t5/Owly",
        Duration::from_secs(2),
    );
    let props_res: Result<(PropMap,), dbus::Error> = proxy.method_call(
        "org.freedesktop.DBus.Properties",
        "GetAll",
        ("io.github.t4t5.Owly.Radio1",),
    );
    let Ok((props,)) = props_res else {
        return (
            false,
            None,
            None,
            format!("owlyd D-Bus absent: {}", props_res.unwrap_err()),
        );
    };
    let state = props
        .get("State")
        .and_then(|v| v.0.as_str())
        .map(str::to_string);
    let mut hardware_ready = None;
    let mut detail = format!("state={}", state.as_deref().unwrap_or("unknown"));
    if deep_probe {
        if let Ok((raw,)) =
            proxy.method_call::<(String,), _, _, _>("io.github.t4t5.Owly.Radio1", "Probe", ())
        {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                hardware_ready = val.get("hardware").and_then(|h| h.as_bool());
                let drv = val.get("driver").and_then(|d| d.as_str()).unwrap_or("?");
                let status = val.get("status").and_then(|s| s.as_str()).unwrap_or("?");
                detail.push_str(&format!(", driver={drv}, probe={status}"));
            }
        }
    }
    (true, state, hardware_ready, detail)
}

#[cfg(target_os = "linux")]
fn linux_report(deep_probe: bool) -> CapabilityReport {
    let mut details = BTreeMap::new();
    let usb_dongles = scan_linux_usb_dongles_in(std::path::Path::new("/sys/bus/usb/devices"));
    let has_5ghz_dongle = usb_dongles.iter().any(|d| d.supports_5ghz_awdl);

    let (bt_adapter, bt_powered, bt_adv, bt_summary) = probe_linux_bluez();
    details.insert("bluez".to_string(), bt_summary.clone());

    let (owly_up_dbus, owly_state, owly_hw, owly_summary) = probe_linux_owlyd(deep_probe);
    details.insert("owlyd".to_string(), owly_summary.clone());

    let awdl_c = std::ffi::CString::new("awdl0").expect("static");
    let awdl_idx = unsafe { libc::if_nametoindex(awdl_c.as_ptr()) };
    details.insert("awdl0Index".to_string(), awdl_idx.to_string());

    let avahi_socket = std::path::Path::new("/run/avahi-daemon/socket").exists();
    details.insert("avahiSocket".to_string(), avahi_socket.to_string());

    let ble_disc = if bt_adapter && bt_powered {
        (
            CapabilityAvailability::Available,
            "BlueZ adapter ready for Continuity 0x004C LE passive scan",
        )
    } else if bt_adapter {
        (
            CapabilityAvailability::RequiresConfiguration,
            "BlueZ adapter present but Powered=false",
        )
    } else {
        (
            CapabilityAvailability::RequiresExternalHardware,
            "No BlueZ Bluetooth LE adapter detected",
        )
    };

    let ble_wake = if bt_adv && bt_powered {
        (
            CapabilityAvailability::Available,
            "BlueZ LEAdvertisingManager1 connectable peripheral (0x004C, 0x05)",
        )
    } else if bt_adv {
        (
            CapabilityAvailability::RequiresConfiguration,
            "BlueZ LEAdvertisingManager1 present; power on adapter",
        )
    } else {
        (
            CapabilityAvailability::RequiresExternalHardware,
            "No BlueZ LEAdvertisingManager1 peripheral advertiser",
        )
    };

    let (awdl_obs_avail, awdl_obs_reason) =
        if awdl_idx != 0 || owly_hw == Some(true) || has_5ghz_dongle {
            (
                CapabilityAvailability::Available,
                format!("Active-monitor AWDL radio available via owlyd ({owly_summary})"),
            )
        } else if owly_up_dbus && owly_hw == Some(false) {
            (
                CapabilityAvailability::RequiresExternalHardware,
                format!("Internal Wi-Fi lacks active-monitor 5 GHz AWDL channels ({owly_summary})"),
            )
        } else if owly_up_dbus {
            (
                CapabilityAvailability::RequiresConfiguration,
                format!("owlyd present ({owly_summary}); run deep probe or attach MT7612U"),
            )
        } else {
            (
                CapabilityAvailability::RequiresExternalHardware,
                "owlyd service not running and no awdl0 interface active".to_string(),
            )
        };

    let (awdl_part_avail, awdl_part_reason) =
        if awdl_idx != 0 || owly_state.as_deref() == Some("up") {
            (
                CapabilityAvailability::Available,
                format!("awdl0 active (scope={awdl_idx}, {owly_summary})"),
            )
        } else if owly_hw == Some(true) || has_5ghz_dongle {
            (
                CapabilityAvailability::RequiresConfiguration,
                format!("Owly radio ready ({owly_summary}); acquire owly lease to bring awdl0 up"),
            )
        } else {
            (
                CapabilityAvailability::RequiresExternalHardware,
                format!("No AWDL link interface ({owly_summary})"),
            )
        };

    let (mdns_avail, mdns_reason) = if awdl_idx != 0 {
        (
            CapabilityAvailability::Available,
            "owly-airdrop MDNS-7 burst announcer/browser on awdl0 (IPv6 link-local)".to_string(),
        )
    } else if avahi_socket {
        (
            CapabilityAvailability::RequiresConfiguration,
            "Avahi daemon available on non-AWDL interfaces; awdl0 requires Owly lease".to_string(),
        )
    } else {
        (
            awdl_part_avail,
            "Requires active awdl0 interface for AirDrop _airdrop._tcp mDNS".to_string(),
        )
    };

    CapabilityReport {
        platform: std::env::consts::OS,
        architecture: std::env::consts::ARCH,
        usb_dongles,
        layers: vec![
            layer(
                "bleDiscovery",
                ble_disc.0,
                "btleplug / BlueZ D-Bus",
                format!("{} ({bt_summary})", ble_disc.1),
                "Run AirDrop Continuity scanner against nearby Apple transmitter",
            ),
            layer(
                "bleWake",
                ble_wake.0,
                "BlueZ LEAdvertisingManager1 (Type=peripheral)",
                format!("{} ({bt_summary})", ble_wake.1),
                "Broadcast v3 advert (0x004C, 0x05) and verify reception on Apple/peer host",
            ),
            layer(
                "awdlFrameObservation",
                awdl_obs_avail,
                "owlyd / nl80211 monitor interface",
                awdl_obs_reason,
                "Run `owly radio probe` or `owly radio up` with MT7612U",
            ),
            layer(
                "awdlParticipation",
                awdl_part_avail,
                "owlyd AWDL netdev (`awdl0`)",
                awdl_part_reason,
                "Verify fe80::/64 link-local ping6 over awdl0 against Apple peer",
            ),
            layer(
                "bonjourDiscovery",
                mdns_avail,
                "owly-airdrop Mdns (UDP 5353 ff02::fb on awdl0)",
                mdns_reason,
                "Browse _airdrop._tcp on awdl0 while peer receiver advertises",
            ),
            layer(
                "protocolDiscovery",
                awdl_part_avail,
                "owly-airdrop TLS POST /Discover",
                "HTTPS/TLS 1.2-1.3 /Discover over IPv6 link-local socket",
                "Execute discoverPeer against target fe80::...%awdl0",
            ),
            layer(
                "send",
                awdl_part_avail,
                "owly-airdrop Sender (Ask + CPIO Gzip/DVZip Upload)",
                "Supports files, folders, URLs, Gzip (0x089) and DVZip (0x489)",
                "Execute bidirectional sendFiles OTA transfer over awdl0",
            ),
            layer(
                "receive",
                awdl_part_avail,
                "owly-airdrop Receiver (HTTPS port 8771 on awdl0)",
                "Sandbox extraction, UFW must allow TCP 8771 on awdl0",
                "Start AirdropReceiver on awdl0:8771 and receive from peer",
            ),
            layer(
                "consentAndDecline",
                CapabilityAvailability::Available,
                "owly-airdrop ASK-3 request queue",
                "Interactive accept/decline per transfer + 15s ASK-2 prompt timeout",
                "Exercise autoAccept=false accept, decline, and timeout paths",
            ),
            layer(
                "cancellation",
                CapabilityAvailability::Available,
                "AirdropSendTask.cancel() & ASK-3 Withdrawn",
                "Mid-Ask and mid-Upload cancellation cleans temporary staging",
                "Cancel multi-MiB upload in flight and assert zero staged leftovers",
            ),
            layer(
                "payloadIntegrity",
                CapabilityAvailability::Available,
                "owly-airdrop CPIO/RelPath sandbox + TLS + SHA-256 verification",
                "Rejects ../ traversal, absolute paths, symlinks, duplicates, size overflow",
                "Run security torture suite with traversal and replay payloads",
            ),
        ],
        details,
    }
}

#[cfg(target_os = "macos")]
fn macos_report() -> CapabilityReport {
    let mut details = BTreeMap::new();
    let awdl_c = std::ffi::CString::new("awdl0").expect("static");
    let awdl_idx = unsafe { libc::if_nametoindex(awdl_c.as_ptr()) };
    details.insert("awdl0Index".to_string(), awdl_idx.to_string());

    let awdl_avail = if awdl_idx != 0 {
        CapabilityAvailability::Available
    } else {
        CapabilityAvailability::RequiresConfiguration
    };

    CapabilityReport {
        platform: std::env::consts::OS,
        architecture: std::env::consts::ARCH,
        usb_dongles: Vec::new(),
        layers: vec![
            layer(
                "bleDiscovery",
                CapabilityAvailability::Available,
                "CoreBluetooth / btleplug",
                "macOS CoreBluetooth scans nearby BLE Continuity 0x004C beacons (TCC permission gated)",
                "Start BLE scan while peer broadcasts Continuity 0x05 beacon",
            ),
            layer(
                "bleWake",
                CapabilityAvailability::BlockedByOsApi,
                "CoreBluetooth CBPeripheralManager",
                "Apple restricts 0x004C Continuity manufacturer advertising to system sharingd; third-party apps activate AWDL via Bonjour P2P",
                "Use Bonjour P2P flags instead of raw 0x004C peripheral advertising",
            ),
            layer(
                "awdlFrameObservation",
                CapabilityAvailability::BlockedByOsApi,
                "awdl0 BPF/monitor",
                "Raw 802.11 AWDL frame capture requires root tcpdump/BPF privileges",
                "Use `ifconfig awdl0` and route sysctl for peer observation without root",
            ),
            layer(
                "awdlParticipation",
                awdl_avail,
                "Native XNU awdl0 + SO_RECV_ANYIF (0x1104)",
                format!("Native awdl0 interface scope={awdl_idx}; P2P sockets require SO_RECV_ANYIF"),
                "Verify awdl0 link-local IPv6 reachability against Apple/Owly peers",
            ),
            layer(
                "bonjourDiscovery",
                awdl_avail,
                "libSystem DNSServiceBrowse/Register (kDNSServiceFlagsIncludeP2P | IncludeAWDL)",
                "Discovers _airdrop._tcp on awdl0 via kDNSServiceInterfaceIndexAny filtered to awdl*/llw*",
                "Browse _airdrop._tcp across awdl0",
            ),
            layer(
                "protocolDiscovery",
                awdl_avail,
                "owly-airdrop TLS POST /Discover (+ route fallback)",
                "Direct /Discover probing of discovered services and awdl0 neighbor routes",
                "Probe peer link-local endpoint over awdl0",
            ),
            layer(
                "send",
                awdl_avail,
                "owly-airdrop Sender",
                "Sends files, folders, URLs via CPIO Gzip/DVZip over TLS",
                "Execute sendFiles over awdl0",
            ),
            layer(
                "receive",
                awdl_avail,
                "owly-airdrop Receiver",
                "Receives TLS uploads and writes to sandboxed destination directory",
                "Start AirdropReceiver on awdl0 and accept transfer",
            ),
            layer(
                "consentAndDecline",
                CapabilityAvailability::Available,
                "owly-airdrop ASK-3 request queue",
                "Interactive accept/decline per request + 15s timeout",
                "Exercise accept and decline flows",
            ),
            layer(
                "cancellation",
                CapabilityAvailability::Available,
                "AirdropSendTask.cancel()",
                "Aborts in-flight TLS upload and triggers staging cleanup",
                "Cancel active send and check destination directory",
            ),
            layer(
                "payloadIntegrity",
                CapabilityAvailability::Available,
                "owly-airdrop CPIO/RelPath sandbox",
                "Path traversal, symlink, duplicate, and size/entry limits enforced",
                "Run security torture tests",
            ),
        ],
        details,
    }
}

#[cfg(target_os = "ios")]
fn ios_report() -> CapabilityReport {
    let mut details = BTreeMap::new();
    let awdl_c = std::ffi::CString::new("awdl0").expect("static");
    let awdl_idx = unsafe { libc::if_nametoindex(awdl_c.as_ptr()) };
    details.insert("awdl0Index".to_string(), awdl_idx.to_string());

    CapabilityReport {
        platform: std::env::consts::OS,
        architecture: std::env::consts::ARCH,
        usb_dongles: Vec::new(),
        layers: vec![
            layer(
                "bleDiscovery",
                CapabilityAvailability::Available,
                "CoreBluetooth CBCentralManager",
                "Requires NSBluetoothAlwaysUsageDescription in host app Info.plist",
                "Scan for 0x004C devices inside iOS test harness",
            ),
            layer(
                "bleWake",
                CapabilityAvailability::BlockedByOsApi,
                "CoreBluetooth CBPeripheralManager",
                "iOS CoreBluetooth strips Apple 0x004C Continuity manufacturer data from third-party apps",
                "Use Bonjour P2P flags or system share sheet for receiver wake",
            ),
            layer(
                "awdlFrameObservation",
                CapabilityAvailability::BlockedByOsApi,
                "iOS app sandbox",
                "No raw 802.11 frame monitor API available to iOS apps",
                "Observe AWDL via Bonjour P2P callbacks only",
            ),
            layer(
                "awdlParticipation",
                CapabilityAvailability::RequiresConfiguration,
                "Bonjour P2P + SO_RECV_ANYIF (or Apple Bonjour port)",
                "Requires NSLocalNetworkUsageDescription, _airdrop._tcp Info.plist, and Darwin Bonjour P2P wiring",
                "Verify simulator and device Bonjour P2P activation on feat/ios-ipados-support",
            ),
            layer(
                "bonjourDiscovery",
                CapabilityAvailability::RequiresConfiguration,
                "libSystem DNSServiceBrowse / NSBonjourServices",
                "Base branch restricts bonjour_macos to macOS; enabled on feat/ios-ipados-support",
                "Run iOS simulator Bonjour browse test on feat/ios-ipados-support",
            ),
            layer(
                "protocolDiscovery",
                CapabilityAvailability::Available,
                "owly-airdrop TLS POST /Discover",
                "HTTPS/TLS protocol layer compiled cleanly in airdrop_cli",
                "Run loopback and AWDL /Discover in iOS harness",
            ),
            layer(
                "send",
                CapabilityAvailability::Available,
                "owly-airdrop Sender",
                "Pure-Rust rustls + CPIO sender compiled for iOS targets",
                "Run /Ask + /Upload test inside iOS simulator",
            ),
            layer(
                "receive",
                CapabilityAvailability::Available,
                "owly-airdrop Receiver",
                "Pure-Rust rustls + sandbox receiver compiled for iOS targets",
                "Run receiver test inside iOS simulator",
            ),
            layer(
                "consentAndDecline",
                CapabilityAvailability::Available,
                "owly-airdrop ASK-3 request queue",
                "Interactive accept/decline per request + 15s timeout",
                "Exercise ASK-3 consent flow",
            ),
            layer(
                "cancellation",
                CapabilityAvailability::Available,
                "AirdropSendTask.cancel()",
                "Cancels active upload task cleanly",
                "Exercise upload cancellation",
            ),
            layer(
                "payloadIntegrity",
                CapabilityAvailability::Available,
                "owly-airdrop CPIO/RelPath sandbox",
                "Strict traversal and resource limits enforced",
                "Run security torture tests",
            ),
        ],
        details,
    }
}

#[cfg(target_os = "android")]
fn android_report() -> CapabilityReport {
    CapabilityReport {
        platform: std::env::consts::OS,
        architecture: std::env::consts::ARCH,
        usb_dongles: Vec::new(),
        layers: vec![
            layer(
                "bleDiscovery",
                CapabilityAvailability::RequiresConfiguration,
                "btleplug / Android BluetoothLeScanner",
                "Requires AirdropAndroidBridge.initScanner(context) and BLUETOOTH_SCAN runtime permission",
                "Verify Android BLE Continuity scan on physical handset",
            ),
            layer(
                "bleWake",
                CapabilityAvailability::RequiresConfiguration,
                "AirdropAndroidBridge (BluetoothLeAdvertiser)",
                "Emits connectable AirDrop v3 (0x004C, 0x05) once bridge initialized and permissions granted",
                "Verify connectable 0x004C 0x05 beacon on BlueZ scanner",
            ),
            layer(
                "awdlFrameObservation",
                CapabilityAvailability::RequiresExternalHardware,
                "Stock kernel SELinux blocks nl80211 monitor",
                "Unrooted stock Android has no nl80211 monitor/injection; external OTG MT7612U via owly-userspace is required",
                "Test USB OTG MT7612U enumeration via Android UsbManager -> fd",
            ),
            layer(
                "awdlParticipation",
                CapabilityAvailability::RequiresExternalHardware,
                "Public Android SDK lacks Apple AWDL",
                "Direct Apple AWDL interop in Quick Share is limited to privileged Pixel 10 firmware; non-Pixel devices need OTG radio",
                "Validate USB OTG owly-userspace transport or Owly Linux relay",
            ),
            layer(
                "bonjourDiscovery",
                CapabilityAvailability::RequiresExternalHardware,
                "owly-airdrop Mdns (needs AWDL link)",
                "Depends on an active AWDL interface or userspace smoltcp PHY",
                "Couple owly-userspace mDNS with USB OTG transport",
            ),
            layer(
                "protocolDiscovery",
                CapabilityAvailability::Available,
                "owly-airdrop TLS POST /Discover",
                "Protocol stack compiles for aarch64-linux-android; needs AWDL transport below it",
                "Exercise over virtual/USB transport",
            ),
            layer(
                "send",
                CapabilityAvailability::Available,
                "owly-airdrop Sender",
                "Protocol stack supports DVZip (0x489) + Gzip (0x089)",
                "Test Android NDK build and fixture exchange",
            ),
            layer(
                "receive",
                CapabilityAvailability::Available,
                "owly-airdrop Receiver",
                "Protocol stack compiled in native library",
                "Test Android receiver staging",
            ),
            layer(
                "consentAndDecline",
                CapabilityAvailability::Available,
                "owly-airdrop ASK-3",
                "Programmatic accept/decline consent flow",
                "Test consent state machine",
            ),
            layer(
                "cancellation",
                CapabilityAvailability::Available,
                "AirdropSendTask.cancel()",
                "Cancels active send task",
                "Test cancellation",
            ),
            layer(
                "payloadIntegrity",
                CapabilityAvailability::Available,
                "owly-airdrop CPIO/RelPath sandbox",
                "Enforces safe path extraction and limits",
                "Test archive limits",
            ),
        ],
        details: BTreeMap::new(),
    }
}

#[cfg(any(windows, test))]
fn is_userspace_usb_service(service: &str) -> bool {
    matches!(
        service.trim().to_ascii_lowercase().as_str(),
        "winusb" | "libusbk" | "libusb0" | "libusb-win32"
    )
}

#[cfg(windows)]
fn windows_devnode_service(devinst: u32) -> Option<String> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_Registry_PropertyW, CM_DRP_SERVICE, CR_BUFFER_SMALL, CR_SUCCESS,
    };

    let mut prop_type = 0u32;
    let mut byte_len = 0u32;
    let rc = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            devinst,
            CM_DRP_SERVICE,
            &mut prop_type,
            std::ptr::null_mut(),
            &mut byte_len,
            0,
        )
    };
    if (rc != CR_SUCCESS && rc != CR_BUFFER_SMALL) || byte_len == 0 {
        return None;
    }

    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let mut out_len = (buf.len() * 2) as u32;
    let rc = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            devinst,
            CM_DRP_SERVICE,
            &mut prop_type,
            buf.as_mut_ptr().cast(),
            &mut out_len,
            0,
        )
    };
    if rc != CR_SUCCESS {
        return None;
    }

    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let svc = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    if svc.is_empty() {
        None
    } else {
        Some(svc)
    }
}

#[cfg(windows)]
fn scan_windows_usb_dongles() -> Vec<UsbDongleInfo> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_Status, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW,
        CM_Locate_DevNodeW, CM_GETIDLIST_FILTER_PRESENT, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS,
        DN_HAS_PROBLEM,
    };

    let mut out = Vec::new();
    let mut len = 0u32;
    let rc = unsafe {
        CM_Get_Device_ID_List_SizeW(&mut len, std::ptr::null(), CM_GETIDLIST_FILTER_PRESENT)
    };
    if rc != CR_SUCCESS || len == 0 {
        return out;
    }
    let mut buf = vec![0u16; len as usize];
    let rc = unsafe {
        CM_Get_Device_ID_ListW(
            std::ptr::null(),
            buf.as_mut_ptr(),
            len,
            CM_GETIDLIST_FILTER_PRESENT,
        )
    };
    if rc != CR_SUCCESS {
        return out;
    }

    for slice in buf.split(|&c| c == 0).filter(|s| !s.is_empty()) {
        let id = String::from_utf16_lossy(slice);
        let upper = id.to_ascii_uppercase();
        let Some((vid, pid)) = upper
            .strip_prefix("USB\\VID_")
            .and_then(|rest| rest.split_once("&PID_"))
            .and_then(|(v, p)| {
                if v.len() == 4 && p.len() >= 4 {
                    Some((&v[..4], &p[..4]))
                } else {
                    None
                }
            })
        else {
            continue;
        };

        let mut wide: Vec<u16> = slice.to_vec();
        wide.push(0);
        let mut devinst = 0u32;
        let mut driver_ready = false;
        let mut status_desc = "devnode lookup failed".to_string();
        if unsafe { CM_Locate_DevNodeW(&mut devinst, wide.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) }
            == CR_SUCCESS
        {
            let mut status = 0u32;
            let mut problem = 0u32;
            let service = windows_devnode_service(devinst);
            if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, devinst, 0) } == CR_SUCCESS
            {
                let has_problem = (status & DN_HAS_PROBLEM) != 0 || problem != 0;
                let svc_label = service.as_deref().unwrap_or("<none>");
                if has_problem {
                    driver_ready = false;
                    status_desc = format!(
                        "PnP present with driver problem code {problem} (service={svc_label}; WinUSB required for nusb)"
                    );
                } else if let Some(ref svc) = service {
                    let winusb_ready = is_userspace_usb_service(svc);
                    driver_ready = winusb_ready;
                    status_desc = if winusb_ready {
                        format!("PnP driver status OK (service={svc}; WinUSB ready for nusb)")
                    } else {
                        format!(
                            "PnP driver status OK (service={svc}; NDIS/kernel driver active without WinUSB)"
                        )
                    };
                } else {
                    driver_ready = false;
                    status_desc = "PnP status OK with no bound service (WinUSB required for nusb)"
                        .to_string();
                }
            }
        }
        if let Some(info) = classify_usb_id(vid, pid, format!("{id}: {status_desc}"), driver_ready)
        {
            out.push(info);
        }
    }
    out.sort_by(|a, b| a.vid_pid.cmp(&b.vid_pid));
    out
}

#[cfg(windows)]
fn windows_report() -> CapabilityReport {
    let mut details = BTreeMap::new();
    let usb_dongles = scan_windows_usb_dongles();
    let has_5ghz_ready = usb_dongles
        .iter()
        .any(|d| d.supports_5ghz_awdl && d.driver_ready);
    let has_5ghz_any = usb_dongles.iter().any(|d| d.supports_5ghz_awdl);
    let has_ar9271 = usb_dongles.iter().any(|d| d.vid_pid == "0cf3:9271");
    details.insert("usbDongleCount".to_string(), usb_dongles.len().to_string());

    let (awdl_avail, awdl_reason, awdl_next) = if has_5ghz_ready {
        (
            CapabilityAvailability::RequiresConfiguration,
            "5 GHz MT7612U (0e8d:7612) attached with driver ready; userspace MT7612U RF init pending in owly-userspace".to_string(),
            "Complete MT7612U firmware/calibration/channel sequence in owly-userspace".to_string(),
        )
    } else if has_5ghz_any {
        (
            CapabilityAvailability::RequiresConfiguration,
            "5 GHz MT7612U (0e8d:7612) attached without WinUSB bound (NDIS WLAN drivers lack Action Frame TX and channel control; WinUSB required for owly-userspace nusb)".to_string(),
            "Bind WinUSB to 0e8d:7612 and run owly-userspace usb_probe".to_string(),
        )
    } else if has_ar9271 {
        (
            CapabilityAvailability::RequiresExternalHardware,
            "Attached Qualcomm AR9271 (0cf3:9271) is 2.4 GHz channel 6 only (no driver/WinUSB bound); Apple AWDL social channels require 5 GHz ch 44/149 (MT7612U 0e8d:7612)".to_string(),
            "Move MT7612U (0e8d:7612) to Windows after Linux RF tests and bind WinUSB".to_string(),
        )
    } else {
        (
            CapabilityAvailability::RequiresExternalHardware,
            "Internal NDIS WDI drivers drop raw 802.11 Apple OUI action frames; no MT7612U (0e8d:7612) dongle attached".to_string(),
            "Attach 5 GHz MT7612U dongle with WinUSB + owly-userspace".to_string(),
        )
    };

    CapabilityReport {
        platform: std::env::consts::OS,
        architecture: std::env::consts::ARCH,
        usb_dongles,
        layers: vec![
            layer(
                "bleDiscovery",
                CapabilityAvailability::Available,
                "WinRT BluetoothLEAdvertisementWatcher / btleplug",
                "Windows WinRT scans nearby Apple Continuity 0x004C beacons",
                "Run BLE scan while Linux/Apple transmits Continuity 0x05",
            ),
            layer(
                "bleWake",
                CapabilityAvailability::Degraded,
                "WinRT BluetoothLEAdvertisementPublisher",
                "Emits 0x004C 0x05 manufacturer payload as ADV_NONCONN_IND (non-connectable per WinRT)",
                "Verify over-the-air capture on BlueZ and test Apple awdl0 wake response",
            ),
            layer(
                "awdlFrameObservation",
                awdl_avail,
                "owly-userspace + nusb/WinUSB (or NDIS/pktmon check)",
                awdl_reason.clone(),
                awdl_next.clone(),
            ),
            layer(
                "awdlParticipation",
                awdl_avail,
                "owly-userspace smoltcp + WinUSB MT7612U",
                awdl_reason,
                awdl_next,
            ),
            layer(
                "bonjourDiscovery",
                CapabilityAvailability::RequiresExternalHardware,
                "owly-airdrop Mdns (needs AWDL interface or userspace PHY)",
                "Requires active AWDL PHY from owly-userspace to exchange ff02::fb mDNS",
                "Couple owly-airdrop mDNS over owly-userspace smoltcp socket",
            ),
            layer(
                "protocolDiscovery",
                CapabilityAvailability::Available,
                "owly-airdrop TLS POST /Discover",
                "TLS/HTTP state machine compiles and passes locally; over-the-air requires AWDL PHY",
                "Test against owly-userspace virtual bridge and MT7612U WinUSB",
            ),
            layer(
                "send",
                CapabilityAvailability::Available,
                "owly-airdrop Sender",
                "TLS/CPIO sender runs natively on Windows",
                "Exercise end-to-end send over owly-userspace once MT7612U RF init lands",
            ),
            layer(
                "receive",
                CapabilityAvailability::Available,
                "owly-airdrop Receiver",
                "TLS/CPIO sandboxed receiver runs natively on Windows",
                "Exercise end-to-end receive over owly-userspace",
            ),
            layer(
                "consentAndDecline",
                CapabilityAvailability::Available,
                "owly-airdrop ASK-3",
                "Interactive accept/decline queue available",
                "Verify ASK-3 consent on Windows test suite",
            ),
            layer(
                "cancellation",
                CapabilityAvailability::Available,
                "AirdropSendTask.cancel()",
                "Aborts active transfer cleanly",
                "Verify Windows transfer cancellation test",
            ),
            layer(
                "payloadIntegrity",
                CapabilityAvailability::Available,
                "owly-airdrop CPIO/RelPath sandbox",
                "Path sanitization and resource limits active on Windows",
                "Run security torture suite on Windows",
            ),
        ],
        details,
    }
}

pub(crate) fn probe_report(deep_probe: bool) -> CapabilityReport {
    #[cfg(target_os = "linux")]
    {
        linux_report(deep_probe)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = deep_probe;
        macos_report()
    }
    #[cfg(target_os = "ios")]
    {
        let _ = deep_probe;
        ios_report()
    }
    #[cfg(target_os = "android")]
    {
        let _ = deep_probe;
        android_report()
    }
    #[cfg(windows)]
    {
        let _ = deep_probe;
        windows_report()
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        windows
    )))]
    {
        let _ = deep_probe;
        CapabilityReport {
            platform: std::env::consts::OS,
            architecture: std::env::consts::ARCH,
            usb_dongles: Vec::new(),
            layers: Vec::new(),
            details: BTreeMap::new(),
        }
    }
}

/// Probes layered AirDrop capabilities for the current OS and hardware, returning
/// JSON (`airdrop_string_free` frees).
#[no_mangle]
pub extern "C" fn airdrop_probe_capabilities(deep_probe: c_int) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| {
        let report = probe_report(deep_probe != 0);
        serde_json::to_string(&report).map_err(|e| format!("capability json encode: {e}"))
    }));
    match res {
        Ok(Ok(json)) => cstring_sanitized(&json).into_raw(),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_probe_capabilities");
            std::ptr::null_mut()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn classifies_awdl_usb_dongles_by_band_support() {
        let mt = classify_usb_id("0E8D", "7612", "test".into(), true).unwrap();
        assert_eq!(mt.vid_pid, "0e8d:7612");
        assert!(mt.supports_5ghz_awdl);

        let ar = classify_usb_id("0cf3", "9271", "test".into(), false).unwrap();
        assert_eq!(ar.vid_pid, "0cf3:9271");
        assert!(!ar.supports_5ghz_awdl);
        assert!(!ar.driver_ready);

        assert!(classify_usb_id("1bdf", "5060", "cam".into(), true).is_none());
    }

    #[test]
    fn windows_userspace_service_distinguishes_winusb_from_ndis() {
        assert!(is_userspace_usb_service("WinUSB"));
        assert!(is_userspace_usb_service("libusbK"));
        assert!(!is_userspace_usb_service("netr28ux"));
        assert!(!is_userspace_usb_service(""));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn scans_synthetic_sysfs_dongles() {
        let dir = tempfile::tempdir().unwrap();
        let mt = dir.path().join("3-2");
        std::fs::create_dir_all(mt.join("3-2:1.0/driver")).unwrap();
        std::fs::write(mt.join("idVendor"), "0e8d\n").unwrap();
        std::fs::write(mt.join("idProduct"), "7612\n").unwrap();

        let ar = dir.path().join("3-3");
        std::fs::create_dir_all(&ar).unwrap();
        std::fs::write(ar.join("idVendor"), "0cf3\n").unwrap();
        std::fs::write(ar.join("idProduct"), "9271\n").unwrap();

        let found = scan_linux_usb_dongles_in(dir.path());
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].vid_pid, "0cf3:9271");
        assert!(!found[0].supports_5ghz_awdl);
        assert!(!found[0].driver_ready);
        assert_eq!(found[1].vid_pid, "0e8d:7612");
        assert!(found[1].supports_5ghz_awdl);
        assert!(found[1].driver_ready);
    }

    #[test]
    fn capability_probe_ffi_exposes_all_eleven_stages_without_single_boolean() {
        let ptr = airdrop_probe_capabilities(1);
        assert!(!ptr.is_null());
        let raw = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string();
        unsafe { crate::airdrop_string_free(ptr) };
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(parsed.get("supported").is_none());
        let layers = parsed["layers"].as_array().unwrap();
        assert_eq!(layers.len(), 11);
        let stages: Vec<&str> = layers
            .iter()
            .map(|l| l["stage"].as_str().unwrap())
            .collect();
        for required in [
            "bleDiscovery",
            "bleWake",
            "awdlFrameObservation",
            "awdlParticipation",
            "bonjourDiscovery",
            "protocolDiscovery",
            "send",
            "receive",
            "consentAndDecline",
            "cancellation",
            "payloadIntegrity",
        ] {
            assert!(stages.contains(&required), "missing stage {required}");
        }
    }
}

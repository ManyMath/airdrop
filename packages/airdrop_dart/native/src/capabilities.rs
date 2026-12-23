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

#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "windows",
    test
))]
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
        ("0b05", "17eb") => Some(UsbDongleInfo {
            vid_pid: "0b05:17eb".to_string(),
            chipset: "ASUS USB-AC55 / MediaTek MT7612U".to_string(),
            supports_5ghz_awdl: true,
            driver_ready,
            detail,
        }),
        ("0846", "9053") => Some(UsbDongleInfo {
            vid_pid: "0846:9053".to_string(),
            chipset: "Netgear A6210 / MediaTek MT7612U".to_string(),
            supports_5ghz_awdl: true,
            driver_ready,
            detail,
        }),
        ("045e", "02e6") => Some(UsbDongleInfo {
            vid_pid: "045e:02e6".to_string(),
            chipset: "Microsoft Wireless Adapter / MediaTek MT7612U".to_string(),
            supports_5ghz_awdl: true,
            driver_ready,
            detail,
        }),
        ("0e8d", "7610") => Some(UsbDongleInfo {
            vid_pid: "0e8d:7610".to_string(),
            chipset: "MediaTek MT7610U (5 GHz experimental)".to_string(),
            supports_5ghz_awdl: true,
            driver_ready,
            detail,
        }),
        ("0bda", "8812") => Some(UsbDongleInfo {
            vid_pid: "0bda:8812".to_string(),
            chipset: "Realtek RTL8812AU".to_string(),
            supports_5ghz_awdl: true,
            driver_ready,
            detail,
        }),
        ("0bda", "b812") => Some(UsbDongleInfo {
            vid_pid: "0bda:b812".to_string(),
            chipset: "Realtek RTL8812BU / RTL8822BU".to_string(),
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

/// The attached adapter that `owly-userspace` can drive, if possible one that is
/// ready to use. It has a driver for the MT7612U, not for other 5 GHz chips.
#[cfg(any(windows, target_os = "android", test))]
fn owly_userspace_radio(dongles: &[UsbDongleInfo]) -> Option<&UsbDongleInfo> {
    let driven = || {
        dongles
            .iter()
            .filter(|d| matches!(d.vid_pid.as_str(), "0e8d:7612" | "0b05:17eb" | "0846:9053"))
    };
    driven()
        .find(|d| d.driver_ready)
        .or_else(|| driven().next())
}

/// Says that `owly-userspace` can't drive the attached adapters.
#[cfg(any(windows, target_os = "android", test))]
fn no_userspace_driver(dongles: &[UsbDongleInfo]) -> Option<String> {
    let dongle = dongles.first()?;
    let mut reason = format!(
        "owly-userspace has no driver yet for the attached {}, {}",
        dongle.vid_pid, dongle.chipset
    );
    if !dongle.supports_5ghz_awdl {
        reason.push_str(". Of the AWDL social channels 6, 44 and 149 it could use channel 6");
    }
    Some(reason)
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
                // For example that a card is untested, and the setting that allows it.
                if let Some(say) = val.pointer("/missing/0/say").and_then(|s| s.as_str()) {
                    detail.push_str(&format!(": {say}"));
                }
            }
        }
    }
    (true, state, hardware_ready, detail)
}

/// The AWDL frame observation and participation stages. `owlyd` is `None` if the
/// service is not running, or what it said about its hardware, if it did. It
/// knows which cards it can use, so the USB ID only counts while it has not said.
#[cfg(target_os = "linux")]
fn linux_awdl_from_probe(
    awdl_idx: u32,
    owlyd: Option<Option<bool>>,
    owly_state: Option<&str>,
    has_5ghz_dongle: bool,
    owly_summary: &str,
) -> (
    (CapabilityAvailability, String),
    (CapabilityAvailability, String),
) {
    let has_radio = owlyd.is_some_and(|hw| hw.unwrap_or(has_5ghz_dongle));
    let observation = if awdl_idx != 0 || has_radio {
        (
            CapabilityAvailability::Available,
            format!("Active-monitor AWDL radio available via owlyd ({owly_summary})"),
        )
    } else if owlyd == Some(Some(false)) {
        (
            CapabilityAvailability::RequiresExternalHardware,
            format!("owlyd has no Wi-Fi card that it will use ({owly_summary})"),
        )
    } else if owlyd.is_some() {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!("owlyd present ({owly_summary}); run deep probe or attach MT7612U"),
        )
    } else if has_5ghz_dongle {
        (
            CapabilityAvailability::RequiresConfiguration,
            "5 GHz dongle attached, but owlyd service not running".to_string(),
        )
    } else {
        (
            CapabilityAvailability::RequiresExternalHardware,
            "owlyd service not running and no awdl0 interface active".to_string(),
        )
    };

    let participation = if awdl_idx != 0 || owly_state == Some("up") {
        (
            CapabilityAvailability::Available,
            format!("awdl0 active (scope={awdl_idx}, {owly_summary})"),
        )
    } else if has_radio {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!("Owly radio ready ({owly_summary}); acquire owly lease to bring awdl0 up"),
        )
    } else if owlyd.is_none() && has_5ghz_dongle {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!("5 GHz dongle attached, but no owlyd to bring awdl0 up ({owly_summary})"),
        )
    } else {
        (
            CapabilityAvailability::RequiresExternalHardware,
            format!("No AWDL link interface ({owly_summary})"),
        )
    };
    (observation, participation)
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

    let ((awdl_obs_avail, awdl_obs_reason), (awdl_part_avail, awdl_part_reason)) =
        linux_awdl_from_probe(
            awdl_idx,
            owly_up_dbus.then_some(owly_hw),
            owly_state.as_deref(),
            has_5ghz_dongle,
            &owly_summary,
        );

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

#[cfg(any(target_os = "ios", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IosRuntimeProbe {
    awdl0_index: u32,
    llw0_index: u32,
    en0_index: u32,
    awdl0_has_link_local: bool,
    en0_has_link_local: bool,
    in_app_bundle: bool,
    has_bluetooth_usage: bool,
    has_local_network_usage: bool,
    has_airdrop_bonjour: bool,
}

#[cfg(target_os = "ios")]
mod ios_probe {
    use std::ffi::{c_char, c_void, CStr, CString};

    use super::IosRuntimeProbe;

    type CFBundleRef = *const c_void;
    type CFArrayRef = *const c_void;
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
        fn CFArrayGetTypeID() -> CFTypeID;
        fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: CFIndex,
            encoding: CFStringEncoding,
        ) -> u8;
        fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> CFTypeRef;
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

    struct FreeIfAddrs(*mut libc::ifaddrs);

    impl Drop for FreeIfAddrs {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { libc::freeifaddrs(self.0) };
            }
        }
    }

    fn if_index(name: &str) -> u32 {
        let Ok(c_name) = CString::new(name) else {
            return 0;
        };
        unsafe { libc::if_nametoindex(c_name.as_ptr()) }
    }

    fn probe_iface_link_locals() -> (bool, bool) {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if unsafe { libc::getifaddrs(&mut ifap) } != 0 || ifap.is_null() {
            return (false, false);
        }
        let _guard = FreeIfAddrs(ifap);
        let mut awdl0_ll = false;
        let mut en0_ll = false;
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = unsafe { &*cur };
            if !ifa.ifa_name.is_null() && !ifa.ifa_addr.is_null() {
                let ifa_name = unsafe { CStr::from_ptr(ifa.ifa_name) }.to_string_lossy();
                let is_awdl = ifa_name == "awdl0";
                let is_en0 = ifa_name == "en0";
                if (is_awdl || is_en0)
                    && unsafe { (*ifa.ifa_addr).sa_family } as i32 == libc::AF_INET6
                {
                    let sin6 = unsafe {
                        std::ptr::read_unaligned(ifa.ifa_addr.cast::<libc::sockaddr_in6>())
                    };
                    let raw = sin6.sin6_addr.s6_addr;
                    if raw[0] == 0xfe && (raw[1] & 0xc0) == 0x80 {
                        if is_awdl {
                            awdl0_ll = true;
                        }
                        if is_en0 {
                            en0_ll = true;
                        }
                    }
                }
            }
            cur = ifa.ifa_next;
        }
        (awdl0_ll, en0_ll)
    }

    fn cf_string_value(val: CFTypeRef) -> Option<String> {
        if val.is_null() || unsafe { CFGetTypeID(val) != CFStringGetTypeID() } {
            return None;
        }
        let char_len = unsafe { CFStringGetLength(val) };
        if char_len <= 0 {
            return None;
        }
        let cap = (char_len as usize)
            .saturating_mul(4)
            .saturating_add(1)
            .clamp(16, 16384);
        let mut buf = vec![0 as c_char; cap];
        let ok = unsafe {
            CFStringGetCString(
                val,
                buf.as_mut_ptr(),
                buf.len() as CFIndex,
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        if ok == 0 {
            return None;
        }
        let text = unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_str()
            .ok()?
            .trim()
            .to_string();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    fn info_plist_value(bundle: CFBundleRef, key: &str) -> CFTypeRef {
        let Ok(c_key) = CString::new(key) else {
            return std::ptr::null();
        };
        let key_cf = unsafe {
            CFStringCreateWithCString(std::ptr::null(), c_key.as_ptr(), K_CF_STRING_ENCODING_UTF8)
        };
        if key_cf.is_null() {
            return std::ptr::null();
        }
        let _key_guard = CfRefGuard(key_cf);
        unsafe { CFBundleGetValueForInfoDictionaryKey(bundle, key_cf) }
    }

    fn has_airdrop_bonjour_service(val: CFTypeRef) -> bool {
        if val.is_null() || unsafe { CFGetTypeID(val) != CFArrayGetTypeID() } {
            return false;
        }
        let count = unsafe { CFArrayGetCount(val) };
        for i in 0..count {
            let elem = unsafe { CFArrayGetValueAtIndex(val, i) };
            if cf_string_value(elem).is_some_and(|s| s == "_airdrop._tcp" || s == "_airdrop._tcp.")
            {
                return true;
            }
        }
        false
    }

    pub(super) fn probe_ios_runtime() -> IosRuntimeProbe {
        let (awdl0_has_link_local, en0_has_link_local) = probe_iface_link_locals();
        let bundle = unsafe { CFBundleGetMainBundle() };
        let in_app_bundle =
            !bundle.is_null() && !unsafe { CFBundleGetIdentifier(bundle) }.is_null();
        let (has_bluetooth_usage, has_local_network_usage, has_airdrop_bonjour) = if in_app_bundle {
            (
                cf_string_value(info_plist_value(
                    bundle,
                    "NSBluetoothAlwaysUsageDescription",
                ))
                .is_some(),
                cf_string_value(info_plist_value(bundle, "NSLocalNetworkUsageDescription"))
                    .is_some(),
                has_airdrop_bonjour_service(info_plist_value(bundle, "NSBonjourServices")),
            )
        } else {
            (false, false, false)
        };
        IosRuntimeProbe {
            awdl0_index: if_index("awdl0"),
            llw0_index: if_index("llw0"),
            en0_index: if_index("en0"),
            awdl0_has_link_local,
            en0_has_link_local,
            in_app_bundle,
            has_bluetooth_usage,
            has_local_network_usage,
            has_airdrop_bonjour,
        }
    }
}

#[cfg(any(target_os = "ios", test))]
fn missing_ios_bonjour_keys(probe: IosRuntimeProbe) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if probe.in_app_bundle {
        if !probe.has_local_network_usage {
            missing.push("NSLocalNetworkUsageDescription");
        }
        if !probe.has_airdrop_bonjour {
            missing.push("NSBonjourServices (_airdrop._tcp)");
        }
    }
    missing
}

#[cfg(any(target_os = "ios", test))]
fn ios_report_from_probe(probe: IosRuntimeProbe) -> CapabilityReport {
    let mut details = BTreeMap::new();
    details.insert("awdl0Index".to_string(), probe.awdl0_index.to_string());
    details.insert("llw0Index".to_string(), probe.llw0_index.to_string());
    details.insert("en0Index".to_string(), probe.en0_index.to_string());
    details.insert(
        "awdl0HasLinkLocal".to_string(),
        probe.awdl0_has_link_local.to_string(),
    );
    details.insert(
        "en0HasLinkLocal".to_string(),
        probe.en0_has_link_local.to_string(),
    );
    details.insert("inAppBundle".to_string(), probe.in_app_bundle.to_string());
    details.insert(
        "hasBluetoothUsageDescription".to_string(),
        probe.has_bluetooth_usage.to_string(),
    );
    details.insert(
        "hasLocalNetworkUsageDescription".to_string(),
        probe.has_local_network_usage.to_string(),
    );
    details.insert(
        "hasAirdropBonjourService".to_string(),
        probe.has_airdrop_bonjour.to_string(),
    );

    let (ble_avail, ble_reason) = if !probe.in_app_bundle || probe.has_bluetooth_usage {
        (
            CapabilityAvailability::Available,
            if probe.in_app_bundle {
                "CoreBluetooth CBCentralManager configured with top-level NSBluetoothAlwaysUsageDescription"
                    .to_string()
            } else {
                "Non-bundle iOS test process; host app bundles require top-level NSBluetoothAlwaysUsageDescription"
                    .to_string()
            },
        )
    } else {
        (
            CapabilityAvailability::RequiresConfiguration,
            "Missing top-level NSBluetoothAlwaysUsageDescription in Info.plist".to_string(),
        )
    };

    let missing_bonjour = missing_ios_bonjour_keys(probe);
    let (bonjour_avail, bonjour_reason) = if missing_bonjour.is_empty() {
        (
            CapabilityAvailability::Available,
            if probe.awdl0_index != 0 {
                format!(
                    "libSystem DNSServiceBrowse/Register P2P configured (awdl0Index={})",
                    probe.awdl0_index
                )
            } else {
                "libSystem DNSServiceBrowse/Register P2P configured (awdl0Index=0)".to_string()
            },
        )
    } else {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!(
                "Missing top-level Info.plist key(s): {}",
                missing_bonjour.join(", ")
            ),
        )
    };

    let (awdl_avail, awdl_reason) = if !missing_bonjour.is_empty() {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!(
                "Missing top-level Info.plist key(s): {} (required for Local Network / Bonjour P2P on iOS)",
                missing_bonjour.join(", ")
            ),
        )
    } else if probe.awdl0_index != 0 {
        (
            CapabilityAvailability::Available,
            format!(
                "Bonjour P2P + SO_RECV_ANYIF (0x1104) ready on awdl0Index={} (awdl0HasLinkLocal={}; \
                 Apple AWDL entitlement still controls OS share sheet presentation)",
                probe.awdl0_index, probe.awdl0_has_link_local
            ),
        )
    } else {
        (
            CapabilityAvailability::RequiresConfiguration,
            "awdl0 interface inactive (awdl0Index=0; Simulator or AWDL radio sleeping)".to_string(),
        )
    };

    CapabilityReport {
        platform: "ios",
        architecture: std::env::consts::ARCH,
        usb_dongles: Vec::new(),
        layers: vec![
            layer(
                "bleDiscovery",
                ble_avail,
                "CoreBluetooth CBCentralManager",
                ble_reason,
                "Grant iOS Bluetooth TCC permission and scan for 0x004C Continuity beacons",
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
                awdl_avail,
                "Bonjour P2P + SO_RECV_ANYIF (0x1104)",
                awdl_reason,
                "Test browseP2p and AWDL socket bind in Release build with root Info.plist keys",
            ),
            layer(
                "bonjourDiscovery",
                bonjour_avail,
                "libSystem DNSServiceBrowse / NSBonjourServices",
                bonjour_reason,
                "Browse _airdrop._tcp with kDNSServiceFlagsIncludeP2P | IncludeAWDL",
            ),
            layer(
                "protocolDiscovery",
                CapabilityAvailability::Available,
                "owly-airdrop TLS POST /Discover",
                "HTTPS/TLS protocol layer compiled in airdrop_cli",
                "Run loopback and AWDL /Discover in Release build",
            ),
            layer(
                "send",
                CapabilityAvailability::Available,
                "owly-airdrop Sender",
                "Pure-Rust rustls + CPIO sender compiled for iOS (Release AOT for devicectl launch)",
                "Run /Ask + /Upload test on device and simulator",
            ),
            layer(
                "receive",
                CapabilityAvailability::Available,
                "owly-airdrop Receiver",
                "Pure-Rust rustls + sandbox receiver compiled for iOS",
                "Run loopback and OTA receiver test on device and simulator",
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
                "Run multi-file, empty, Unicode, and nested directory integrity tests",
            ),
        ],
        details,
    }
}

#[cfg(target_os = "ios")]
fn ios_report() -> CapabilityReport {
    ios_report_from_probe(ios_probe::probe_ios_runtime())
}

#[cfg(any(target_os = "android", test))]
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AndroidUsbDeviceSnapshot {
    vendor_id_hex: String,
    product_id_hex: String,
    has_permission: bool,
    product_name: Option<String>,
    device_class: i32,
    interface_count: i32,
}

#[cfg(any(target_os = "android", test))]
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AndroidPlatformSnapshot {
    sdk_int: u32,
    manufacturer: String,
    brand: String,
    model: String,
    device: String,
    board: String,
    hardware: String,
    soc_model: String,
    bridge_initialized: bool,
    btleplug_scanner_initialized: bool,
    ble_scanner_ready: bool,
    bluetooth_present: bool,
    bluetooth_enabled: bool,
    multiple_advertisement_supported: bool,
    #[serde(rename = "le2MPhySupported")]
    le_2m_phy_supported: bool,
    le_extended_advertising_supported: bool,
    ble_scan_permission_granted: bool,
    ble_advertise_permission_granted: bool,
    wifi_direct_supported: bool,
    wifi_aware_supported: bool,
    usb_host_supported: bool,
    quick_share_present: bool,
    quick_share_version_name: Option<String>,
    usb_devices: Vec<AndroidUsbDeviceSnapshot>,
}

#[cfg(target_os = "android")]
static ANDROID_PLATFORM_STATE_JSON: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Receives the JSON platform/radio snapshot pushed from Kotlin `AirdropAndroidBridge`.
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_manymath_airdrop_AirdropAndroidBridge_nativeSetPlatformState(
    env: jni::JNIEnv,
    _class: jni::objects::JClass,
    json: jni::objects::JString,
) {
    if json.is_null() {
        return;
    }
    match env.get_string(json) {
        Ok(s) => {
            let text = String::from(s);
            let mut slot = ANDROID_PLATFORM_STATE_JSON
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *slot = Some(text);
        }
        Err(_) => {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
        }
    }
}

#[cfg(target_os = "android")]
fn read_sys_prop(name: &str) -> Option<String> {
    let c_name = std::ffi::CString::new(name).ok()?;
    let mut buf = [0u8; 92];
    let len = unsafe { libc::__system_property_get(c_name.as_ptr(), buf.as_mut_ptr().cast()) };
    if len <= 0 {
        return None;
    }
    let slice = &buf[..(len as usize).min(buf.len())];
    let text = std::str::from_utf8(slice).ok()?.trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

#[cfg(target_os = "android")]
fn probe_android_net_ifaces() -> (Vec<String>, bool, bool) {
    let mut active = Vec::new();
    let mut has_awdl = false;
    let mut has_aware = false;
    for name in ["awdl0", "aware_data0", "p2p0", "wlan0"] {
        let Ok(c_name) = std::ffi::CString::new(name) else {
            continue;
        };
        let idx = unsafe { libc::if_nametoindex(c_name.as_ptr()) };
        if idx != 0 {
            if name == "awdl0" {
                has_awdl = true;
            } else if name == "aware_data0" {
                has_aware = true;
            }
            active.push(format!("{name}({idx})"));
        }
    }
    (active, has_awdl, has_aware)
}

#[cfg(any(target_os = "android", test))]
fn build_android_report(
    snap: Option<&AndroidPlatformSnapshot>,
    sys_props: &BTreeMap<String, String>,
    net_ifaces: &[String],
    has_awdl_iface: bool,
    has_aware_iface: bool,
) -> CapabilityReport {
    let mut details = sys_props.clone();
    if !net_ifaces.is_empty() {
        details.insert("netInterfaces".to_string(), net_ifaces.join(","));
    }

    let mut usb_dongles = Vec::new();
    if let Some(s) = snap {
        details.insert("sdkInt".to_string(), s.sdk_int.to_string());
        if !s.manufacturer.is_empty() {
            details.insert("manufacturer".to_string(), s.manufacturer.clone());
        }
        if !s.brand.is_empty() {
            details.insert("brand".to_string(), s.brand.clone());
        }
        if !s.model.is_empty() {
            details.insert("model".to_string(), s.model.clone());
        }
        if !s.device.is_empty() {
            details.insert("device".to_string(), s.device.clone());
        }
        if !s.board.is_empty() {
            details.insert("board".to_string(), s.board.clone());
        }
        if !s.hardware.is_empty() {
            details.insert("hardware".to_string(), s.hardware.clone());
        }
        if !s.soc_model.is_empty() {
            details.insert("socModel".to_string(), s.soc_model.clone());
        }
        details.insert(
            "bridgeInitialized".to_string(),
            s.bridge_initialized.to_string(),
        );
        details.insert(
            "btleplugScannerInitialized".to_string(),
            s.btleplug_scanner_initialized.to_string(),
        );
        details.insert(
            "bleScannerReady".to_string(),
            s.ble_scanner_ready.to_string(),
        );
        details.insert(
            "bluetoothEnabled".to_string(),
            s.bluetooth_enabled.to_string(),
        );
        details.insert(
            "multipleAdvertisementSupported".to_string(),
            s.multiple_advertisement_supported.to_string(),
        );
        details.insert(
            "le2MPhySupported".to_string(),
            s.le_2m_phy_supported.to_string(),
        );
        details.insert(
            "leExtendedAdvertisingSupported".to_string(),
            s.le_extended_advertising_supported.to_string(),
        );
        details.insert(
            "wifiDirectSupported".to_string(),
            s.wifi_direct_supported.to_string(),
        );
        details.insert(
            "wifiAwareSupported".to_string(),
            s.wifi_aware_supported.to_string(),
        );
        details.insert(
            "usbHostSupported".to_string(),
            s.usb_host_supported.to_string(),
        );
        details.insert(
            "quickSharePresent".to_string(),
            s.quick_share_present.to_string(),
        );
        if let Some(ref ver) = s.quick_share_version_name {
            details.insert("quickShareVersion".to_string(), ver.clone());
        }

        for usb in &s.usb_devices {
            let label = usb.product_name.as_deref().unwrap_or("USB device");
            let detail = if usb.has_permission {
                format!(
                    "{label} (class={}, ifaces={}, Android UsbManager permission granted)",
                    usb.device_class, usb.interface_count
                )
            } else {
                format!(
                    "{label} (class={}, ifaces={}, call AirdropAndroidBridge.requestUsbPermission)",
                    usb.device_class, usb.interface_count
                )
            };
            if let Some(info) = classify_usb_id(
                &usb.vendor_id_hex,
                &usb.product_id_hex,
                detail,
                usb.has_permission,
            ) {
                usb_dongles.push(info);
            }
        }
        usb_dongles.sort_by(|a, b| a.vid_pid.cmp(&b.vid_pid));
        details.insert("usbDongleCount".to_string(), usb_dongles.len().to_string());
    } else {
        details.insert("bridgeInitialized".to_string(), "false".to_string());
    }

    let ble_disc = match snap {
        Some(s) if s.bridge_initialized && s.ble_scanner_ready => (
            CapabilityAvailability::Available,
            "AirdropAndroidBridge BluetoothLeScanner ready for Continuity 0x004C low-latency scan (no external droidplug dependency)".to_string(),
        ),
        Some(s) if s.bridge_initialized && !s.bluetooth_present => (
            CapabilityAvailability::Unsupported,
            "Android Bluetooth adapter is absent on this device".to_string(),
        ),
        Some(s) if s.bridge_initialized && !s.ble_scan_permission_granted => (
            CapabilityAvailability::RequiresConfiguration,
            "Grant BLUETOOTH_SCAN runtime permission (or location permission on API <= 30) to start BLE Continuity scan".to_string(),
        ),
        Some(s) if s.bridge_initialized && !s.bluetooth_enabled => (
            CapabilityAvailability::RequiresConfiguration,
            "Bluetooth adapter is disabled; enable Bluetooth to scan Apple Continuity beacons".to_string(),
        ),
        _ => (
            CapabilityAvailability::RequiresConfiguration,
            "Call AirdropAndroidBridge.init(applicationContext) and grant BLUETOOTH_SCAN permission".to_string(),
        ),
    };

    let ble_wake = match snap {
        Some(s)
            if s.bridge_initialized
                && s.bluetooth_enabled
                && s.ble_advertise_permission_granted
                && s.multiple_advertisement_supported =>
        {
            (
                CapabilityAvailability::Available,
                "AirdropAndroidBridge BluetoothLeAdvertiser emitting connectable AirDrop v3 (0x004C, 0x05)".to_string(),
            )
        }
        Some(s) if s.bridge_initialized && !s.bluetooth_present => (
            CapabilityAvailability::Unsupported,
            "Android Bluetooth adapter is absent on this device".to_string(),
        ),
        Some(s) if s.bridge_initialized && !s.ble_advertise_permission_granted => (
            CapabilityAvailability::RequiresConfiguration,
            "Grant BLUETOOTH_CONNECT and BLUETOOTH_ADVERTISE runtime permissions for AirDrop BLE wake".to_string(),
        ),
        Some(s) if s.bridge_initialized && !s.bluetooth_enabled => (
            CapabilityAvailability::RequiresConfiguration,
            "Bluetooth adapter is disabled; enable Bluetooth for AirDrop v3 BLE wake".to_string(),
        ),
        Some(s) if s.bridge_initialized && !s.multiple_advertisement_supported => (
            CapabilityAvailability::Unsupported,
            "Bluetooth controller reports isMultipleAdvertisementSupported=false".to_string(),
        ),
        _ => (
            CapabilityAvailability::RequiresConfiguration,
            "Call AirdropAndroidBridge.init(applicationContext) and grant BLUETOOTH_CONNECT + BLUETOOTH_ADVERTISE".to_string(),
        ),
    };

    let radio = owly_userspace_radio(&usb_dongles);
    let no_driver = no_userspace_driver(&usb_dongles);
    let wifi_aware = snap.is_some_and(|s| s.wifi_aware_supported) || has_aware_iface;
    let quick_share = snap.is_some_and(|s| s.quick_share_present);
    let soc_desc = snap
        .and_then(|s| (!s.soc_model.is_empty()).then_some(s.soc_model.as_str()))
        .or_else(|| details.get("socModel").map(String::as_str))
        .unwrap_or("unknown");

    let (awdl_obs_avail, awdl_obs_reason, awdl_obs_next) = if has_awdl_iface {
        (
            CapabilityAvailability::Available,
            "awdl0 network interface present".to_string(),
            "Run browseP2p and AirDrop HTTPS exchange over awdl0".to_string(),
        )
    } else if let Some(d) = radio.filter(|d| d.driver_ready) {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!(
                "{}, {}, attached with UsbManager permission granted; open fd via openUsbDeviceFd for owly-userspace",
                d.vid_pid, d.chipset
            ),
            "Bind UsbRadioHandle::open_from_fd with owly-userspace once MT7612U RF init lands".to_string(),
        )
    } else if let Some(d) = radio {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!(
                "{}, {}, attached without Android UsbManager permission",
                d.vid_pid, d.chipset
            ),
            "Call AirdropAndroidBridge.requestUsbPermission(vid, pid) to obtain UsbDeviceConnection fd".to_string(),
        )
    } else if let Some(reason) = &no_driver {
        (
            CapabilityAvailability::RequiresExternalHardware,
            reason.clone(),
            "Attach USB OTG MT7612U (0e8d:7612) and enumerate via UsbManager".to_string(),
        )
    } else {
        (
            CapabilityAvailability::RequiresExternalHardware,
            format!(
                "Stock Android SELinux blocks nl80211 monitor on internal Wi-Fi (soc={soc_desc}, wifiAware={wifi_aware}); attach an MT7612U over USB OTG"
            ),
            "Attach USB OTG MT7612U (0e8d:7612) and enumerate via UsbManager".to_string(),
        )
    };

    let (awdl_part_avail, awdl_part_reason, awdl_part_next) = if has_awdl_iface {
        (
            CapabilityAvailability::Available,
            "awdl0 link interface active on Android".to_string(),
            "Verify fe80::/64 reachability to Apple peer".to_string(),
        )
    } else if let Some(d) = radio {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!(
                "{}, {}, detected (driver_ready={}); connect owly-userspace smoltcp over detached USB fd",
                d.vid_pid, d.chipset, d.driver_ready
            ),
            "Grant USB permission and attach owly-userspace transport".to_string(),
        )
    } else if let Some(reason) = no_driver {
        (
            CapabilityAvailability::RequiresExternalHardware,
            reason,
            "Plug MT7612U (0e8d:7612) via USB OTG and call AirdropAndroidBridge.openUsbDeviceFd"
                .to_string(),
        )
    } else if wifi_aware && quick_share {
        (
            CapabilityAvailability::BlockedByOsApi,
            format!(
                "Device has Wi-Fi Aware and Quick Share (soc={soc_desc}), but Android public SDK exposes no Apple AWDL interface to apps"
            ),
            "Test system Quick Share AirDrop sheet externally or attach USB OTG MT7612U for userspace control".to_string(),
        )
    } else {
        let qs_note = if quick_share {
            "Google Play Services Quick Share is present for BLE/Wi-Fi Direct Android transfers, but lacks Wi-Fi Aware hardware/Apple AWDL"
        } else {
            "Device lacks public Apple AWDL and Wi-Fi Aware hardware"
        };
        (
            CapabilityAvailability::RequiresExternalHardware,
            format!(
                "{qs_note} (soc={soc_desc}); attach an MT7612U over USB OTG for owly-userspace AWDL"
            ),
            "Plug MT7612U (0e8d:7612) via USB OTG and call AirdropAndroidBridge.openUsbDeviceFd"
                .to_string(),
        )
    };

    let (mdns_avail, mdns_reason) = if has_awdl_iface {
        (
            CapabilityAvailability::Available,
            "owly-airdrop Mdns active over awdl0 IPv6 link-local".to_string(),
        )
    } else {
        (
            awdl_part_avail,
            "Depends on active AWDL interface or userspace OTG smoltcp PHY for ff02::fb mDNS"
                .to_string(),
        )
    };

    CapabilityReport {
        platform: "android",
        architecture: std::env::consts::ARCH,
        usb_dongles,
        layers: vec![
            layer(
                "bleDiscovery",
                ble_disc.0,
                "AirdropAndroidBridge (BluetoothLeScanner)",
                ble_disc.1,
                "Verify live Apple 0x004C Continuity scan against nearby transmitter",
            ),
            layer(
                "bleWake",
                ble_wake.0,
                "AirdropAndroidBridge (BluetoothLeAdvertiser)",
                ble_wake.1,
                "Broadcast connectable 0x004C 0x05 AirDrop v3 beacon and verify OTA",
            ),
            layer(
                "awdlFrameObservation",
                awdl_obs_avail,
                "UsbManager OTG fd / owly-userspace",
                awdl_obs_reason,
                awdl_obs_next,
            ),
            layer(
                "awdlParticipation",
                awdl_part_avail,
                "owly-userspace + UsbDeviceConnection fd",
                awdl_part_reason,
                awdl_part_next,
            ),
            layer(
                "bonjourDiscovery",
                mdns_avail,
                "owly-airdrop Mdns (needs AWDL link)",
                mdns_reason,
                "Couple owly-airdrop mDNS with USB OTG transport",
            ),
            layer(
                "protocolDiscovery",
                CapabilityAvailability::Available,
                "owly-airdrop TLS POST /Discover",
                "Protocol stack compiles and supports randomized service ports on aarch64-linux-android",
                "Exercise over loopback or USB OTG transport",
            ),
            layer(
                "send",
                CapabilityAvailability::Available,
                "owly-airdrop Sender",
                "Protocol stack supports randomized ports, DVZip (0x489), and Gzip (0x089)",
                "Run Android protocol transfer matrix on randomized ports",
            ),
            layer(
                "receive",
                CapabilityAvailability::Available,
                "owly-airdrop Receiver",
                "Protocol stack binds IPv6 TLS HTTPS AirDrop receiver on randomized or 8770 port",
                "Run Android receiver staging and integrity checks",
            ),
            layer(
                "consentAndDecline",
                CapabilityAvailability::Available,
                "owly-airdrop ASK-3",
                "Interactive accept/decline consent queue available",
                "Exercise accept and decline flows",
            ),
            layer(
                "cancellation",
                CapabilityAvailability::Available,
                "AirdropSendTask.cancel()",
                "Cancels active send task cleanly",
                "Exercise mid-upload cancellation",
            ),
            layer(
                "payloadIntegrity",
                CapabilityAvailability::Available,
                "owly-airdrop CPIO/RelPath sandbox",
                "Enforces safe path extraction, TLS, and transfer resource limits",
                "Run archive traversal and size-limit checks",
            ),
        ],
        details,
    }
}

#[cfg(target_os = "android")]
fn android_report() -> CapabilityReport {
    let mut sys_props = BTreeMap::new();
    for (prop, key) in [
        ("ro.product.manufacturer", "manufacturer"),
        ("ro.product.brand", "brand"),
        ("ro.product.model", "model"),
        ("ro.product.device", "device"),
        ("ro.board.platform", "board"),
        ("ro.hardware", "hardware"),
        ("ro.soc.model", "socModel"),
        ("ro.build.version.sdk", "sdkInt"),
        ("ro.build.version.release", "androidRelease"),
    ] {
        if let Some(val) = read_sys_prop(prop) {
            sys_props.insert(key.to_string(), val);
        }
    }

    let (net_ifaces, has_awdl_iface, has_aware_iface) = probe_android_net_ifaces();
    let raw_json = ANDROID_PLATFORM_STATE_JSON
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let parsed = raw_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<AndroidPlatformSnapshot>(s).ok());
    build_android_report(
        parsed.as_ref(),
        &sys_props,
        &net_ifaces,
        has_awdl_iface,
        has_aware_iface,
    )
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

#[cfg(any(windows, test))]
fn parse_windows_usb_vid_pid(id: &str) -> Option<(&str, &str)> {
    let (vid, remainder) = id.strip_prefix("USB\\VID_")?.split_once("&PID_")?;
    let pid = remainder.get(..4)?;
    (vid.len() == 4
        && vid.bytes().all(|byte| byte.is_ascii_hexdigit())
        && pid.bytes().all(|byte| byte.is_ascii_hexdigit()))
    .then_some((vid, pid))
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
        let Some((vid, pid)) = parse_windows_usb_vid_pid(&upper) else {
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
    let usb_dongles = scan_windows_usb_dongles();
    let awdl0_scope_id = crate::transfer::windows_interface_scope_id("awdl0");
    let awdl0_link_local = if awdl0_scope_id != 0 {
        crate::transfer::windows_interface_ipv6_link_local("awdl0").ok()
    } else {
        None
    };
    windows_report_from_probe(usb_dongles, awdl0_scope_id, awdl0_link_local.as_deref())
}

#[cfg(any(windows, test))]
fn windows_report_from_probe(
    usb_dongles: Vec<UsbDongleInfo>,
    awdl0_scope_id: u32,
    awdl0_link_local: Option<&str>,
) -> CapabilityReport {
    let mut details = BTreeMap::new();
    let radio = owly_userspace_radio(&usb_dongles);
    let ready_radio = radio.filter(|d| d.driver_ready);
    let awdl0_has_link_local = awdl0_scope_id != 0 && awdl0_link_local.is_some();

    details.insert("usbDongleCount".to_string(), usb_dongles.len().to_string());
    details.insert("awdl0ScopeId".to_string(), awdl0_scope_id.to_string());
    details.insert(
        "awdl0HasLinkLocal".to_string(),
        awdl0_has_link_local.to_string(),
    );
    if let Some(ll) = awdl0_link_local {
        details.insert("awdl0LinkLocal".to_string(), ll.to_string());
    }

    let (awdl_avail, awdl_reason, awdl_next) = if awdl0_has_link_local {
        let ll = awdl0_link_local.unwrap_or("fe80::");
        (
            CapabilityAvailability::Available,
            format!(
                "Userspace AWDL interface awdl0 (scopeId={awdl0_scope_id}, {ll}) active via MT7612U WinUSB + Wintun"
            ),
            "Run AirdropTransfer.browseP2p() / startReceiver on awdl0".to_string(),
        )
    } else if awdl0_scope_id != 0 {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!(
                "Wintun awdl0 (scopeId={awdl0_scope_id}) present without a link-local IPv6 address"
            ),
            "Assign a modified EUI-64 fe80::/64 address to awdl0 via owly-userspace wintun_awdl"
                .to_string(),
        )
    } else if let Some(d) = ready_radio {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!(
                "{}, {}, attached with WinUSB ready; awdl0 not started yet",
                d.vid_pid, d.chipset
            ),
            "Run owly-userspace wintun_awdl (or live_usb_airdrop) to bring up awdl0".to_string(),
        )
    } else if let Some(d) = radio {
        (
            CapabilityAvailability::RequiresConfiguration,
            format!(
                "{}, {}, attached without WinUSB bound (NDIS WLAN drivers lack Action Frame TX and channel control; WinUSB required for owly-userspace nusb)",
                d.vid_pid, d.chipset
            ),
            format!(
                "Bind WinUSB to {} and run owly-userspace usb_probe",
                d.vid_pid
            ),
        )
    } else if let Some(reason) = no_userspace_driver(&usb_dongles) {
        (
            CapabilityAvailability::RequiresExternalHardware,
            reason,
            "Attach an MT7612U (0e8d:7612) dongle and bind WinUSB".to_string(),
        )
    } else {
        (
            CapabilityAvailability::RequiresExternalHardware,
            "Internal NDIS WDI drivers drop raw 802.11 Apple OUI action frames; no MT7612U (0e8d:7612) dongle attached".to_string(),
            "Attach an MT7612U dongle with WinUSB + owly-userspace".to_string(),
        )
    };

    let (bonjour_avail, bonjour_mech, bonjour_reason, bonjour_next) = if awdl0_has_link_local {
        (
            CapabilityAvailability::Available,
            "owly-airdrop Mdns on awdl0",
            format!("awdl0 (scopeId={awdl0_scope_id}) ready for ff02::fb mDNS"),
            "Run AirdropTransfer.browseP2p()".to_string(),
        )
    } else if ready_radio.is_some() {
        (
            CapabilityAvailability::RequiresConfiguration,
            "owly-airdrop Mdns on Wintun awdl0",
            "MT7612U WinUSB ready; start owly-userspace wintun_awdl to expose awdl0 for ff02::fb mDNS".to_string(),
            "Start wintun_awdl on awdl0 before calling browseP2p()".to_string(),
        )
    } else {
        (
            CapabilityAvailability::RequiresExternalHardware,
            "owly-airdrop Mdns (needs AWDL interface or userspace PHY)",
            "Requires active AWDL PHY from owly-userspace to exchange ff02::fb mDNS".to_string(),
            "Attach MT7612U with WinUSB and run owly-userspace wintun_awdl".to_string(),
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
                "owly-userspace + nusb/WinUSB",
                awdl_reason.clone(),
                awdl_next.clone(),
            ),
            layer(
                "awdlParticipation",
                awdl_avail,
                "owly-userspace Wintun + WinUSB MT7612U",
                awdl_reason,
                awdl_next,
            ),
            layer(
                "bonjourDiscovery",
                bonjour_avail,
                bonjour_mech,
                bonjour_reason,
                bonjour_next,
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

        let asus = classify_usb_id("0b05", "17eb", "asus".into(), false).unwrap();
        assert_eq!(asus.vid_pid, "0b05:17eb");
        assert!(asus.supports_5ghz_awdl);

        let rtl = classify_usb_id("0bda", "b812", "rtl".into(), false).unwrap();
        assert_eq!(rtl.vid_pid, "0bda:b812");
        assert!(rtl.supports_5ghz_awdl);

        let ar = classify_usb_id("0cf3", "9271", "test".into(), false).unwrap();
        assert_eq!(ar.vid_pid, "0cf3:9271");
        assert!(!ar.supports_5ghz_awdl);
        assert!(!ar.driver_ready);

        assert!(classify_usb_id("1bdf", "5060", "cam".into(), true).is_none());
    }

    #[test]
    fn android_capability_builder_reflects_bridge_ble_quickshare_and_otg() {
        let empty = build_android_report(None, &BTreeMap::new(), &[], false, false);
        assert_eq!(empty.platform, "android");
        assert_eq!(empty.layers.len(), 11);
        assert_eq!(
            empty.details.get("bridgeInitialized").map(String::as_str),
            Some("false")
        );
        let ble_disc = empty
            .layers
            .iter()
            .find(|l| l.stage == "bleDiscovery")
            .unwrap();
        assert_eq!(
            ble_disc.availability,
            CapabilityAvailability::RequiresConfiguration
        );

        let seeker_json = r#"{
          "sdkInt": 35,
          "manufacturer": "Solana Mobile Inc.",
          "brand": "solanamobile",
          "model": "Seeker",
          "device": "seeker",
          "board": "mt6878",
          "hardware": "mt6878",
          "socModel": "MT6878",
          "bridgeInitialized": true,
          "btleplugScannerInitialized": false,
          "bleScannerReady": true,
          "bluetoothPresent": true,
          "bluetoothEnabled": true,
          "multipleAdvertisementSupported": true,
          "le2MPhySupported": true,
          "leExtendedAdvertisingSupported": true,
          "bleScanPermissionGranted": true,
          "bleAdvertisePermissionGranted": true,
          "wifiDirectSupported": true,
          "wifiAwareSupported": false,
          "usbHostSupported": true,
          "quickSharePresent": true,
          "quickShareVersionName": "26.29.32",
          "usbDevices": [
            {
              "vendorIdHex": "0e8d",
              "productIdHex": "7612",
              "hasPermission": false,
              "productName": "MT7612U",
              "deviceClass": 0,
              "interfaceCount": 1
            }
          ]
        }"#;
        let snap: AndroidPlatformSnapshot = serde_json::from_str(seeker_json).unwrap();
        let report = build_android_report(
            Some(&snap),
            &BTreeMap::new(),
            &["p2p0(39)".to_string(), "wlan0(36)".to_string()],
            false,
            false,
        );
        assert_eq!(
            report
                .layers
                .iter()
                .find(|l| l.stage == "bleDiscovery")
                .unwrap()
                .availability,
            CapabilityAvailability::Available
        );
        assert_eq!(
            report
                .layers
                .iter()
                .find(|l| l.stage == "bleWake")
                .unwrap()
                .availability,
            CapabilityAvailability::Available
        );
        assert_eq!(
            report
                .layers
                .iter()
                .find(|l| l.stage == "awdlParticipation")
                .unwrap()
                .availability,
            CapabilityAvailability::RequiresConfiguration
        );
        assert_eq!(report.usb_dongles.len(), 1);
        assert!(report.usb_dongles[0].supports_5ghz_awdl);
        assert!(!report.usb_dongles[0].driver_ready);
        assert_eq!(
            report.details.get("le2MPhySupported").map(String::as_str),
            Some("true")
        );
        assert_eq!(
            report.details.get("quickSharePresent").map(String::as_str),
            Some("true")
        );

        let mut permitted_snap = snap;
        permitted_snap.usb_devices[0].has_permission = true;
        let permitted =
            build_android_report(Some(&permitted_snap), &BTreeMap::new(), &[], false, false);
        assert!(permitted.usb_dongles[0].driver_ready);
    }

    #[test]
    fn android_and_windows_reports_know_which_dongles_owly_userspace_can_drive() {
        let awdl = |report: &CapabilityReport| {
            let layer = |stage| report.layers.iter().find(|l| l.stage == stage).unwrap();
            let (obs, part) = (layer("awdlFrameObservation"), layer("awdlParticipation"));
            assert_eq!(obs.availability, part.availability);
            (part.availability, obs.reason.clone(), part.reason.clone())
        };
        for (vid, pid, driven) in [
            ("0e8d", "7612", true),
            ("0b05", "17eb", true),
            ("0846", "9053", true),
            ("045e", "02e6", false),
            ("0e8d", "7610", false),
            ("0bda", "8812", false),
            ("0bda", "b812", false),
            ("0cf3", "9271", false),
        ] {
            let expected = if driven {
                CapabilityAvailability::RequiresConfiguration
            } else {
                CapabilityAvailability::RequiresExternalHardware
            };
            for ready in [false, true] {
                let dongle = classify_usb_id(vid, pid, String::new(), ready).unwrap();
                let snap: AndroidPlatformSnapshot = serde_json::from_value(serde_json::json!({
                    "bridgeInitialized": true,
                    "usbDevices": [{
                        "vendorIdHex": vid,
                        "productIdHex": pid,
                        "hasPermission": ready,
                        "deviceClass": 0,
                        "interfaceCount": 1
                    }]
                }))
                .unwrap();
                for report in [
                    windows_report_from_probe(vec![dongle.clone()], 0, None),
                    build_android_report(Some(&snap), &BTreeMap::new(), &[], false, false),
                ] {
                    let (availability, observation, participation) = awdl(&report);
                    assert_eq!(availability, expected, "{} {vid}:{pid}", report.platform);
                    for reason in [observation, participation] {
                        assert!(reason.contains(&dongle.vid_pid), "{reason}");
                        assert!(reason.contains(&dongle.chipset), "{reason}");
                        assert_eq!(reason.contains("has no driver"), !driven, "{reason}");
                    }
                }
            }
        }
    }

    #[test]
    fn windows_report_does_not_rule_out_the_2_4_ghz_band() {
        let ar = classify_usb_id("0cf3", "9271", String::new(), false).unwrap();
        let report = windows_report_from_probe(vec![ar], 0, None);
        let layer = report
            .layers
            .iter()
            .find(|l| l.stage == "awdlParticipation")
            .unwrap();
        assert_eq!(
            layer.availability,
            CapabilityAvailability::RequiresExternalHardware
        );
        assert!(layer.reason.contains("AR9271"));
        assert!(layer.reason.contains("channel 6"));
        assert!(!layer.reason.contains("require 5 GHz"));
    }

    #[test]
    fn windows_userspace_service_distinguishes_winusb_from_ndis() {
        assert!(is_userspace_usb_service("WinUSB"));
        assert!(is_userspace_usb_service("libusbK"));
        assert!(!is_userspace_usb_service("netr28ux"));
        assert!(!is_userspace_usb_service(""));
    }

    #[test]
    fn windows_usb_ids_require_safe_ascii_hex_fields() {
        assert_eq!(
            parse_windows_usb_vid_pid("USB\\VID_0E8D&PID_7612&REV_0100"),
            Some(("0E8D", "7612"))
        );
        assert_eq!(parse_windows_usb_vid_pid("USB\\VID_0E8D&PID_761"), None);
        assert_eq!(parse_windows_usb_vid_pid("USB\\VID_0E8D&PID_76💣2"), None);
        assert_eq!(parse_windows_usb_vid_pid("USB\\VID_ZE8D&PID_7612"), None);
    }

    #[test]
    fn ios_capability_builder_validates_plist_and_awdl_state() {
        let ready = ios_report_from_probe(IosRuntimeProbe {
            awdl0_index: 16,
            llw0_index: 17,
            en0_index: 11,
            awdl0_has_link_local: true,
            en0_has_link_local: true,
            in_app_bundle: true,
            has_bluetooth_usage: true,
            has_local_network_usage: true,
            has_airdrop_bonjour: true,
        });
        assert_eq!(ready.platform, "ios");
        assert_eq!(ready.layers.len(), 11);
        assert_eq!(
            ready.details.get("awdl0Index").map(String::as_str),
            Some("16")
        );
        assert_eq!(
            ready
                .details
                .get("hasBluetoothUsageDescription")
                .map(String::as_str),
            Some("true")
        );
        for stage in ["bleDiscovery", "bonjourDiscovery", "awdlParticipation"] {
            let entry = ready.layers.iter().find(|l| l.stage == stage).unwrap();
            assert_eq!(entry.availability, CapabilityAvailability::Available);
        }

        let misconfigured = ios_report_from_probe(IosRuntimeProbe {
            awdl0_index: 16,
            llw0_index: 0,
            en0_index: 11,
            awdl0_has_link_local: false,
            en0_has_link_local: true,
            in_app_bundle: true,
            has_bluetooth_usage: false,
            has_local_network_usage: true,
            has_airdrop_bonjour: false,
        });
        let ble = misconfigured
            .layers
            .iter()
            .find(|l| l.stage == "bleDiscovery")
            .unwrap();
        assert_eq!(
            ble.availability,
            CapabilityAvailability::RequiresConfiguration
        );
        assert!(ble.reason.contains("NSBluetoothAlwaysUsageDescription"));
        for stage in ["bonjourDiscovery", "awdlParticipation"] {
            let entry = misconfigured
                .layers
                .iter()
                .find(|l| l.stage == stage)
                .unwrap();
            assert_eq!(
                entry.availability,
                CapabilityAvailability::RequiresConfiguration
            );
            assert!(entry.reason.contains("NSBonjourServices (_airdrop._tcp)"));
        }

        let sim = ios_report_from_probe(IosRuntimeProbe {
            awdl0_index: 0,
            llw0_index: 0,
            en0_index: 1,
            awdl0_has_link_local: false,
            en0_has_link_local: false,
            in_app_bundle: true,
            has_bluetooth_usage: true,
            has_local_network_usage: true,
            has_airdrop_bonjour: true,
        });
        assert_eq!(
            sim.layers
                .iter()
                .find(|l| l.stage == "bonjourDiscovery")
                .unwrap()
                .availability,
            CapabilityAvailability::Available
        );
        let sim_awdl = sim
            .layers
            .iter()
            .find(|l| l.stage == "awdlParticipation")
            .unwrap();
        assert_eq!(
            sim_awdl.availability,
            CapabilityAvailability::RequiresConfiguration
        );
        assert!(sim_awdl.reason.contains("awdl0Index=0"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_report_believes_owlyd_rather_than_the_usb_id() {
        use CapabilityAvailability::{Available, RequiresConfiguration, RequiresExternalHardware};

        let awdl = |owlyd, dongle| {
            let ((obs, obs_reason), (part, _)) =
                linux_awdl_from_probe(0, owlyd, Some("off"), dongle, "summary");
            (obs, part, obs_reason)
        };
        // owlyd refuses the attached RTL8812AU, or likes a card without a USB ID.
        let (obs, part, reason) = awdl(Some(Some(false)), true);
        assert_eq!(
            (obs, part),
            (RequiresExternalHardware, RequiresExternalHardware)
        );
        assert!(reason.contains("no Wi-Fi card that it will use"));
        let (obs, part, _) = awdl(Some(Some(true)), false);
        assert_eq!((obs, part), (Available, RequiresConfiguration));
        // It hasn't said, or it isn't there.
        let (obs, part, _) = awdl(Some(None), true);
        assert_eq!((obs, part), (Available, RequiresConfiguration));
        let (obs, part, reason) = awdl(None, true);
        assert_eq!((obs, part), (RequiresConfiguration, RequiresConfiguration));
        assert!(reason.contains("owlyd service not running"));
        let (obs, part, _) = awdl(None, false);
        assert_eq!(
            (obs, part),
            (RequiresExternalHardware, RequiresExternalHardware)
        );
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

    #[test]
    fn windows_capability_builder_reflects_awdl0_and_winusb_state() {
        let ready_dongle =
            vec![classify_usb_id("0e8d", "7612", "WINUSB".to_string(), true).unwrap()];

        let pending = windows_report_from_probe(ready_dongle.clone(), 0, None);
        assert_eq!(
            pending.details.get("awdl0ScopeId").map(String::as_str),
            Some("0")
        );
        assert_eq!(
            pending.details.get("awdl0HasLinkLocal").map(String::as_str),
            Some("false")
        );
        for stage in [
            "awdlFrameObservation",
            "awdlParticipation",
            "bonjourDiscovery",
        ] {
            let entry = pending.layers.iter().find(|l| l.stage == stage).unwrap();
            assert_eq!(
                entry.availability,
                CapabilityAvailability::RequiresConfiguration
            );
        }

        let live = windows_report_from_probe(ready_dongle, 42, Some("fe80::202:b3ff:fe01:0203"));
        assert_eq!(
            live.details.get("awdl0ScopeId").map(String::as_str),
            Some("42")
        );
        assert_eq!(
            live.details.get("awdl0HasLinkLocal").map(String::as_str),
            Some("true")
        );
        for stage in [
            "awdlFrameObservation",
            "awdlParticipation",
            "bonjourDiscovery",
        ] {
            let entry = live.layers.iter().find(|l| l.stage == stage).unwrap();
            assert_eq!(entry.availability, CapabilityAvailability::Available);
        }
    }
}

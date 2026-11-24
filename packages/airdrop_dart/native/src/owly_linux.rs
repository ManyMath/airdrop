//! Linux `owlyd` D-Bus client (`io.github.t4t5.Owly.Radio1`).
//!
//! Queries radio capabilities, active AWDL lease/link metadata (including the
//! MDNS-7 burst schedule), and discovered AWDL peers—including the optional
//! randomized AirDrop `port` parsed from AWDL Service Response TLV type 2.

use std::collections::HashMap;
use std::net::Ipv6Addr;
use std::time::Duration;

use dbus::arg::{PropMap, RefArg, Variant};
use dbus::blocking::Connection;
use serde::Serialize;

const OWLY_DEST: &str = "io.github.t4t5.Owly";
const OWLY_PATH: &str = "/io/github/t4t5/Owly";
const OWLY_IFACE: &str = "io.github.t4t5.Owly.Radio1";
const DBUS_PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
const DBUS_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OwlyAnnounce {
    pub count: u32,
    pub interval_us: u32,
    pub pause_us: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OwlyLink {
    pub interface: String,
    pub index: u32,
    pub mac: String,
    pub address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub announce: Option<OwlyAnnounce>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OwlyPeer {
    pub mac: String,
    pub address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rssi: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OwlyStatus {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    pub lease: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<OwlyLink>,
    pub peers: Vec<OwlyPeer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probe: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OwlyLeaseDto {
    pub lease: u64,
    pub link: OwlyLink,
}

/// Converts a colon-separated MAC address (`aa:bb:cc:dd:ee:ff` or unpadded
/// `ether_ntoa` octets) to its modified EUI-64 IPv6 link-local address.
pub(crate) fn mac_to_link_local(mac: &str) -> Option<Ipv6Addr> {
    let mut b = [0u8; 6];
    let mut parts = mac.trim().split(':');
    for slot in &mut b {
        let hex = parts.next()?;
        if hex.is_empty() || hex.len() > 2 {
            return None;
        }
        *slot = u8::from_str_radix(hex, 16).ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(Ipv6Addr::new(
        0xfe80,
        0,
        0,
        0,
        u16::from_be_bytes([b[0] ^ 0x02, b[1]]),
        u16::from_be_bytes([b[2], 0xff]),
        u16::from_be_bytes([0xfe, b[3]]),
        u16::from_be_bytes([b[4], b[5]]),
    ))
}

fn connect_bus(bus_address: Option<&str>) -> Result<Connection, String> {
    match bus_address {
        Some(addr) => {
            Connection::new_address(addr).map_err(|e| format!("D-Bus connect {addr}: {e}"))
        }
        None => Connection::new_system().map_err(|e| format!("D-Bus system connect: {e}")),
    }
}

fn unwrap_variant(mut arg: &dyn RefArg) -> &dyn RefArg {
    while arg.arg_type() == dbus::arg::ArgType::Variant {
        let Some(mut iter) = arg.as_iter() else {
            break;
        };
        let Some(inner) = iter.next() else {
            break;
        };
        arg = inner;
    }
    arg
}

fn dict_entries(dict: &dyn RefArg) -> HashMap<String, &dyn RefArg> {
    let mut out = HashMap::new();
    let Some(mut iter) = unwrap_variant(dict).as_iter() else {
        return out;
    };
    while let (Some(k), Some(v)) = (iter.next(), iter.next()) {
        if let Some(key) = unwrap_variant(k).as_str() {
            out.insert(key.to_string(), unwrap_variant(v));
        }
    }
    out
}

fn parse_link_from_dict(dict: &dyn RefArg) -> Option<OwlyLink> {
    let map = dict_entries(dict);
    let interface = map.get("interface")?.as_str()?.to_string();
    let index = map
        .get("index")?
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())?;
    let mac = map.get("mac")?.as_str()?.to_string();
    let address = map.get("address")?.as_str()?.to_string();
    let announce = map.get("announce").and_then(|arg| {
        let mut items = unwrap_variant(*arg).as_iter()?;
        let count = u32::try_from(items.next()?.as_u64()?).ok()?;
        let interval_us = u32::try_from(items.next()?.as_u64()?).ok()?;
        let pause_us = u32::try_from(items.next()?.as_u64()?).ok()?;
        Some(OwlyAnnounce {
            count,
            interval_us,
            pause_us,
        })
    });
    Some(OwlyLink {
        interface,
        index,
        mac,
        address,
        announce,
    })
}

fn parse_link_from_propmap(props: &PropMap) -> Option<OwlyLink> {
    let interface = props.get("interface")?.0.as_str()?.to_string();
    let index = props
        .get("index")?
        .0
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())?;
    let mac = props.get("mac")?.0.as_str()?.to_string();
    let address = props.get("address")?.0.as_str()?.to_string();
    let announce = props.get("announce").and_then(|v| {
        let mut items = unwrap_variant(&*v.0).as_iter()?;
        let count = u32::try_from(items.next()?.as_u64()?).ok()?;
        let interval_us = u32::try_from(items.next()?.as_u64()?).ok()?;
        let pause_us = u32::try_from(items.next()?.as_u64()?).ok()?;
        Some(OwlyAnnounce {
            count,
            interval_us,
            pause_us,
        })
    });
    Some(OwlyLink {
        interface,
        index,
        mac,
        address,
        announce,
    })
}

fn parse_peers_from_arg(arg: &dyn RefArg) -> Vec<OwlyPeer> {
    let mut out = Vec::new();
    let Some(items) = unwrap_variant(arg).as_iter() else {
        return out;
    };
    for entry in items {
        let map = dict_entries(entry);
        let Some(mac) = map.get("mac").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(addr) = mac_to_link_local(mac) else {
            continue;
        };
        let rssi = map
            .get("rssi")
            .and_then(|v| v.as_i64())
            .and_then(|v| i16::try_from(v).ok());
        let port = map
            .get("port")
            .and_then(|v| v.as_u64())
            .and_then(|v| u16::try_from(v).ok())
            .filter(|&p| p != 0);
        out.push(OwlyPeer {
            mac: mac.to_string(),
            address: addr.to_string(),
            rssi,
            port,
        });
    }
    out
}

pub(crate) fn status_with_bus(bus_address: Option<&str>, include_probe: bool) -> OwlyStatus {
    let conn = match connect_bus(bus_address) {
        Ok(c) => c,
        Err(e) => {
            return OwlyStatus {
                available: false,
                state: None,
                lease: 0,
                link: None,
                peers: Vec::new(),
                probe: None,
                error: Some(e),
            };
        }
    };
    let proxy = conn.with_proxy(OWLY_DEST, OWLY_PATH, DBUS_TIMEOUT);
    let props_res: Result<(PropMap,), dbus::Error> =
        proxy.method_call(DBUS_PROPS_IFACE, "GetAll", (OWLY_IFACE,));
    let Ok((props,)) = props_res else {
        return OwlyStatus {
            available: false,
            state: None,
            lease: 0,
            link: None,
            peers: Vec::new(),
            probe: None,
            error: Some(format!("owlyd unavailable: {}", props_res.unwrap_err())),
        };
    };

    let state = props
        .get("State")
        .and_then(|v| v.0.as_str())
        .map(str::to_string);
    let lease = props.get("Lease").and_then(|v| v.0.as_u64()).unwrap_or(0);
    let link = props.get("Link").and_then(|v| parse_link_from_dict(&*v.0));
    let peers = props
        .get("Peers")
        .map(|v| parse_peers_from_arg(&*v.0))
        .unwrap_or_default();

    let probe = if include_probe {
        proxy
            .method_call::<(String,), _, _, _>(OWLY_IFACE, "Probe", ())
            .ok()
            .and_then(|(raw,)| serde_json::from_str(&raw).ok())
    } else {
        None
    };

    OwlyStatus {
        available: true,
        state,
        lease,
        link,
        peers,
        probe,
        error: None,
    }
}

pub(crate) fn status(include_probe: bool) -> OwlyStatus {
    status_with_bus(None, include_probe)
}

pub(crate) fn list_peers_with_bus(bus_address: Option<&str>) -> Result<Vec<OwlyPeer>, String> {
    let conn = connect_bus(bus_address)?;
    let proxy = conn.with_proxy(OWLY_DEST, OWLY_PATH, DBUS_TIMEOUT);
    let (val,): (Variant<Box<dyn RefArg>>,) = proxy
        .method_call(DBUS_PROPS_IFACE, "Get", (OWLY_IFACE, "Peers"))
        .map_err(|e| format!("owlyd Peers: {e}"))?;
    Ok(parse_peers_from_arg(&*val.0))
}

pub(crate) fn list_peers() -> Result<Vec<OwlyPeer>, String> {
    list_peers_with_bus(None)
}

pub(crate) fn active_link() -> Option<OwlyLink> {
    let st = status_with_bus(None, false);
    if st.available && st.state.as_deref() == Some("up") {
        st.link
    } else {
        None
    }
}

pub(crate) fn is_awdl_scope(scope_id: u32) -> bool {
    if scope_id == 0 {
        return false;
    }
    if active_link().is_some_and(|l| l.index == scope_id) {
        return true;
    }
    let mut name = [0 as std::ffi::c_char; libc::IF_NAMESIZE];
    let ptr = unsafe { libc::if_indextoname(scope_id, name.as_mut_ptr()) };
    if ptr.is_null() {
        return false;
    }
    unsafe { std::ffi::CStr::from_ptr(ptr) }
        .to_str()
        .is_ok_and(|n| n.starts_with("awdl"))
}

#[allow(dead_code)]
pub(crate) fn acquire_with_bus(
    bus_address: Option<&str>,
    duration_secs: u32,
) -> Result<OwlyLeaseDto, String> {
    let conn = connect_bus(bus_address)?;
    let proxy = conn.with_proxy(OWLY_DEST, OWLY_PATH, Duration::from_secs(20));
    let (lease, link_map): (u64, PropMap) = proxy
        .method_call(OWLY_IFACE, "Acquire", (duration_secs,))
        .map_err(|e| format!("owlyd Acquire: {e}"))?;
    let link = parse_link_from_propmap(&link_map)
        .ok_or_else(|| "owlyd Acquire returned incomplete Link dictionary".to_string())?;
    Ok(OwlyLeaseDto { lease, link })
}

#[allow(dead_code)]
pub(crate) fn release_with_bus(bus_address: Option<&str>, lease: u64) -> Result<(), String> {
    let conn = connect_bus(bus_address)?;
    let proxy = conn.with_proxy(OWLY_DEST, OWLY_PATH, Duration::from_secs(10));
    proxy
        .method_call::<(), _, _, _>(OWLY_IFACE, "Release", (lease,))
        .map_err(|e| format!("owlyd Release({lease}): {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::blocking::LocalConnection;
    use dbus::channel::{MatchingReceiver, Sender as _};
    use dbus::message::MatchRule;
    use dbus::strings::ErrorName;
    use dbus::{Message, MessageType};
    use std::ffi::CString;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn mac_to_link_local_matches_modified_eui64() {
        assert_eq!(
            mac_to_link_local("86:08:04:8a:2b:f4"),
            Some("fe80::8408:4ff:fe8a:2bf4".parse::<Ipv6Addr>().unwrap())
        );
        assert_eq!(
            mac_to_link_local("86:8:4:8a:2b:f4"),
            Some("fe80::8408:4ff:fe8a:2bf4".parse::<Ipv6Addr>().unwrap())
        );
        assert_eq!(mac_to_link_local("invalid"), None);
        assert_eq!(mac_to_link_local("aa:bb:cc:dd:ee"), None);
    }

    struct PrivateBus {
        _dir: tempfile::TempDir,
        child: Child,
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    fn parses_owly_status_link_and_dynamic_peer_port_over_dbus() {
        let Ok(dir) = tempfile::tempdir() else {
            return;
        };
        let sock = dir.path().join("bus");
        let address = format!("unix:path={}", sock.display());
        let Ok(child) = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile"])
            .arg(format!("--address={address}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let _bus = PrivateBus { _dir: dir, child };
        for _ in 0..100 {
            if sock.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(sock.exists(), "private dbus-daemon socket never appeared");

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let addr_srv = address.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let server = std::thread::spawn(move || {
            let conn = LocalConnection::new_address(&addr_srv).unwrap();
            conn.request_name(OWLY_DEST, false, true, false).unwrap();
            let mut rule = MatchRule::new();
            rule.msg_type = Some(MessageType::MethodCall);
            conn.start_receive(
                rule,
                Box::new(move |msg: Message, c: &LocalConnection| {
                    let iface = msg.interface().map(|s| s.to_string());
                    let member = msg.member().map(|s| s.to_string());
                    let reply = match (iface.as_deref(), member.as_deref()) {
                        (Some(OWLY_IFACE), Some("Probe")) => msg.method_return().append1(
                            r#"{"hardware":true,"driver":"mt76x2u","mode":"active-monitor"}"#,
                        ),
                        (Some(DBUS_PROPS_IFACE), Some("GetAll")) => {
                            let mut link: PropMap = HashMap::new();
                            link.insert("interface".into(), Variant(Box::new("awdl0".to_string())));
                            link.insert("index".into(), Variant(Box::new(42u32)));
                            link.insert(
                                "mac".into(),
                                Variant(Box::new("02:00:00:00:00:01".to_string())),
                            );
                            link.insert(
                                "address".into(),
                                Variant(Box::new("fe80::ff:fe00:1".to_string())),
                            );
                            link.insert(
                                "announce".into(),
                                Variant(Box::new((64u32, 16400u32, 3000000u32))),
                            );

                            let mut p1: PropMap = HashMap::new();
                            p1.insert(
                                "mac".into(),
                                Variant(Box::new("02:00:00:00:00:24".to_string())),
                            );
                            p1.insert("rssi".into(), Variant(Box::new(-44i16)));
                            p1.insert("port".into(), Variant(Box::new(35529u16)));

                            let mut p2: PropMap = HashMap::new();
                            p2.insert(
                                "mac".into(),
                                Variant(Box::new("02:00:00:00:00:25".to_string())),
                            );

                            let mut props: PropMap = HashMap::new();
                            props.insert("State".into(), Variant(Box::new("up".to_string())));
                            props.insert("Lease".into(), Variant(Box::new(7u64)));
                            props.insert("Link".into(), Variant(Box::new(link)));
                            props.insert("Peers".into(), Variant(Box::new(vec![p1, p2])));
                            msg.method_return().append1(props)
                        }
                        (Some(DBUS_PROPS_IFACE), Some("Get")) => {
                            let mut p1: PropMap = HashMap::new();
                            p1.insert(
                                "mac".into(),
                                Variant(Box::new("02:00:00:00:00:24".to_string())),
                            );
                            p1.insert("rssi".into(), Variant(Box::new(-44i16)));
                            p1.insert("port".into(), Variant(Box::new(35529u16)));
                            msg.method_return().append1(Variant(vec![p1]))
                        }
                        _ => {
                            let err = ErrorName::from("org.freedesktop.DBus.Error.UnknownMethod");
                            let text = CString::new("unsupported").unwrap();
                            msg.error(&err, &text)
                        }
                    };
                    let _ = c.send(reply);
                    true
                }),
            );
            let _ = ready_tx.send(());
            while !stop_srv.load(Ordering::Relaxed) {
                let _ = conn.process(Duration::from_millis(20));
            }
        });

        ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let st = status_with_bus(Some(&address), true);
        assert!(st.available);
        assert_eq!(st.state.as_deref(), Some("up"));
        assert_eq!(st.lease, 7);
        let link = st.link.expect("link parsed");
        assert_eq!(link.interface, "awdl0");
        assert_eq!(link.index, 42);
        assert_eq!(
            link.announce,
            Some(OwlyAnnounce {
                count: 64,
                interval_us: 16400,
                pause_us: 3000000
            })
        );
        assert_eq!(st.peers.len(), 2);
        assert_eq!(st.peers[0].port, Some(35529));
        assert_eq!(st.peers[0].rssi, Some(-44));
        assert_eq!(st.peers[0].address, "fe80::ff:fe00:24");
        assert_eq!(st.peers[1].port, None);
        assert_eq!(
            st.probe.as_ref().and_then(|p| p["driver"].as_str()),
            Some("mt76x2u")
        );

        let peers = list_peers_with_bus(Some(&address)).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].port, Some(35529));

        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
    }
}

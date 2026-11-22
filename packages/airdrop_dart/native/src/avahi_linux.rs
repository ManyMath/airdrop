//! Linux Avahi D-Bus `_airdrop._tcp` mDNS registration and browsing (`org.freedesktop.Avahi`).
//!
//! Using Avahi over D-Bus avoids UDP `:5353` socket contention (`SO_REUSEPORT` load balancing
//! and `firewalld` unsolicited multicast filtering) when `avahi-daemon` already owns port 5353.
//! Callers fall back to `owly_airdrop::driver::mdns::Mdns` if `org.freedesktop.Avahi` is absent.

use std::collections::{BTreeMap, HashSet};
use std::net::Ipv6Addr;
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use dbus::blocking::Connection;
use dbus::channel::MatchingReceiver;
use dbus::message::MatchRule;
use dbus::{Message, MessageType, Path};

const AVAHI_DEST: &str = "org.freedesktop.Avahi";
const AVAHI_IF_UNSPEC: i32 = -1;
const AVAHI_PROTO_UNSPEC: i32 = -1;
const AVAHI_PROTO_INET6: i32 = 1;
const SERVICE_TYPE: &str = "_airdrop._tcp";
const MAX_BROWSE_SERVICES: usize = 128;

type ResolveServiceReply = (
    i32,
    i32,
    String,
    String,
    String,
    String,
    i32,
    String,
    u16,
    Vec<Vec<u8>>,
    u32,
);

#[derive(Debug, Clone)]
pub(crate) struct AvahiPeer {
    pub instance: String,
    pub host: String,
    pub address: Ipv6Addr,
    pub scope_id: u32,
    pub port: u16,
    pub flags: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct PendingItem {
    iface: i32,
    proto: i32,
    name: String,
    stype: String,
    domain: String,
}

pub(crate) struct AvahiRegistration {
    stop_tx: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl AvahiRegistration {
    pub(crate) fn register(
        scope_id: u32,
        instance: &str,
        port: u16,
        flags: u32,
    ) -> Result<Self, String> {
        let instance = instance.to_string();
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let (stop_tx, stop_rx) = mpsc::channel::<()>();

        let handle = thread::Builder::new()
            .name("avahi-reg".to_string())
            .spawn(move || {
                let conn = match Connection::new_system() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = init_tx.send(Err(format!("D-Bus system connect: {e}")));
                        return;
                    }
                };
                let server = conn.with_proxy(AVAHI_DEST, "/", Duration::from_secs(3));
                if let Err(e) = server.method_call::<(u32,), _, _, _>(
                    "org.freedesktop.Avahi.Server",
                    "GetAPIVersion",
                    (),
                ) {
                    let _ = init_tx.send(Err(format!("Avahi unavailable: {e}")));
                    return;
                }

                let (group_path,): (Path<'static>,) =
                    match server.method_call("org.freedesktop.Avahi.Server", "EntryGroupNew", ()) {
                        Ok(p) => p,
                        Err(e) => {
                            let _ = init_tx.send(Err(format!("Avahi EntryGroupNew: {e}")));
                            return;
                        }
                    };

                let group = conn.with_proxy(AVAHI_DEST, group_path, Duration::from_secs(3));
                let iface_arg = if scope_id == 0 {
                    AVAHI_IF_UNSPEC
                } else {
                    scope_id as i32
                };
                let txt = vec![format!("flags={flags}").into_bytes()];
                if let Err(e) = group.method_call::<(), _, _, _>(
                    "org.freedesktop.Avahi.EntryGroup",
                    "AddService",
                    (
                        iface_arg,
                        AVAHI_PROTO_INET6,
                        0u32,
                        instance,
                        SERVICE_TYPE,
                        "",
                        "",
                        port,
                        txt,
                    ),
                ) {
                    let _: Result<(), _> =
                        group.method_call("org.freedesktop.Avahi.EntryGroup", "Free", ());
                    let _ = init_tx.send(Err(format!("Avahi AddService: {e}")));
                    return;
                }

                if let Err(e) = group.method_call::<(), _, _, _>(
                    "org.freedesktop.Avahi.EntryGroup",
                    "Commit",
                    (),
                ) {
                    let _: Result<(), _> =
                        group.method_call("org.freedesktop.Avahi.EntryGroup", "Free", ());
                    let _ = init_tx.send(Err(format!("Avahi Commit: {e}")));
                    return;
                }

                let _ = init_tx.send(Ok(()));

                loop {
                    match stop_rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let _ = conn.process(Duration::ZERO);
                        }
                    }
                }

                let _: Result<(), _> =
                    group.method_call("org.freedesktop.Avahi.EntryGroup", "Free", ());
            })
            .map_err(|e| format!("spawn avahi thread: {e}"))?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                stop_tx: Some(stop_tx),
                thread: Some(handle),
            }),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => {
                let _ = handle.join();
                Err("Avahi registration thread exited unexpectedly".to_string())
            }
        }
    }
}

impl Drop for AvahiRegistration {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

pub(crate) fn browse_avahi(scope_id: u32, timeout_ms: u32) -> Result<Vec<AvahiPeer>, String> {
    let conn = Connection::new_system().map_err(|e| format!("D-Bus system connect: {e}"))?;
    let server = conn.with_proxy(AVAHI_DEST, "/", Duration::from_secs(3));
    let _: (u32,) = server
        .method_call("org.freedesktop.Avahi.Server", "GetAPIVersion", ())
        .map_err(|e| format!("Avahi unavailable: {e}"))?;

    let mut rule = MatchRule::new();
    rule.msg_type = Some(MessageType::Signal);
    rule.interface = Some("org.freedesktop.Avahi.ServiceBrowser".into());
    rule.member = Some("ItemNew".into());

    let dbus_proxy = conn.with_proxy(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        Duration::from_secs(3),
    );
    let match_str = rule.match_str();
    let _: () = dbus_proxy
        .method_call("org.freedesktop.DBus", "AddMatch", (&match_str,))
        .map_err(|e| format!("D-Bus AddMatch: {e}"))?;

    let events: Arc<Mutex<Vec<(String, PendingItem)>>> = Arc::new(Mutex::new(Vec::new()));
    let events_ref = Arc::clone(&events);
    let token = conn.start_receive(
        rule,
        Box::new(move |msg: Message, _| {
            let Some(path) = msg.path().map(|p| p.to_string()) else {
                return true;
            };
            if let Ok((iface, proto, name, stype, domain, _flags)) =
                msg.read_all::<(i32, i32, String, String, String, u32)>()
            {
                if let Ok(mut guard) = events_ref.lock() {
                    if guard.len() < MAX_BROWSE_SERVICES {
                        guard.push((
                            path,
                            PendingItem {
                                iface,
                                proto,
                                name,
                                stype,
                                domain,
                            },
                        ));
                    }
                }
            }
            true
        }),
    );

    let iface_arg = if scope_id == 0 {
        AVAHI_IF_UNSPEC
    } else {
        scope_id as i32
    };
    let browser_res: Result<(Path<'static>,), dbus::Error> = server.method_call(
        "org.freedesktop.Avahi.Server",
        "ServiceBrowserNew",
        (iface_arg, AVAHI_PROTO_UNSPEC, SERVICE_TYPE, "local", 0u32),
    );
    let Ok((browser_path,)) = browser_res else {
        conn.stop_receive(token);
        let _: Result<(), _> =
            dbus_proxy.method_call("org.freedesktop.DBus", "RemoveMatch", (&match_str,));
        return Err(format!(
            "Avahi ServiceBrowserNew: {}",
            browser_res.unwrap_err()
        ));
    };

    let expected_path = browser_path.to_string();
    let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms.max(50)));
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        let _ = conn.process(rem.min(Duration::from_millis(25)));
    }

    let browser = conn.with_proxy(AVAHI_DEST, browser_path, Duration::from_secs(2));
    let _: Result<(), _> = browser.method_call("org.freedesktop.Avahi.ServiceBrowser", "Free", ());
    conn.stop_receive(token);
    let _: Result<(), _> =
        dbus_proxy.method_call("org.freedesktop.DBus", "RemoveMatch", (&match_str,));

    let pending: HashSet<PendingItem> = {
        let guard = events.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .filter(|(path, _)| path == &expected_path)
            .map(|(_, item)| item.clone())
            .collect()
    };

    let mut peers: BTreeMap<(String, u32), AvahiPeer> = BTreeMap::new();
    let resolve_deadline = Instant::now() + Duration::from_secs(2);
    for item in pending.into_iter().take(MAX_BROWSE_SERVICES) {
        let remaining = resolve_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let resolver = conn.with_proxy(AVAHI_DEST, "/", remaining.min(Duration::from_millis(250)));
        let resolve: Result<ResolveServiceReply, dbus::Error> = resolver.method_call(
            "org.freedesktop.Avahi.Server",
            "ResolveService",
            (
                item.iface,
                item.proto,
                item.name.as_str(),
                item.stype.as_str(),
                item.domain.as_str(),
                AVAHI_PROTO_INET6,
                0u32,
            ),
        );
        if let Ok((r_iface, _, name, _, _, host, _, addr_str, port, txt, _)) = resolve {
            if r_iface <= 0 {
                continue;
            }
            let peer_scope = r_iface as u32;
            if scope_id != 0 && peer_scope != scope_id {
                continue;
            }
            let ip_part = addr_str.split('%').next().unwrap_or(&addr_str);
            let Ok(address) = ip_part.parse::<Ipv6Addr>() else {
                continue;
            };
            let flags = parse_flags_txt(&txt);
            peers.insert(
                (name.clone(), peer_scope),
                AvahiPeer {
                    instance: name,
                    host: host.trim_end_matches('.').to_string(),
                    address,
                    scope_id: peer_scope,
                    port,
                    flags,
                },
            );
        }
    }

    Ok(peers.into_values().collect())
}

pub(crate) fn parse_flags_txt(txt: &[Vec<u8>]) -> u32 {
    for entry in txt {
        let Ok(s) = std::str::from_utf8(entry) else {
            continue;
        };
        if let Some(val) = s.trim().strip_prefix("flags=") {
            let trimmed = val.trim();
            if let Some(hex) = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                return u32::from_str_radix(hex, 16).unwrap_or(0);
            }
            return trimmed.parse::<u32>().unwrap_or(0);
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_flags_txt_handles_decimal_and_hex() {
        assert_eq!(parse_flags_txt(&[b"flags=139".to_vec()]), 139);
        assert_eq!(
            parse_flags_txt(&[b"foo=bar".to_vec(), b"flags=0x8b".to_vec()]),
            0x8b
        );
        assert_eq!(parse_flags_txt(&[b"other=1".to_vec()]), 0);
        assert_eq!(parse_flags_txt(&[]), 0);
    }

    #[test]
    fn browse_avahi_does_not_panic_regardless_of_daemon_presence() {
        // Inside sandboxes without system D-Bus or Avahi, this cleanly returns Err;
        // on live hosts with avahi-daemon running, it cleanly returns Ok(vec).
        let _ = browse_avahi(0, 80);
    }

    #[test]
    fn live_avahi_register_and_browse_when_available() {
        let Ok(reg) = AvahiRegistration::register(0, "airdrop-cli-selftest", 48770, 0x89) else {
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut peers = Vec::new();
        while Instant::now() < deadline {
            peers = browse_avahi(0, 600).expect("browse after register");
            if peers
                .iter()
                .any(|p| p.instance == "airdrop-cli-selftest" && p.port == 48770 && p.flags == 0x89)
            {
                break;
            }
        }
        assert!(
            peers.iter().any(|p| p.instance == "airdrop-cli-selftest"
                && p.port == 48770
                && p.flags == 0x89),
            "expected registered test service in {peers:?}"
        );
        drop(reg);
    }
}

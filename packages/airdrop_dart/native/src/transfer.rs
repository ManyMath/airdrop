use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, CStr, CString};
use std::net::{Ipv6Addr, SocketAddrV6};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::Duration;

use owly_airdrop::driver::mdns::{Mdns, Registration};
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
use owly_airdrop::driver::receiver::Receiver;
use owly_airdrop::driver::receiver::{Options as ReceiverOptions, ReceiverEvent, Request};
use owly_airdrop::driver::sender::{Event as SenderEvent, Payload, Sender};
use owly_airdrop::driver::tls::Identity;
#[cfg(any(target_os = "linux", windows))]
use owly_airdrop::proto::mdns::Burst;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "linux"))]
use owly_airdrop::proto::mdns::SUPPORTS_DVZIP;
use owly_airdrop::proto::mdns::{BrowseEvent, Service, RECEIVER_FLAGS};
use owly_airdrop::proto::messages::Offer;
use owly_airdrop::proto::receiver::Config as ReceiverConfig;
use owly_airdrop::proto::sender::{Config as SenderConfig, Outcome};
use serde::Serialize;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::ble_adv::build_v3_payload_from_ptrs;
use crate::{cstring_sanitized, set_last_error};

static CRYPTO_INIT: Once = Once::new();
static SHARED_RT: OnceLock<Runtime> = OnceLock::new();
const MAX_RECEIVER_CONNECTIONS: u32 = 1024;
const MAX_RECEIVE_ENTRIES: u32 = 4096;
const MAX_PEER_TEXT_CHARS: usize = 256;
const MAX_FILE_TYPE_CHARS: usize = 128;
const MAX_FILE_OFFER_METADATA_BYTES: usize = 64 << 10;
const MAX_URL_OFFER_COUNT: usize = 1024;
const MAX_URL_LENGTH_BYTES: usize = 8 << 10;
const MAX_URL_OFFER_BYTES: usize = 64 << 10;
const MAX_SEND_ROOTS: usize = 1024;
const MAX_EVENT_QUEUE_EVENTS: usize = 256;
const MAX_EVENT_QUEUE_BYTES: usize = 8 << 20;

fn is_unsafe_display_control(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{061c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}'
                | '\u{feff}'
        )
}

/// Keep peer-provided labels safe for logs and plain-text UI. Callers must
/// still use their UI framework's normal escaping when rendering the result.
fn sanitize_untrusted_text(value: &str, max_chars: usize) -> String {
    value
        .chars()
        .filter(|ch| !is_unsafe_display_control(*ch))
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

fn sanitize_untrusted_optional(value: Option<String>, max_chars: usize) -> Option<String> {
    value
        .map(|value| sanitize_untrusted_text(&value, max_chars))
        .filter(|value| !value.is_empty())
}

fn validate_local_label(value: &str, label: &str, allow_empty: bool) -> Result<(), String> {
    if !allow_empty && value.trim().is_empty() {
        return Err(format!("{label} must not be empty"));
    }
    if value.chars().count() > MAX_PEER_TEXT_CHARS {
        return Err(format!(
            "{label} must not exceed {MAX_PEER_TEXT_CHARS} characters"
        ));
    }
    if value.chars().any(is_unsafe_display_control) {
        return Err(format!(
            "{label} must not contain control or bidi characters"
        ));
    }
    Ok(())
}

fn validate_url_offer(urls: &[String]) -> Result<(), String> {
    if urls.len() > MAX_URL_OFFER_COUNT {
        return Err(format!(
            "URL offer contains {} items; limit is {MAX_URL_OFFER_COUNT}",
            urls.len()
        ));
    }
    let mut total = 0usize;
    for url in urls {
        if url.len() > MAX_URL_LENGTH_BYTES {
            return Err(format!(
                "URL offer contains an item larger than {MAX_URL_LENGTH_BYTES} bytes"
            ));
        }
        total = total
            .checked_add(url.len())
            .ok_or_else(|| "URL offer size overflowed".to_string())?;
        if total > MAX_URL_OFFER_BYTES {
            return Err(format!(
                "URL offer exceeds the {MAX_URL_OFFER_BYTES}-byte limit"
            ));
        }
    }
    Ok(())
}

fn validate_offer(
    offer: &Offer,
    max_receive_bytes: u64,
    max_receive_entries: u32,
) -> Result<(), String> {
    match offer {
        Offer::Files(files) => {
            if files.len() > max_receive_entries as usize {
                return Err(format!(
                    "file offer contains {} entries; limit is {max_receive_entries}",
                    files.len()
                ));
            }
            let mut declared_bytes = 0u64;
            let mut metadata_bytes = 0usize;
            for file in files {
                metadata_bytes = metadata_bytes
                    .checked_add(file.name.len())
                    .and_then(|total| total.checked_add(file.file_type.len()))
                    .and_then(|total| total.checked_add(file.bom_path.len()))
                    .ok_or_else(|| "file offer metadata size overflowed".to_string())?;
                if metadata_bytes > MAX_FILE_OFFER_METADATA_BYTES {
                    return Err(format!(
                        "file offer metadata exceeds the {MAX_FILE_OFFER_METADATA_BYTES}-byte limit"
                    ));
                }
                if let Some(size) = file.size {
                    declared_bytes = declared_bytes
                        .checked_add(size)
                        .ok_or_else(|| "file offer declared-size total overflowed".to_string())?;
                    if declared_bytes > max_receive_bytes {
                        return Err(format!(
                            "file offer declares more than the {max_receive_bytes}-byte receive limit"
                        ));
                    }
                }
            }
            Ok(())
        }
        Offer::Urls(urls) => validate_url_offer(urls),
    }
}

fn validate_send_paths(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("paths list must not be empty".to_string());
    }
    if paths.len() > MAX_SEND_ROOTS {
        return Err(format!(
            "paths list contains {} roots; limit is {MAX_SEND_ROOTS}",
            paths.len()
        ));
    }
    for path in paths {
        if path.as_os_str().is_empty() {
            return Err("send path must not be empty".to_string());
        }
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|e| format!("inspect send path {}: {e}", path.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!("refusing symlinked send path: {}", path.display()));
        }
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(format!(
                "send path is not a regular file or directory: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

fn ensure_rustls_provider() {
    CRYPTO_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Returns the process-wide shared multi-threaded Tokio runtime.
pub(crate) fn shared_rt() -> Result<&'static Runtime, String> {
    if let Some(rt) = SHARED_RT.get() {
        return Ok(rt);
    }
    let rt = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime: {e}"))?;
    let _ = SHARED_RT.set(rt);
    Ok(SHARED_RT.get().expect("initialized runtime"))
}

fn next_service_id() -> Result<String, String> {
    let mut bytes = [0u8; 6];
    getrandom::fill(&mut bytes).map_err(|e| format!("service id entropy: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(target_os = "linux")]
fn interface_name(scope_id: u32) -> Option<String> {
    let mut name = [0 as std::ffi::c_char; libc::IF_NAMESIZE];
    let ptr = unsafe { libc::if_indextoname(scope_id, name.as_mut_ptr()) };
    if ptr.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

#[cfg(any(target_os = "linux", windows, test))]
fn is_awdl_interface_name(name: &str) -> bool {
    name.starts_with("awdl")
}

#[cfg(any(windows, test))]
fn is_eui64_link_local(ip: Ipv6Addr) -> bool {
    let o = ip.octets();
    ip.is_unicast_link_local() && o[11] == 0xff && o[12] == 0xfe
}

#[cfg(any(windows, test))]
fn pick_preferred_link_local(addrs: &[Ipv6Addr], prefer_eui64: bool) -> Option<Ipv6Addr> {
    if prefer_eui64 {
        if let Some(eui64) = addrs.iter().copied().find(|&ip| is_eui64_link_local(ip)) {
            return Some(eui64);
        }
    }
    addrs.iter().copied().find(|ip| ip.is_unicast_link_local())
}

#[cfg(target_os = "linux")]
fn awdl_mdns_burst(scope_id: u32) -> Option<Burst> {
    if let Some(link) = crate::owly_linux::active_link() {
        if link.index == scope_id {
            if let Some(a) = link.announce {
                return Some(Burst {
                    count: a.count,
                    interval: Duration::from_micros(u64::from(a.interval_us)),
                    pause: Duration::from_micros(u64::from(a.pause_us)),
                });
            }
        }
    }
    interface_name(scope_id)
        .filter(|name| is_awdl_interface_name(name))
        .map(|_| Burst {
            count: 64,
            interval: Duration::from_micros(16_400),
            pause: Duration::from_secs(3),
        })
}

unsafe fn read_c_str(ptr: *const c_char, label: &str) -> Result<String, String> {
    if ptr.is_null() {
        return Err(format!("null {label}"));
    }
    CStr::from_ptr(ptr)
        .to_str()
        .map(|s| s.to_string())
        .map_err(|e| format!("invalid UTF-8 in {label}: {e}"))
}

fn into_c_json<T: Serialize>(value: &T) -> *mut c_char {
    match serde_json::to_string(value) {
        Ok(json) => cstring_sanitized(&json).into_raw(),
        Err(e) => {
            set_last_error(format!("json encode: {e}"));
            std::ptr::null_mut()
        }
    }
}

unsafe fn parse_target_v6(
    addr_v6: *const c_char,
    scope_id: u32,
    port: u16,
) -> Result<SocketAddrV6, String> {
    let ip_str = read_c_str(addr_v6, "addr_v6")?;
    let ip: Ipv6Addr = ip_str
        .parse()
        .map_err(|e| format!("invalid IPv6 address {ip_str:?}: {e}"))?;
    Ok(SocketAddrV6::new(ip, port, 0, scope_id))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MdnsPeerDto {
    instance: String,
    host: String,
    address: String,
    scope_id: u32,
    port: u16,
    flags: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    computer_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_name: Option<String>,
    direct: bool,
}

impl MdnsPeerDto {
    fn sanitize(mut self) -> Self {
        self.instance = sanitize_untrusted_text(&self.instance, MAX_PEER_TEXT_CHARS);
        self.host = sanitize_untrusted_text(&self.host, MAX_PEER_TEXT_CHARS);
        self.computer_name = sanitize_untrusted_optional(self.computer_name, MAX_PEER_TEXT_CHARS);
        self.model_name = sanitize_untrusted_optional(self.model_name, MAX_PEER_TEXT_CHARS);
        self
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DiscoverDto {
    found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    computer_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_name: Option<String>,
}

impl DiscoverDto {
    fn sanitize(mut self) -> Self {
        self.computer_name = sanitize_untrusted_optional(self.computer_name, MAX_PEER_TEXT_CHARS);
        self.model_name = sanitize_untrusted_optional(self.model_name, MAX_PEER_TEXT_CHARS);
        self
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SendResultDto {
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

fn outcome_to_dto(outcome: Outcome) -> SendResultDto {
    match outcome {
        Outcome::Delivered => SendResultDto {
            status: "delivered",
            reason: None,
        },
        Outcome::Declined => SendResultDto {
            status: "declined",
            reason: None,
        },
        Outcome::Failed(reason) => SendResultDto {
            status: "failed",
            reason: Some(reason),
        },
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AskFileDto {
    name: String,
    file_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    is_directory: bool,
}

/// Consent-prompt view of a peer-offered file. The name is display-only (saved
/// paths come from the archive), so strip bidi/control characters that could
/// spoof an extension and bound it like other peer labels.
fn ask_file_dto(file: &owly_airdrop::proto::messages::AskFile) -> AskFileDto {
    AskFileDto {
        name: sanitize_untrusted_text(&file.name, MAX_PEER_TEXT_CHARS),
        file_type: sanitize_untrusted_text(&file.file_type, MAX_FILE_TYPE_CHARS),
        size: file.size,
        is_directory: file.is_directory,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReceiverEventDto {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sender_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sender_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<Vec<AskFileDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paths: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    urls: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

impl ReceiverEventDto {
    fn estimated_size(&self) -> usize {
        let strings = self
            .peer
            .iter()
            .chain(self.sender_name.iter())
            .chain(self.sender_model.iter())
            .chain(self.reason.iter())
            .map(String::len)
            .sum::<usize>();
        let files = self
            .files
            .iter()
            .flatten()
            .map(|file| file.name.len() + file.file_type.len() + 32)
            .sum::<usize>();
        let paths = self.paths.iter().flatten().map(String::len).sum::<usize>();
        let urls = self.urls.iter().flatten().map(String::len).sum::<usize>();
        128usize
            .saturating_add(strings)
            .saturating_add(files)
            .saturating_add(paths)
            .saturating_add(urls)
    }

    fn dropped_oversized(self) -> Self {
        Self {
            kind: "eventDropped",
            id: self.id,
            peer: None,
            sender_name: None,
            sender_model: None,
            files: None,
            paths: None,
            urls: None,
            reason: Some("receiver event exceeded the in-memory queue byte limit".to_string()),
        }
    }
}

#[derive(Default)]
struct ReceiverEventQueue {
    items: VecDeque<ReceiverEventDto>,
    bytes: usize,
    dropped_events: u64,
}

impl ReceiverEventQueue {
    fn push(&mut self, mut event: ReceiverEventDto) {
        let mut size = event.estimated_size();
        if size > MAX_EVENT_QUEUE_BYTES {
            event = event.dropped_oversized();
            size = event.estimated_size();
        }
        while self.items.len() >= MAX_EVENT_QUEUE_EVENTS
            || self.bytes.saturating_add(size) > MAX_EVENT_QUEUE_BYTES
        {
            let Some(removed) = self.items.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(removed.estimated_size());
            self.dropped_events = self.dropped_events.saturating_add(1);
        }
        self.bytes = self.bytes.saturating_add(size);
        self.items.push_back(event);
    }

    fn drain(&mut self) -> Vec<ReceiverEventDto> {
        self.bytes = 0;
        let mut events = self.items.drain(..).collect::<Vec<_>>();
        let dropped = std::mem::take(&mut self.dropped_events);
        if dropped > 0 {
            events.insert(
                0,
                ReceiverEventDto {
                    kind: "queueOverflow",
                    id: None,
                    peer: None,
                    sender_name: None,
                    sender_model: None,
                    files: None,
                    paths: None,
                    urls: None,
                    reason: Some(format!(
                        "{dropped} older receiver event(s) were dropped to enforce queue limits"
                    )),
                },
            );
        }
        events
    }
}

#[allow(dead_code)]
enum MdnsRegistration {
    Owly(Registration),
    #[cfg(target_os = "linux")]
    Avahi(crate::avahi_linux::AvahiRegistration),
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    Bonjour(crate::bonjour_apple::BonjourRegistration),
}

fn register_owly_mdns(
    runtime: &'static Runtime,
    scope_id: u32,
    instance: String,
    host: String,
    port: u16,
    addr: Ipv6Addr,
) -> Result<MdnsRegistration, String> {
    let service = Service {
        instance,
        host,
        port,
        addr,
        flags: RECEIVER_FLAGS,
    };
    let mdns = Mdns::new(scope_id);
    #[cfg(target_os = "linux")]
    let mdns = mdns.with_burst(awdl_mdns_burst(scope_id));
    #[cfg(windows)]
    let mdns = if scope_id != 0 && scope_id == windows_interface_scope_id("awdl0") {
        mdns.with_burst(Some(Burst {
            count: 64,
            interval: Duration::from_micros(16_400),
            pause: Duration::from_secs(3),
        }))
    } else {
        mdns
    };
    let reg = runtime
        .block_on(mdns.register(service))
        .map_err(|e| format!("mDNS register on scope {scope_id}: {e}"))?;
    Ok(MdnsRegistration::Owly(reg))
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
async fn discover_target(
    sender: &Sender,
    target: SocketAddrV6,
    timeout: Duration,
) -> std::io::Result<Option<owly_airdrop::proto::sender::Receiver>> {
    crate::darwin_awdl::discover_p2p(sender, target, timeout).await
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
async fn discover_target(
    sender: &Sender,
    target: SocketAddrV6,
    _timeout: Duration,
) -> std::io::Result<Option<owly_airdrop::proto::sender::Receiver>> {
    sender.discover(target).await
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
async fn send_target(
    sender: &Sender,
    target: SocketAddrV6,
    payload: &Payload,
    receiver_flags: u32,
    events: Option<mpsc::UnboundedSender<SenderEvent>>,
) -> std::io::Result<Outcome> {
    crate::darwin_awdl::send_p2p(sender, target, payload, receiver_flags, events).await
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
async fn send_target(
    sender: &Sender,
    target: SocketAddrV6,
    payload: &Payload,
    receiver_flags: u32,
    events: Option<mpsc::UnboundedSender<SenderEvent>>,
) -> std::io::Result<Outcome> {
    sender.send(target, payload, receiver_flags, events).await
}

/// Opaque handle to a running AirDrop HTTPS/mDNS receiver backed by `owly-airdrop`.
pub struct AirdropReceiverHandle {
    runtime: &'static Runtime,
    port: u16,
    events: Arc<Mutex<ReceiverEventQueue>>,
    pending_requests: Arc<Mutex<HashMap<u64, Request>>>,
    registration: Option<MdnsRegistration>,
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    relay_guard: Option<crate::darwin_awdl::RelayGuard>,
    stop_tx: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl AirdropReceiverHandle {
    #[allow(clippy::too_many_arguments)]
    fn start(
        bind_ip: Ipv6Addr,
        scope_id: u32,
        port: u16,
        computer_name: String,
        model_name: String,
        save_dir: PathBuf,
        register_mdns: bool,
        auto_accept: bool,
        max_receive_bytes: u64,
        max_receive_entries: u32,
        max_connections: u32,
    ) -> Result<Self, String> {
        ensure_rustls_provider();
        let runtime = shared_rt()?;
        let identity = Identity::generate().map_err(|e| format!("tls identity: {e}"))?;
        let mut config = ReceiverConfig::new(computer_name.clone());
        config.model_name = model_name;
        config.limits.max_upload_body = max_receive_bytes;
        config.limits.extract.max_total = max_receive_bytes;
        config.limits.extract.max_entries = max_receive_entries;
        let mut options = ReceiverOptions::new(config, save_dir);
        options.max_connections = max_connections as usize;
        let addr = SocketAddrV6::new(bind_ip, port, 0, scope_id);

        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let (receiver, mut rx, actual_port, peer_map, relay_guard) = runtime
            .block_on(crate::darwin_awdl::bind_receiver_p2p(
                addr, &identity, options,
            ))
            .map_err(|e| format!("receiver bind {addr}: {e}"))?;
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        let (receiver, mut rx, actual_port) = {
            let (receiver, rx) = runtime
                .block_on(Receiver::bind(addr, &identity, options))
                .map_err(|e| format!("receiver bind {addr}: {e}"))?;
            let actual_port = receiver
                .local_addr()
                .map_err(|e| format!("receiver local_addr: {e}"))?
                .port();
            (receiver, rx, actual_port)
        };

        let registration = if register_mdns && scope_id != 0 {
            let instance = next_service_id()?;
            #[cfg(target_os = "linux")]
            {
                if crate::owly_linux::is_awdl_scope(scope_id) {
                    Some(register_owly_mdns(
                        runtime,
                        scope_id,
                        instance,
                        computer_name,
                        actual_port,
                        bind_ip,
                    )?)
                } else {
                    match crate::avahi_linux::AvahiRegistration::register(
                        scope_id,
                        &instance,
                        actual_port,
                        RECEIVER_FLAGS,
                    ) {
                        Ok(reg) => Some(MdnsRegistration::Avahi(reg)),
                        Err(_) => Some(register_owly_mdns(
                            runtime,
                            scope_id,
                            instance,
                            computer_name,
                            actual_port,
                            bind_ip,
                        )?),
                    }
                }
            }
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            {
                match crate::bonjour_apple::register_airdrop_p2p(
                    scope_id,
                    &instance,
                    actual_port,
                    RECEIVER_FLAGS,
                ) {
                    Ok(reg) => Some(MdnsRegistration::Bonjour(reg)),
                    Err(_) => Some(register_owly_mdns(
                        runtime,
                        scope_id,
                        instance,
                        computer_name,
                        actual_port,
                        bind_ip,
                    )?),
                }
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios")))]
            {
                Some(register_owly_mdns(
                    runtime,
                    scope_id,
                    instance,
                    computer_name,
                    actual_port,
                    bind_ip,
                )?)
            }
        } else {
            None
        };

        let events = Arc::new(Mutex::new(ReceiverEventQueue::default()));
        let events_buf = events.clone();
        let pending_requests: Arc<Mutex<HashMap<u64, Request>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let pending_buf = pending_requests.clone();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

        let task = runtime.spawn(async move {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            let format_peer = |peer: SocketAddrV6| -> String {
                if peer.ip().is_loopback() {
                    if let Some(ext) = peer_map
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&peer.port())
                        .cloned()
                    {
                        return ext;
                    }
                }
                peer.to_string()
            };
            #[cfg(not(any(target_os = "macos", target_os = "ios")))]
            let format_peer = |peer: SocketAddrV6| -> String { peer.to_string() };
            let server_task = tokio::spawn(receiver.run());
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    maybe = rx.recv() => match maybe {
                        Some(ev) => {
                            let dto = match ev {
                                ReceiverEvent::Discovered { peer, request } => ReceiverEventDto {
                                    kind: "discovered",
                                    id: None,
                                    peer: Some(format_peer(peer)),
                                    sender_name: sanitize_untrusted_optional(
                                        request.sender_computer_name,
                                        MAX_PEER_TEXT_CHARS,
                                    ),
                                    sender_model: sanitize_untrusted_optional(
                                        request.sender_model_name,
                                        MAX_PEER_TEXT_CHARS,
                                    ),
                                    files: None,
                                    paths: None,
                                    urls: None,
                                    reason: None,
                                },
                                ReceiverEvent::Request(req) => {
                                    let req_id = req.id;
                                    let peer = format_peer(req.peer);
                                    let sender_name = sanitize_untrusted_optional(
                                        Some(req.ask.sender_computer_name.clone()),
                                        MAX_PEER_TEXT_CHARS,
                                    );
                                    let sender_model = sanitize_untrusted_optional(
                                        Some(req.ask.sender_model_name.clone()),
                                        MAX_PEER_TEXT_CHARS,
                                    );
                                    if let Err(reason) = validate_offer(
                                        &req.ask.offer,
                                        max_receive_bytes,
                                        max_receive_entries,
                                    ) {
                                        req.decline();
                                        ReceiverEventDto {
                                            kind: "requestRejected",
                                            id: Some(req_id),
                                            peer: Some(peer),
                                            sender_name,
                                            sender_model,
                                            files: None,
                                            paths: None,
                                            urls: None,
                                            reason: Some(reason),
                                        }
                                    } else {
                                        let (files, urls) = match &req.ask.offer {
                                            Offer::Files(list) => (
                                                Some(list.iter().map(ask_file_dto).collect()),
                                                None,
                                            ),
                                            Offer::Urls(u) => (None, Some(u.clone())),
                                        };

                                        let kind = if auto_accept {
                                            req.accept();
                                            "requestAccepted"
                                        } else {
                                            pending_buf
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .insert(req_id, req);
                                            "request"
                                        };
                                        ReceiverEventDto {
                                            kind,
                                            id: Some(req_id),
                                            peer: Some(peer),
                                            sender_name,
                                            sender_model,
                                            files,
                                            paths: None,
                                            urls,
                                            reason: None,
                                        }
                                    }
                                }
                                ReceiverEvent::Withdrawn { id } => {
                                    pending_buf
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .remove(&id);
                                    ReceiverEventDto {
                                        kind: "withdrawn",
                                        id: Some(id),
                                        peer: None,
                                        sender_name: None,
                                        sender_model: None,
                                        files: None,
                                        paths: None,
                                        urls: None,
                                        reason: None,
                                    }
                                }
                                ReceiverEvent::Urls { id, urls } => ReceiverEventDto {
                                    kind: "urls",
                                    id: Some(id),
                                    peer: None,
                                    sender_name: None,
                                    sender_model: None,
                                    files: None,
                                    paths: None,
                                    urls: Some(urls),
                                    reason: None,
                                },
                                ReceiverEvent::Received { id, paths } => ReceiverEventDto {
                                    kind: "received",
                                    id: Some(id),
                                    peer: None,
                                    sender_name: None,
                                    sender_model: None,
                                    files: None,
                                    paths: Some(
                                        paths
                                            .into_iter()
                                            .map(|p| p.to_string_lossy().into_owned())
                                            .collect(),
                                    ),
                                    urls: None,
                                    reason: None,
                                },
                                ReceiverEvent::Failed { id, reason } => {
                                    pending_buf
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .remove(&id);
                                    ReceiverEventDto {
                                        kind: "failed",
                                        id: Some(id),
                                        peer: None,
                                        sender_name: None,
                                        sender_model: None,
                                        files: None,
                                        paths: None,
                                        urls: None,
                                        reason: Some(reason),
                                    }
                                }
                            };
                            events_buf
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(dto);
                        }
                        None => break,
                    }
                }
            }
            drop(rx);
            pending_buf
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            server_task.abort();
            let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
        });

        Ok(Self {
            runtime,
            port: actual_port,
            events,
            pending_requests,
            registration,
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            relay_guard,
            stop_tx: Some(stop_tx),
            task: Some(task),
        })
    }

    fn poll_events(&self) -> Vec<ReceiverEventDto> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
    }

    fn respond(&self, request_id: u64, accept: bool) -> Result<(), String> {
        let req = self
            .pending_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&request_id)
            .ok_or_else(|| format!("no pending request with id {request_id}"))?;
        if accept {
            req.accept();
        } else {
            req.decline();
        }
        Ok(())
    }

    fn stop(mut self) {
        drop(self.registration.take());
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let Some(guard) = self.relay_guard.take() {
            guard.shutdown();
        }
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            self.runtime.block_on(async move {
                let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
            });
        }
    }
}

#[derive(Default)]
struct SendTaskState {
    accepted: bool,
    sent_bytes: u64,
    total_bytes: u64,
    done: Option<SendResultDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SendPollDto {
    accepted: bool,
    sent_bytes: u64,
    total_bytes: u64,
    done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

/// Opaque handle to a streaming async AirDrop file send (`airdrop_send_files_start`).
pub struct AirdropSendHandle {
    state: Arc<Mutex<SendTaskState>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

fn browse_scope_sync(scope_id: u32, timeout_ms: u32) -> Result<Vec<MdnsPeerDto>, String> {
    #[cfg(target_os = "linux")]
    if !crate::owly_linux::is_awdl_scope(scope_id) {
        if let Ok(peers) = crate::avahi_linux::browse_avahi(scope_id, timeout_ms) {
            return Ok(peers
                .into_iter()
                .map(|p| MdnsPeerDto {
                    instance: p.instance,
                    host: p.host,
                    address: p.address.to_string(),
                    scope_id: p.scope_id,
                    port: p.port,
                    flags: p.flags,
                    computer_name: None,
                    model_name: None,
                    direct: false,
                })
                .collect());
        }
    }

    let rt = shared_rt()?;
    rt.block_on(browse_scope_async(scope_id, timeout_ms))
}

async fn browse_scope_async(scope_id: u32, timeout_ms: u32) -> Result<Vec<MdnsPeerDto>, String> {
    let mut browse = Mdns::new(scope_id)
        .browse()
        .await
        .map_err(|e| format!("mDNS browse on scope {scope_id}: {e}"))?;
    let mut found: HashMap<String, MdnsPeerDto> = HashMap::new();
    let deadline =
        tokio::time::Instant::now() + Duration::from_millis(u64::from(timeout_ms.max(50)));
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            maybe = browse.events.recv() => match maybe {
                Some(BrowseEvent::Found(f)) => {
                    found.insert(
                        f.instance.clone(),
                        MdnsPeerDto {
                            instance: f.instance,
                            host: f.host,
                            address: f.addr.to_string(),
                            scope_id,
                            port: f.port,
                            flags: f.flags,
                            computer_name: None,
                            model_name: None,
                            direct: false,
                        },
                    );
                }
                Some(BrowseEvent::Lost(id)) => {
                    found.remove(&id);
                }
                None => break,
            }
        }
    }
    Ok(found.into_values().collect())
}

/// Probe native AWDL neighbor routes directly, as current Owly does under
/// DISC-5. Apple receivers can be awake and reachable without publishing an
/// `_airdrop._tcp` record that a third-party process can resolve.
#[cfg(any(target_os = "macos", target_os = "ios"))]
async fn discover_awdl_route_peers(
    timeout: Duration,
) -> Result<Vec<crate::bonjour_apple::P2pPeer>, String> {
    use futures_util::{stream, StreamExt};

    ensure_rustls_provider();
    let awdl = CString::new("awdl0").expect("static interface name");
    let scope_id = unsafe { libc::if_nametoindex(awdl.as_ptr()) };
    if scope_id == 0 {
        return Err("awdl0 interface not found".to_string());
    }

    // Keep one TLS connector and sender identity for the whole browse. Route
    // snapshots are sampled frequently, and rebuilding rustls state for every
    // peer on every pass is both wasteful and gives one browse many SenderIDs.
    let sender = Arc::new(
        Sender::new(SenderConfig::new("airdrop", next_service_id()?))
            .map_err(|e| format!("sender init: {e}"))?,
    );
    let deadline = tokio::time::Instant::now() + timeout;
    let mut found: HashMap<Ipv6Addr, crate::bonjour_apple::P2pPeer> = HashMap::new();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }

        let addresses = crate::awdl_peers_apple::list_awdl_peer_addresses(scope_id)?
            .into_iter()
            .filter(|address| !found.contains_key(address))
            .take(128)
            .collect::<Vec<_>>();
        let probe_timeout = remaining.min(Duration::from_millis(1500));
        let attempts = stream::iter(addresses.into_iter().map(|address| {
            let sender = sender.clone();
            async move {
                let target = SocketAddrV6::new(address, 8770, 0, scope_id);
                let response = match tokio::time::timeout(
                    probe_timeout,
                    discover_target(&sender, target, probe_timeout),
                )
                .await
                {
                    Ok(Ok(Some(response))) => response,
                    Ok(Ok(None)) | Ok(Err(_)) | Err(_) => return Ok(None),
                };
                Ok::<_, String>(Some((address, response)))
            }
        }))
        .buffer_unordered(8)
        .collect::<Vec<_>>()
        .await;

        for (address, response) in attempts.into_iter().filter_map(Result::ok).flatten() {
            let computer_name = response.computer_name;
            let model_name = response.model_name;
            found.insert(
                address,
                crate::bonjour_apple::P2pPeer {
                    instance: format!("direct-{}", address.to_string().replace(':', "")),
                    host: computer_name.clone(),
                    address,
                    scope_id,
                    port: 8770,
                    // Current Owly chooses DVZip when TXT flags are unknown.
                    flags: RECEIVER_FLAGS | SUPPORTS_DVZIP,
                    computer_name: Some(computer_name),
                    model_name,
                    direct: true,
                },
            );
        }

        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::time::sleep(remaining.min(Duration::from_millis(200))).await;
    }

    let mut peers = found.into_values().collect::<Vec<_>>();
    peers.sort_by_key(|peer| peer.address);
    Ok(peers)
}

fn send_payload_blocking(
    target: SocketAddrV6,
    receiver_flags: u32,
    sender_name: String,
    payload: Payload,
) -> Result<SendResultDto, String> {
    ensure_rustls_provider();
    let rt = shared_rt()?;
    rt.block_on(async move {
        let sender = Sender::new(SenderConfig::new(sender_name, next_service_id()?))
            .map_err(|e| format!("sender init: {e}"))?;
        let outcome = send_target(&sender, target, &payload, receiver_flags, None)
            .await
            .map_err(|e| format!("send {target}: {e}"))?;
        Ok(outcome_to_dto(outcome))
    })
}

#[cfg(windows)]
fn wide_ptr_to_string(ptr: *const u16) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    while len < 1024 && unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    Some(String::from_utf16_lossy(slice))
}

#[cfg(windows)]
pub(crate) fn windows_interface_scope_id(name: &str) -> u32 {
    use windows_sys::Win32::Foundation::NO_ERROR;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        if_nametoindex, ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToIndex,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;

    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut luid = NET_LUID_LH::default();
    if unsafe { ConvertInterfaceAliasToLuid(wide.as_ptr(), &mut luid) } == NO_ERROR {
        let mut index = 0u32;
        if unsafe { ConvertInterfaceLuidToIndex(&luid, &mut index) } == NO_ERROR && index != 0 {
            return index;
        }
    }
    CString::new(name)
        .map(|c| unsafe { if_nametoindex(c.as_ptr().cast()) })
        .unwrap_or(0)
}

#[cfg(windows)]
pub(crate) fn windows_interface_ipv6_link_local(name: &str) -> Result<String, String> {
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET6, SOCKADDR_IN6};

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 * 1024u32;
    // `GetAdaptersAddresses` writes `IP_ADAPTER_ADDRESSES_LH` objects into this
    // allocation. A byte vector has only byte alignment, so use machine words
    // to satisfy the structure's alignment requirement on every Windows ABI.
    let mut buf = Vec::<u64>::new();
    for _ in 0..4 {
        let words = (size as usize).div_ceil(size_of::<u64>());
        buf.resize(words, 0);
        let rc = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_INET6),
                flags,
                std::ptr::null(),
                buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &mut size,
            )
        };
        if rc == NO_ERROR {
            let mut cur = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            while !cur.is_null() {
                let adapter = unsafe { &*cur };
                let friendly_match = wide_ptr_to_string(adapter.FriendlyName)
                    .is_some_and(|friendly| friendly == name);
                let adapter_name_match = !adapter.AdapterName.is_null()
                    && unsafe { CStr::from_ptr(adapter.AdapterName.cast()) }.to_string_lossy()
                        == name;
                if friendly_match || adapter_name_match {
                    let mut link_locals = Vec::new();
                    let mut uc = adapter.FirstUnicastAddress;
                    while !uc.is_null() {
                        let unicast = unsafe { &*uc };
                        if !unicast.Address.lpSockaddr.is_null()
                            && unicast.Address.iSockaddrLength as usize >= size_of::<SOCKADDR_IN6>()
                            && unsafe { (*unicast.Address.lpSockaddr).sa_family } == AF_INET6
                        {
                            let sin6 = unsafe {
                                std::ptr::read_unaligned(
                                    unicast.Address.lpSockaddr.cast::<SOCKADDR_IN6>(),
                                )
                            };
                            let ip = Ipv6Addr::from(unsafe { sin6.sin6_addr.u.Byte });
                            if ip.is_unicast_link_local() {
                                link_locals.push(ip);
                            }
                        }
                        uc = unicast.Next;
                    }
                    if let Some(ip) =
                        pick_preferred_link_local(&link_locals, is_awdl_interface_name(name))
                    {
                        return Ok(ip.to_string());
                    }
                    return Err(format!("no IPv6 link-local address on {name}"));
                }
                cur = adapter.Next;
            }
            return Err(format!("network adapter not found: {name}"));
        }
        if rc != ERROR_BUFFER_OVERFLOW {
            return Err(format!("GetAdaptersAddresses failed with error {rc}"));
        }
    }
    Err("GetAdaptersAddresses exceeded retry limit".to_string())
}

/// Resolve a network interface name (e.g. `"awdl0"`, `"lo"`, `"en0"`, or a
/// Windows friendly adapter alias such as `"Wi-Fi"`) to its numeric IPv6
/// scope ID, returning `0` on failure.
///
/// # Safety
///
/// If non-null, `ifname` must point to a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn airdrop_interface_scope_id(ifname: *const c_char) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(name) = read_c_str(ifname, "ifname") else {
            return 0;
        };
        #[cfg(unix)]
        {
            let Ok(c) = CString::new(name) else {
                return 0;
            };
            libc::if_nametoindex(c.as_ptr())
        }
        #[cfg(windows)]
        {
            windows_interface_scope_id(&name)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = name;
            0
        }
    }))
    .unwrap_or(0)
}

/// Returns the first IPv6 link-local address (`fe80::/10`, without zone suffix)
/// configured on `ifname`, or null on failure (`airdrop_string_free` frees).
///
/// # Safety
///
/// If non-null, `ifname` must point to a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn airdrop_interface_ipv6_link_local(ifname: *const c_char) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| -> Result<String, String> {
        let name = read_c_str(ifname, "ifname")?;
        #[cfg(unix)]
        {
            let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut ifap) != 0 {
                return Err(format!("getifaddrs: {}", std::io::Error::last_os_error()));
            }
            struct FreeIfAddrs(*mut libc::ifaddrs);
            impl Drop for FreeIfAddrs {
                fn drop(&mut self) {
                    if !self.0.is_null() {
                        unsafe { libc::freeifaddrs(self.0) };
                    }
                }
            }
            let _guard = FreeIfAddrs(ifap);

            let mut cur = ifap;
            while !cur.is_null() {
                let ifa = &*cur;
                if !ifa.ifa_name.is_null() && !ifa.ifa_addr.is_null() {
                    let ifa_name = CStr::from_ptr(ifa.ifa_name).to_string_lossy();
                    if ifa_name == name && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET6 {
                        let sin6 =
                            std::ptr::read_unaligned(ifa.ifa_addr.cast::<libc::sockaddr_in6>());
                        let mut raw = sin6.sin6_addr.s6_addr;
                        if raw[0] == 0xfe && (raw[1] & 0xc0) == 0x80 {
                            raw[2] = 0;
                            raw[3] = 0;
                        }
                        let ip = Ipv6Addr::from(raw);
                        if ip.is_unicast_link_local() {
                            return Ok(ip.to_string());
                        }
                    }
                }
                cur = ifa.ifa_next;
            }
            Err(format!("no IPv6 link-local address on {name}"))
        }
        #[cfg(windows)]
        {
            windows_interface_ipv6_link_local(&name)
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err(format!(
                "interface link-local lookup is unsupported on this platform (requested {name})"
            ))
        }
    }));

    match res {
        Ok(Ok(ip)) => cstring_sanitized(&ip).into_raw(),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_interface_ipv6_link_local");
            std::ptr::null_mut()
        }
    }
}

/// Browse `_airdrop._tcp` mDNS announcements on `scope_id` for `timeout_ms`
/// milliseconds, returning a JSON array of peers (`airdrop_string_free` frees).
#[no_mangle]
pub extern "C" fn airdrop_browse_mdns(scope_id: u32, timeout_ms: u32) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| browse_scope_sync(scope_id, timeout_ms)));
    match res {
        Ok(Ok(peers)) => into_c_json(
            &peers
                .into_iter()
                .map(MdnsPeerDto::sanitize)
                .collect::<Vec<_>>(),
        ),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_browse_mdns");
            std::ptr::null_mut()
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "linux"))]
fn merge_p2p_peers(direct: Vec<MdnsPeerDto>, mdns: Vec<MdnsPeerDto>) -> Vec<MdnsPeerDto> {
    let mut merged: HashMap<(String, u32), MdnsPeerDto> = HashMap::new();
    for peer in direct {
        merged.insert((peer.address.clone(), peer.scope_id), peer);
    }
    // A resolved DNS-SD service carries an authoritative port and capability
    // flags, so it wins over a direct DISC-5 probe while preserving any
    // /Discover name/model metadata gathered earlier.
    for mut peer in mdns {
        let key = (peer.address.clone(), peer.scope_id);
        if let Some(prev) = merged.get(&key) {
            if peer.computer_name.is_none() {
                peer.computer_name = prev.computer_name.clone();
            }
            if peer.model_name.is_none() {
                peer.model_name = prev.model_name.clone();
            }
        }
        merged.insert(key, peer);
    }
    let mut peers = merged.into_values().collect::<Vec<_>>();
    peers.sort_by(|a, b| a.address.cmp(&b.address).then(a.port.cmp(&b.port)));
    peers
}

#[cfg(target_os = "linux")]
async fn probe_owly_targets<F>(
    timeout: Duration,
    mut fetch_targets: F,
) -> Result<Vec<MdnsPeerDto>, String>
where
    F: FnMut() -> Result<Vec<(String, Ipv6Addr, u32, u16)>, String>,
{
    use futures_util::{stream, StreamExt};

    let sender = Arc::new(
        Sender::new(SenderConfig::new("airdrop", next_service_id()?))
            .map_err(|e| format!("sender init: {e}"))?,
    );
    let deadline = tokio::time::Instant::now() + timeout;
    let mut found: HashMap<(Ipv6Addr, u16), MdnsPeerDto> = HashMap::new();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let targets = fetch_targets()?
            .into_iter()
            .filter(|(_, addr, _, port)| !found.contains_key(&(*addr, *port)))
            .take(128)
            .collect::<Vec<_>>();
        let probe_timeout = remaining.min(Duration::from_millis(1500));
        let attempts = stream::iter(targets.into_iter().map(|(label, address, scope_id, port)| {
            let sender = sender.clone();
            async move {
                let target = SocketAddrV6::new(address, port, 0, scope_id);
                let response =
                    match tokio::time::timeout(probe_timeout, sender.discover(target)).await {
                        Ok(Ok(Some(response))) => response,
                        Ok(Ok(None)) | Ok(Err(_)) | Err(_) => return Ok(None),
                    };
                Ok::<_, String>(Some((label, address, scope_id, port, response)))
            }
        }))
        .buffer_unordered(8)
        .collect::<Vec<_>>()
        .await;

        for (label, address, scope_id, port, response) in
            attempts.into_iter().filter_map(Result::ok).flatten()
        {
            let computer_name = response.computer_name;
            let model_name = response.model_name;
            found.insert(
                (address, port),
                MdnsPeerDto {
                    instance: label,
                    host: computer_name.clone(),
                    address: address.to_string(),
                    scope_id,
                    port,
                    flags: RECEIVER_FLAGS | SUPPORTS_DVZIP,
                    computer_name: Some(computer_name),
                    model_name,
                    direct: true,
                },
            );
        }

        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::time::sleep(remaining.min(Duration::from_millis(250))).await;
    }
    Ok(found.into_values().collect())
}

#[cfg(target_os = "linux")]
async fn discover_owly_awdl_peers(
    scope_id: u32,
    timeout: Duration,
) -> Result<Vec<MdnsPeerDto>, String> {
    probe_owly_targets(timeout, || {
        let peers = crate::owly_linux::list_peers()?;
        Ok(peers
            .into_iter()
            .filter_map(|p| {
                let addr: Ipv6Addr = p.address.parse().ok()?;
                Some((p.mac, addr, scope_id, p.port.unwrap_or(8770)))
            })
            .collect())
    })
    .await
}

/// Browse `_airdrop._tcp` over native peer-to-peer Wi-Fi / AWDL:
/// - macOS: `libSystem` Bonjour `DNSServiceBrowse` with
///   `kDNSServiceFlagsIncludeP2P | kDNSServiceFlagsIncludeAWDL`, which wakes `awdl0` rootless.
/// - Linux/other Unix: browses the `awdl0` interface (`owly` daemon) via `owly-airdrop` mDNS
///   and probes `owlyd`'s AWDL peers (using any randomized port advertised in Service Response TLV).
#[no_mangle]
pub extern "C" fn airdrop_browse_p2p(timeout_ms: u32) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<MdnsPeerDto>, String> {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            ensure_rustls_provider();
            let rt = shared_rt()?;
            let timeout = Duration::from_millis(u64::from(timeout_ms.max(50)));
            let (bonjour, direct) = rt.block_on(async {
                tokio::join!(
                    crate::bonjour_apple::browse_airdrop_p2p(timeout),
                    discover_awdl_route_peers(timeout)
                )
            });
            let to_dto = |p: crate::bonjour_apple::P2pPeer| MdnsPeerDto {
                instance: p.instance,
                host: p.host,
                address: p.address.to_string(),
                scope_id: p.scope_id,
                port: p.port,
                flags: p.flags,
                computer_name: p.computer_name,
                model_name: p.model_name,
                direct: p.direct,
            };
            match (bonjour, direct) {
                (Err(bonjour_err), Err(direct_err)) => Err(format!(
                    "Bonjour P2P failed: {bonjour_err}; direct AWDL discovery failed: {direct_err}"
                )),
                (bonjour, direct) => {
                    let direct_dtos = direct.unwrap_or_default().into_iter().map(to_dto).collect();
                    let mdns_dtos = bonjour
                        .unwrap_or_default()
                        .into_iter()
                        .map(to_dto)
                        .collect();
                    Ok(merge_p2p_peers(direct_dtos, mdns_dtos))
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            let active_link = crate::owly_linux::active_link();
            let scope_id = active_link.map(|l| l.index).unwrap_or_else(|| {
                let awdl_c = CString::new("awdl0").expect("static");
                unsafe { libc::if_nametoindex(awdl_c.as_ptr()) }
            });
            if scope_id == 0 {
                return Err("awdl0 interface not found (start owly radio first)".to_string());
            }
            let wake_guard = crate::ble_adv::try_start_ephemeral_wake();
            let rt = shared_rt()?;
            let timeout = Duration::from_millis(u64::from(timeout_ms.max(50)));
            let result = rt.block_on(async {
                let (mdns, direct) = tokio::join!(
                    browse_scope_async(scope_id, timeout_ms),
                    discover_owly_awdl_peers(scope_id, timeout)
                );
                match (mdns, direct) {
                    (Err(mdns_err), Err(direct_err)) => Err(format!(
                        "mDNS browse failed: {mdns_err}; owlyd AWDL peer probe failed: {direct_err}"
                    )),
                    (mdns, direct) => Ok(merge_p2p_peers(
                        direct.unwrap_or_default(),
                        mdns.unwrap_or_default(),
                    )),
                }
            });
            if let Some(wake) = wake_guard {
                wake.stop();
            }
            result
        }
        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "linux"))
        ))]
        {
            let awdl_c = CString::new("awdl0").expect("static");
            let scope_id = unsafe { libc::if_nametoindex(awdl_c.as_ptr()) };
            if scope_id == 0 {
                return Err("awdl0 interface not found (start owly daemon first)".to_string());
            }
            browse_scope_sync(scope_id, timeout_ms)
        }
        #[cfg(windows)]
        {
            let scope_id = windows_interface_scope_id("awdl0");
            if scope_id == 0 {
                return Err(
                    "awdl0 interface not found (start owly userspace Wintun bridge first)"
                        .to_string(),
                );
            }
            let wake_guard = crate::ble_adv::try_start_ephemeral_wake();
            let result = browse_scope_sync(scope_id, timeout_ms);
            if let Some(wake) = wake_guard {
                wake.stop();
            }
            result
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = timeout_ms;
            Err("P2P/AWDL mDNS browse is not available on this OS".to_string())
        }
    }));

    match res {
        Ok(Ok(peers)) => into_c_json(
            &peers
                .into_iter()
                .map(MdnsPeerDto::sanitize)
                .collect::<Vec<_>>(),
        ),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_browse_p2p");
            std::ptr::null_mut()
        }
    }
}

/// Inspect Linux `owlyd` daemon status, active link, and discovered AWDL peers
/// (including randomized Service Response TLV ports), returning JSON (`airdrop_string_free`).
#[no_mangle]
pub extern "C" fn airdrop_owly_status(include_probe: c_int) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| {
        #[cfg(target_os = "linux")]
        {
            into_c_json(&crate::owly_linux::status(include_probe != 0))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = include_probe;
            cstring_sanitized(
                r#"{"available":false,"lease":0,"peers":[],"error":"owlyd is Linux-only"}"#,
            )
            .into_raw()
        }
    }));
    match res {
        Ok(ptr) => ptr,
        Err(_) => {
            set_last_error("panic in airdrop_owly_status");
            std::ptr::null_mut()
        }
    }
}

/// Probe a receiver over TLS `POST /Discover` and return JSON (`airdrop_string_free`).
///
/// # Safety
///
/// `addr_v6` must be a valid NUL-terminated UTF-8 IPv6 address string.
#[no_mangle]
pub unsafe extern "C" fn airdrop_discover_peer(
    addr_v6: *const c_char,
    scope_id: u32,
    port: u16,
) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| -> Result<DiscoverDto, String> {
        ensure_rustls_provider();
        let target = parse_target_v6(addr_v6, scope_id, port)?;
        let rt = shared_rt()?;
        rt.block_on(async move {
            let sender = Sender::new(SenderConfig::new("airdrop", next_service_id()?))
                .map_err(|e| format!("sender init: {e}"))?;
            match discover_target(&sender, target, Duration::from_secs(10))
                .await
                .map_err(|e| format!("discover {target}: {e}"))?
            {
                Some(r) => Ok(DiscoverDto {
                    found: true,
                    computer_name: Some(r.computer_name),
                    model_name: r.model_name,
                }
                .sanitize()),
                None => Ok(DiscoverDto {
                    found: false,
                    computer_name: None,
                    model_name: None,
                }),
            }
        })
    }));

    match res {
        Ok(Ok(dto)) => into_c_json(&dto),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_discover_peer");
            std::ptr::null_mut()
        }
    }
}

/// Send files to an AirDrop receiver (`POST /Ask` + `POST /Upload`), returning
/// JSON `{status, reason?}` (`airdrop_string_free`).
///
/// # Safety
///
/// `addr_v6`, `sender_name`, and `paths_json` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn airdrop_send_files(
    addr_v6: *const c_char,
    scope_id: u32,
    port: u16,
    receiver_flags: u32,
    sender_name: *const c_char,
    paths_json: *const c_char,
) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| -> Result<SendResultDto, String> {
        let target = parse_target_v6(addr_v6, scope_id, port)?;
        let sender_name = read_c_str(sender_name, "sender_name")?;
        validate_local_label(&sender_name, "sender_name", false)?;
        let paths_raw = read_c_str(paths_json, "paths_json")?;
        let paths: Vec<PathBuf> = serde_json::from_str(&paths_raw)
            .map_err(|e| format!("invalid paths_json array: {e}"))?;
        validate_send_paths(&paths)?;
        send_payload_blocking(target, receiver_flags, sender_name, Payload::Files(paths))
    }));

    match res {
        Ok(Ok(dto)) => into_c_json(&dto),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_send_files");
            std::ptr::null_mut()
        }
    }
}

/// Send URLs to an AirDrop receiver (`POST /Ask`), returning JSON `{status, reason?}`
/// (`airdrop_string_free`).
///
/// # Safety
///
/// `addr_v6`, `sender_name`, and `urls_json` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn airdrop_send_urls(
    addr_v6: *const c_char,
    scope_id: u32,
    port: u16,
    sender_name: *const c_char,
    urls_json: *const c_char,
) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| -> Result<SendResultDto, String> {
        let target = parse_target_v6(addr_v6, scope_id, port)?;
        let sender_name = read_c_str(sender_name, "sender_name")?;
        validate_local_label(&sender_name, "sender_name", false)?;
        let urls_raw = read_c_str(urls_json, "urls_json")?;
        let urls: Vec<String> =
            serde_json::from_str(&urls_raw).map_err(|e| format!("invalid urls_json array: {e}"))?;
        if urls.is_empty() {
            return Err("urls list must not be empty".to_string());
        }
        validate_url_offer(&urls)?;
        send_payload_blocking(target, RECEIVER_FLAGS, sender_name, Payload::Urls(urls))
    }));

    match res {
        Ok(Ok(dto)) => into_c_json(&dto),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_send_urls");
            std::ptr::null_mut()
        }
    }
}

/// Starts a background AirDrop file send returning a pollable/cancellable handle.
///
/// # Safety
///
/// `addr_v6`, `sender_name`, and `paths_json` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn airdrop_send_files_start(
    addr_v6: *const c_char,
    scope_id: u32,
    port: u16,
    receiver_flags: u32,
    sender_name: *const c_char,
    paths_json: *const c_char,
) -> *mut AirdropSendHandle {
    let res = catch_unwind(AssertUnwindSafe(|| -> Result<AirdropSendHandle, String> {
        ensure_rustls_provider();
        let target = parse_target_v6(addr_v6, scope_id, port)?;
        let sender_name = read_c_str(sender_name, "sender_name")?;
        validate_local_label(&sender_name, "sender_name", false)?;
        let paths_raw = read_c_str(paths_json, "paths_json")?;
        let paths: Vec<PathBuf> = serde_json::from_str(&paths_raw)
            .map_err(|e| format!("invalid paths_json array: {e}"))?;
        validate_send_paths(&paths)?;

        let rt = shared_rt()?;
        let state = Arc::new(Mutex::new(SendTaskState::default()));
        let state_bg = state.clone();

        let task = rt.spawn(async move {
            let service_id = match next_service_id() {
                Ok(id) => id,
                Err(e) => {
                    let mut st = state_bg.lock().unwrap_or_else(|e| e.into_inner());
                    st.done = Some(SendResultDto {
                        status: "failed",
                        reason: Some(e),
                    });
                    return;
                }
            };
            let sender = match Sender::new(SenderConfig::new(sender_name, service_id)) {
                Ok(s) => s,
                Err(e) => {
                    let mut st = state_bg.lock().unwrap_or_else(|e| e.into_inner());
                    st.done = Some(SendResultDto {
                        status: "failed",
                        reason: Some(format!("sender init: {e}")),
                    });
                    return;
                }
            };
            let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<SenderEvent>();
            let state_prog = state_bg.clone();
            let prog_task = tokio::spawn(async move {
                while let Some(ev) = ev_rx.recv().await {
                    let mut st = state_prog.lock().unwrap_or_else(|e| e.into_inner());
                    match ev {
                        SenderEvent::Accepted => st.accepted = true,
                        SenderEvent::Progress(p) => {
                            st.sent_bytes = p.sent;
                            st.total_bytes = p.total;
                        }
                    }
                }
            });

            let result = match send_target(
                &sender,
                target,
                &Payload::Files(paths),
                receiver_flags,
                Some(ev_tx),
            )
            .await
            {
                Ok(outcome) => outcome_to_dto(outcome),
                Err(e) => SendResultDto {
                    status: "failed",
                    reason: Some(format!("send {target}: {e}")),
                },
            };
            let _ = prog_task.await;
            let mut st = state_bg.lock().unwrap_or_else(|e| e.into_inner());
            st.done = Some(result);
        });

        Ok(AirdropSendHandle {
            state,
            task: Mutex::new(Some(task)),
        })
    }));

    match res {
        Ok(Ok(handle)) => Box::into_raw(Box::new(handle)),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_send_files_start");
            std::ptr::null_mut()
        }
    }
}

/// Returns current progress JSON `{accepted, sentBytes, totalBytes, done, status?, reason?}`
/// (`airdrop_string_free` frees).
#[no_mangle]
pub extern "C" fn airdrop_send_poll(handle: *mut AirdropSendHandle) -> *mut c_char {
    let Some(handle) = (unsafe { handle.as_ref() }) else {
        set_last_error("null send handle");
        return std::ptr::null_mut();
    };
    let dto = {
        let st = handle.state.lock().unwrap_or_else(|e| e.into_inner());
        SendPollDto {
            accepted: st.accepted,
            sent_bytes: st.sent_bytes,
            total_bytes: st.total_bytes,
            done: st.done.is_some(),
            status: st.done.as_ref().map(|d| d.status),
            reason: st.done.as_ref().and_then(|d| d.reason.clone()),
        }
    };
    into_c_json(&dto)
}

/// Cancels an in-flight background send (`0` on success, `-1` on null handle).
#[no_mangle]
pub extern "C" fn airdrop_send_cancel(handle: *mut AirdropSendHandle) -> c_int {
    let Some(handle) = (unsafe { handle.as_ref() }) else {
        set_last_error("null send handle");
        return -1;
    };
    if let Some(task) = handle.task.lock().unwrap_or_else(|e| e.into_inner()).take() {
        task.abort();
    }
    let mut st = handle.state.lock().unwrap_or_else(|e| e.into_inner());
    if st.done.is_none() {
        st.done = Some(SendResultDto {
            status: "cancelled",
            reason: Some("cancelled by caller".to_string()),
        });
    }
    0
}

/// Stops (if still running) and frees an [`AirdropSendHandle`].
///
/// # Safety
///
/// `handle` must be null or a pointer returned by `airdrop_send_files_start` and
/// not yet freed.
#[no_mangle]
pub unsafe extern "C" fn airdrop_send_free(handle: *mut AirdropSendHandle) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let handle = Box::from_raw(handle);
        if let Some(task) = handle.task.lock().unwrap_or_else(|e| e.into_inner()).take() {
            task.abort();
        }
        drop(handle);
    }));
}

/// Start an AirDrop TLS receiver (and optional mDNS registration) in the
/// background. Returns null on error (call `airdrop_last_error`).
///
/// When `auto_accept` is `0`, incoming requests are held in `ASK-3` pending state
/// until `airdrop_receiver_respond` accepts or declines them.
///
/// # Safety
///
/// `bind_v6`, `computer_name`, `model_name`, and `save_dir` must be valid
/// NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn airdrop_receiver_start(
    bind_v6: *const c_char,
    scope_id: u32,
    port: u16,
    computer_name: *const c_char,
    model_name: *const c_char,
    save_dir: *const c_char,
    register_mdns: c_int,
    auto_accept: c_int,
    max_receive_bytes: u64,
    max_receive_entries: u32,
    max_connections: u32,
) -> *mut AirdropReceiverHandle {
    let res = catch_unwind(AssertUnwindSafe(
        || -> Result<AirdropReceiverHandle, String> {
            let ip_str = read_c_str(bind_v6, "bind_v6")?;
            let ip: Ipv6Addr = ip_str
                .parse()
                .map_err(|e| format!("invalid IPv6 address {ip_str:?}: {e}"))?;
            let computer_name = read_c_str(computer_name, "computer_name")?;
            let model_name = read_c_str(model_name, "model_name")?;
            validate_local_label(&computer_name, "computer_name", false)?;
            validate_local_label(&model_name, "model_name", true)?;
            let save_dir = PathBuf::from(read_c_str(save_dir, "save_dir")?);
            if max_receive_bytes == 0 {
                return Err("max_receive_bytes must be positive".to_string());
            }
            if max_receive_entries == 0 {
                return Err("max_receive_entries must be positive".to_string());
            }
            if max_receive_entries > MAX_RECEIVE_ENTRIES {
                return Err(format!(
                    "max_receive_entries must not exceed {MAX_RECEIVE_ENTRIES}"
                ));
            }
            if max_connections == 0 {
                return Err("max_connections must be positive".to_string());
            }
            if max_connections > MAX_RECEIVER_CONNECTIONS {
                return Err(format!(
                    "max_connections must not exceed {MAX_RECEIVER_CONNECTIONS}"
                ));
            }
            AirdropReceiverHandle::start(
                ip,
                scope_id,
                port,
                computer_name,
                model_name,
                save_dir,
                register_mdns != 0,
                auto_accept != 0,
                max_receive_bytes,
                max_receive_entries,
                max_connections,
            )
        },
    ));

    match res {
        Ok(Ok(handle)) => Box::into_raw(Box::new(handle)),
        Ok(Err(e)) => {
            set_last_error(e);
            std::ptr::null_mut()
        }
        Err(_) => {
            set_last_error("panic in airdrop_receiver_start");
            std::ptr::null_mut()
        }
    }
}

/// Return the bound TCP port of a running [`AirdropReceiverHandle`], or `0` on null.
#[no_mangle]
pub extern "C" fn airdrop_receiver_port(handle: *mut AirdropReceiverHandle) -> u16 {
    let Some(handle) = (unsafe { handle.as_ref() }) else {
        set_last_error("null receiver handle");
        return 0;
    };
    handle.port
}

/// Drain pending receiver events as a JSON array (`airdrop_string_free`).
#[no_mangle]
pub extern "C" fn airdrop_receiver_poll_events(handle: *mut AirdropReceiverHandle) -> *mut c_char {
    let Some(handle) = (unsafe { handle.as_ref() }) else {
        set_last_error("null receiver handle");
        return std::ptr::null_mut();
    };
    match catch_unwind(AssertUnwindSafe(|| handle.poll_events())) {
        Ok(events) => into_c_json(&events),
        Err(_) => {
            set_last_error("panic in airdrop_receiver_poll_events");
            std::ptr::null_mut()
        }
    }
}

/// Respond to a pending `request` event emitted when `auto_accept == 0`.
/// Returns `0` on success, `-1` if null or `request_id` is not pending.
#[no_mangle]
pub extern "C" fn airdrop_receiver_respond(
    handle: *mut AirdropReceiverHandle,
    request_id: u64,
    accept: c_int,
) -> c_int {
    let Some(handle) = (unsafe { handle.as_ref() }) else {
        set_last_error("null receiver handle");
        return -1;
    };
    match catch_unwind(AssertUnwindSafe(|| handle.respond(request_id, accept != 0))) {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => {
            set_last_error(e);
            -1
        }
        Err(_) => {
            set_last_error("panic in airdrop_receiver_respond");
            -1
        }
    }
}

/// Stop and free an [`AirdropReceiverHandle`].
#[no_mangle]
pub extern "C" fn airdrop_receiver_stop(handle: *mut AirdropReceiverHandle) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let handle = unsafe { Box::from_raw(handle) };
        handle.stop();
    }));
}

/// Build an Apple AirDrop v3 BLE Continuity TLV (`0x05`, without company ID)
/// via `owly-airdrop`, returning a heap buffer freed with `airdrop_bytes_free`.
///
/// # Safety
///
/// - `out_len` must be a valid writable pointer.
/// - If `tag_ptr` is non-null, it must be valid for 3 bytes.
/// - If `hashes_ptr` is non-null and `hash_count > 0`, it must be valid for
///   `min(hash_count, 4) * 2` bytes.
#[no_mangle]
pub unsafe extern "C" fn airdrop_build_ble_advert_v3(
    tag_ptr: *const u8,
    hashes_ptr: *const u8,
    hash_count: u32,
    out_len: *mut u32,
) -> *mut u8 {
    if out_len.is_null() {
        set_last_error("null out_len");
        return std::ptr::null_mut();
    }
    let res = catch_unwind(AssertUnwindSafe(|| {
        let data = build_v3_payload_from_ptrs(tag_ptr, hashes_ptr, hash_count);
        let mut boxed = data.into_boxed_slice();
        let ptr = boxed.as_mut_ptr();
        let len = boxed.len() as u32;
        std::mem::forget(boxed);
        (ptr, len)
    }));

    match res {
        Ok((ptr, len)) => {
            *out_len = len;
            ptr
        }
        Err(_) => {
            *out_len = 0;
            set_last_error("panic in airdrop_build_ble_advert_v3");
            std::ptr::null_mut()
        }
    }
}

/// Free a C string returned by this library (`airdrop_browse_mdns`,
/// `airdrop_browse_p2p`, `airdrop_interface_ipv6_link_local`,
/// `airdrop_discover_peer`, `airdrop_send_files`, `airdrop_send_urls`,
/// `airdrop_send_poll`, `airdrop_receiver_poll_events`).
///
/// # Safety
///
/// `ptr` must be null or a pointer previously returned by one of the string
/// functions in this library, and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn airdrop_string_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

/// Free a byte buffer returned by `airdrop_build_ble_advert_v3`.
///
/// # Safety
///
/// `ptr` and `len` must match the buffer returned by `airdrop_build_ble_advert_v3`.
#[no_mangle]
pub unsafe extern "C" fn airdrop_bytes_free(ptr: *mut u8, len: u32) {
    if !ptr.is_null() && len > 0 {
        drop(Vec::from_raw_parts(ptr, len as usize, len as usize));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use owly_airdrop::proto::mdns::SUPPORTS_DVZIP;
    use std::ffi::CString;

    fn take_json(ptr: *mut c_char) -> serde_json::Value {
        assert!(!ptr.is_null());
        let s = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string();
        unsafe { airdrop_string_free(ptr) };
        serde_json::from_str(&s).unwrap()
    }

    #[test]
    fn scope_id_and_link_local_handle_missing() {
        let missing = CString::new("nonexistent-iface-999").unwrap();
        assert_eq!(unsafe { airdrop_interface_scope_id(missing.as_ptr()) }, 0);
        assert_eq!(unsafe { airdrop_interface_scope_id(std::ptr::null()) }, 0);
        assert!(unsafe { airdrop_interface_ipv6_link_local(missing.as_ptr()) }.is_null());

        #[cfg(target_os = "linux")]
        {
            let lo = CString::new("lo").unwrap();
            assert_ne!(unsafe { airdrop_interface_scope_id(lo.as_ptr()) }, 0);
        }

        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
            use windows_sys::Win32::NetworkManagement::IpHelper::{
                GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
                GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
            };
            use windows_sys::Win32::Networking::WinSock::AF_INET6;

            let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
            let mut size = 16 * 1024u32;
            let mut buf = vec![0u8; size as usize];
            let mut rc = unsafe {
                GetAdaptersAddresses(
                    u32::from(AF_INET6),
                    flags,
                    std::ptr::null(),
                    buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                    &mut size,
                )
            };
            if rc == ERROR_BUFFER_OVERFLOW {
                buf.resize(size as usize, 0);
                rc = unsafe {
                    GetAdaptersAddresses(
                        u32::from(AF_INET6),
                        flags,
                        std::ptr::null(),
                        buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                        &mut size,
                    )
                };
            }
            assert_eq!(rc, NO_ERROR);
            let mut cur = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            let mut checked_any = false;
            while !cur.is_null() {
                let adapter = unsafe { &*cur };
                if let Some(friendly) = wide_ptr_to_string(adapter.FriendlyName) {
                    if !friendly.is_empty() && adapter.Ipv6IfIndex != 0 {
                        let c_friendly = CString::new(friendly.as_str()).unwrap();
                        let scope = unsafe { airdrop_interface_scope_id(c_friendly.as_ptr()) };
                        assert_eq!(scope, adapter.Ipv6IfIndex);
                        checked_any = true;
                        let ll = unsafe { airdrop_interface_ipv6_link_local(c_friendly.as_ptr()) };
                        if !ll.is_null() {
                            let s = unsafe { CStr::from_ptr(ll) }.to_str().unwrap().to_string();
                            unsafe { airdrop_string_free(ll) };
                            let parsed: Ipv6Addr = s.parse().unwrap();
                            assert!(parsed.is_unicast_link_local());
                        }
                    }
                }
                cur = adapter.Next;
            }
            assert!(checked_any, "expected at least one IPv6 Windows adapter");
        }
    }

    #[test]
    fn receiver_ffi_rejects_an_effectively_unbounded_connection_limit() {
        let bind = CString::new("::1").unwrap();
        let name = CString::new("BoundedRx").unwrap();
        let model = CString::new("Test").unwrap();
        let save_dir = CString::new(".").unwrap();
        let receiver = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                name.as_ptr(),
                model.as_ptr(),
                save_dir.as_ptr(),
                0,
                0,
                1 << 20,
                64,
                MAX_RECEIVER_CONNECTIONS + 1,
            )
        };
        assert!(receiver.is_null());
        let error = unsafe { CStr::from_ptr(crate::airdrop_last_error()) }
            .to_str()
            .unwrap();
        assert!(error.contains("max_connections must not exceed"));

        let receiver = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                name.as_ptr(),
                model.as_ptr(),
                save_dir.as_ptr(),
                0,
                0,
                1 << 20,
                MAX_RECEIVE_ENTRIES + 1,
                8,
            )
        };
        assert!(receiver.is_null());
        let error = unsafe { CStr::from_ptr(crate::airdrop_last_error()) }
            .to_str()
            .unwrap();
        assert!(error.contains("max_receive_entries must not exceed"));
    }

    #[test]
    fn untrusted_peer_text_strips_display_controls_and_is_bounded() {
        let input = format!(
            "  Alice\n\u{202e}{}  ",
            "x".repeat(MAX_PEER_TEXT_CHARS + 20)
        );
        let sanitized = sanitize_untrusted_text(&input, MAX_PEER_TEXT_CHARS);
        assert!(!sanitized.contains('\n'));
        assert!(!sanitized.contains('\u{202e}'));
        assert!(sanitized.chars().count() <= MAX_PEER_TEXT_CHARS);
        assert!(sanitized.starts_with("Alice"));
        assert!(sanitize_untrusted_optional(Some("\n\u{202e}".into()), 10).is_none());
        assert!(validate_local_label("Alice", "name", false).is_ok());
        assert!(validate_local_label("Alice\nAdmin", "name", false).is_err());
        assert!(validate_local_label("\u{202e}Alice", "name", false).is_err());
        assert!(validate_local_label("", "name", false).is_err());
    }

    #[test]
    fn offered_file_names_strip_bidi_spoofing_and_are_bounded() {
        let spoof = owly_airdrop::proto::messages::AskFile {
            name: "invoice\u{202e}fdp.exe".into(),
            file_type: "public.data".into(),
            size: Some(1),
            bom_path: "./x".into(),
            is_directory: false,
        };
        assert_eq!(ask_file_dto(&spoof).name, "invoicefdp.exe");
        let long = owly_airdrop::proto::messages::AskFile {
            name: "n".repeat(MAX_PEER_TEXT_CHARS * 4),
            ..spoof
        };
        assert_eq!(
            ask_file_dto(&long).name.chars().count(),
            MAX_PEER_TEXT_CHARS
        );
    }

    #[test]
    fn url_offers_are_bounded_by_count_item_and_total_size() {
        assert!(
            validate_url_offer(&vec!["https://example.test".into(); MAX_URL_OFFER_COUNT]).is_ok()
        );
        assert!(validate_url_offer(&vec![String::new(); MAX_URL_OFFER_COUNT + 1]).is_err());
        assert!(validate_url_offer(&["x".repeat(MAX_URL_LENGTH_BYTES + 1)]).is_err());
        assert!(validate_url_offer(&vec!["x".repeat(1024); 65]).is_err());
    }

    #[test]
    fn receiver_event_queue_is_bounded_by_count_and_bytes() {
        let mut queue = ReceiverEventQueue::default();
        for id in 0..300 {
            queue.push(ReceiverEventDto {
                kind: "failed",
                id: Some(id),
                peer: None,
                sender_name: None,
                sender_model: None,
                files: None,
                paths: None,
                urls: None,
                reason: Some("small".into()),
            });
        }
        assert_eq!(queue.items.len(), MAX_EVENT_QUEUE_EVENTS);

        for id in 0..10 {
            queue.push(ReceiverEventDto {
                kind: "failed",
                id: Some(id),
                peer: None,
                sender_name: None,
                sender_model: None,
                files: None,
                paths: None,
                urls: None,
                reason: Some("x".repeat(1 << 20)),
            });
        }
        assert!(queue.bytes <= MAX_EVENT_QUEUE_BYTES);
        assert!(queue.items.len() < MAX_EVENT_QUEUE_EVENTS);
        let drained = queue.drain();
        assert!(!drained.is_empty());
        assert_eq!(drained[0].kind, "queueOverflow");
        assert_eq!(queue.bytes, 0);
        assert_eq!(queue.dropped_events, 0);
        assert!(queue.items.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn send_paths_refuse_selected_symlinks() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let real_dir = tmp.path().join("real");
        std::fs::create_dir(&real_dir).unwrap();
        let file = real_dir.join("secret.txt");
        std::fs::write(&file, b"secret").unwrap();
        assert!(validate_send_paths(std::slice::from_ref(&file)).is_ok());

        let file_link = tmp.path().join("file-link");
        symlink(&file, &file_link).unwrap();
        let error = validate_send_paths(&[file_link]).unwrap_err();
        assert!(error.contains("refusing symlinked send path"));
    }

    #[test]
    fn awdl_interface_names_select_burst_announcements() {
        assert!(is_awdl_interface_name("awdl0"));
        assert!(is_awdl_interface_name("awdl-test"));
        assert!(!is_awdl_interface_name("wlan0"));
        assert!(!is_awdl_interface_name("lo"));
    }

    #[test]
    fn preferred_link_local_prefers_eui64_on_awdl() {
        let rfc7217: Ipv6Addr = "fe80::1234:5678:9abc:def0".parse().unwrap();
        let eui64: Ipv6Addr = "fe80::0011:22ff:fe33:4455".parse().unwrap();
        let global: Ipv6Addr = "2001:db8::1".parse().unwrap();
        assert_eq!(
            pick_preferred_link_local(&[global, rfc7217, eui64], true),
            Some(eui64)
        );
        assert_eq!(
            pick_preferred_link_local(&[global, rfc7217, eui64], false),
            Some(rfc7217)
        );
        assert_eq!(pick_preferred_link_local(&[rfc7217], true), Some(rfc7217));
        assert_eq!(pick_preferred_link_local(&[global], true), None);
    }

    #[test]
    fn ble_advert_v3_builds_expected_wire_bytes() {
        let tag = [0x11u8, 0x22, 0x33];
        let hashes = [0xaa, 0xbb, 0xcc, 0xdd];
        let mut len = 0u32;
        let ptr =
            unsafe { airdrop_build_ble_advert_v3(tag.as_ptr(), hashes.as_ptr(), 2, &mut len) };
        assert!(!ptr.is_null());
        assert_eq!(len, 20);
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
        assert_eq!(bytes[0..3], [0x05, 0x12, 0x40]);
        assert_eq!(bytes[3..6], tag);
        assert_eq!(bytes[6..10], [0, 0, 0, 0]);
        assert_eq!(bytes[10], 0x03);
        assert_eq!(bytes[11..15], hashes);
        assert_eq!(bytes[15..20], [0, 0, 0, 0, 0]);
        unsafe { airdrop_bytes_free(ptr, len) };
    }

    #[test]
    fn loopback_discover_and_send_roundtrip() {
        let tmp_recv = tempfile::tempdir().unwrap();
        let tmp_send = tempfile::tempdir().unwrap();
        let file_path = tmp_send.path().join("hello.txt");
        let payload = b"hello from airdrop over owly-airdrop";
        std::fs::write(&file_path, payload).unwrap();

        let bind = CString::new("::1").unwrap();
        let r_name = CString::new("DartDrop Receiver").unwrap();
        let r_model = CString::new("TestModel").unwrap();
        let save_dir = CString::new(tmp_recv.path().to_str().unwrap()).unwrap();

        let recv = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                r_name.as_ptr(),
                r_model.as_ptr(),
                save_dir.as_ptr(),
                0,
                1,
                1 << 30,
                1024,
                8,
            )
        };
        assert!(
            !recv.is_null(),
            "receiver start failed: {}",
            unsafe { CStr::from_ptr(crate::airdrop_last_error()) }.to_string_lossy()
        );
        let port = airdrop_receiver_port(recv);
        assert_ne!(port, 0);

        let disc_val = take_json(unsafe { airdrop_discover_peer(bind.as_ptr(), 0, port) });
        assert_eq!(disc_val["found"], true);
        assert_eq!(disc_val["computerName"], "DartDrop Receiver");

        let s_name = CString::new("DartDrop Sender").unwrap();
        let paths_json =
            CString::new(serde_json::to_string(&vec![file_path.to_str().unwrap()]).unwrap())
                .unwrap();
        let send_val = take_json(unsafe {
            airdrop_send_files(
                bind.as_ptr(),
                0,
                port,
                RECEIVER_FLAGS,
                s_name.as_ptr(),
                paths_json.as_ptr(),
            )
        });
        assert_eq!(send_val["status"], "delivered");

        let ev_val = take_json(airdrop_receiver_poll_events(recv));
        let evs = ev_val.as_array().unwrap();
        assert!(evs.iter().any(|e| e["kind"] == "received"));
        assert_eq!(
            std::fs::read(tmp_recv.path().join("hello.txt")).unwrap(),
            payload
        );

        airdrop_receiver_stop(recv);
    }

    #[test]
    fn interactive_ask_accept_decline_urls_and_streaming_progress() {
        let tmp_recv = tempfile::tempdir().unwrap();
        let tmp_send = tempfile::tempdir().unwrap();
        let file_path = tmp_send.path().join("streamed.bin");
        let payload = vec![0x5A; 32 * 1024];
        std::fs::write(&file_path, &payload).unwrap();

        let bind = CString::new("::1").unwrap();
        let r_name = CString::new("Interactive Rx").unwrap();
        let r_model = CString::new("RustBox").unwrap();
        let save_dir = CString::new(tmp_recv.path().to_str().unwrap()).unwrap();

        let recv = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                r_name.as_ptr(),
                r_model.as_ptr(),
                save_dir.as_ptr(),
                0,
                0, // auto_accept = false
                1 << 30,
                1024,
                8,
            )
        };
        assert!(!recv.is_null());
        let port = airdrop_receiver_port(recv);
        let s_name = CString::new("Streaming Tx").unwrap();

        // 1. Streaming file send + interactive accept
        let paths_json =
            CString::new(serde_json::to_string(&vec![file_path.to_str().unwrap()]).unwrap())
                .unwrap();
        let send_handle = unsafe {
            airdrop_send_files_start(
                bind.as_ptr(),
                0,
                port,
                RECEIVER_FLAGS,
                s_name.as_ptr(),
                paths_json.as_ptr(),
            )
        };
        assert!(!send_handle.is_null());

        let mut accepted_req = false;
        let mut final_poll = serde_json::Value::Null;
        for _ in 0..200 {
            let ev_val = take_json(airdrop_receiver_poll_events(recv));
            for ev in ev_val.as_array().unwrap() {
                if ev["kind"] == "request" && !accepted_req {
                    let req_id = ev["id"].as_u64().unwrap();
                    assert_eq!(ev["files"][0]["name"], "streamed.bin");
                    assert_eq!(airdrop_receiver_respond(recv, req_id, 1), 0);
                    accepted_req = true;
                }
            }
            let p = take_json(airdrop_send_poll(send_handle));
            if p["done"] == true {
                final_poll = p;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        unsafe { airdrop_send_free(send_handle) };
        assert!(accepted_req);
        assert_eq!(final_poll["done"], true);
        assert_eq!(final_poll["status"], "delivered");
        assert_eq!(
            std::fs::read(tmp_recv.path().join("streamed.bin")).unwrap(),
            payload
        );

        // 2. Interactive decline
        let decline_handle = unsafe {
            airdrop_send_files_start(
                bind.as_ptr(),
                0,
                port,
                RECEIVER_FLAGS,
                s_name.as_ptr(),
                paths_json.as_ptr(),
            )
        };
        let mut declined_req = false;
        let mut decline_poll = serde_json::Value::Null;
        for _ in 0..200 {
            let ev_val = take_json(airdrop_receiver_poll_events(recv));
            for ev in ev_val.as_array().unwrap() {
                if ev["kind"] == "request" && !declined_req {
                    let req_id = ev["id"].as_u64().unwrap();
                    assert_eq!(airdrop_receiver_respond(recv, req_id, 0), 0);
                    declined_req = true;
                }
            }
            let p = take_json(airdrop_send_poll(decline_handle));
            if p["done"] == true {
                decline_poll = p;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        unsafe { airdrop_send_free(decline_handle) };
        assert!(declined_req);
        assert_eq!(decline_poll["status"], "declined");

        // 3. URL share (needs receiver response thread while blocking send_urls waits)
        let urls_json = CString::new(r#"["https://github.com/ManyMath/airdrop"]"#).unwrap();
        let recv_addr = recv as usize;
        let respond_thread = std::thread::spawn(move || {
            let r_ptr = recv_addr as *mut AirdropReceiverHandle;
            for _ in 0..100 {
                let ev_val = take_json(airdrop_receiver_poll_events(r_ptr));
                for ev in ev_val.as_array().unwrap() {
                    if ev["kind"] == "request" {
                        let req_id = ev["id"].as_u64().unwrap();
                        assert_eq!(airdrop_receiver_respond(r_ptr, req_id, 1), 0);
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let url_val = take_json(unsafe {
            airdrop_send_urls(bind.as_ptr(), 0, port, s_name.as_ptr(), urls_json.as_ptr())
        });
        respond_thread.join().unwrap();
        assert_eq!(url_val["status"], "delivered");

        airdrop_receiver_stop(recv);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn owly_probe_uses_randomized_service_response_port_and_delivers_payload() {
        ensure_rustls_provider();
        let tmp_recv = tempfile::tempdir().unwrap();
        let tmp_send = tempfile::tempdir().unwrap();
        let file_path = tmp_send.path().join("quickshare-sim.bin");
        let payload = b"randomized-service-response-port-payload";
        std::fs::write(&file_path, payload).unwrap();

        let bind = CString::new("::1").unwrap();
        let r_name = CString::new("AndroidQuickShareSim").unwrap();
        let r_model = CString::new("Android").unwrap();
        let save_dir = CString::new(tmp_recv.path().to_str().unwrap()).unwrap();

        let recv = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                r_name.as_ptr(),
                r_model.as_ptr(),
                save_dir.as_ptr(),
                0,
                1,
                1 << 30,
                1024,
                8,
            )
        };
        assert!(!recv.is_null());
        let random_port = airdrop_receiver_port(recv);
        assert_ne!(random_port, 0);
        assert_ne!(random_port, 8770);

        let rt = shared_rt().unwrap();
        let discovered = rt
            .block_on(probe_owly_targets(Duration::from_secs(2), || {
                Ok(vec![(
                    "02:00:00:00:00:24".to_string(),
                    Ipv6Addr::LOCALHOST,
                    0,
                    random_port,
                )])
            }))
            .unwrap();
        assert_eq!(discovered.len(), 1);
        let peer = &discovered[0];
        assert_eq!(peer.port, random_port);
        assert_eq!(peer.computer_name.as_deref(), Some("AndroidQuickShareSim"));
        assert_eq!(peer.model_name.as_deref(), Some("Android"));
        assert!(peer.direct);

        let target = SocketAddrV6::new(peer.address.parse().unwrap(), peer.port, 0, peer.scope_id);
        let res = send_payload_blocking(
            target,
            peer.flags,
            "LinuxOwlySender".to_string(),
            Payload::Files(vec![file_path]),
        )
        .unwrap();
        assert_eq!(res.status, "delivered");
        assert_eq!(
            std::fs::read(tmp_recv.path().join("quickshare-sim.bin")).unwrap(),
            payload
        );

        airdrop_receiver_stop(recv);
    }

    fn tls_roundtrip_http(port: u16, requests: &[&[u8]]) -> Vec<u8> {
        use std::io::{Read, Write};
        use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6, TcpStream};

        ensure_rustls_provider();
        let cfg = owly_airdrop::driver::tls::client_config(None).unwrap();
        let mut conn =
            rustls::ClientConnection::new(cfg, owly_airdrop::driver::tls::server_name()).unwrap();
        let addr = SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::LOCALHOST, port, 0, 0));
        let mut tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_millis(800)))
            .unwrap();
        tcp.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut stream = rustls::Stream::new(&mut conn, &mut tcp);
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        for req in requests {
            if stream.write_all(req).is_err() || stream.flush().is_err() {
                break;
            }
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        out.extend_from_slice(&buf[..n]);
                        if out.windows(4).any(|w| w == b"\r\n\r\n") && out.len() < 4096 {
                            // Allow brief extra read for body / close, then return.
                            std::thread::sleep(Duration::from_millis(30));
                        }
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
        out
    }

    #[test]
    fn oversized_remote_offer_is_declined_without_queueing_attacker_payload() {
        use owly_airdrop::proto::messages::AskRequest;

        let tmp_recv = tempfile::tempdir().unwrap();
        let bind = CString::new("::1").unwrap();
        let receiver_name = CString::new("BoundedReceiver").unwrap();
        let receiver_model = CString::new("Test").unwrap();
        let save_dir = CString::new(tmp_recv.path().to_str().unwrap()).unwrap();
        let receiver = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                receiver_name.as_ptr(),
                receiver_model.as_ptr(),
                save_dir.as_ptr(),
                0,
                1,
                1 << 20,
                64,
                4,
            )
        };
        assert!(!receiver.is_null());

        let ask = AskRequest {
            transfer_id: Some("00000000-0000-4000-8000-000000000010".into()),
            transfer_type: None,
            sender_computer_name: "Mallory\n\u{202e}Admin".into(),
            sender_model_name: "x".repeat(MAX_PEER_TEXT_CHARS + 20),
            sender_id: "010203040599".into(),
            bundle_id: "com.apple.finder".into(),
            sender_record: None,
            file_icon: None,
            described: String::new(),
            offer: Offer::Urls(vec![String::new(); MAX_URL_OFFER_COUNT + 1]),
        };
        let body = owly_airdrop::proto::plist::to_bytes(&ask.to_plist());
        let mut request = owly_airdrop::proto::http::post_head(
            "/Ask",
            &[
                ("Content-Type", "application/octet-stream"),
                ("Content-Length", &body.len().to_string()),
            ],
        );
        request.extend_from_slice(&body);
        let _ = tls_roundtrip_http(airdrop_receiver_port(receiver), &[&request]);

        let mut rejection = None;
        for _ in 0..50 {
            let events = take_json(airdrop_receiver_poll_events(receiver));
            rejection = events
                .as_array()
                .unwrap()
                .iter()
                .find(|event| event["kind"] == "requestRejected")
                .cloned();
            if rejection.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let rejection = rejection.expect("expected requestRejected event");
        assert_eq!(rejection["senderName"], "MalloryAdmin");
        assert!(rejection["senderModel"].as_str().unwrap().len() <= MAX_PEER_TEXT_CHARS);
        assert!(rejection.get("urls").is_none());
        assert!(rejection["reason"].as_str().unwrap().contains("limit"));

        airdrop_receiver_stop(receiver);
    }

    fn gzip_odc_archive(entries: &[(owly_airdrop::proto::archive::cpio::Entry, &[u8])]) -> Vec<u8> {
        use owly_airdrop::proto::archive::cpio::{odc_header, odc_trailer};

        let mut raw = Vec::new();
        for (entry, data) in entries {
            raw.extend_from_slice(&odc_header(entry));
            raw.extend_from_slice(data);
        }
        raw.extend_from_slice(&odc_trailer());

        // Minimal RFC 1952 gzip wrapping RFC 1951 uncompressed DEFLATE block(s)
        // so dev tests do not add extra crate dependencies or alter Cargo.lock.
        let mut gz = Vec::with_capacity(raw.len() + 32);
        gz.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03]);
        if raw.is_empty() {
            gz.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
        } else {
            let chunks = raw.chunks(u16::MAX as usize);
            let total_chunks = chunks.len();
            for (idx, chunk) in chunks.enumerate() {
                let is_last = idx + 1 == total_chunks;
                let len = chunk.len() as u16;
                let nlen = !len;
                gz.push(u8::from(is_last));
                gz.extend_from_slice(&len.to_le_bytes());
                gz.extend_from_slice(&nlen.to_le_bytes());
                gz.extend_from_slice(chunk);
            }
        }
        let mut crc = 0xffff_ffffu32;
        for &byte in &raw {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320u32 & mask);
            }
        }
        gz.extend_from_slice(&(!crc).to_le_bytes());
        gz.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        gz
    }

    #[test]
    fn raw_malformed_tls_http_and_replay_leave_receiver_healthy() {
        use std::io::Write;
        use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6, TcpStream};

        let tmp_recv = tempfile::tempdir().unwrap();
        let tmp_send = tempfile::tempdir().unwrap();
        let valid_file = tmp_send.path().join("after_torture.txt");
        std::fs::write(&valid_file, b"ok-after-malformed").unwrap();

        let bind = CString::new("::1").unwrap();
        let r_name = CString::new("TortureRx").unwrap();
        let r_model = CString::new("Linux").unwrap();
        let save_dir = CString::new(tmp_recv.path().to_str().unwrap()).unwrap();

        let recv = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                r_name.as_ptr(),
                r_model.as_ptr(),
                save_dir.as_ptr(),
                0,
                1,
                1 << 20,
                16,
                4,
            )
        };
        assert!(!recv.is_null());
        let port = airdrop_receiver_port(recv);

        // 1. Truncated/garbage raw TCP bytes instead of TLS ClientHello.
        let addr = SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::LOCALHOST, port, 0, 0));
        if let Ok(mut raw_tcp) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
            let _ = raw_tcp.write_all(b"NOT-A-TLS-CLIENT-HELLO\r\n");
            let _ = raw_tcp.flush();
        }

        // 2. Unknown HTTP route over valid TLS.
        let unknown_req =
            owly_airdrop::proto::http::post_head("/UnknownRoute", &[("Content-Length", "0")]);
        let resp_unknown = tls_roundtrip_http(port, &[&unknown_req]);
        assert!(
            resp_unknown.is_empty()
                || String::from_utf8_lossy(&resp_unknown).contains("400")
                || String::from_utf8_lossy(&resp_unknown).contains("404"),
            "unexpected unknown route response: {:?}",
            String::from_utf8_lossy(&resp_unknown)
        );

        // 3. Corrupt bplist on /Ask.
        let mut bad_ask = owly_airdrop::proto::http::post_head(
            "/Ask",
            &[
                ("Content-Type", "application/octet-stream"),
                ("Content-Length", "9"),
            ],
        );
        bad_ask.extend_from_slice(b"notbplist");
        let resp_bad_ask = tls_roundtrip_http(port, &[&bad_ask]);
        assert!(
            resp_bad_ask.is_empty()
                || String::from_utf8_lossy(&resp_bad_ask).contains("400")
                || String::from_utf8_lossy(&resp_bad_ask).contains("404"),
        );

        // 4. Unsolicited /Upload without an accepted /Ask (replay / state skip).
        let fake_upload = owly_airdrop::proto::http::post_head(
            "/Upload",
            &[
                ("Content-Type", "application/x-cpio"),
                ("Content-Length", "4"),
            ],
        );
        let mut fake_req = fake_upload;
        fake_req.extend_from_slice(b"\x1f\x8b\x08\x00");
        let _ = tls_roundtrip_http(port, &[&fake_req]);

        // 5. Receiver remains healthy and delivers a subsequent valid transfer.
        let s_name = CString::new("CleanSender").unwrap();
        let paths_json =
            CString::new(serde_json::to_string(&vec![valid_file.to_str().unwrap()]).unwrap())
                .unwrap();
        let send_val = take_json(unsafe {
            airdrop_send_files(
                bind.as_ptr(),
                0,
                port,
                RECEIVER_FLAGS,
                s_name.as_ptr(),
                paths_json.as_ptr(),
            )
        });
        assert_eq!(send_val["status"], "delivered");
        assert_eq!(
            std::fs::read(tmp_recv.path().join("after_torture.txt")).unwrap(),
            b"ok-after-malformed"
        );

        airdrop_receiver_stop(recv);
    }

    #[test]
    fn cpio_traversal_symlink_and_duplicate_entries_never_escape_dest() {
        use owly_airdrop::proto::archive::cpio::Entry;
        use owly_airdrop::proto::messages::{AskFile, AskRequest};

        let outer = tempfile::tempdir().unwrap();
        let dest = outer.path().join("inbox");
        std::fs::create_dir_all(&dest).unwrap();

        let bind = CString::new("::1").unwrap();
        let r_name = CString::new("SandboxRx").unwrap();
        let r_model = CString::new("Linux").unwrap();
        let save_dir = CString::new(dest.to_str().unwrap()).unwrap();

        let recv = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                r_name.as_ptr(),
                r_model.as_ptr(),
                save_dir.as_ptr(),
                0,
                1,
                1 << 20,
                64,
                4,
            )
        };
        assert!(!recv.is_null());
        let port = airdrop_receiver_port(recv);

        for (idx, (bad_name, mode)) in [
            ("../escaped.txt", 0o100644u32),
            ("/abs_escaped.txt", 0o100644u32),
            ("./symlink_escape", 0o120000u32),
        ]
        .into_iter()
        .enumerate()
        {
            let ask = AskRequest {
                transfer_id: Some(format!("00000000-0000-4000-8000-00000000000{}", idx + 1)),
                transfer_type: None,
                sender_computer_name: "MaliciousPeer".into(),
                sender_model_name: "Test".into(),
                sender_id: "010203040506".into(),
                bundle_id: "com.apple.finder".into(),
                sender_record: None,
                file_icon: None,
                described: String::new(),
                offer: Offer::Files(vec![AskFile {
                    name: "payload.txt".into(),
                    file_type: "public.plain-text".into(),
                    size: Some(4),
                    bom_path: "./payload.txt".into(),
                    is_directory: false,
                }]),
            };
            let ask_bytes = owly_airdrop::proto::plist::to_bytes(&ask.to_plist());
            let mut ask_req = owly_airdrop::proto::http::post_head(
                "/Ask",
                &[
                    ("Content-Type", "application/octet-stream"),
                    ("Connection", "keep-alive"),
                    ("Content-Length", &ask_bytes.len().to_string()),
                ],
            );
            ask_req.extend_from_slice(&ask_bytes);

            let archive = gzip_odc_archive(&[(
                Entry {
                    name: bad_name.into(),
                    mode,
                    size: 4,
                    nlink: 1,
                    ino: 1,
                    uid: 0,
                    gid: 0,
                    mtime: 0,
                },
                b"pwnd",
            )]);
            let mut up_req = owly_airdrop::proto::http::post_head(
                "/Upload",
                &[
                    ("Content-Type", "application/x-cpio"),
                    ("Content-Length", &archive.len().to_string()),
                ],
            );
            up_req.extend_from_slice(&archive);

            let resp = tls_roundtrip_http(port, &[&ask_req, &up_req]);
            let resp_text = String::from_utf8_lossy(&resp);
            assert!(
                !resp_text.ends_with("200 OK\r\n\r\n"),
                "malicious CPIO entry {bad_name} must not succeed: {resp_text}"
            );
        }

        // Duplicate entry inside one CPIO archive must also fail without clobbering.
        let ask_dup = AskRequest {
            transfer_id: Some("00000000-0000-4000-8000-000000000004".into()),
            transfer_type: None,
            sender_computer_name: "DupPeer".into(),
            sender_model_name: "Test".into(),
            sender_id: "010203040507".into(),
            bundle_id: "com.apple.finder".into(),
            sender_record: None,
            file_icon: None,
            described: String::new(),
            offer: Offer::Files(vec![AskFile {
                name: "dup.txt".into(),
                file_type: "public.plain-text".into(),
                size: Some(4),
                bom_path: "./dup.txt".into(),
                is_directory: false,
            }]),
        };
        let ask_dup_bytes = owly_airdrop::proto::plist::to_bytes(&ask_dup.to_plist());
        let mut ask_dup_req = owly_airdrop::proto::http::post_head(
            "/Ask",
            &[
                ("Content-Type", "application/octet-stream"),
                ("Connection", "keep-alive"),
                ("Content-Length", &ask_dup_bytes.len().to_string()),
            ],
        );
        ask_dup_req.extend_from_slice(&ask_dup_bytes);
        let dup_archive = gzip_odc_archive(&[
            (
                Entry {
                    name: "./dup.txt".into(),
                    mode: 0o100644,
                    size: 4,
                    nlink: 1,
                    ino: 1,
                    uid: 0,
                    gid: 0,
                    mtime: 0,
                },
                b"one!",
            ),
            (
                Entry {
                    name: "./dup.txt".into(),
                    mode: 0o100644,
                    size: 4,
                    nlink: 1,
                    ino: 2,
                    uid: 0,
                    gid: 0,
                    mtime: 0,
                },
                b"two!",
            ),
        ]);
        let mut up_dup_req = owly_airdrop::proto::http::post_head(
            "/Upload",
            &[
                ("Content-Type", "application/x-cpio"),
                ("Content-Length", &dup_archive.len().to_string()),
            ],
        );
        up_dup_req.extend_from_slice(&dup_archive);
        let dup_resp = tls_roundtrip_http(port, &[&ask_dup_req, &up_dup_req]);
        assert!(
            dup_resp.windows(6).filter(|w| *w == b"200 OK").count() <= 1,
            "duplicate CPIO upload must not return 200 OK"
        );

        assert!(!outer.path().join("escaped.txt").exists());
        assert!(!dest.join("dup.txt").exists());
        airdrop_receiver_stop(recv);
    }

    #[test]
    fn replay_upload_limits_and_dvzip_streaming_are_enforced() {
        let tmp_recv = tempfile::tempdir().unwrap();
        let tmp_send = tempfile::tempdir().unwrap();

        // Incompressible 512 KiB file for DVZip (0x489) streaming + limit tests.
        let mut big_bytes = vec![0u8; 512 * 1024];
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        for b in &mut big_bytes {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            *b = (state >> 32) as u8;
        }
        let big_file = tmp_send.path().join("dvzip_stream.bin");
        std::fs::write(&big_file, &big_bytes).unwrap();

        let small_file = tmp_send.path().join("tiny.txt");
        std::fs::write(&small_file, b"tiny-ok").unwrap();

        let bind = CString::new("::1").unwrap();
        let r_name = CString::new("LimitRx").unwrap();
        let r_model = CString::new("Linux").unwrap();
        let save_dir = CString::new(tmp_recv.path().to_str().unwrap()).unwrap();

        // 1. max_receive_bytes = 64 KiB rejects 512 KiB, then accepts 7-byte file.
        let cap_recv = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                r_name.as_ptr(),
                r_model.as_ptr(),
                save_dir.as_ptr(),
                0,
                1,
                64 << 10,
                2,
                4,
            )
        };
        assert!(!cap_recv.is_null());
        let cap_port = airdrop_receiver_port(cap_recv);
        let s_name = CString::new("LimitTx").unwrap();
        let big_paths =
            CString::new(serde_json::to_string(&vec![big_file.to_str().unwrap()]).unwrap())
                .unwrap();
        let too_big = take_json(unsafe {
            airdrop_send_files(
                bind.as_ptr(),
                0,
                cap_port,
                RECEIVER_FLAGS | SUPPORTS_DVZIP,
                s_name.as_ptr(),
                big_paths.as_ptr(),
            )
        });
        assert_ne!(too_big["status"], "delivered");
        assert!(!tmp_recv.path().join("dvzip_stream.bin").exists());

        // max_receive_entries = 2 rejects 3 files.
        let mut three_paths = Vec::new();
        for i in 0..3 {
            let p = tmp_send.path().join(format!("e{i}.txt"));
            std::fs::write(&p, b"x").unwrap();
            three_paths.push(p.to_string_lossy().into_owned());
        }
        let three_c = CString::new(serde_json::to_string(&three_paths).unwrap()).unwrap();
        let too_many = take_json(unsafe {
            airdrop_send_files(
                bind.as_ptr(),
                0,
                cap_port,
                RECEIVER_FLAGS,
                s_name.as_ptr(),
                three_c.as_ptr(),
            )
        });
        assert_ne!(too_many["status"], "delivered");

        // Subsequent small transfer still succeeds!
        let small_c =
            CString::new(serde_json::to_string(&vec![small_file.to_str().unwrap()]).unwrap())
                .unwrap();
        let small_res = take_json(unsafe {
            airdrop_send_files(
                bind.as_ptr(),
                0,
                cap_port,
                RECEIVER_FLAGS,
                s_name.as_ptr(),
                small_c.as_ptr(),
            )
        });
        assert_eq!(small_res["status"], "delivered");
        assert_eq!(
            std::fs::read(tmp_recv.path().join("tiny.txt")).unwrap(),
            b"tiny-ok"
        );
        airdrop_receiver_stop(cap_recv);

        // 2. Full DVZip (0x489) 512 KiB upload succeeds byte-identically when allowed.
        let dv_recv_dir = tempfile::tempdir().unwrap();
        let dv_save = CString::new(dv_recv_dir.path().to_str().unwrap()).unwrap();
        let dv_recv = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                r_name.as_ptr(),
                r_model.as_ptr(),
                dv_save.as_ptr(),
                0,
                1,
                4 << 20,
                32,
                4,
            )
        };
        assert!(!dv_recv.is_null());
        let dv_port = airdrop_receiver_port(dv_recv);
        let dv_res = take_json(unsafe {
            airdrop_send_files(
                bind.as_ptr(),
                0,
                dv_port,
                RECEIVER_FLAGS | SUPPORTS_DVZIP,
                s_name.as_ptr(),
                big_paths.as_ptr(),
            )
        });
        assert_eq!(dv_res["status"], "delivered");
        assert_eq!(
            std::fs::read(dv_recv_dir.path().join("dvzip_stream.bin")).unwrap(),
            big_bytes
        );
        airdrop_receiver_stop(dv_recv);
    }

    #[test]
    fn mid_ask_cancellation_emits_withdrawn_and_ask_timeout_auto_declines() {
        let tmp_recv = tempfile::tempdir().unwrap();
        let tmp_send = tempfile::tempdir().unwrap();
        let file_path = tmp_send.path().join("hold.txt");
        std::fs::write(&file_path, b"hold-for-ask").unwrap();

        let bind = CString::new("::1").unwrap();
        let r_name = CString::new("PromptRx").unwrap();
        let r_model = CString::new("Linux").unwrap();
        let save_dir = CString::new(tmp_recv.path().to_str().unwrap()).unwrap();

        let recv = unsafe {
            airdrop_receiver_start(
                bind.as_ptr(),
                0,
                0,
                r_name.as_ptr(),
                r_model.as_ptr(),
                save_dir.as_ptr(),
                0,
                0,
                1 << 20,
                16,
                4,
            )
        };
        assert!(!recv.is_null());
        let port = airdrop_receiver_port(recv);
        let s_name = CString::new("CancelPromptTx").unwrap();
        let paths_json =
            CString::new(serde_json::to_string(&vec![file_path.to_str().unwrap()]).unwrap())
                .unwrap();

        // 1. Mid-/Ask cancel emits `withdrawn`.
        let handle = unsafe {
            airdrop_send_files_start(
                bind.as_ptr(),
                0,
                port,
                RECEIVER_FLAGS,
                s_name.as_ptr(),
                paths_json.as_ptr(),
            )
        };
        let mut saw_req = false;
        for _ in 0..100 {
            let evs = take_json(airdrop_receiver_poll_events(recv));
            if evs
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["kind"] == "request")
            {
                saw_req = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(saw_req);
        assert_eq!(airdrop_send_cancel(handle), 0);
        let polled = take_json(airdrop_send_poll(handle));
        assert_eq!(polled["status"], "cancelled");
        unsafe { airdrop_send_free(handle) };

        let mut saw_withdrawn = false;
        for _ in 0..50 {
            let evs = take_json(airdrop_receiver_poll_events(recv));
            if evs
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["kind"] == "withdrawn")
            {
                saw_withdrawn = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(saw_withdrawn);
        assert!(!tmp_recv.path().join("hold.txt").exists());

        // 2. Unresponded /Ask hits owly-airdrop's 15s ASK-2 prompt timeout cleanly.
        let timeout_handle = unsafe {
            airdrop_send_files_start(
                bind.as_ptr(),
                0,
                port,
                RECEIVER_FLAGS,
                s_name.as_ptr(),
                paths_json.as_ptr(),
            )
        };
        let mut timed_out_result = serde_json::Value::Null;
        for _ in 0..200 {
            let p = take_json(airdrop_send_poll(timeout_handle));
            if p["done"] == true {
                timed_out_result = p;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        unsafe { airdrop_send_free(timeout_handle) };
        assert_eq!(timed_out_result["done"], true);
        assert_ne!(timed_out_result["status"], "delivered");
        assert!(!tmp_recv.path().join("hold.txt").exists());

        airdrop_receiver_stop(recv);
    }
}

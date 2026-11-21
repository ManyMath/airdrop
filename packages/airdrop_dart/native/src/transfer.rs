use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, CStr, CString};
use std::net::{Ipv6Addr, SocketAddrV6};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use owly_airdrop::driver::mdns::Mdns;
use owly_airdrop::driver::receiver::{Options as ReceiverOptions, Receiver, ReceiverEvent};
use owly_airdrop::driver::sender::{Payload, Sender};
use owly_airdrop::driver::tls::Identity;
use owly_airdrop::proto::ble::Advert;
use owly_airdrop::proto::mdns::{BrowseEvent, Service, RECEIVER_FLAGS};
use owly_airdrop::proto::receiver::Config as ReceiverConfig;
use owly_airdrop::proto::sender::{Config as SenderConfig, Outcome};
use serde::Serialize;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::oneshot;

use crate::{cstring_sanitized, set_last_error};

static CRYPTO_INIT: Once = Once::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn ensure_rustls_provider() {
    CRYPTO_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn new_rt() -> Result<Runtime, String> {
    Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime: {e}"))
}

fn next_service_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mixed = nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let bytes = mixed.to_le_bytes();
    bytes[..6].iter().map(|b| format!("{b:02x}")).collect()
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MdnsPeerDto {
    instance: String,
    host: String,
    address: String,
    scope_id: u32,
    port: u16,
    flags: u32,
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SendResultDto {
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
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
    paths: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    urls: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

/// Opaque handle to a running AirDrop HTTPS/mDNS receiver backed by `owly-airdrop`.
pub struct AirdropReceiverHandle {
    runtime: Runtime,
    port: u16,
    events: Arc<Mutex<VecDeque<ReceiverEventDto>>>,
    stop_tx: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl AirdropReceiverHandle {
    fn start(
        bind_ip: Ipv6Addr,
        scope_id: u32,
        port: u16,
        computer_name: String,
        model_name: String,
        save_dir: PathBuf,
        register_mdns: bool,
    ) -> Result<Self, String> {
        ensure_rustls_provider();
        let runtime = new_rt()?;
        let identity = Identity::generate().map_err(|e| format!("tls identity: {e}"))?;
        let mut config = ReceiverConfig::new(computer_name.clone());
        config.model_name = model_name;
        let options = ReceiverOptions::new(config, save_dir);
        let addr = SocketAddrV6::new(bind_ip, port, 0, scope_id);

        let (receiver, mut rx) = runtime
            .block_on(Receiver::bind(addr, &identity, options))
            .map_err(|e| format!("receiver bind {addr}: {e}"))?;
        let actual_port = receiver
            .local_addr()
            .map_err(|e| format!("receiver local_addr: {e}"))?
            .port();

        let registration = if register_mdns && scope_id != 0 {
            let service = Service {
                instance: next_service_id(),
                host: computer_name,
                port: actual_port,
                addr: bind_ip,
                flags: RECEIVER_FLAGS,
            };
            let reg = runtime
                .block_on(Mdns::new(scope_id).register(service))
                .map_err(|e| format!("mDNS register on scope {scope_id}: {e}"))?;
            Some(reg)
        } else {
            None
        };

        let events = Arc::new(Mutex::new(VecDeque::new()));
        let events_buf = events.clone();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

        let task = runtime.spawn(async move {
            let server_task = tokio::spawn(receiver.run());
            let _registration = registration;
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    maybe = rx.recv() => match maybe {
                        Some(ev) => {
                            let dto = match ev {
                                ReceiverEvent::Discovered { peer, request } => ReceiverEventDto {
                                    kind: "discovered",
                                    id: None,
                                    peer: Some(peer.to_string()),
                                    sender_name: request.sender_computer_name,
                                    paths: None,
                                    urls: None,
                                    reason: None,
                                },
                                ReceiverEvent::Request(req) => {
                                    let dto = ReceiverEventDto {
                                        kind: "requestAccepted",
                                        id: Some(req.id),
                                        peer: Some(req.peer.to_string()),
                                        sender_name: Some(req.ask.sender_computer_name.clone()),
                                        paths: None,
                                        urls: None,
                                        reason: None,
                                    };
                                    req.accept();
                                    dto
                                }
                                ReceiverEvent::Withdrawn { id } => ReceiverEventDto {
                                    kind: "withdrawn",
                                    id: Some(id),
                                    peer: None,
                                    sender_name: None,
                                    paths: None,
                                    urls: None,
                                    reason: None,
                                },
                                ReceiverEvent::Urls { id, urls } => ReceiverEventDto {
                                    kind: "urls",
                                    id: Some(id),
                                    peer: None,
                                    sender_name: None,
                                    paths: None,
                                    urls: Some(urls),
                                    reason: None,
                                },
                                ReceiverEvent::Received { id, paths } => ReceiverEventDto {
                                    kind: "received",
                                    id: Some(id),
                                    peer: None,
                                    sender_name: None,
                                    paths: Some(
                                        paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect()
                                    ),
                                    urls: None,
                                    reason: None,
                                },
                                ReceiverEvent::Failed { id, reason } => ReceiverEventDto {
                                    kind: "failed",
                                    id: Some(id),
                                    peer: None,
                                    sender_name: None,
                                    paths: None,
                                    urls: None,
                                    reason: Some(reason),
                                },
                            };
                            let mut q = events_buf.lock().unwrap_or_else(|e| e.into_inner());
                            if q.len() >= 256 {
                                q.pop_front();
                            }
                            q.push_back(dto);
                        }
                        None => break,
                    }
                }
            }
            drop(rx);
            let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
        });

        Ok(Self {
            runtime,
            port: actual_port,
            events,
            stop_tx: Some(stop_tx),
            task: Some(task),
        })
    }

    fn poll_events(&self) -> Vec<ReceiverEventDto> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    fn stop(mut self) {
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

/// Resolve a network interface name (e.g. `"awdl0"`, `"lo"`, `"en0"`) to its
/// numeric IPv6 scope ID (`if_nametoindex`), returning `0` on failure.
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
        #[cfg(not(unix))]
        {
            let _ = name;
            0
        }
    }))
    .unwrap_or(0)
}

/// Browse `_airdrop._tcp` mDNS announcements on `scope_id` for `timeout_ms`
/// milliseconds, returning a JSON array of peers (`airdrop_string_free` frees).
#[no_mangle]
pub extern "C" fn airdrop_browse_mdns(scope_id: u32, timeout_ms: u32) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<MdnsPeerDto>, String> {
        let rt = new_rt()?;
        rt.block_on(async move {
            let mut browse = Mdns::new(scope_id)
                .browse()
                .await
                .map_err(|e| format!("mDNS browse on scope {scope_id}: {e}"))?;
            let mut found: HashMap<String, MdnsPeerDto> = HashMap::new();
            let deadline = tokio::time::Instant::now()
                + Duration::from_millis(u64::from(timeout_ms.max(50)));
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
        })
    }));

    match res {
        Ok(Ok(peers)) => into_c_json(&peers),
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
        let ip_str = read_c_str(addr_v6, "addr_v6")?;
        let ip: Ipv6Addr = ip_str
            .parse()
            .map_err(|e| format!("invalid IPv6 address {ip_str:?}: {e}"))?;
        let target = SocketAddrV6::new(ip, port, 0, scope_id);
        let rt = new_rt()?;
        rt.block_on(async move {
            let sender = Sender::new(SenderConfig::new("airdrop_dart", next_service_id()))
                .map_err(|e| format!("sender init: {e}"))?;
            match sender
                .discover(target)
                .await
                .map_err(|e| format!("discover {target}: {e}"))?
            {
                Some(r) => Ok(DiscoverDto {
                    found: true,
                    computer_name: Some(r.computer_name),
                    model_name: r.model_name,
                }),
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
        ensure_rustls_provider();
        let ip_str = read_c_str(addr_v6, "addr_v6")?;
        let ip: Ipv6Addr = ip_str
            .parse()
            .map_err(|e| format!("invalid IPv6 address {ip_str:?}: {e}"))?;
        let sender_name = read_c_str(sender_name, "sender_name")?;
        let paths_raw = read_c_str(paths_json, "paths_json")?;
        let paths: Vec<PathBuf> = serde_json::from_str(&paths_raw)
            .map_err(|e| format!("invalid paths_json array: {e}"))?;
        if paths.is_empty() {
            return Err("paths list must not be empty".to_string());
        }

        let target = SocketAddrV6::new(ip, port, 0, scope_id);
        let rt = new_rt()?;
        rt.block_on(async move {
            let sender = Sender::new(SenderConfig::new(sender_name, next_service_id()))
                .map_err(|e| format!("sender init: {e}"))?;
            let outcome = sender
                .send(target, &Payload::Files(paths), receiver_flags, None)
                .await
                .map_err(|e| format!("send {target}: {e}"))?;
            Ok(match outcome {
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
            })
        })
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

/// Start an AirDrop TLS receiver (and optional mDNS registration) in the
/// background. Returns null on error (call `airdrop_last_error`).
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
) -> *mut AirdropReceiverHandle {
    let res = catch_unwind(AssertUnwindSafe(|| -> Result<AirdropReceiverHandle, String> {
        let ip_str = read_c_str(bind_v6, "bind_v6")?;
        let ip: Ipv6Addr = ip_str
            .parse()
            .map_err(|e| format!("invalid IPv6 address {ip_str:?}: {e}"))?;
        let computer_name = read_c_str(computer_name, "computer_name")?;
        let model_name = read_c_str(model_name, "model_name")?;
        let save_dir = PathBuf::from(read_c_str(save_dir, "save_dir")?);
        AirdropReceiverHandle::start(
            ip,
            scope_id,
            port,
            computer_name,
            model_name,
            save_dir,
            register_mdns != 0,
        )
    }));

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
        let mut tag = [0u8; 3];
        if !tag_ptr.is_null() {
            tag.copy_from_slice(std::slice::from_raw_parts(tag_ptr, 3));
        }
        let mut hashes = [[0u8; 2]; 4];
        let count = (hash_count as usize).min(4);
        if !hashes_ptr.is_null() && count > 0 {
            let raw = std::slice::from_raw_parts(hashes_ptr, count * 2);
            for (slot, chunk) in hashes.iter_mut().zip(raw.chunks_exact(2)) {
                slot.copy_from_slice(chunk);
            }
        }
        let data = Advert {
            tag,
            apple_id: hashes[0],
            phone: hashes[1],
            email: hashes[2],
            email2: hashes[3],
        }
        .manufacturer_data();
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
/// `airdrop_discover_peer`, `airdrop_send_files`, `airdrop_receiver_poll_events`).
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
    use std::ffi::CString;

    #[test]
    fn scope_id_handles_loopback_and_missing() {
        let missing = CString::new("nonexistent-iface-999").unwrap();
        assert_eq!(unsafe { airdrop_interface_scope_id(missing.as_ptr()) }, 0);
        assert_eq!(unsafe { airdrop_interface_scope_id(std::ptr::null()) }, 0);

        #[cfg(target_os = "linux")]
        {
            let lo = CString::new("lo").unwrap();
            assert_ne!(unsafe { airdrop_interface_scope_id(lo.as_ptr()) }, 0);
        }
    }

    #[test]
    fn ble_advert_v3_builds_expected_wire_bytes() {
        let tag = [0x11u8, 0x22, 0x33];
        let hashes = [0xaa, 0xbb, 0xcc, 0xdd];
        let mut len = 0u32;
        let ptr = unsafe { airdrop_build_ble_advert_v3(tag.as_ptr(), hashes.as_ptr(), 2, &mut len) };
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
        let payload = b"hello from airdrop_dart over owly-airdrop";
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
            )
        };
        assert!(!recv.is_null());
        let port = airdrop_receiver_port(recv);
        assert_ne!(port, 0);

        let disc_ptr = unsafe { airdrop_discover_peer(bind.as_ptr(), 0, port) };
        assert!(!disc_ptr.is_null());
        let disc_json = unsafe { CStr::from_ptr(disc_ptr) }.to_str().unwrap().to_string();
        unsafe { airdrop_string_free(disc_ptr) };
        let disc_val: serde_json::Value = serde_json::from_str(&disc_json).unwrap();
        assert_eq!(disc_val["found"], true);
        assert_eq!(disc_val["computerName"], "DartDrop Receiver");

        let s_name = CString::new("DartDrop Sender").unwrap();
        let paths_json = CString::new(
            serde_json::to_string(&vec![file_path.to_str().unwrap()]).unwrap(),
        )
        .unwrap();
        let send_ptr = unsafe {
            airdrop_send_files(
                bind.as_ptr(),
                0,
                port,
                RECEIVER_FLAGS,
                s_name.as_ptr(),
                paths_json.as_ptr(),
            )
        };
        assert!(!send_ptr.is_null());
        let send_json = unsafe { CStr::from_ptr(send_ptr) }.to_str().unwrap().to_string();
        unsafe { airdrop_string_free(send_ptr) };
        let send_val: serde_json::Value = serde_json::from_str(&send_json).unwrap();
        assert_eq!(send_val["status"], "delivered");

        let ev_ptr = airdrop_receiver_poll_events(recv);
        assert!(!ev_ptr.is_null());
        let ev_json = unsafe { CStr::from_ptr(ev_ptr) }.to_str().unwrap().to_string();
        unsafe { airdrop_string_free(ev_ptr) };
        assert!(ev_json.contains("received"), "events: {ev_json}");
        assert_eq!(std::fs::read(tmp_recv.path().join("hello.txt")).unwrap(), payload);

        airdrop_receiver_stop(recv);
    }
}

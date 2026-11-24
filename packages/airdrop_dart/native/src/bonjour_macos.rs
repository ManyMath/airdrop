//! Native macOS Bonjour (`libSystem` `dns_sd.h`) `_airdrop._tcp` P2P/AWDL discovery.
//!
//! Uses `kDNSServiceFlagsIncludeP2P | kDNSServiceFlagsIncludeAWDL` (`0x120000`) and
//! `kDNSServiceInterfaceIndexP2P` (`0xFFFF_FFFD`), which triggers `mDNSResponder` to
//! activate `awdl0` without root privileges.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::net::Ipv6Addr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const K_DNS_SERVICE_FLAGS_ADD: u32 = 0x2;
const K_DNS_SERVICE_FLAGS_INCLUDE_P2P: u32 = 0x2_0000;
const K_DNS_SERVICE_FLAGS_INCLUDE_AWDL: u32 = 0x10_0000;
const P2P_FLAGS: u32 = K_DNS_SERVICE_FLAGS_INCLUDE_P2P | K_DNS_SERVICE_FLAGS_INCLUDE_AWDL;
const K_DNS_SERVICE_INTERFACE_INDEX_ANY: u32 = 0;
const K_DNS_SERVICE_PROTOCOL_IPV6: u32 = 0x02;
const MAX_BROWSE_SERVICES: usize = 128;

type DNSServiceRef = *mut c_void;
type DNSServiceFlags = u32;
type DNSServiceErrorType = i32;
type DNSServiceProtocol = u32;

type DNSServiceBrowseReply = unsafe extern "C" fn(
    sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    service_name: *const c_char,
    regtype: *const c_char,
    reply_domain: *const c_char,
    context: *mut c_void,
);

type DNSServiceResolveReply = unsafe extern "C" fn(
    sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    fullname: *const c_char,
    hosttarget: *const c_char,
    port_be: u16,
    txt_len: u16,
    txt_record: *const u8,
    context: *mut c_void,
);

type DNSServiceGetAddrInfoReply = unsafe extern "C" fn(
    sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    hostname: *const c_char,
    address: *const libc::sockaddr,
    ttl: u32,
    context: *mut c_void,
);

type DNSServiceRegisterReply = Option<
    unsafe extern "C" fn(
        sd_ref: DNSServiceRef,
        flags: DNSServiceFlags,
        error_code: DNSServiceErrorType,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        context: *mut c_void,
    ),
>;

#[link(name = "System")]
extern "C" {
    fn DNSServiceRegister(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        host: *const c_char,
        port: u16,
        txt_len: u16,
        txt_record: *const u8,
        call_back: DNSServiceRegisterReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;

    fn DNSServiceBrowse(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        regtype: *const c_char,
        domain: *const c_char,
        callback: DNSServiceBrowseReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;

    fn DNSServiceResolve(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        callback: DNSServiceResolveReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;

    fn DNSServiceGetAddrInfo(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        protocol: DNSServiceProtocol,
        hostname: *const c_char,
        callback: DNSServiceGetAddrInfoReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;

    fn DNSServiceRefSockFD(sd_ref: DNSServiceRef) -> i32;
    fn DNSServiceProcessResult(sd_ref: DNSServiceRef) -> DNSServiceErrorType;
    fn DNSServiceRefDeallocate(sd_ref: DNSServiceRef);

    fn TXTRecordGetValuePtr(
        txt_len: u16,
        txt_record: *const c_void,
        key: *const c_char,
        value_len: *mut u8,
    ) -> *const c_void;
}

/// Discovered macOS Bonjour P2P/AWDL AirDrop peer.
#[derive(Debug, Clone)]
pub(crate) struct P2pPeer {
    pub instance: String,
    pub host: String,
    pub address: Ipv6Addr,
    pub scope_id: u32,
    pub port: u16,
    pub flags: u32,
    pub computer_name: Option<String>,
    pub model_name: Option<String>,
    pub direct: bool,
}

struct ServiceGuard(DNSServiceRef);

impl Drop for ServiceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { DNSServiceRefDeallocate(self.0) };
            self.0 = std::ptr::null_mut();
        }
    }
}

pub(crate) struct BonjourRegistration(DNSServiceRef);

unsafe impl Send for BonjourRegistration {}
unsafe impl Sync for BonjourRegistration {}

impl Drop for BonjourRegistration {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { DNSServiceRefDeallocate(self.0) };
            self.0 = std::ptr::null_mut();
        }
    }
}

fn encode_txt_flags(flags: u32) -> Vec<u8> {
    let kv = format!("flags={flags}");
    let len = u8::try_from(kv.len()).unwrap_or(u8::MAX);
    let mut out = Vec::with_capacity(1 + usize::from(len));
    out.push(len);
    out.extend_from_slice(&kv.as_bytes()[..usize::from(len)]);
    out
}

/// Registers `_airdrop._tcp` with Bonjour P2P + AWDL flags (`kDNSServiceFlagsIncludeP2P | AWDL`).
pub(crate) fn register_airdrop_p2p(
    scope_id: u32,
    instance: &str,
    port: u16,
    flags: u32,
) -> Result<BonjourRegistration, String> {
    let iface = if scope_id != 0 {
        scope_id
    } else {
        let awdl = CString::new("awdl0").expect("static interface name");
        let idx = unsafe { libc::if_nametoindex(awdl.as_ptr()) };
        if idx == 0 {
            return Err("awdl0 interface not found for Bonjour registration".to_string());
        }
        idx
    };
    let c_name = CString::new(instance).map_err(|e| format!("invalid Bonjour instance: {e}"))?;
    let c_regtype = CString::new("_airdrop._tcp").expect("static regtype");
    let txt = encode_txt_flags(flags);
    let mut reg_ref: DNSServiceRef = std::ptr::null_mut();
    let err = unsafe {
        DNSServiceRegister(
            &mut reg_ref,
            P2P_FLAGS,
            iface,
            c_name.as_ptr(),
            c_regtype.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            port.to_be(),
            txt.len() as u16,
            txt.as_ptr(),
            None,
            std::ptr::null_mut(),
        )
    };
    if err != 0 || reg_ref.is_null() {
        return Err(format!("DNSServiceRegister failed with err={err}"));
    }
    Ok(BonjourRegistration(reg_ref))
}

struct ResolveCtx {
    shared: Arc<Mutex<BrowseCollector>>,
    instance: String,
    interface_index: u32,
}

struct AddrCtx {
    shared: Arc<Mutex<BrowseCollector>>,
    key: String,
    instance: String,
    host: String,
    interface_index: u32,
    port: u16,
    flags: u32,
}

struct PendingResolve {
    instance: String,
    regtype: String,
    domain: String,
    interface_index: u32,
}

struct PendingAddr {
    instance: String,
    host: String,
    interface_index: u32,
    port: u16,
    flags: u32,
}

#[derive(Default)]
struct BrowseCollector {
    new_resolves: Vec<PendingResolve>,
    new_addrs: Vec<PendingAddr>,
    peers: HashMap<String, P2pPeer>,
    resolve_keys_started: HashMap<String, ()>,
}

unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

fn parse_txt_flags(txt_len: u16, txt_record: *const u8) -> u32 {
    if txt_len == 0 || txt_record.is_null() {
        return 0;
    }
    let key = CString::new("flags").expect("static key");
    let mut val_len: u8 = 0;
    let ptr = unsafe {
        TXTRecordGetValuePtr(
            txt_len,
            txt_record.cast::<c_void>(),
            key.as_ptr(),
            &mut val_len,
        )
    };
    if ptr.is_null() || val_len == 0 {
        return 0;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), val_len as usize) };
    let Ok(s) = std::str::from_utf8(bytes) else {
        return 0;
    };
    let trimmed = s.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).unwrap_or(0)
    } else {
        trimmed.parse::<u32>().unwrap_or(0)
    }
}

unsafe extern "C" fn on_browse(
    _sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    service_name: *const c_char,
    regtype: *const c_char,
    reply_domain: *const c_char,
    context: *mut c_void,
) {
    if error_code != 0 || context.is_null() {
        return;
    }
    if !crate::darwin_awdl::is_p2p_interface(interface_index) {
        return;
    }
    let collector = &*(context as *const Mutex<BrowseCollector>);
    let instance = cstr_to_string(service_name);
    let regtype = cstr_to_string(regtype);
    let domain = cstr_to_string(reply_domain);
    if instance.is_empty() {
        return;
    }

    let mut guard = collector.lock().unwrap_or_else(|e| e.into_inner());
    let key = format!("{instance}@{interface_index}");
    if flags & K_DNS_SERVICE_FLAGS_ADD == 0 {
        guard.peers.remove(&key);
        return;
    }
    if guard.resolve_keys_started.contains_key(&key) {
        return;
    }
    if guard.resolve_keys_started.len() >= MAX_BROWSE_SERVICES {
        return;
    }
    guard.resolve_keys_started.insert(key, ());
    guard.new_resolves.push(PendingResolve {
        instance,
        regtype,
        domain,
        interface_index,
    });
}

unsafe extern "C" fn on_resolve(
    _sd_ref: DNSServiceRef,
    _flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    _fullname: *const c_char,
    hosttarget: *const c_char,
    port_be: u16,
    txt_len: u16,
    txt_record: *const u8,
    context: *mut c_void,
) {
    if error_code != 0 || context.is_null() {
        return;
    }
    let ctx = &*(context as *const ResolveCtx);
    let host = cstr_to_string(hosttarget);
    if host.is_empty() {
        return;
    }
    let port = u16::from_be(port_be);
    let flags = parse_txt_flags(txt_len, txt_record);
    let iface = if interface_index != 0 {
        interface_index
    } else {
        ctx.interface_index
    };
    let mut guard = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
    if guard.new_addrs.len() >= MAX_BROWSE_SERVICES {
        return;
    }
    guard.new_addrs.push(PendingAddr {
        instance: ctx.instance.clone(),
        host,
        interface_index: iface,
        port,
        flags,
    });
}

unsafe extern "C" fn on_addrinfo(
    _sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    _hostname: *const c_char,
    address: *const libc::sockaddr,
    _ttl: u32,
    context: *mut c_void,
) {
    if error_code != 0 || context.is_null() || address.is_null() {
        return;
    }
    if flags & K_DNS_SERVICE_FLAGS_ADD == 0 {
        return;
    }
    if (*address).sa_family as i32 != libc::AF_INET6 {
        return;
    }
    let sin6 = std::ptr::read_unaligned(address.cast::<libc::sockaddr_in6>());
    let mut raw = sin6.sin6_addr.s6_addr;
    // Strip KAME embedded interface scope bytes (fe80:<scope>::...) if present.
    if raw[0] == 0xfe && (raw[1] & 0xc0) == 0x80 && (raw[2] != 0 || raw[3] != 0) {
        raw[2] = 0;
        raw[3] = 0;
    }
    let ip = Ipv6Addr::from(raw);
    let ctx = &*(context as *const AddrCtx);
    let scope_id = if sin6.sin6_scope_id != 0 {
        sin6.sin6_scope_id
    } else if interface_index != 0 {
        interface_index
    } else {
        ctx.interface_index
    };

    let mut guard = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
    if guard.peers.len() >= MAX_BROWSE_SERVICES && !guard.peers.contains_key(&ctx.key) {
        return;
    }
    guard.peers.insert(
        ctx.key.clone(),
        P2pPeer {
            instance: ctx.instance.clone(),
            host: ctx.host.trim_end_matches('.').to_string(),
            address: ip,
            scope_id,
            port: ctx.port,
            flags: ctx.flags,
            computer_name: None,
            model_name: None,
            direct: false,
        },
    );
}

/// Browses `_airdrop._tcp` across macOS Bonjour P2P/AWDL interfaces until `timeout`.
pub(crate) async fn browse_airdrop_p2p(timeout: Duration) -> Result<Vec<P2pPeer>, String> {
    tokio::task::spawn_blocking(move || browse_blocking(timeout))
        .await
        .map_err(|e| format!("bonjour P2P task join: {e}"))?
}

fn browse_blocking(timeout: Duration) -> Result<Vec<P2pPeer>, String> {
    let collector = Arc::new(Mutex::new(BrowseCollector::default()));
    let collector_raw = Arc::as_ptr(&collector) as *mut c_void;

    let regtype = CString::new("_airdrop._tcp").expect("static regtype");
    let mut browse_ref: DNSServiceRef = std::ptr::null_mut();
    let err = unsafe {
        DNSServiceBrowse(
            &mut browse_ref,
            P2P_FLAGS,
            K_DNS_SERVICE_INTERFACE_INDEX_ANY,
            regtype.as_ptr(),
            std::ptr::null(),
            on_browse,
            collector_raw,
        )
    };
    if err != 0 || browse_ref.is_null() {
        return Err(format!("DNSServiceBrowse failed with err={err}"));
    }
    let _browse_guard = ServiceGuard(browse_ref);

    // Keep child ServiceGuards before their Box contexts in drop order so every
    // DNSServiceRefDeallocate finishes before any context memory is released.
    let mut resolve_contexts: Vec<Box<ResolveCtx>> = Vec::new();
    let mut addr_contexts: Vec<Box<AddrCtx>> = Vec::new();
    let mut active_guards: Vec<ServiceGuard> = Vec::new();

    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let slice_ms = remaining.as_millis().clamp(1, 50) as i32;

        let mut pollfds = Vec::with_capacity(1 + active_guards.len());
        let mut refs = Vec::with_capacity(1 + active_guards.len());

        let browse_fd = unsafe { DNSServiceRefSockFD(browse_ref) };
        if browse_fd >= 0 {
            pollfds.push(libc::pollfd {
                fd: browse_fd,
                events: libc::POLLIN,
                revents: 0,
            });
            refs.push(browse_ref);
        }
        for g in &active_guards {
            let fd = unsafe { DNSServiceRefSockFD(g.0) };
            if fd >= 0 {
                pollfds.push(libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
                refs.push(g.0);
            }
        }

        if !pollfds.is_empty() {
            let ready = unsafe { libc::poll(pollfds.as_mut_ptr(), pollfds.len() as _, slice_ms) };
            if ready > 0 {
                for (pfd, sd_ref) in pollfds.iter().zip(refs.iter()) {
                    if pfd.revents & libc::POLLIN != 0 {
                        let _ = unsafe { DNSServiceProcessResult(*sd_ref) };
                    }
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }

        let (pending_resolves, pending_addrs) = {
            let mut guard = collector.lock().unwrap_or_else(|e| e.into_inner());
            (
                std::mem::take(&mut guard.new_resolves),
                std::mem::take(&mut guard.new_addrs),
            )
        };

        for pr in pending_resolves {
            let Ok(c_name) = CString::new(pr.instance.clone()) else {
                continue;
            };
            let Ok(c_reg) = CString::new(pr.regtype) else {
                continue;
            };
            let Ok(c_dom) = CString::new(pr.domain) else {
                continue;
            };
            let mut ctx = Box::new(ResolveCtx {
                shared: Arc::clone(&collector),
                instance: pr.instance,
                interface_index: pr.interface_index,
            });
            let ctx_ptr: *mut c_void = (&mut *ctx as *mut ResolveCtx).cast();
            let mut res_ref: DNSServiceRef = std::ptr::null_mut();
            let r_err = unsafe {
                DNSServiceResolve(
                    &mut res_ref,
                    P2P_FLAGS,
                    pr.interface_index,
                    c_name.as_ptr(),
                    c_reg.as_ptr(),
                    c_dom.as_ptr(),
                    on_resolve,
                    ctx_ptr,
                )
            };
            if r_err == 0 && !res_ref.is_null() {
                resolve_contexts.push(ctx);
                active_guards.push(ServiceGuard(res_ref));
            }
        }

        for pa in pending_addrs {
            let Ok(c_host) = CString::new(pa.host.clone()) else {
                continue;
            };
            let key = format!("{}@{}", pa.instance, pa.interface_index);
            let mut ctx = Box::new(AddrCtx {
                shared: Arc::clone(&collector),
                key,
                instance: pa.instance,
                host: pa.host,
                interface_index: pa.interface_index,
                port: pa.port,
                flags: pa.flags,
            });
            let ctx_ptr: *mut c_void = (&mut *ctx as *mut AddrCtx).cast();
            let mut addr_ref: DNSServiceRef = std::ptr::null_mut();
            let a_err = unsafe {
                DNSServiceGetAddrInfo(
                    &mut addr_ref,
                    P2P_FLAGS,
                    pa.interface_index,
                    K_DNS_SERVICE_PROTOCOL_IPV6,
                    c_host.as_ptr(),
                    on_addrinfo,
                    ctx_ptr,
                )
            };
            if a_err == 0 && !addr_ref.is_null() {
                addr_contexts.push(ctx);
                active_guards.push(ServiceGuard(addr_ref));
            }
        }
    }

    // Explicitly deallocate all child services before contexts drop.
    drop(active_guards);
    drop(addr_contexts);
    drop(resolve_contexts);

    let guard = collector.lock().unwrap_or_else(|e| e.into_inner());
    Ok(guard.peers.values().cloned().collect())
}

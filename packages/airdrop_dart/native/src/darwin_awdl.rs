//! Darwin (`macOS` / `iOS`) AWDL socket helpers.
//!
//! XNU rejects unentitled incoming connections on `IFF_AWDL` (`awdl0`) with
//! `ECONNREFUSED` and drops unentitled outbound connections unless `SO_RECV_ANYIF`
//! (`0x1104`) is set on the socket before `bind()` / `connect()`. Because the
//! upstream `owly-airdrop 0.1` crate calls `TcpListener::bind` and
//! `TcpStream::connect` directly, this helper inspects interface names and, for
//! `awdl*`/`llw*` scoped operations, terminates the `SO_RECV_ANYIF` socket in
//! `airdrop_cli` and relays over `::1`.

use std::collections::HashMap;
use std::ffi::CStr;
use std::io;
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6};
use std::os::fd::AsRawFd;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use owly_airdrop::driver::receiver::{Options as ReceiverOptions, Receiver, ReceiverEvent};
use owly_airdrop::driver::sender::{Event as SenderEvent, Payload, Sender};
use owly_airdrop::driver::tls::Identity;
use owly_airdrop::proto::sender::{Outcome, Receiver as DiscoverReceiver};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{mpsc, Semaphore};
use tokio::task::AbortHandle;

const SO_RECV_ANYIF: libc::c_int = 0x1104;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Returns `true` when `scope_id` resolves to an Apple peer-to-peer interface (`awdl*` or `llw*`).
pub(crate) fn is_p2p_interface(scope_id: u32) -> bool {
    if scope_id == 0 {
        return false;
    }
    let mut name = [0 as libc::c_char; libc::IF_NAMESIZE];
    let ptr = unsafe { libc::if_indextoname(scope_id, name.as_mut_ptr()) };
    if ptr.is_null() {
        return false;
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .is_ok_and(is_p2p_interface_name)
}

pub(crate) fn is_p2p_interface_name(name: &str) -> bool {
    name.starts_with("awdl") || name.starts_with("llw")
}

/// Sets Darwin's `SO_RECV_ANYIF` (`0x1104`) on `fd` so XNU permits AWDL traffic.
pub(crate) fn set_recv_anyif(fd: std::os::fd::RawFd) -> io::Result<()> {
    let enable: libc::c_int = 1;
    let rc = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            SO_RECV_ANYIF,
            (&enable as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Drops/aborts all tracked Tokio tasks when cancelled or dropped.
pub(crate) struct RelayGuard {
    handles: Arc<Mutex<Vec<AbortHandle>>>,
}

impl RelayGuard {
    fn new() -> Self {
        Self {
            handles: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn push(&self, handle: AbortHandle) {
        self.handles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(handle);
    }

    pub(crate) fn shutdown(&self) {
        let handles = std::mem::take(&mut *self.handles.lock().unwrap_or_else(|e| e.into_inner()));
        for h in handles {
            h.abort();
        }
    }
}

impl Drop for RelayGuard {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn connect_awdl(target: SocketAddrV6, timeout_dur: Duration) -> io::Result<TcpStream> {
    let sock = TcpSocket::new_v6()?;
    set_recv_anyif(sock.as_raw_fd())?;
    let stream = tokio::time::timeout(timeout_dur, sock.connect(SocketAddr::V6(target)))
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

async fn bind_loopback_proxy() -> io::Result<(TcpListener, SocketAddrV6)> {
    let listener = TcpListener::bind(SocketAddr::V6(SocketAddrV6::new(
        Ipv6Addr::LOCALHOST,
        0,
        0,
        0,
    )))
    .await?;
    let SocketAddr::V6(addr) = listener.local_addr()? else {
        return Err(io::Error::other("expected IPv6 loopback proxy address"));
    };
    Ok((listener, addr))
}

/// Runs `sender.discover(target)` over an `SO_RECV_ANYIF`-enabled AWDL socket.
pub(crate) async fn discover_p2p(
    sender: &Sender,
    target: SocketAddrV6,
    timeout_dur: Duration,
) -> io::Result<Option<DiscoverReceiver>> {
    if !is_p2p_interface(target.scope_id()) {
        return sender.discover(target).await;
    }

    // Dial first so real connection errors (e.g. ConnectionRefused/TimedOut)
    // surface directly rather than being masked as a local proxy drop.
    let mut remote = connect_awdl(target, timeout_dur.min(CONNECT_TIMEOUT)).await?;
    let (proxy, proxy_addr) = bind_loopback_proxy().await?;
    let relay = tokio::spawn(async move {
        if let Ok(Ok((mut local, _))) = tokio::time::timeout(CONNECT_TIMEOUT, proxy.accept()).await
        {
            let _ = local.set_nodelay(true);
            let _ = tokio::io::copy_bidirectional(&mut local, &mut remote).await;
        }
    });
    let _abort = AbortOnDrop(relay.abort_handle());
    sender.discover(proxy_addr).await
}

/// Runs `sender.send(...)` over an `SO_RECV_ANYIF`-enabled AWDL socket.
pub(crate) async fn send_p2p(
    sender: &Sender,
    target: SocketAddrV6,
    payload: &Payload,
    receiver_flags: u32,
    events: Option<mpsc::UnboundedSender<SenderEvent>>,
) -> io::Result<Outcome> {
    if !is_p2p_interface(target.scope_id()) {
        return sender.send(target, payload, receiver_flags, events).await;
    }

    let (proxy, proxy_addr) = bind_loopback_proxy().await?;
    let relay = tokio::spawn(async move {
        if let Ok((mut local, _)) = proxy.accept().await {
            let _ = local.set_nodelay(true);
            if let Ok(mut remote) = connect_awdl(target, CONNECT_TIMEOUT).await {
                let _ = tokio::io::copy_bidirectional(&mut local, &mut remote).await;
            }
        }
    });
    let _abort = AbortOnDrop(relay.abort_handle());
    sender
        .send(proxy_addr, payload, receiver_flags, events)
        .await
}

/// Binds an AWDL receiver using `SO_RECV_ANYIF` and forwards accepted streams into `Receiver`.
pub(crate) async fn bind_receiver_p2p(
    addr: SocketAddrV6,
    identity: &Identity,
    options: ReceiverOptions,
) -> io::Result<(
    Receiver,
    mpsc::Receiver<ReceiverEvent>,
    u16,
    Arc<Mutex<HashMap<u16, String>>>,
    Option<RelayGuard>,
)> {
    if !is_p2p_interface(addr.scope_id()) {
        let (receiver, rx) = Receiver::bind(addr, identity, options).await?;
        let port = receiver.local_addr()?.port();
        return Ok((
            receiver,
            rx,
            port,
            Arc::new(Mutex::new(HashMap::new())),
            None,
        ));
    }

    let sock = TcpSocket::new_v6()?;
    sock.set_reuseaddr(true)?;
    set_recv_anyif(sock.as_raw_fd())?;
    sock.bind(SocketAddr::V6(addr))?;
    let ext_listener = sock.listen(128)?;
    let external_port = ext_listener.local_addr()?.port();

    let max_permits = options.max_connections.clamp(1, 4);
    let (receiver, rx) = Receiver::bind(
        SocketAddrV6::new(Ipv6Addr::LOCALHOST, 0, 0, 0),
        identity,
        options,
    )
    .await?;
    let internal_addr = receiver.local_addr()?;

    let peer_map: Arc<Mutex<HashMap<u16, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let peer_map_bg = Arc::clone(&peer_map);
    let guard = RelayGuard::new();
    let guard_handles = Arc::clone(&guard.handles);
    let sem = Arc::new(Semaphore::new(max_permits));

    let accept_task = tokio::spawn(async move {
        loop {
            let permit = match Arc::clone(&sem).acquire_owned().await {
                Ok(p) => p,
                Err(_) => break,
            };
            let Ok((mut ext_stream, ext_peer)) = ext_listener.accept().await else {
                drop(permit);
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let _ = ext_stream.set_nodelay(true);
            let peer_map_conn = Arc::clone(&peer_map_bg);

            let conn_task = tokio::spawn(async move {
                let _permit = permit;
                let Ok(mut int_stream) = TcpStream::connect(internal_addr).await else {
                    return;
                };
                let _ = int_stream.set_nodelay(true);
                let proxy_port = int_stream.local_addr().ok().map(|a| a.port());
                if let Some(p) = proxy_port {
                    let mut m = peer_map_conn.lock().unwrap_or_else(|e| e.into_inner());
                    if m.len() >= 256 {
                        m.clear();
                    }
                    m.insert(p, ext_peer.to_string());
                }
                let _ = tokio::io::copy_bidirectional(&mut ext_stream, &mut int_stream).await;
            });
            let mut handles = guard_handles.lock().unwrap_or_else(|e| e.into_inner());
            handles.retain(|h| !h.is_finished());
            handles.push(conn_task.abort_handle());
        }
    });
    guard.push(accept_task.abort_handle());

    Ok((receiver, rx, external_port, peer_map, Some(guard)))
}

struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_p2p_interface_names() {
        assert!(is_p2p_interface_name("awdl0"));
        assert!(is_p2p_interface_name("llw0"));
        assert!(!is_p2p_interface_name("en0"));
        assert!(!is_p2p_interface_name("lo0"));
    }

    #[test]
    fn set_recv_anyif_works_on_ipv6_tcp_socket() {
        let sock = TcpSocket::new_v6().unwrap();
        set_recv_anyif(sock.as_raw_fd()).unwrap();
    }
}

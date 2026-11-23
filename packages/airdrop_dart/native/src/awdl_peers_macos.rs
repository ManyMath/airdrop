//! Reads native macOS AWDL peers from the IPv6 routing table.
//!
//! Current Apple receivers can be present on AWDL without publishing an
//! `_airdrop._tcp` instance that a third-party browser can resolve. macOS adds
//! those peers as link-layer host routes on `awdl0`; querying the public route
//! sysctl gives us their link-local IPv6 addresses without spawning `ndp` or
//! requiring a neighbor-cache entitlement (which is only needed for MACs).

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::net::Ipv6Addr;

const CTL_NET: libc::c_int = 4;
const AF_ROUTE: libc::c_int = 17;
const NET_RT_DUMP: libc::c_int = 1;
const RTM_VERSION: u8 = 5;
const RTF_HOST: libc::c_int = 0x4;
const RTF_LLINFO: libc::c_int = 0x400;
const RTAX_DST: libc::c_int = 0;

pub(crate) fn list_awdl_peer_addresses(scope_id: u32) -> Result<Vec<Ipv6Addr>, String> {
    let mut mib = [CTL_NET, AF_ROUTE, 0, libc::AF_INET6, NET_RT_DUMP, 0];

    // The routing table can grow between the sizing and data calls. Retry a
    // bounded number of times rather than accepting a truncated snapshot.
    for _ in 0..3 {
        let mut len = 0usize;
        let size_result = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                std::ptr::null_mut(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if size_result != 0 {
            return Err(format!(
                "route sysctl size: {}",
                std::io::Error::last_os_error()
            ));
        }

        let mut bytes = vec![0u8; len.saturating_add(1024)];
        let mut actual = bytes.len();
        let read_result = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                bytes.as_mut_ptr().cast::<c_void>(),
                &mut actual,
                std::ptr::null_mut(),
                0,
            )
        };
        if read_result == 0 {
            bytes.truncate(actual);
            return parse_route_dump(&bytes, scope_id);
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOMEM) {
            return Err(format!(
                "route sysctl read: {}",
                std::io::Error::last_os_error()
            ));
        }
    }

    Err("route table changed during three snapshot attempts".to_string())
}

fn parse_route_dump(bytes: &[u8], scope_id: u32) -> Result<Vec<Ipv6Addr>, String> {
    let header_len = size_of::<libc::rt_msghdr>();
    let mut found = BTreeSet::new();
    let mut offset = 0usize;

    while offset + header_len <= bytes.len() {
        let header = unsafe {
            std::ptr::read_unaligned(bytes.as_ptr().add(offset).cast::<libc::rt_msghdr>())
        };
        let message_len = usize::from(header.rtm_msglen);
        if message_len < header_len || offset + message_len > bytes.len() {
            return Err(format!("invalid route message length {message_len}"));
        }
        offset += message_len;

        if header.rtm_version != RTM_VERSION
            || u32::from(header.rtm_index) != scope_id
            || header.rtm_flags & (RTF_HOST | RTF_LLINFO) != (RTF_HOST | RTF_LLINFO)
            || header.rtm_addrs & (1 << RTAX_DST) == 0
        {
            continue;
        }

        let sockaddr_offset = offset - message_len + header_len;
        // sockaddr_in6 is 28 bytes on Darwin. Read only the stable ABI fields
        // needed here: length, family, and the 16-byte address at offset 8.
        if sockaddr_offset + 28 > offset {
            continue;
        }
        let sockaddr = &bytes[sockaddr_offset..sockaddr_offset + 28];
        if sockaddr[0] < 28 || i32::from(sockaddr[1]) != libc::AF_INET6 {
            continue;
        }
        let mut octets = [0u8; 16];
        octets.copy_from_slice(&sockaddr[8..24]);
        // Darwin may embed the interface index in bytes 2-3 of a link-local
        // address. SocketAddrV6 carries it separately, so normalize it away.
        if octets[0] == 0xfe && octets[1] & 0xc0 == 0x80 {
            octets[2] = 0;
            octets[3] = 0;
        }
        let address = Ipv6Addr::from(octets);
        if address.is_unicast_link_local() {
            found.insert(address);
        }
    }

    Ok(found.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route_message(scope_id: u16, address: [u8; 16], flags: libc::c_int) -> Vec<u8> {
        let header_len = size_of::<libc::rt_msghdr>();
        let message_len = header_len + 28;
        let mut bytes = vec![0u8; message_len];
        let mut header: libc::rt_msghdr = unsafe { std::mem::zeroed() };
        header.rtm_msglen = message_len as u16;
        header.rtm_version = RTM_VERSION;
        header.rtm_index = scope_id;
        header.rtm_flags = flags;
        header.rtm_addrs = 1 << RTAX_DST;
        unsafe {
            std::ptr::write_unaligned(bytes.as_mut_ptr().cast::<libc::rt_msghdr>(), header);
        }
        bytes[header_len] = 28;
        bytes[header_len + 1] = libc::AF_INET6 as u8;
        bytes[header_len + 8..header_len + 24].copy_from_slice(&address);
        bytes
    }

    #[test]
    fn parses_only_link_layer_host_routes_on_requested_interface() {
        let mut scoped = [0u8; 16];
        scoped[0..4].copy_from_slice(&[0xfe, 0x80, 0x00, 0x10]);
        scoped[15] = 1;
        let mut other = scoped;
        other[15] = 2;

        let mut dump = route_message(16, scoped, RTF_HOST | RTF_LLINFO);
        dump.extend(route_message(17, other, RTF_HOST | RTF_LLINFO));
        dump.extend(route_message(16, other, RTF_HOST));

        assert_eq!(
            parse_route_dump(&dump, 16).unwrap(),
            vec!["fe80::1".parse::<Ipv6Addr>().unwrap()]
        );
    }

    #[test]
    fn rejects_truncated_route_messages() {
        let mut dump = route_message(16, [0; 16], RTF_HOST | RTF_LLINFO);
        dump.truncate(dump.len() - 1);
        assert!(parse_route_dump(&dump, 16).is_err());
    }
}

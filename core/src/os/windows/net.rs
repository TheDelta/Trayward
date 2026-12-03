//! Listening on a TCP port that no other program can take over: Winsock lets a second
//! socket bind the same address and port with `SO_REUSEADDR` (and then take some of
//! its connections) unless the first one said `SO_EXCLUSIVEADDRUSE` before binding.
//! std's `TcpListener::bind` doesn't, so the socket is made here and handed to std.
//!
//! And the PC's own addresses, with what their network is to Windows (private, a
//! domain's, public): the adapters from `GetAdaptersAddresses`, the networks from the
//! Network List Manager (COM), matched by the adapter's id.

use crate::os::{LocalAddress, NetworkKind};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::os::windows::io::{FromRawSocket, RawSocket};
use std::sync::Once;
use windows::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, IN_ADDR, IN_ADDR_0, IN6_ADDR, IN6_ADDR_0, IPPROTO_TCP, SO_EXCLUSIVEADDRUSE, SOCK_STREAM,
    SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKET, SOL_SOCKET, WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED, WSADATA,
    WSAGetLastError, WSASocketW, WSAStartup, bind, closesocket, listen as wsa_listen, setsockopt,
};

/// How many connections may wait to be accepted (what std uses).
const BACKLOG: i32 = 128;

/// A listener on `addr` that no other socket can bind while it's open, whatever options
/// that one sets.
pub fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
    listen_with(addr, SO_EXCLUSIVEADDRUSE)
}

/// A listener on `addr`, with the socket option `option` (at the socket level) set to 1
/// before it's bound.
fn listen_with(addr: SocketAddr, option: i32) -> io::Result<TcpListener> {
    started();
    let family = if addr.is_ipv4() { AF_INET } else { AF_INET6 };
    // SAFETY: plain values; the socket made is owned by `Socket` until handed to std.
    let socket = unsafe {
        WSASocketW(
            i32::from(family.0),
            SOCK_STREAM.0,
            IPPROTO_TCP.0,
            None,
            0,
            WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
        )
    }
    .map_err(|_| last_error())?;
    let socket = Socket(socket);
    // SAFETY: an open socket and a live value passed with its length.
    if unsafe { setsockopt(socket.0, SOL_SOCKET, option, Some(&1i32.to_ne_bytes())) } != 0 {
        return Err(last_error());
    }
    let bound = match addr {
        SocketAddr::V4(v4) => {
            let sa = SOCKADDR_IN {
                sin_family: AF_INET,
                sin_port: v4.port().to_be(),
                sin_addr: IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes(v4.ip().octets()) } },
                ..Default::default()
            };
            // SAFETY: an open socket; the address is a live SOCKADDR_IN passed with its size.
            unsafe { bind(socket.0, (&raw const sa).cast::<SOCKADDR>(), size_of::<SOCKADDR_IN>() as i32) }
        }
        SocketAddr::V6(v6) => {
            let mut sa = SOCKADDR_IN6 {
                sin6_family: AF_INET6,
                sin6_port: v6.port().to_be(),
                sin6_flowinfo: v6.flowinfo(),
                sin6_addr: IN6_ADDR { u: IN6_ADDR_0 { Byte: v6.ip().octets() } },
                ..Default::default()
            };
            sa.Anonymous.sin6_scope_id = v6.scope_id();
            // SAFETY: an open socket; the address is a live SOCKADDR_IN6 passed with its size.
            unsafe { bind(socket.0, (&raw const sa).cast::<SOCKADDR>(), size_of::<SOCKADDR_IN6>() as i32) }
        }
    };
    if bound != 0 {
        return Err(last_error());
    }
    // SAFETY: an open, bound socket.
    if unsafe { wsa_listen(socket.0, BACKLOG) } != 0 {
        return Err(last_error());
    }
    let raw = socket.0.0 as RawSocket;
    std::mem::forget(socket);
    // SAFETY: a listening socket that nothing else owns: std's listener closes it.
    Ok(unsafe { TcpListener::from_raw_socket(raw) })
}

/// Winsock started for this process (std starts it only when it makes its first socket):
/// once, never cleaned up, as std does.
fn started() {
    static START: Once = Once::new();
    START.call_once(|| {
        let mut data = WSADATA::default();
        // SAFETY: an out-pointer to a live value; version 2.2.
        let _ = unsafe { WSAStartup(0x0202, &mut data) };
    });
}

/// Winsock's last error, as std's error (so `AddrInUse` is `AddrInUse`).
fn last_error() -> io::Error {
    // SAFETY: reads the calling thread's last Winsock error.
    io::Error::from_raw_os_error(unsafe { WSAGetLastError() }.0)
}

/// The unicast addresses of the adapters that are up (not the loopback's), each with
/// what its network is to Windows. Blocking (COM, the adapters' list): never on the UI
/// thread.
pub fn addresses() -> Vec<LocalAddress> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_FRIENDLY_NAME, GAA_FLAG_SKIP_MULTICAST,
        GetAdaptersAddresses, IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_UNSPEC, IpDadStatePreferred, IpSuffixOriginRandom};
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    let networks = networks();
    let flags =
        GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_SKIP_FRIENDLY_NAME;
    // u64s: the list's structs want 8-byte alignment. A few tries: adapters can come
    // between asking for the size and the list.
    let mut size = 16 * 1024u32;
    let mut buf: Vec<u64> = Vec::new();
    for _ in 0..4 {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer is `size` bytes (rounded up), aligned for the list's structs.
        let r = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC.0),
                flags,
                None,
                Some(buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
                &mut size,
            )
        };
        match r {
            0 => break,
            ERROR_BUFFER_OVERFLOW => buf.clear(),
            _ => return Vec::new(),
        }
    }
    if buf.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut adapter = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !adapter.is_null() {
        // SAFETY: the list Windows wrote into `buf`, which lives through the loop; each
        // `Next` is the next adapter in it, or null.
        let a = unsafe { &*adapter };
        adapter = a.Next;
        if a.OperStatus != IfOperStatusUp || a.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
            continue;
        }
        // SAFETY: the adapter's name, a NUL-terminated string in the list.
        let name = unsafe { a.AdapterName.to_string() }.unwrap_or_default();
        let id = windows::core::GUID::try_from(name.trim_matches(['{', '}'])).ok();
        let network = id.and_then(|id| networks.iter().find(|(n, _)| *n == id)).map_or(NetworkKind::Unknown, |n| n.1);
        let mut unicast = a.FirstUnicastAddress;
        while !unicast.is_null() {
            // SAFETY: an address of the adapter, in the same list.
            let u = unsafe { &*unicast };
            unicast = u.Next;
            // SAFETY: the socket address the entry points at, of the length it says.
            let Some(ip) = (unsafe { ip_of(u.Address.lpSockaddr, u.Address.iSockaddrLength) }) else { continue };
            out.push(LocalAddress {
                ip,
                network,
                temporary: u.SuffixOrigin == IpSuffixOriginRandom,
                preferred: u.DadState == IpDadStatePreferred,
            });
        }
    }
    out
}

/// The address in a socket address of `len` bytes at `sa`, if it's IPv4 or IPv6.
///
/// # Safety
/// `sa` is null or points at `len` readable bytes of a socket address.
unsafe fn ip_of(sa: *const SOCKADDR, len: i32) -> Option<IpAddr> {
    if sa.is_null() {
        return None;
    }
    // SAFETY: a socket address starts with its family (the caller's promise).
    let family = unsafe { (*sa).sa_family };
    if family == AF_INET && len as usize >= size_of::<SOCKADDR_IN>() {
        // SAFETY: an IPv4 socket address, as long as one.
        let v4 = unsafe { &*sa.cast::<SOCKADDR_IN>() };
        // SAFETY: every field of the union is the same four bytes.
        let bytes = unsafe { v4.sin_addr.S_un.S_addr }.to_ne_bytes();
        Some(IpAddr::V4(Ipv4Addr::from(bytes)))
    } else if family == AF_INET6 && len as usize >= size_of::<SOCKADDR_IN6>() {
        // SAFETY: an IPv6 socket address, as long as one.
        let v6 = unsafe { &*sa.cast::<SOCKADDR_IN6>() };
        // SAFETY: every field of the union is the same sixteen bytes.
        let bytes = unsafe { v6.sin6_addr.u.Byte };
        Some(IpAddr::V6(Ipv6Addr::from(bytes)))
    } else {
        None
    }
}

/// The networks Windows is connected to: each connection's adapter, and what its network
/// is. Nothing when the Network List Manager can't be asked.
fn networks() -> Vec<(windows::core::GUID, NetworkKind)> {
    use windows::Win32::Networking::NetworkListManager::{
        INetworkListManager, NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED, NLM_NETWORK_CATEGORY_PRIVATE,
        NLM_NETWORK_CATEGORY_PUBLIC, NetworkListManager,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    // SAFETY: COM for this thread for the time of the call (released after, if it was
    // started here); the objects are released when dropped, before that.
    unsafe {
        let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let found = (|| -> windows::core::Result<Vec<(windows::core::GUID, NetworkKind)>> {
            let list: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
            let connections = list.GetNetworkConnections()?;
            let mut out = Vec::new();
            // At most a few hundred: a list that never ends is no list.
            for _ in 0..256 {
                let mut next = [None];
                let mut fetched = 0u32;
                connections.Next(&mut next, Some(&mut fetched))?;
                let Some(connection) = next.into_iter().next().flatten().filter(|_| fetched == 1) else { break };
                let Ok(adapter) = connection.GetAdapterId() else { continue };
                let kind = match connection.GetNetwork().and_then(|n| n.GetCategory()) {
                    Ok(NLM_NETWORK_CATEGORY_PRIVATE) => NetworkKind::Private,
                    Ok(NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED) => NetworkKind::Domain,
                    Ok(NLM_NETWORK_CATEGORY_PUBLIC) => NetworkKind::Public,
                    _ => NetworkKind::Unknown,
                };
                out.push((adapter, kind));
            }
            Ok(out)
        })();
        if started {
            CoUninitialize();
        }
        found.unwrap_or_default()
    }
}

/// A socket closed when dropped.
struct Socket(SOCKET);

impl Drop for Socket {
    fn drop(&mut self) {
        // SAFETY: our own socket, closed exactly once.
        let _ = unsafe { closesocket(self.0) };
    }
}

/// For tests here and of the web companion's server.
#[cfg(test)]
pub(crate) mod testing {
    use std::net::{SocketAddr, TcpListener};
    use windows::Win32::Networking::WinSock::SO_REUSEADDR;

    /// A listener on `addr` with `SO_REUSEADDR`: what another program would do to take
    /// the port over.
    pub fn listen_reusing(addr: SocketAddr) -> std::io::Result<TcpListener> {
        super::listen_with(addr, SO_REUSEADDR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    fn taken(e: &io::Error) -> bool {
        // Windows says "in use" or "access denied" (WSAEACCES) for a port bound exclusively.
        e.kind() == io::ErrorKind::AddrInUse || e.raw_os_error() == Some(10013)
    }

    #[test]
    fn no_one_else_binds_its_port() {
        for addr in ["127.0.0.1:0", "[::1]:0"] {
            let listener = listen(addr.parse().unwrap()).unwrap();
            let bound = listener.local_addr().unwrap();
            // Plainly, or with SO_REUSEADDR: refused.
            let plain = TcpListener::bind(bound).unwrap_err();
            assert!(taken(&plain), "{plain:?}");
            let reusing = testing::listen_reusing(bound).unwrap_err();
            assert!(taken(&reusing), "{reusing:?}");
            // It works as std's listener.
            let mut client = TcpStream::connect(bound).unwrap();
            let (mut server, _) = listener.accept().unwrap();
            client.write_all(b"hi").unwrap();
            let mut got = [0u8; 2];
            server.read_exact(&mut got).unwrap();
            assert_eq!(&got, b"hi");
            // Closed: free again.
            drop((listener, server));
            drop(listen(bound).unwrap());
        }
        // An option Winsock doesn't know: no socket.
        assert!(listen_with("127.0.0.1:0".parse().unwrap(), 0x7fff_0000).is_err());
    }
}

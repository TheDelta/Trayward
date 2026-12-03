//! Listening on a TCP port that no other program can take over: Winsock lets a second
//! socket bind the same address and port with `SO_REUSEADDR` (and then take some of
//! its connections) unless the first one said `SO_EXCLUSIVEADDRUSE` before binding.
//! std's `TcpListener::bind` doesn't, so the socket is made here and handed to std.

use std::io;
use std::net::{SocketAddr, TcpListener};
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

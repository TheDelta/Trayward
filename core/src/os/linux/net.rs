//! The PC's addresses, and listening on a TCP port (std's listener: on Linux a port another
//! socket listens on can't be bound again unless both say `SO_REUSEPORT`).
//!
//! Linux has no setting like Windows' "private" or "public" network: an address in a local
//! range (`web::local_range`: 10/8, 172.16/12, 192.168/16, fd00::/8, link-local) on a real
//! interface (Ethernet, Wi-Fi) counts as one on a private network. Container and VM bridges,
//! VPN tunnels and the loopback are left out: no phone is there.

use crate::os::{LocalAddress, NetworkKind};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};

pub fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
    TcpListener::bind(addr)
}

/// Interfaces no phone is on: containers' and VMs' bridges and their ends, VPN tunnels.
fn virtual_interface(name: &str) -> bool {
    const PREFIXES: [&str; 26] = [
        // Containers and their bridges.
        "docker",
        "br-",
        "veth",
        "podman",
        "cni",
        "flannel",
        "lxcbr",
        "lxdbr",
        "incusbr",
        "cilium",
        "kube",
        // Virtual machines.
        "virbr",
        "vboxnet",
        "vmnet",
        // VPNs and tunnels.
        "tun",
        "tap",
        "wg",
        "tailscale",
        "zt",
        "ppp",
        "cscotun",
        "gpd",
        "nordlynx",
        "proton",
        "ipsec",
        "utun",
    ];
    name == "lo" || name.eq_ignore_ascii_case("CloudflareWARP") || PREFIXES.iter().any(|p| name.starts_with(p))
}

/// What an address on interface `name` is to the web companion.
fn classify(name: &str, ip: IpAddr) -> Option<LocalAddress> {
    if virtual_interface(name) || ip.is_loopback() || ip.is_unspecified() {
        return None;
    }
    let network = if crate::web::local_range(ip) { NetworkKind::Private } else { NetworkKind::Public };
    Some(LocalAddress { ip, network, temporary: false, preferred: true })
}

/// The addresses of the interfaces that are up (`getifaddrs`).
pub fn addresses() -> Vec<LocalAddress> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list` with a list it allocated, freed once below.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut at = list;
    // SAFETY: each node and the strings and addresses it points to stay valid until
    // freeifaddrs; an address is read as the structure its family says it is.
    unsafe {
        while let Some(node) = at.as_ref() {
            at = node.ifa_next;
            let up = node.ifa_flags & (libc::IFF_UP as u32) != 0;
            // An interface without an address (or a name) has nothing to listen on.
            let Some(addr) = node.ifa_addr.as_ref().filter(|_| up && !node.ifa_name.is_null()) else { continue };
            let name = std::ffi::CStr::from_ptr(node.ifa_name).to_string_lossy();
            let ip = match i32::from(addr.sa_family) {
                libc::AF_INET => {
                    let Some(a) = node.ifa_addr.cast::<libc::sockaddr_in>().as_ref() else { continue };
                    IpAddr::V4(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)))
                }
                libc::AF_INET6 => {
                    let Some(a) = node.ifa_addr.cast::<libc::sockaddr_in6>().as_ref() else { continue };
                    IpAddr::V6(Ipv6Addr::from(a.sin6_addr.s6_addr))
                }
                _ => continue,
            };
            out.extend(classify(&name, ip));
        }
        libc::freeifaddrs(list);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn a_local_address_on_a_real_interface_is_private() {
        let at = |name, text| classify(name, ip(text)).map(|a| a.network);
        assert_eq!(at("wlp2s0", "192.168.1.20"), Some(NetworkKind::Private));
        assert_eq!(at("enp3s0", "fd00::5"), Some(NetworkKind::Private));
        assert_eq!(at("eth0", "203.0.113.7"), Some(NetworkKind::Public));
        // No phone is on these.
        assert_eq!(at("docker0", "172.17.0.1"), None);
        assert_eq!(at("virbr0", "192.168.122.1"), None);
        assert_eq!(at("wg0", "10.8.0.2"), None);
        assert_eq!(at("vboxnet0", "192.168.56.1"), None);
        assert_eq!(at("cscotun0", "10.20.0.7"), None);
        assert_eq!(at("nordlynx", "10.5.0.2"), None);
        assert_eq!(at("lo", "127.0.0.1"), None);
        assert_eq!(at("eth0", "::1"), None);
    }

    #[test]
    fn reads_the_pcs_addresses() {
        // Whatever this PC has: none from the loopback.
        assert!(addresses().iter().all(|a| !a.ip.is_loopback()));
    }
}

//! The PC's addresses, and listening on a TCP port (std's listener: on Linux a port another
//! socket listens on can't be bound again unless both say `SO_REUSEPORT`).
//!
//! Linux has no setting like Windows' "private" or "public" network: an address in a local
//! range (`web::local_range`: 10/8, 172.16/12, 192.168/16, fc00::/7; link-local ones are never
//! listened on) on a real interface counts as one on a private network. An interface is real when
//! the kernel says so: an Ethernet-type device (Ethernet, Wi-Fi, USB tethering) that is hardware,
//! or a bridge that has such a device. Container and VM bridges, VPN tunnels, point-to-point links
//! and the loopback are left out, whatever their name: no phone is there. A list of names known
//! to be virtual is checked too, for a tunnel that looks like Ethernet. IPv6 addresses carry
//! their flags (`/proc/net/if_inet6`): a temporary one, made up for privacy, and one that's
//! deprecated or still being checked, aren't listened on.

use crate::os::{LocalAddress, NetworkKind};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::path::Path;

pub fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
    TcpListener::bind(addr)
}

/// Where the kernel describes the network interfaces.
const SYS_NET: &str = "/sys/class/net";
/// The kernel's IPv6 addresses with their flags.
const IF_INET6: &str = "/proc/net/if_inet6";

/// The kernel's type of an Ethernet-like interface (`ARPHRD_ETHER`): Ethernet, Wi-Fi, a bridge.
/// Tunnels, WireGuard, PPP and mobile broadband in raw IP mode have other types.
const ETHER: &str = "1";

/// An IPv6 address made up for privacy (`IFA_F_TEMPORARY`).
const TEMPORARY: u32 = 0x01;
/// Not to be used: still being checked as unique (`IFA_F_TENTATIVE`), found twice on the network
/// (`IFA_F_DADFAILED`) or on its way out (`IFA_F_DEPRECATED`).
const NOT_PREFERRED: u32 = 0x40 | 0x08 | 0x20;

/// Interfaces no phone is on, by name: containers' and VMs' bridges and their ends, VPN tunnels.
/// A second check after the kernel's word ([`real_interface`]), for those that look like Ethernet.
fn virtual_interface(name: &str) -> bool {
    const PREFIXES: [&str; 37] = [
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
        "ve-",
        "vb-",
        "waydroid",
        // Virtual machines.
        "virbr",
        "vboxnet",
        "vmnet",
        "mpqemubr",
        // VPNs, tunnels, mobile broadband.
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
        "vpn",
        "nebula",
        "xfrm",
        "wwan",
        "gre",
        "sit",
        "ip6tnl",
    ];
    name == "lo" || name.eq_ignore_ascii_case("CloudflareWARP") || PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Whether interface `name` is real, as the kernel describes it under `sys` (`/sys/class/net`): of
/// the Ethernet type, and hardware (a `device` of its own), or a bridge, a VLAN or a bond over one
/// that is (`eno1.10`, `bond0`, a bridge over a bond).
fn real_interface(sys: &Path, name: &str) -> bool {
    real_within(sys, name, 4)
}

/// [`real_interface`], over at most `depth` others.
fn real_within(sys: &Path, name: &str, depth: u8) -> bool {
    // A name from the kernel has no '/'; one that had could read elsewhere.
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return false;
    }
    let at = sys.join(name);
    let ether = |at: &Path| std::fs::read_to_string(at.join("type")).is_ok_and(|t| t.trim() == ETHER);
    if !ether(&at) {
        return false;
    }
    if at.join("device").exists() {
        return true;
    }
    let Some(depth) = depth.checked_sub(1) else { return false };
    // A bridge the PC's own Ethernet is in (its address is the bridge's, then).
    let real = |under: &str| real_within(sys, under, depth);
    let entries = |at: &Path| {
        let names =
            std::fs::read_dir(at).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
        names.collect::<Vec<_>>()
    };
    if entries(&at.join("brif")).iter().any(|port| real(port)) {
        return true;
    }
    // A VLAN or a bond says so itself (a VPN's or a container's overlay has something under it too).
    let kind = std::fs::read_to_string(at.join("uevent")).unwrap_or_default();
    kind.lines().any(|l| matches!(l, "DEVTYPE=vlan" | "DEVTYPE=bond"))
        && entries(&at).iter().filter_map(|e| e.strip_prefix("lower_")).any(real)
}

/// One line of `/proc/net/if_inet6`: the address, its interface's name and its flags.
#[derive(Debug, PartialEq, Eq)]
pub struct Inet6 {
    pub ip: Ipv6Addr,
    pub interface: String,
    pub flags: u32,
}

/// `/proc/net/if_inet6`'s lines: the address as 32 hex digits, the interface's index, the prefix's
/// length, the scope and the flags in hex, and the interface's name. A line not read so is passed
/// over.
pub fn parse_if_inet6(text: &str) -> Vec<Inet6> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [hex, _, _, _, flags, interface] = fields.as_slice() else { return None };
            let ip = u128::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 32).map(Ipv6Addr::from)?;
            let flags = u32::from_str_radix(flags, 16).ok()?;
            Some(Inet6 { ip, interface: interface.to_string(), flags })
        })
        .collect()
}

/// What an address on interface `name` is to the web companion; `real` says whether the kernel
/// calls the interface real, `flags` an IPv6 address's (0 for IPv4).
fn classify(name: &str, real: bool, ip: IpAddr, flags: u32) -> Option<LocalAddress> {
    // (`br-…` is a container's bridge, unless a real port is in it, as in `br-lan`: the kernel says.)
    if !real || (virtual_interface(name) && !name.starts_with("br-")) || ip.is_loopback() || ip.is_unspecified() {
        return None;
    }
    let network = if crate::web::local_range(ip) { NetworkKind::Private } else { NetworkKind::Public };
    Some(LocalAddress { ip, network, temporary: flags & TEMPORARY != 0, preferred: flags & NOT_PREFERRED == 0 })
}

/// The addresses of the interfaces that are up (`getifaddrs`), but for point-to-point links.
pub fn addresses() -> Vec<LocalAddress> {
    let inet6 = std::fs::read_to_string(IF_INET6).map(|t| parse_if_inet6(&t)).unwrap_or_default();
    // An IPv6 address the kernel doesn't list with its flags: not known to be usable.
    let flags_of = |name: &str, ip: Ipv6Addr| {
        inet6.iter().find(|a| a.ip == ip && a.interface == name).map_or(NOT_PREFERRED, |a| a.flags)
    };
    let mut out = Vec::new();
    for (name, ip) in up_addresses() {
        let flags = match ip {
            IpAddr::V4(_) => 0,
            IpAddr::V6(v6) => flags_of(&name, v6),
        };
        out.extend(classify(&name, real_interface(Path::new(SYS_NET), &name), ip, flags));
    }
    out
}

/// Each address of an interface that is up and isn't a point-to-point link, with the interface's
/// name.
fn up_addresses() -> Vec<(String, IpAddr)> {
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
            let point_to_point = node.ifa_flags & (libc::IFF_POINTOPOINT as u32) != 0;
            // An interface without an address (or a name) has nothing to listen on.
            let Some(addr) = node.ifa_addr.as_ref().filter(|_| up && !point_to_point && !node.ifa_name.is_null())
            else {
                continue;
            };
            let name = std::ffi::CStr::from_ptr(node.ifa_name).to_string_lossy().into_owned();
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
            out.push((name, ip));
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
        let at = |name, text| classify(name, true, ip(text), 0).map(|a| a.network);
        assert_eq!(at("wlp2s0", "192.168.1.20"), Some(NetworkKind::Private));
        assert_eq!(at("enp3s0", "fd00::5"), Some(NetworkKind::Private));
        assert_eq!(at("eth0", "203.0.113.7"), Some(NetworkKind::Public));
        // No phone is on these, even when they look like Ethernet.
        assert_eq!(at("docker0", "172.17.0.1"), None);
        assert_eq!(at("virbr0", "192.168.122.1"), None);
        assert_eq!(at("wg0", "10.8.0.2"), None);
        assert_eq!(at("vboxnet0", "192.168.56.1"), None);
        assert_eq!(at("cscotun0", "10.20.0.7"), None);
        assert_eq!(at("nordlynx", "10.5.0.2"), None);
        assert_eq!(at("vpn0", "10.1.0.2"), None);
        assert_eq!(at("wwan0", "10.64.3.9"), None);
        assert_eq!(at("waydroid0", "192.168.240.1"), None);
        assert_eq!(at("lo", "127.0.0.1"), None);
        assert_eq!(at("eth0", "::1"), None);
        // Whatever its name, an interface the kernel doesn't call real (a tunnel called "home").
        assert_eq!(classify("home", false, ip("10.8.0.2"), 0), None);
    }

    #[test]
    fn an_ipv6_address_says_whether_it_is_made_up_or_usable() {
        let of = |flags| classify("wlp2s0", true, ip("fd00::5"), flags).map(|a| (a.temporary, a.preferred));
        assert_eq!(of(0x80), Some((false, true)));
        assert_eq!(of(0x01), Some((true, true)));
        assert_eq!(of(0x20), Some((false, false)));
        assert_eq!(of(0x40), Some((false, false)));
        assert_eq!(of(0x08), Some((false, false)));
    }

    #[test]
    fn reads_the_kernels_ipv6_addresses_with_their_flags() {
        let text = "fd000000000000000000000000000005 02 40 00 80 wlp2s0\n\
                    fd00000000000000a1b2c3d4e5f60718 02 40 00 01 wlp2s0\n\
                    fe800000000000000000000000000001 02 40 20 c0 wlp2s0\n\
                    00000000000000000000000000000001 01 80 10 80       lo\n\
                    not a line\n\
                    fd0000000000000000000000000005 02 40 00 80 short\n\
                    fd000000000000000000000000000005 02 40 00 zz wlp2s0\n";
        let read = parse_if_inet6(text);
        assert_eq!(read.len(), 4);
        assert_eq!(read[0], Inet6 { ip: "fd00::5".parse().unwrap(), interface: "wlp2s0".into(), flags: 0x80 });
        assert_eq!(read[1].flags, 0x01);
        assert_eq!((read[2].ip, read[2].flags), ("fe80::1".parse().unwrap(), 0xc0));
        assert_eq!((read[3].ip, read[3].interface.as_str()), (Ipv6Addr::LOCALHOST, "lo"));
        assert!(parse_if_inet6("").is_empty());
    }

    #[test]
    fn an_interface_is_real_when_the_kernel_says_it_is_hardware() {
        let sys = std::env::temp_dir().join(format!("trayward-sys-net-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&sys);
        let make = |name: &str, kind: &str, device: bool| {
            let at = sys.join(name);
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join("type"), format!("{kind}\n")).unwrap();
            if device {
                std::fs::create_dir_all(at.join("device")).unwrap();
            }
        };
        make("enp3s0", "1", true);
        make("wlp2s0", "1", true);
        make("home", "65534", false); // WireGuard
        make("tun0", "65534", false);
        make("ppp0", "512", false);
        make("docker0", "1", false); // a container bridge, no hardware port
        make("br0", "1", false); // a bridge holding the PC's Ethernet
        make("eno1", "1", true);
        make("veth1", "1", false);
        std::fs::create_dir_all(sys.join("br0/brif/eno1")).unwrap();
        std::fs::create_dir_all(sys.join("docker0/brif/veth1")).unwrap();
        // A VLAN, a bond, and a bridge over it; a VLAN over a container's bridge; an overlay.
        let over = |name: &str, kind: &str, under: &str| {
            make(name, "1", false);
            std::fs::write(sys.join(name).join("uevent"), format!("DEVTYPE={kind}\nINTERFACE={name}\n")).unwrap();
            std::fs::create_dir_all(sys.join(name).join(format!("lower_{under}"))).unwrap();
        };
        over("eno1.10", "vlan", "eno1");
        over("bond0", "bond", "enp3s0");
        over("docker0.5", "vlan", "docker0");
        over("overlay", "vxlan", "eno1");
        over("loop", "vlan", "loop");
        make("br-lan", "1", false);
        std::fs::create_dir_all(sys.join("br-lan/brif/bond0")).unwrap();
        make("br-0a1b2c", "1", false);
        std::fs::create_dir_all(sys.join("br-0a1b2c/brif/veth1")).unwrap();
        for (name, real) in [
            ("enp3s0", true),
            ("wlp2s0", true),
            ("br0", true),
            ("eno1.10", true),
            ("bond0", true),
            ("br-lan", true),
            ("docker0.5", false),
            ("br-0a1b2c", false),
            ("overlay", false),
            ("loop", false),
            ("home", false),
            ("tun0", false),
            ("ppp0", false),
            ("docker0", false),
            ("missing", false),
            ("", false),
            ("../enp3s0", false),
            ("..", false),
        ] {
            assert_eq!(real_interface(&sys, name), real, "{name}");
        }
        let _ = std::fs::remove_dir_all(&sys);
    }

    #[test]
    fn reads_the_pcs_addresses() {
        // Whatever this PC has: none from the loopback.
        assert!(addresses().iter().all(|a| !a.ip.is_loopback()));
    }
}

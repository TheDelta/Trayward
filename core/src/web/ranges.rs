//! The address ranges of local networks, the only ones the web companion has to do with:
//! it listens only on the PC's addresses in them ([`super::companion::networks`]) and
//! takes connections only from them ([`super::server`]). IPv4's private ranges (RFC 1918)
//! and IPv6's unique local addresses (RFC 4193); never a global address, not even on a
//! network Windows calls private (IPv6 from the internet, a VPN's or a company's network).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The local ranges, each a network and its prefix length: `10/8`, `172.16/12`,
/// `192.168/16` and `fc00::/7`.
pub const LOCAL_RANGES: [(IpAddr, u8); 4] = [
    (IpAddr::V4(Ipv4Addr::new(10, 0, 0, 0)), 8),
    (IpAddr::V4(Ipv4Addr::new(172, 16, 0, 0)), 12),
    (IpAddr::V4(Ipv4Addr::new(192, 168, 0, 0)), 16),
    (IpAddr::V6(Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0)), 7),
];

/// Whether `ip` is in one of the [`LOCAL_RANGES`]. An IPv4 address in IPv6
/// (`::ffff:192.168.1.20`) counts as its IPv4 one.
pub fn local_range(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    LOCAL_RANGES.iter().any(|&(net, len)| within(ip, net, len))
}

/// Whether `ip` is in the network `net` with the prefix length `len`.
pub(crate) fn within(ip: IpAddr, net: IpAddr, len: u8) -> bool {
    let (ip, net, bits) = match (ip, net) {
        (IpAddr::V4(ip), IpAddr::V4(net)) => (u128::from(u32::from(ip)), u128::from(u32::from(net)), 32),
        (IpAddr::V6(ip), IpAddr::V6(net)) => (u128::from(ip), u128::from(net), 128),
        _ => return false,
    };
    // The bits after the prefix don't count (all of them for a prefix of 0).
    (ip ^ net).checked_shr(bits - u32::from(len).min(bits)).unwrap_or(0) == 0
}

/// Who a connection is from, to count them: an IPv4 address as it is (also one in IPv6),
/// an IPv6 one by its `/64`, as a device makes up as many addresses in it as it likes.
pub fn peer(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let mut octets = v6.octets();
            octets.iter_mut().skip(8).for_each(|b| *b = 0);
            IpAddr::from(octets)
        }
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn only_local_ranges() {
        for local in [
            "10.0.0.1",
            "10.255.255.255",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.0.1",
            "192.168.255.255",
            "fc00::1",
            "fd12:3456:789a::5",
            "fd00:ffff::1",
            "::ffff:192.168.1.20",
        ] {
            assert!(local_range(ip(local)), "{local}");
        }
        for other in [
            "9.255.255.255",
            "11.0.0.1",
            "172.15.255.255",
            "172.32.0.1",
            "192.167.1.1",
            "192.169.0.1",
            "100.64.1.2",
            "169.254.1.1",
            "127.0.0.1",
            "8.8.8.8",
            "0.0.0.0",
            "2001:db8::5",
            "2a01:4f8::1",
            "fe80::1",
            "fb00::1",
            "fe00::1",
            "::1",
            "::",
            "::ffff:8.8.8.8",
            // IPv4 compatible (deprecated): not an IPv4 address.
            "::192.168.1.20",
        ] {
            assert!(!local_range(ip(other)), "{other}");
        }
        assert!(within(ip("1.2.3.4"), ip("0.0.0.0"), 0) && within(ip("::1"), ip("::"), 0));
        assert!(within(ip("1.2.3.4"), ip("1.2.3.4"), 32) && !within(ip("1.2.3.5"), ip("1.2.3.4"), 32));
        assert!(!within(ip("10.0.0.1"), ip("fc00::"), 7));
    }

    #[test]
    fn counts_ipv6_by_its_64() {
        assert_eq!(peer(ip("192.168.1.30")), ip("192.168.1.30"));
        assert_eq!(peer(ip("::ffff:192.168.1.30")), ip("192.168.1.30"));
        assert_eq!(peer(ip("fd00:1:2:3:aaaa:bbbb:cccc:dddd")), ip("fd00:1:2:3::"));
        assert_eq!(peer(ip("fd00:1:2:3::1")), peer(ip("fd00:1:2:3::2")));
        assert_ne!(peer(ip("fd00:1:2:3::1")), peer(ip("fd00:1:2:4::1")));
    }
}

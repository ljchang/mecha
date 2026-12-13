//! The addresses a fetch made on someone else's say-so must never reach.
//!
//! One list, taken by every process that resolves a name a stranger had a
//! hand in and then connects to it: `http_fetch` in `mecha-core`, the
//! picture fetch of the mail renderer in `mecha-mail`, and the vault
//! (docs/VAULT-DESIGN.md §3). Until this crate there were two copies and
//! they disagreed: the renderer's refused a multicast address and an IPv4
//! address inside the NAT64 prefix, and `http_fetch`'s did not. The list
//! here is the wider of the two, so nothing either refused is let through.
//!
//! The crate depends on nothing, this workspace's crates included. That
//! is what lets a process that must not link the agent use the same list
//! as the agent.
//!
//! What it does not do: resolve a name, or pin a connection to the
//! addresses that were vetted. A caller that checks and then lets its
//! client resolve again has checked nothing, and each caller here does
//! its own pinning.

use std::net::{IpAddr, Ipv4Addr};

/// True for an address on this machine, on a network only this machine's
/// side can see, or with no single host behind it.
///
/// An IPv4 address wearing IPv6 is checked as the IPv4 address it is:
/// mapped (`::ffff:a.b.c.d`), behind the well-known NAT64 prefix
/// (`64:ff9b::/96`, RFC 6052), and behind the first `/96` of the prefix
/// set aside for a network's own translator (`64:ff9b:1::/96`, RFC 8215).
///
/// **The limit, so it is known and not found:** a network may run its
/// translator on any other prefix, of its own or elsewhere in
/// `64:ff9b:1::/48`, and may embed the IPv4 address at another offset.
/// Nothing in an address says so, and on such a network an internal IPv4
/// address behind that prefix reads here as public.
pub fn is_internal(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                // 169.254.0.0/16, which includes the cloud metadata endpoint.
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                // 100.64.0.0/10, carrier-grade NAT and tailnets.
                || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]))
                // 0.0.0.0/8
                || v4.octets()[0] == 0
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // fc00::/7 unique-local, fe80::/10 link-local.
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_internal(&IpAddr::V4(v4)))
                || (matches!(v6.segments()[..6], [0x64, 0xff9b, 0 | 1, 0, 0, 0])
                    && is_internal(&IpAddr::V4(Ipv4Addr::new(
                        (v6.segments()[6] >> 8) as u8,
                        v6.segments()[6] as u8,
                        (v6.segments()[7] >> 8) as u8,
                        v6.segments()[7] as u8,
                    ))))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn internal(s: &str) -> bool {
        is_internal(&s.parse().unwrap())
    }

    /// Every address either earlier copy refused, however it is spelled.
    #[test]
    fn an_address_on_this_machine_or_its_network_is_internal() {
        for inside in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.9",
            "192.168.1.1",
            "169.254.169.254",
            "100.100.100.100",
            "0.0.0.0",
            "0.1.2.3",
            "255.255.255.255",
            "192.0.2.7",
            "::1",
            "::",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "::ffff:127.0.0.1",
        ] {
            assert!(internal(inside), "{inside}");
        }
    }

    /// The cases `http_fetch`'s own copy let through, which are the ones a
    /// merge that took the narrower list would lose again.
    #[test]
    fn multicast_and_an_internal_address_behind_nat64_are_internal() {
        for inside in [
            "224.0.0.1",
            "239.255.255.250",
            "ff02::1",
            "ff05::2",
            // 10.0.0.1, 127.0.0.1 and the metadata address, behind NAT64.
            "64:ff9b::a00:1",
            "64:ff9b::7f00:1",
            "64:ff9b::a9fe:a9fe",
            // The same behind a network's own translator (RFC 8215).
            "64:ff9b:1::a00:1",
            "64:ff9b:1::a9fe:a9fe",
        ] {
            assert!(internal(inside), "{inside}");
        }
    }

    /// A public address is not refused for the clothes it wears: the
    /// NAT64 prefix in front of a public IPv4 address is still public.
    #[test]
    fn a_public_address_is_not_internal() {
        for outside in [
            "93.184.216.34",
            "100.63.255.255",
            "100.128.0.1",
            "2606:2800:220:1:248:1893:25c8:1946",
            "64:ff9b::5db8:d822",
            "64:ff9b:1::5db8:d822",
            "::ffff:93.184.216.34",
        ] {
            assert!(!internal(outside), "{outside}");
        }
    }

    /// The two prefixes are each a `/96` and nothing wider: an address
    /// that only starts the same way is judged as the IPv6 address it is.
    /// The first of these is the known limit the function's own words
    /// name, pinned here so that widening it is a decision.
    #[test]
    fn only_a_whole_nat64_prefix_unwraps() {
        assert!(!internal("64:ff9b:2::a00:1"));
        assert!(!internal("64:ff9b:0:0:0:1:a00:1"));
        assert!(!internal("64:ff9b:1:0:0:1:a00:1"));
    }
}

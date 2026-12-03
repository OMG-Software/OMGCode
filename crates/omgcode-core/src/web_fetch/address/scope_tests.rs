//! The address scope a self-hosted review host uses (ADR-0143): private
//! ranges are allowed in addition to global ones, and nothing else is.

use super::*;

fn ip(text: &str) -> IpAddr {
    text.parse().expect("IP literal")
}

fn socket(text: &str) -> SocketAddr {
    SocketAddr::new(ip(text), 443)
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(future)
}

/// First and last address of each private range, written out by hand.
const PRIVATE: [(&str, &str); 5] = [
    ("10.0.0.0", "10.255.255.255"),
    ("100.64.0.0", "100.127.255.255"),
    ("172.16.0.0", "172.31.255.255"),
    ("192.168.0.0", "192.168.255.255"),
    ("fc00::", "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
];

/// Addresses no scope accepts: loopback, link-local (including the cloud
/// metadata address), unspecified, multicast, broadcast, reserved,
/// documentation, benchmarking, and IPv6 forms that embed an IPv4 address.
const NEVER: [&str; 36] = [
    "127.0.0.1",
    "127.255.255.255",
    "169.254.0.0",
    "169.254.169.254",
    "169.254.255.255",
    "0.0.0.0",
    "0.255.255.255",
    "224.0.0.1",
    "239.255.255.255",
    "240.0.0.1",
    "255.255.255.255",
    "192.0.0.1",
    "192.0.2.1",
    "192.88.99.1",
    "198.18.0.1",
    "198.19.255.255",
    "198.51.100.1",
    "203.0.113.1",
    "::",
    "::1",
    "fe80::1",
    "febf:ffff::1",
    "fec0::1",
    "ff02::1",
    "2001:db8::1",
    "3fff::1",
    "2002::1",
    "64:ff9b::7f00:1",
    "::ffff:127.0.0.1",
    "::ffff:10.0.0.1",
    "::ffff:169.254.169.254",
    "::127.0.0.1",
    "5f00::1",
    "fe80::fc00:1",
    "1::1",
    "8000::1",
];

#[test]
fn the_global_scope_refuses_every_private_range() {
    for (first, last) in PRIVATE {
        for text in [first, last] {
            assert!(!AddressScope::Global.allows(ip(text)), "{text}");
        }
    }
}

#[test]
fn the_private_scope_allows_each_private_range_at_its_edges() {
    for (first, last) in PRIVATE {
        for text in [first, last] {
            assert!(AddressScope::GlobalOrPrivate.allows(ip(text)), "{text}");
        }
    }
    for text in [
        "10.1.2.3",
        "172.20.0.9",
        "192.168.1.1",
        "100.100.0.1",
        "fd12:3456::1",
    ] {
        assert!(AddressScope::GlobalOrPrivate.allows(ip(text)), "{text}");
    }
}

#[test]
fn the_private_scope_allows_global_addresses_too() {
    for text in [
        "8.8.8.8",
        "93.184.216.34",
        "2606:4700::1111",
        "2a00:1450::1",
    ] {
        assert!(AddressScope::GlobalOrPrivate.allows(ip(text)), "{text}");
        assert!(AddressScope::Global.allows(ip(text)), "{text}");
    }
}

#[test]
fn addresses_just_outside_a_private_range_follow_the_global_rule() {
    // The neighbours of each private range are global, so both scopes allow them.
    for text in [
        "9.255.255.255",
        "11.0.0.0",
        "100.63.255.255",
        "100.128.0.0",
        "172.15.255.255",
        "172.32.0.0",
        "192.167.255.255",
        "192.169.0.0",
    ] {
        assert!(AddressScope::Global.allows(ip(text)), "{text}");
        assert!(AddressScope::GlobalOrPrivate.allows(ip(text)), "{text}");
    }
    // Unique local space ends at fdff, and link-local starts right after the
    // site-local block, so these stay refused under both scopes.
    for text in ["fe00::1", "fb00::1", "fe80::1"] {
        assert!(!AddressScope::Global.allows(ip(text)), "{text}");
        assert!(!AddressScope::GlobalOrPrivate.allows(ip(text)), "{text}");
    }
}

#[test]
fn no_scope_allows_loopback_link_local_or_the_other_special_ranges() {
    for text in NEVER {
        assert!(!AddressScope::Global.allows(ip(text)), "{text}");
        assert!(!AddressScope::GlobalOrPrivate.allows(ip(text)), "{text}");
    }
}

#[test]
fn an_ipv4_mapped_address_is_never_private() {
    for text in ["::ffff:10.0.0.1", "::ffff:192.168.1.1", "::ffff:172.16.0.1"] {
        assert!(!AddressScope::GlobalOrPrivate.allows(ip(text)), "{text}");
    }
}

#[test]
fn a_set_is_refused_when_any_member_is_outside_the_scope() {
    let private_only = [socket("10.0.0.5"), socket("192.168.1.9")];
    assert_eq!(
        check_addresses_in(AddressScope::GlobalOrPrivate, &private_only),
        Ok(())
    );
    assert_eq!(
        check_addresses_in(AddressScope::Global, &private_only),
        Err(AddressRefusal::NotGlobalUnicast)
    );
    let mixed_good = [socket("10.0.0.5"), socket("8.8.8.8"), socket("fd00::1")];
    assert_eq!(
        check_addresses_in(AddressScope::GlobalOrPrivate, &mixed_good),
        Ok(())
    );
    for bad in ["127.0.0.1", "169.254.169.254", "::1", "fe80::1", "0.0.0.0"] {
        let set = [socket("10.0.0.5"), socket(bad)];
        assert_eq!(
            check_addresses_in(AddressScope::GlobalOrPrivate, &set),
            Err(AddressRefusal::NotGlobalUnicast),
            "{bad} beside a private address"
        );
        let reversed = [socket(bad), socket("10.0.0.5")];
        assert_eq!(
            check_addresses_in(AddressScope::GlobalOrPrivate, &reversed),
            Err(AddressRefusal::NotGlobalUnicast),
            "{bad} before a private address"
        );
    }
    assert_eq!(
        check_addresses_in(AddressScope::GlobalOrPrivate, &[]),
        Err(AddressRefusal::Empty)
    );
}

#[test]
fn the_unscoped_check_is_the_global_scope() {
    let set = [socket("10.0.0.5")];
    assert_eq!(check_addresses(&set), Err(AddressRefusal::NotGlobalUnicast));
    assert_eq!(
        check_addresses(&set),
        check_addresses_in(AddressScope::Global, &set)
    );
}

#[test]
fn pinning_under_the_private_scope_keeps_a_private_answer() {
    let private = vec![socket("10.0.0.5"), socket("fd00::5")];
    assert_eq!(
        block_on(pin_addresses_in(AddressScope::GlobalOrPrivate, async {
            Ok(private.clone())
        })),
        Ok(private)
    );
}

#[test]
fn pinning_under_the_private_scope_still_refuses_loopback_and_link_local() {
    for bad in ["127.0.0.1", "169.254.169.254", "::1", "fe80::1"] {
        let answer = vec![socket("10.0.0.5"), socket(bad)];
        assert_eq!(
            block_on(pin_addresses_in(AddressScope::GlobalOrPrivate, async {
                Ok(answer)
            })),
            Err(ResolveError::Blocked),
            "{bad}"
        );
    }
}

#[test]
fn the_private_scope_resolver_refuses_localhost_and_records_the_failure() {
    let state = Arc::new(ResolveState::default());
    let resolver = PinningResolver::with_scope(Arc::clone(&state), AddressScope::GlobalOrPrivate);
    let name: Name = "localhost".parse().expect("name");
    let Err(error) = block_on(resolver.resolve(name)) else {
        panic!("localhost must not resolve under the private scope");
    };
    assert_eq!(
        error.downcast_ref::<ResolveError>(),
        Some(&ResolveError::Blocked)
    );
    assert_eq!(state.failure(), Some(ResolveError::Blocked));
}

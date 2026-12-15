//! Address policy and the pinning DNS resolver.
//!
//! The model chooses the host, so a name can resolve to the user's own
//! machine or network. The resolver below is the only name resolution the
//! fetch client uses. It validates the whole answer and returns only that
//! answer, so the connection goes to exactly the addresses that were checked.
//! There is no second lookup between the check and the connect (DNS
//! rebinding), and a host that returns even one non-global address is refused
//! whole, so a mixed answer cannot be used to reach the private one.
//!
//! The policy is a deny list over a global-unicast allow list. It is a
//! prototype table, not a claim that every reserved range is listed; IPv6
//! outside `2000::/3` is refused wholesale for that reason.

use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// The most addresses returned from one lookup. The whole answer is checked
/// first, and a larger answer that passes is then cut to this many.
const MAX_RESOLVED_ADDRESSES: usize = 32;

/// IPv4 ranges that are not global unicast: network address and prefix length.
const BLOCKED_V4: [([u8; 4], u8); 16] = [
    ([0, 0, 0, 0], 8),
    ([10, 0, 0, 0], 8),
    ([100, 64, 0, 0], 10),
    ([127, 0, 0, 0], 8),
    ([169, 254, 0, 0], 16),
    ([172, 16, 0, 0], 12),
    ([192, 0, 0, 0], 24),
    ([192, 0, 2, 0], 24),
    ([192, 88, 99, 0], 24),
    ([192, 168, 0, 0], 16),
    ([198, 18, 0, 0], 15),
    ([198, 51, 100, 0], 24),
    ([203, 0, 113, 0], 24),
    // Multicast, then the reserved block that holds the broadcast address.
    ([224, 0, 0, 0], 4),
    ([240, 0, 0, 0], 4),
    ([255, 255, 255, 255], 32),
];

/// IPv6 ranges refused even where they overlap the allowed `2000::/3`, or lie
/// outside it, so the reason for each refusal stays visible: network address
/// and prefix length.
const BLOCKED_V6: [([u16; 8], u8); 13] = [
    // Unspecified, loopback, IPv4-compatible.
    ([0, 0, 0, 0, 0, 0, 0, 0], 96),
    // IPv4-mapped. The embedded IPv4 address is refused whatever it is.
    ([0, 0, 0, 0, 0, 0xffff, 0, 0], 96),
    // NAT64.
    ([0x64, 0xff9b, 0, 0, 0, 0, 0, 0], 96),
    ([0x64, 0xff9b, 1, 0, 0, 0, 0, 0], 48),
    // IETF protocol assignments, including Teredo.
    ([0x2001, 0, 0, 0, 0, 0, 0, 0], 23),
    // Documentation.
    ([0x2001, 0xdb8, 0, 0, 0, 0, 0, 0], 32),
    ([0x3fff, 0, 0, 0, 0, 0, 0, 0], 20),
    // 6to4.
    ([0x2002, 0, 0, 0, 0, 0, 0, 0], 16),
    // Segment routing.
    ([0x5f00, 0, 0, 0, 0, 0, 0, 0], 16),
    // Unique local, link-local, site-local, multicast.
    ([0xfc00, 0, 0, 0, 0, 0, 0, 0], 7),
    ([0xfe80, 0, 0, 0, 0, 0, 0, 0], 10),
    ([0xfec0, 0, 0, 0, 0, 0, 0, 0], 10),
    ([0xff00, 0, 0, 0, 0, 0, 0, 0], 8),
];

/// IPv4 private ranges that [`AddressScope::GlobalOrPrivate`] adds to the
/// global addresses: RFC 1918 and the shared address space of RFC 6598. Every
/// other blocked range stays refused for every scope.
const PRIVATE_V4: [([u8; 4], u8); 4] = [
    ([10, 0, 0, 0], 8),
    ([100, 64, 0, 0], 10),
    ([172, 16, 0, 0], 12),
    ([192, 168, 0, 0], 16),
];

/// IPv6 unique local addresses (`fc00::/7`), the one private IPv6 range
/// [`AddressScope::GlobalOrPrivate`] adds.
const PRIVATE_V6: [([u16; 8], u8); 1] = [([0xfc00, 0, 0, 0, 0, 0, 0, 0], 7)];

/// Which addresses a resolver accepts.
///
/// Web fetch and the cloud review hosts accept only [`Self::Global`]. A
/// self-hosted review host was recorded by the operator, usually sits on a
/// private network, and so also accepts [`Self::GlobalOrPrivate`]. Loopback,
/// link-local, unspecified, multicast, broadcast, documentation, benchmarking,
/// and every other range in the deny lists above are refused by both, and
/// every IPv6 address outside `2000::/3` and `fc00::/7` is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AddressScope {
    /// Global unicast addresses only.
    Global,
    /// Global unicast addresses and the private ranges the operator's own
    /// network uses: `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`,
    /// `100.64.0.0/10`, and `fc00::/7`.
    GlobalOrPrivate,
    /// Any address, loopback included. Loopback fixtures in tests only; the
    /// variant does not exist in other builds.
    #[cfg(test)]
    Any,
}

impl AddressScope {
    /// Whether one address is allowed under this scope.
    pub(crate) fn allows(self, ip: IpAddr) -> bool {
        match self {
            Self::Global => is_global_unicast(ip),
            Self::GlobalOrPrivate => is_global_unicast(ip) || is_private(ip),
            #[cfg(test)]
            Self::Any => true,
        }
    }
}

/// Whether `ip` lies in one of the private ranges of [`PRIVATE_V4`] and
/// [`PRIVATE_V6`]. An IPv4-mapped IPv6 address is not private, whatever it
/// embeds.
fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(address) => {
            let bits = address.to_bits();
            PRIVATE_V4
                .iter()
                .any(|(network, prefix)| v4_contains(bits, *network, *prefix))
        }
        IpAddr::V6(address) => {
            let bits = address.to_bits();
            PRIVATE_V6
                .iter()
                .any(|(network, prefix)| v6_contains(bits, *network, *prefix))
        }
    }
}

fn v4_contains(bits: u32, network: [u8; 4], prefix: u8) -> bool {
    let mask = u32::MAX
        .checked_shl(32_u32.saturating_sub(u32::from(prefix)))
        .unwrap_or(0);
    bits & mask == Ipv4Addr::from(network).to_bits() & mask
}

fn v6_contains(bits: u128, network: [u16; 8], prefix: u8) -> bool {
    let mask = u128::MAX
        .checked_shl(128_u32.saturating_sub(u32::from(prefix)))
        .unwrap_or(0);
    bits & mask == Ipv6Addr::from(network).to_bits() & mask
}

/// Why an address set is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressRefusal {
    /// The lookup returned no address.
    Empty,
    /// At least one address is not global unicast.
    NotGlobalUnicast,
}

/// Report whether `ip` is a global unicast address this module allows.
///
/// IPv4 is allowed unless a blocked range holds it. IPv6 is allowed only
/// inside `2000::/3` and outside every blocked range.
pub fn is_global_unicast(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(address) => v4_allowed(address),
        IpAddr::V6(address) => v6_allowed(address),
    }
}

fn v4_allowed(address: Ipv4Addr) -> bool {
    let bits = address.to_bits();
    !BLOCKED_V4
        .iter()
        .any(|(network, prefix)| v4_contains(bits, *network, *prefix))
}

fn v6_allowed(address: Ipv6Addr) -> bool {
    let bits = address.to_bits();
    if bits >> 125 != 0b001 {
        return false;
    }
    !BLOCKED_V6
        .iter()
        .any(|(network, prefix)| v6_contains(bits, *network, *prefix))
}

/// Refuse the whole set when it is empty or any address is not global
/// unicast. The port is not part of the policy.
pub fn check_addresses(addresses: &[SocketAddr]) -> Result<(), AddressRefusal> {
    check_addresses_in(AddressScope::Global, addresses)
}

/// [`check_addresses`] under an explicit scope.
pub(crate) fn check_addresses_in(
    scope: AddressScope,
    addresses: &[SocketAddr],
) -> Result<(), AddressRefusal> {
    if addresses.is_empty() {
        return Err(AddressRefusal::Empty);
    }
    if addresses.iter().all(|address| scope.allows(address.ip())) {
        Ok(())
    } else {
        Err(AddressRefusal::NotGlobalUnicast)
    }
}

/// A resolution failure, as the client's error chain carries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ResolveError {
    /// The answer held an address the policy refuses.
    #[error("the host resolves to an address that is not allowed")]
    Blocked,
    /// The lookup failed or returned nothing.
    #[error("the host name did not resolve")]
    Lookup,
}

/// The first resolution failure of one fetch, shared between the resolver
/// and the fetcher.
///
/// `reqwest` and `hyper` wrap a resolver error in their own connect error, so
/// the resolver also records the failure here and the fetcher reads it after
/// a failed send. The error chain is checked too; either route identifies it.
#[derive(Debug, Default)]
pub(crate) struct ResolveState {
    failure: Mutex<Option<ResolveError>>,
}

impl ResolveState {
    fn record(&self, error: ResolveError) {
        // A poisoned lock only means another thread panicked while holding
        // a plain `Option`; the value is still valid.
        let mut slot = self.failure.lock().unwrap_or_else(PoisonError::into_inner);
        slot.get_or_insert(error);
    }

    /// The failure recorded so far, if any.
    pub(crate) fn failure(&self) -> Option<ResolveError> {
        *self.failure.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Validate the whole answer of a name lookup, then keep at most
/// [`MAX_RESOLVED_ADDRESSES`] of it.
///
/// `lookup` is the name lookup. It is a parameter so the policy path can be
/// tested without the network. The system resolver's answer is bounded by
/// the DNS message size, so the whole answer can be held and checked.
///
/// This is the global-only case of [`pin_addresses_in`], which the resolver
/// runs; only the tests of the default scope call this form.
#[cfg(test)]
pub(super) async fn pin_addresses<F>(lookup: F) -> Result<Vec<SocketAddr>, ResolveError>
where
    F: Future<Output = io::Result<Vec<SocketAddr>>>,
{
    pin_addresses_in(AddressScope::Global, lookup).await
}

/// [`pin_addresses`] under an explicit scope.
pub(crate) async fn pin_addresses_in<F>(
    scope: AddressScope,
    lookup: F,
) -> Result<Vec<SocketAddr>, ResolveError>
where
    F: Future<Output = io::Result<Vec<SocketAddr>>>,
{
    let mut addresses = lookup.await.map_err(|_| ResolveError::Lookup)?;
    match check_addresses_in(scope, &addresses) {
        Ok(()) => {
            addresses.truncate(MAX_RESOLVED_ADDRESSES);
            Ok(addresses)
        }
        Err(AddressRefusal::Empty) => Err(ResolveError::Lookup),
        Err(AddressRefusal::NotGlobalUnicast) => Err(ResolveError::Blocked),
    }
}

/// How many name lookups may run at once under one limit.
///
/// A lookup runs the operating system's resolver on a blocking thread that
/// cannot be stopped. A cancelled or timed-out request returns at once, but
/// its lookup keeps running, so a client that counted only requests could
/// start new lookups while the old ones still hold their threads. The permit
/// moves into the blocking closure and is released only when the system call
/// returns, so the threads outstanding under one limit never exceed it,
/// whatever its callers do. A limit that a client owns ends with the client,
/// so a caller that builds a client per operation shares one limit among them
/// (the review-host client does). A lookup that finds the limit reached fails
/// as an ordinary lookup failure.
#[derive(Debug)]
pub(crate) struct LookupLimit {
    running: AtomicUsize,
    max: usize,
}

impl LookupLimit {
    /// A limit of `max` lookups at once.
    pub(crate) const fn new(max: usize) -> Self {
        Self {
            running: AtomicUsize::new(0),
            max,
        }
    }

    /// Take a permit, or `None` when `max` lookups are already running.
    pub(crate) fn try_start(self: &Arc<Self>) -> Option<LookupPermit> {
        self.running
            .try_update(Ordering::AcqRel, Ordering::Acquire, |running| {
                (running < self.max).then(|| running.saturating_add(1))
            })
            .ok()
            .map(|_| LookupPermit {
                limit: Arc::clone(self),
            })
    }

    /// The lookups running now.
    #[cfg(test)]
    pub(crate) fn running(&self) -> usize {
        self.running.load(Ordering::Acquire)
    }
}

/// One running lookup. Dropping it frees the slot.
pub(crate) struct LookupPermit {
    limit: Arc<LookupLimit>,
}

impl Drop for LookupPermit {
    fn drop(&mut self) {
        self.limit.running.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Resolve `host` on a blocking thread that holds a permit of `limit` until
/// the system call returns, whether or not anything still awaits the answer.
pub(crate) async fn bounded_lookup(
    host: String,
    limit: &Arc<LookupLimit>,
) -> io::Result<Vec<SocketAddr>> {
    bounded_lookup_with(host, limit, |host| {
        // Port 0 lets `reqwest` apply the URL's port.
        (host, 0_u16)
            .to_socket_addrs()
            .map(Iterator::collect::<Vec<_>>)
    })
    .await
}

/// [`bounded_lookup`] with the blocking lookup given, so a test can hold one
/// open past its caller's deadline.
async fn bounded_lookup_with(
    host: String,
    limit: &Arc<LookupLimit>,
    lookup: impl FnOnce(&str) -> io::Result<Vec<SocketAddr>> + Send + 'static,
) -> io::Result<Vec<SocketAddr>> {
    let permit = limit
        .try_start()
        .ok_or_else(|| io::Error::other("too many name lookups are still running"))?;
    tokio::task::spawn_blocking(move || {
        let found = lookup(host.as_str());
        drop(permit);
        found
    })
    .await
    .map_err(|_| io::Error::other("the name lookup ended abnormally"))?
}

/// The DNS resolver for one fetch client.
///
/// It resolves with `tokio` (the system resolver on a blocking thread),
/// applies [`check_addresses`] and hands the client only what passed. The
/// client connects to exactly those addresses. Its error carries
/// [`ResolveError`], and the failure is also recorded in the shared
/// [`ResolveState`].
#[derive(Clone, Debug)]
pub(crate) struct PinningResolver {
    state: Arc<ResolveState>,
    scope: AddressScope,
    limit: Option<Arc<LookupLimit>>,
}

impl PinningResolver {
    /// A resolver that accepts global unicast addresses only.
    pub(super) fn new(state: Arc<ResolveState>) -> Self {
        Self::with_scope(state, AddressScope::Global)
    }

    /// A resolver that accepts the addresses `scope` allows.
    pub(crate) fn with_scope(state: Arc<ResolveState>, scope: AddressScope) -> Self {
        Self {
            state,
            scope,
            limit: None,
        }
    }

    /// A resolver that accepts the addresses `scope` allows and has at most
    /// `limit` lookups running at once, counting the ones that outlive their
    /// request.
    pub(crate) fn with_limit(
        state: Arc<ResolveState>,
        scope: AddressScope,
        limit: Arc<LookupLimit>,
    ) -> Self {
        Self {
            state,
            scope,
            limit: Some(limit),
        }
    }
}

impl Resolve for PinningResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let state = Arc::clone(&self.state);
        let scope = self.scope;
        let limit = self.limit.clone();
        Box::pin(async move {
            let lookup = async {
                match &limit {
                    Some(limit) => bounded_lookup(host, limit).await,
                    // Port 0 lets `reqwest` apply the URL's port.
                    None => tokio::net::lookup_host((host.as_str(), 0_u16))
                        .await
                        .map(|found| found.collect::<Vec<_>>()),
                }
            };
            match pin_addresses_in(scope, lookup).await {
                Ok(addresses) => {
                    let pinned: Addrs = Box::new(addresses.into_iter());
                    Ok(pinned)
                }
                Err(error) => {
                    state.record(error);
                    Err(error.into())
                }
            }
        })
    }
}

#[cfg(test)]
mod scope_tests;

#[cfg(test)]
mod tests;

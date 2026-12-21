//! The one place core starts an HTTP client (ADR-0172).
//!
//! Every `reqwest` client in core starts from [`builder`]. It sets TLS 1.2
//! as the lowest version a connection may negotiate (CASA 4.1.1) and leaves
//! certificate and host name verification on, against the operating system's
//! trust store (CASA 4.1.2). The workspace `clippy.toml` refuses
//! `reqwest::Client::builder`, `reqwest::Client::new`, and the builder methods
//! that change the TLS versions, turn verification off, replace the TLS
//! backend, or log session keys anywhere else, so a new client cannot leave
//! the floor or verification out.
//!
//! With the `native-tls` backend, reqwest 0.13.5 hands the floor to
//! native-tls 0.2.18. On Linux it calls OpenSSL's
//! `SSL_CTX_set_min_proto_version`; on Windows it enables only SChannel's
//! TLS 1.2 and 1.3 client protocols. The operating system's own policy can
//! raise the floor further but no longer lower it.
//!
//! A plain-HTTP loopback request, which the local model rule allows (CASA
//! exception E-1), uses no TLS, so the floor does not apply to it.

use reqwest::ClientBuilder;
use reqwest::tls::Version;

/// The lowest TLS version any core client negotiates.
pub(crate) const MIN_TLS_VERSION: Version = Version::TLS_1_2;

/// A client builder with the TLS 1.2 floor and the backend's certificate and
/// host name verification. Callers add their own proxy, redirect, retry,
/// timeout, and resolver settings, and must not loosen TLS.
#[expect(
    clippy::disallowed_methods,
    reason = "the one permitted start of a reqwest client, which sets the TLS floor"
)]
pub(crate) fn builder() -> ClientBuilder {
    reqwest::Client::builder().tls_version_min(MIN_TLS_VERSION)
}

#[cfg(test)]
mod tests;

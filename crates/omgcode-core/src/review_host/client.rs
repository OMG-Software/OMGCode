//! The HTTPS client that review host fetch adapters send through.
//!
//! One request builds one client inside one current-thread runtime and drops
//! both on return, so no pooled connection outlives the request (the shape of
//! the web fetch and provider clients). Every wait, from the name lookup
//! through the connect and the body, runs under [`guarded`], which enforces one
//! deadline for the whole request across redirect hops and watches the cancel
//! token.
//!
//! What this client guarantees, and what an adapter cannot change:
//!
//! - **Origin.** A caller gives path segments and query pairs, never a URL.
//!   The request URL is the host's recorded REST base plus those segments, and
//!   it is checked to stay on the REST origin. The token goes to that origin
//!   only.
//! - **Redirects.** A redirect to another origin (scheme, host, or port) is
//!   never followed and fails with [`RedirectRefusal::CrossOrigin`]; one that
//!   carries a user name or a password fails with
//!   [`RedirectRefusal::Credentials`]. A redirect within the origin is followed
//!   at most [`MAX_REDIRECTS`] times, with the token, because the contract needs
//!   it for Bitbucket Cloud's diffstat.
//! - **Addresses.** Every resolved address must pass the host kind's scope
//!   (global unicast for cloud kinds, plus private ranges for self-hosted
//!   kinds), and the connection is pinned to the checked answer.
//! - **Bounds.** A JSON body is at most [`MAX_JSON_BYTES`]; a file download
//!   stops after [`MAX_FILE_BYTES`] and one byte; connecting times out after
//!   [`CONNECT_TIMEOUT`] and a request after [`REQUEST_DEADLINE`]; at most
//!   [`MAX_IN_FLIGHT`] requests run at once per client, and at most
//!   [`MAX_IN_FLIGHT`] name lookups run at once in the whole process, counted
//!   until the system call returns, whichever client started them.
//! - **Methods.** Only `GET`. Posting is a later increment.
//! - **Errors.** An error carries a stable code and no text from the server,
//!   no URL, and no token.

use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, HeaderMap, HeaderName, HeaderValue, LOCATION,
    USER_AGENT,
};
use reqwest::{Client, Response, Url, redirect::Policy};
use thiserror::Error;

use super::authorization::{token_header, validate_review_token};
use super::{ReviewHostEndpoint, ReviewHostKind, TokenScheme};
use crate::control::Secret;
use crate::turn::CancelToken;
use crate::web_fetch::address::{
    AddressScope, LookupLimit, PinningResolver, ResolveError, ResolveState,
};
use crate::web_fetch::client::{chain_has_io_error, chain_resolve_error};

/// How long connecting may take.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one request may take, across its redirect hops.
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(60);
/// The most redirects within the REST origin one request follows.
pub const MAX_REDIRECTS: usize = 2;
/// The most requests one client has in flight.
pub const MAX_IN_FLIGHT: usize = 4;
/// The largest JSON response, in bytes.
pub const MAX_JSON_BYTES: usize = 8 * 1024 * 1024;
/// The largest file a download keeps, in bytes. A download is read to one
/// byte more, so a larger file is noticed and not mistaken for a complete one.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;

/// How often a waiting request checks the cancel token.
const CANCEL_POLL: Duration = Duration::from_millis(25);
/// The longest request URL, in bytes.
const MAX_URL_BYTES: usize = 16 * 1024;
/// The longest `Location` value followed, in bytes.
const MAX_LOCATION_BYTES: usize = 8 * 1024;
/// The most path segments, query pairs, and the longest of each part. The
/// segments hold an adapter's fixed prefix (at most ten) and a repository path
/// of up to 30 components, the most a review stores.
const MAX_SEGMENTS: usize = 48;
const MAX_SEGMENT_BYTES: usize = 4096;
const MAX_QUERY_PAIRS: usize = 16;
const MAX_QUERY_KEY_BYTES: usize = 64;
const MAX_QUERY_VALUE_BYTES: usize = 4096;
const MAX_ACCEPT_BYTES: usize = 128;
/// The longest response header value an adapter can read, in bytes.
const MAX_KEPT_HEADER_BYTES: usize = 1024;
/// The kept headers whose value is a list that a host may split over several
/// field lines.
const LIST_HEADERS: [&str; 1] = ["link"];
/// The response headers an adapter can read, in lower case: paging, pacing,
/// and the media type.
const KEPT_HEADERS: [&str; 8] = [
    "content-type",
    "link",
    "retry-after",
    "x-ratelimit-limit",
    "x-ratelimit-remaining",
    "x-ratelimit-reset",
    "ratelimit-remaining",
    "ratelimit-reset",
];

/// Why a request was refused before anything was sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestRefusal {
    /// No path segment, or more than [`MAX_SEGMENTS`].
    Segments,
    /// A segment is empty, `.`, `..`, longer than 4,096 bytes, or has a
    /// control character.
    Segment,
    /// More than 16 query pairs, a bad key, a key the host kind fixes, or a
    /// value longer than 4,096 bytes or with a control character.
    Query,
    /// The `Accept` value is not 1 to 128 bytes of visible ASCII and spaces.
    Accept,
    /// The URL these parts make is too long or leaves the REST origin.
    Url,
}

impl RequestRefusal {
    /// The fixed reason.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Segments => "a request has 1 to 48 path segments",
            Self::Segment => {
                "a path segment is empty, a dot segment, too long, or has a control character"
            }
            Self::Query => "a query pair is not allowed",
            Self::Accept => "the Accept value is not allowed",
            Self::Url => "the request URL is too long or leaves the host's REST origin",
        }
    }
}

impl std::fmt::Display for RequestRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.reason())
    }
}

/// Why a redirect was not followed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RedirectRefusal {
    /// The target has another scheme, host, or port than the REST origin.
    CrossOrigin,
    /// The target carries a user name or a password. The origin ignores them,
    /// and the transport would turn them into a second `Authorization` header
    /// beside the configured token.
    Credentials,
    /// More than [`MAX_REDIRECTS`] redirects.
    TooMany,
    /// The `Location` value is not a usable URL.
    Invalid,
}

impl RedirectRefusal {
    /// The fixed reason.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::CrossOrigin => "the target is another origin",
            Self::Credentials => "the target carries credentials",
            Self::TooMany => "there were too many redirects",
            Self::Invalid => "the target is not a usable URL",
        }
    }
}

impl std::fmt::Display for RedirectRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.reason())
    }
}

/// Why a request to a review host failed. Each reason has a stable code, and
/// none carries text from the server, a URL, or the token.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum ReviewHostError {
    /// The request was refused before it was sent.
    #[error("the request was refused: {0}")]
    Request(RequestRefusal),
    /// The token cannot be sent as a header.
    #[error("the host's token cannot be sent")]
    TokenUnusable,
    /// The name resolves to an address this host kind may not use.
    #[error("the host name resolves to an address the review host policy refuses")]
    AddressRefused,
    /// The name could not be resolved.
    #[error("the host name could not be resolved")]
    DnsFailed,
    /// The connection failed.
    #[error("the connection to the host failed")]
    ConnectFailed,
    /// The TLS handshake or the certificate check failed.
    #[error("the TLS handshake or the certificate check failed")]
    TlsFailed,
    /// The request ran past its deadline.
    #[error("the request timed out")]
    Timeout,
    /// The cancel token was set.
    #[error("the request was cancelled")]
    Cancelled,
    /// A redirect was not followed.
    #[error("the host redirected the request: {0}")]
    Redirect(RedirectRefusal),
    /// A JSON response was larger than its limit.
    #[error("the response is larger than the limit")]
    ResponseTooLarge,
    /// The response has a content encoding the client did not ask for.
    #[error("the response has an unsupported content encoding")]
    UnsupportedEncoding,
    /// The connection failed while the body was read.
    #[error("the connection failed while the response was read")]
    BodyReadFailed,
    /// Any other transport failure.
    #[error("the request failed")]
    Transport,
    /// The client could not be set up.
    #[error("the review host client failed internally")]
    Internal,
}

impl ReviewHostError {
    /// The stable code, which journals and the interface show.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Request(_) => "review_host_request_refused",
            Self::TokenUnusable => "review_host_token_unusable",
            Self::AddressRefused => "review_host_address_refused",
            Self::DnsFailed => "review_host_dns_failed",
            Self::ConnectFailed => "review_host_connect_failed",
            Self::TlsFailed => "review_host_tls_failed",
            Self::Timeout => "review_host_timeout",
            Self::Cancelled => "review_host_cancelled",
            Self::Redirect(_) => "review_host_redirect",
            Self::ResponseTooLarge => "review_host_response_too_large",
            Self::UnsupportedEncoding => "review_host_unsupported_encoding",
            Self::BodyReadFailed => "review_host_body_read_failed",
            Self::Transport => "review_host_transport",
            Self::Internal => "review_host_internal",
        }
    }
}

/// How much of a response body a request keeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BodyLimit {
    /// A JSON response: at most [`MAX_JSON_BYTES`], and a larger one fails.
    Json,
    /// A file: at most [`MAX_FILE_BYTES`] plus one byte are read, and
    /// [`ReviewResponse::exceeds_file_limit`] says whether the file was
    /// larger than [`MAX_FILE_BYTES`].
    File,
}

impl BodyLimit {
    const fn read_bytes(self) -> usize {
        match self {
            Self::Json => MAX_JSON_BYTES,
            Self::File => MAX_FILE_BYTES + 1,
        }
    }
}

/// One `GET` to a review host: path segments below the REST base, query
/// pairs, an `Accept` value, and a body limit. It cannot name another host.
#[derive(Clone, Debug)]
pub struct ReviewRequest {
    segments: Vec<String>,
    query: Vec<(String, String)>,
    accept: HeaderValue,
    limit: BodyLimit,
}

impl ReviewRequest {
    /// A request for `segments` below the REST base. A segment is raw text:
    /// a `/` inside it is sent as `%2F`, so GitLab's `group/project` stays one
    /// segment.
    ///
    /// # Errors
    ///
    /// [`RequestRefusal::Segments`] or [`RequestRefusal::Segment`].
    pub fn get(segments: &[&str], limit: BodyLimit) -> Result<Self, RequestRefusal> {
        if segments.is_empty() || segments.len() > MAX_SEGMENTS {
            return Err(RequestRefusal::Segments);
        }
        let mut kept = Vec::with_capacity(segments.len());
        for segment in segments {
            let allowed = !segment.is_empty()
                && segment.len() <= MAX_SEGMENT_BYTES
                && *segment != "."
                && *segment != ".."
                && !segment.chars().any(char::is_control);
            if !allowed {
                return Err(RequestRefusal::Segment);
            }
            kept.push((*segment).to_owned());
        }
        Ok(Self {
            segments: kept,
            query: Vec::new(),
            accept: HeaderValue::from_static("application/json"),
            limit,
        })
    }

    /// Add one query pair. The key is 1 to 64 bytes of letters, digits, and
    /// `. _ - $`; the value is text without control characters.
    ///
    /// # Errors
    ///
    /// [`RequestRefusal::Query`].
    pub fn with_query(mut self, key: &str, value: &str) -> Result<Self, RequestRefusal> {
        let key_ok = !key.is_empty()
            && key.len() <= MAX_QUERY_KEY_BYTES
            && key.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'$')
            });
        let value_ok = value.len() <= MAX_QUERY_VALUE_BYTES && !value.chars().any(char::is_control);
        if !key_ok || !value_ok || self.query.len() >= MAX_QUERY_PAIRS {
            return Err(RequestRefusal::Query);
        }
        self.query.push((key.to_owned(), value.to_owned()));
        Ok(self)
    }

    /// Replace the `Accept` value, which is `application/json` by default.
    ///
    /// # Errors
    ///
    /// [`RequestRefusal::Accept`].
    pub fn with_accept(mut self, media: &str) -> Result<Self, RequestRefusal> {
        let allowed = !media.is_empty()
            && media.len() <= MAX_ACCEPT_BYTES
            && media.bytes().all(|byte| (0x20..=0x7e).contains(&byte));
        if !allowed {
            return Err(RequestRefusal::Accept);
        }
        self.accept = HeaderValue::from_str(media).map_err(|_| RequestRefusal::Accept)?;
        Ok(self)
    }

    /// How much of the body the request keeps.
    pub const fn limit(&self) -> BodyLimit {
        self.limit
    }
}

/// A response the host sent. Everything in it is untrusted.
pub struct ReviewResponse {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    limit: BodyLimit,
}

impl ReviewResponse {
    /// The HTTP status of the final response.
    pub const fn status(&self) -> u16 {
        self.status
    }

    /// The body, up to the request's limit.
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Take the body.
    pub fn into_body(self) -> Vec<u8> {
        self.body
    }

    /// Whether a [`BodyLimit::File`] body was larger than [`MAX_FILE_BYTES`].
    /// The body then holds the first `MAX_FILE_BYTES + 1` bytes, and the
    /// caller must not store it.
    pub fn exceeds_file_limit(&self) -> bool {
        self.limit == BodyLimit::File && self.body.len() > MAX_FILE_BYTES
    }

    /// One of the headers an adapter may read: `content-type`, `link`,
    /// `retry-after`, and the rate-limit headers, when the host sent them with
    /// a value of at most 1,024 bytes. The name is matched without case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(kept, _)| kept.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

impl std::fmt::Debug for ReviewResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ReviewResponse")
            .field("status", &self.status)
            .field("body_bytes", &self.body.len())
            .finish_non_exhaustive()
    }
}

/// A count of requests in flight that blocks at its maximum and wakes on
/// release or cancellation.
struct ConcurrencyLimit {
    busy: Mutex<usize>,
    freed: Condvar,
    max: usize,
    /// The requests waiting for a slot now.
    waiting: AtomicUsize,
}

/// One slot held for the length of a request.
struct Slot<'limit> {
    limit: &'limit ConcurrencyLimit,
}

/// A request's place in the queue for a slot, for as long as it waits.
struct Queued<'limit> {
    waiting: &'limit AtomicUsize,
}

impl<'limit> Queued<'limit> {
    fn enter(waiting: &'limit AtomicUsize) -> Self {
        waiting.fetch_add(1, Ordering::AcqRel);
        Self { waiting }
    }
}

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        self.waiting.fetch_sub(1, Ordering::AcqRel);
    }
}

impl ConcurrencyLimit {
    const fn new(max: usize) -> Self {
        Self {
            busy: Mutex::new(0),
            freed: Condvar::new(),
            max,
            waiting: AtomicUsize::new(0),
        }
    }

    /// The requests waiting for a slot. A test that needs a waiter to be
    /// queued before it acts waits for this count instead of sleeping.
    #[cfg(test)]
    fn waiting(&self) -> usize {
        self.waiting.load(Ordering::Acquire)
    }

    /// Wait for a free slot, checking `cancel` between short waits. A wait
    /// that outlasts `deadline` fails with [`ReviewHostError::Timeout`], so a
    /// queued request does not run past the one deadline every request has.
    fn acquire(
        &self,
        cancel: &CancelToken,
        deadline: Instant,
    ) -> Result<Slot<'_>, ReviewHostError> {
        let mut busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        let mut queued = None;
        loop {
            if cancel.is_cancelled() {
                return Err(ReviewHostError::Cancelled);
            }
            // Expiry comes before the slot check: a deadline that has passed is
            // a timeout whether or not a slot is free, so a request never starts
            // after the time it was given.
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ReviewHostError::Timeout);
            }
            if *busy < self.max {
                *busy = busy.saturating_add(1);
                return Ok(Slot { limit: self });
            }
            queued.get_or_insert_with(|| Queued::enter(&self.waiting));
            busy = self
                .freed
                .wait_timeout(busy, CANCEL_POLL.min(remaining))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut busy = self
            .limit
            .busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *busy = busy.saturating_sub(1);
        drop(busy);
        self.limit.freed.notify_one();
    }
}

/// The limits and transport rules one client uses.
///
/// Production code can only make [`ClientPolicy::production`]. The loopback
/// constructor used by the tests does not exist outside `cfg(test)`, so no
/// production path can allow plain HTTP.
#[derive(Clone, Copy, Debug)]
struct ClientPolicy {
    allow_http: bool,
    deadline: Duration,
    connect_timeout: Duration,
}

impl ClientPolicy {
    const fn production() -> Self {
        Self {
            allow_http: false,
            deadline: REQUEST_DEADLINE,
            connect_timeout: CONNECT_TIMEOUT,
        }
    }

    /// Plain HTTP and a short deadline. Tests only.
    #[cfg(test)]
    const fn loopback(deadline: Duration) -> Self {
        Self {
            allow_http: true,
            deadline,
            connect_timeout: deadline,
        }
    }
}

/// The HTTPS client for one review host.
///
/// It holds the host's REST base and its token header, so build it once per
/// review operation and drop it when the operation ends. It keeps no
/// connection, cookie, or cache between requests. `get` builds a runtime, so it
/// must not be called from inside an async runtime thread.
pub struct ReviewHostClient {
    kind: ReviewHostKind,
    rest_base: Url,
    fixed_query: Option<(&'static str, &'static str)>,
    scope: AddressScope,
    token: (HeaderName, HeaderValue),
    policy: ClientPolicy,
    slots: ConcurrencyLimit,
    /// The name lookups still running, including those of cancelled requests.
    /// Every production client shares one limit (see [`process_lookups`]).
    lookups: Arc<LookupLimit>,
}

/// The name-lookup limit that every review-host client of this process shares.
///
/// A lookup runs the operating system's resolver on a blocking thread that
/// cannot be stopped, and it keeps running after its request was cancelled and
/// its client was dropped. A limit that lived and died with one client would
/// let each replacement client start [`MAX_IN_FLIGHT`] more lookups while the
/// stuck ones still hold their threads, so the limit outlives every client.
fn process_lookups() -> Arc<LookupLimit> {
    static LOOKUPS: OnceLock<Arc<LookupLimit>> = OnceLock::new();
    Arc::clone(LOOKUPS.get_or_init(|| Arc::new(LookupLimit::new(MAX_IN_FLIGHT))))
}

/// The authorization header for a token that core's checked load returned,
/// or [`ReviewHostError::TokenUnusable`] when it cannot be one.
fn header(
    token: &Secret,
    scheme: TokenScheme,
    username: &str,
) -> Result<(HeaderName, HeaderValue), ReviewHostError> {
    validate_review_token(token).map_err(|_| ReviewHostError::TokenUnusable)?;
    token_header(scheme, username, token).ok_or(ReviewHostError::TokenUnusable)
}

impl ReviewHostClient {
    /// A client that sends `token` to the REST origin of `endpoint`.
    ///
    /// The token is the one core's checked load returned for this host. It is
    /// copied once into a sensitive header value; the caller keeps ownership
    /// of the zeroing buffer.
    ///
    /// # Errors
    ///
    /// [`ReviewHostError::TokenUnusable`] when the token cannot be a header
    /// value.
    pub fn new(endpoint: &ReviewHostEndpoint, token: &Secret) -> Result<Self, ReviewHostError> {
        Self::with_scheme(endpoint, token, endpoint.kind().token_scheme(), "")
    }

    /// [`Self::new`] with the header scheme the token's source needs: a Git
    /// Credential Manager token for GitLab is an OAuth token, which GitLab
    /// takes as `Bearer`, not `PRIVATE-TOKEN` (ADR-0149). `username` is sent
    /// only by [`TokenScheme::BasicWithUser`].
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub fn with_scheme(
        endpoint: &ReviewHostEndpoint,
        token: &Secret,
        scheme: TokenScheme,
        username: &str,
    ) -> Result<Self, ReviewHostError> {
        Self::build(
            endpoint.kind(),
            endpoint.rest_base().clone(),
            endpoint.fixed_query(),
            scope_for(endpoint.kind()),
            ClientPolicy::production(),
            process_lookups(),
            header(token, scheme, username)?,
        )
    }

    fn build(
        kind: ReviewHostKind,
        rest_base: Url,
        fixed_query: Option<(&'static str, &'static str)>,
        scope: AddressScope,
        policy: ClientPolicy,
        lookups: Arc<LookupLimit>,
        token: (HeaderName, HeaderValue),
    ) -> Result<Self, ReviewHostError> {
        Ok(Self {
            kind,
            rest_base,
            fixed_query,
            scope,
            token,
            policy,
            slots: ConcurrencyLimit::new(MAX_IN_FLIGHT),
            lookups,
        })
    }

    /// A client for a loopback fixture: plain HTTP, any address, a short
    /// deadline, and a name-lookup limit of its own, so parallel tests do not
    /// share the process's. Tests only.
    #[cfg(test)]
    pub(crate) fn loopback(
        kind: ReviewHostKind,
        rest_base: Url,
        scope: AddressScope,
        deadline: Duration,
        token: &Secret,
    ) -> Result<Self, ReviewHostError> {
        Self::loopback_sharing(
            kind,
            rest_base,
            scope,
            deadline,
            Arc::new(LookupLimit::new(MAX_IN_FLIGHT)),
            token,
        )
    }

    /// [`Self::loopback`] with a name-lookup limit the caller supplies, to
    /// stand for the process's limit that production clients share. Tests only.
    #[cfg(test)]
    pub(crate) fn loopback_sharing(
        kind: ReviewHostKind,
        rest_base: Url,
        scope: AddressScope,
        deadline: Duration,
        lookups: Arc<LookupLimit>,
        token: &Secret,
    ) -> Result<Self, ReviewHostError> {
        let fixed_query = match kind {
            ReviewHostKind::AzureDevOps | ReviewHostKind::AzureDevOpsServer => {
                Some(("api-version", "7.1"))
            }
            _ => None,
        };
        Self::build(
            kind,
            rest_base,
            fixed_query,
            scope,
            ClientPolicy::loopback(deadline),
            lookups,
            header(token, kind.token_scheme(), "")?,
        )
    }

    /// The kind of host this client talks to.
    pub const fn kind(&self) -> ReviewHostKind {
        self.kind
    }

    /// Send one `GET` and return the final response, whatever its status.
    ///
    /// Blocks until one of the client's four slots is free. A status such as
    /// 404 or 429 is a response, not an error: the adapter decides what it
    /// means.
    ///
    /// # Errors
    ///
    /// A [`ReviewHostError`] with a stable code.
    pub fn get(
        &self,
        request: &ReviewRequest,
        cancel: &CancelToken,
    ) -> Result<ReviewResponse, ReviewHostError> {
        if cancel.is_cancelled() {
            return Err(ReviewHostError::Cancelled);
        }
        let url = self.url_for(request)?;
        // One deadline covers the wait for a slot as well as the request.
        let deadline = Instant::now()
            .checked_add(self.policy.deadline)
            .ok_or(ReviewHostError::Internal)?;
        let _slot = self.slots.acquire(cancel, deadline)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .map_err(|_| ReviewHostError::Internal)?;
        let result = runtime.block_on(self.run(url, request, cancel, deadline));
        // A name lookup runs on a blocking thread that cannot be stopped.
        // Dropping the runtime would wait for it, so detach it instead.
        runtime.shutdown_background();
        result
    }

    /// The URL of `request`: the REST base, the segments, and the query. The
    /// result is checked to stay on the REST origin below the base path.
    fn url_for(&self, request: &ReviewRequest) -> Result<Url, ReviewHostError> {
        let refused = ReviewHostError::Request(RequestRefusal::Url);
        if let Some((key, _)) = self.fixed_query
            && request.query.iter().any(|(name, _)| name == key)
        {
            return Err(ReviewHostError::Request(RequestRefusal::Query));
        }
        let mut url = self.rest_base.clone();
        {
            let mut path = url.path_segments_mut().map_err(|()| refused)?;
            path.pop_if_empty()
                .extend(request.segments.iter().map(String::as_str));
        }
        if !request.query.is_empty() || self.fixed_query.is_some() {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in &request.query {
                pairs.append_pair(key, value);
            }
            if let Some((key, value)) = self.fixed_query {
                pairs.append_pair(key, value);
            }
        }
        let base_path = self.rest_base.path().trim_end_matches('/');
        let below_base = url
            .path()
            .strip_prefix(base_path)
            .is_some_and(|rest| rest.starts_with('/'));
        if url.origin() != self.rest_base.origin()
            || !below_base
            || url.as_str().len() > MAX_URL_BYTES
        {
            return Err(refused);
        }
        Ok(url)
    }

    async fn run(
        &self,
        start: Url,
        request: &ReviewRequest,
        cancel: &CancelToken,
        deadline: Instant,
    ) -> Result<ReviewResponse, ReviewHostError> {
        let state = Arc::new(ResolveState::default());
        let client = self.http_client(&state)?;
        let user_agent = HeaderValue::from_str(&format!(
            "OMGCode/{} review_host",
            env!("CARGO_PKG_VERSION")
        ))
        .map_err(|_| ReviewHostError::Internal)?;

        let mut current = start;
        let mut followed = 0_usize;
        loop {
            let response = guarded(
                self.send(&client, &current, request, &user_agent, deadline),
                deadline,
                cancel,
            )
            .await?
            .map_err(|error| classify_send_error(&error, &state))?;
            let status = response.status().as_u16();

            if matches!(status, 301 | 302 | 303 | 307 | 308)
                && let Some(location) = response.headers().get(LOCATION)
            {
                let target = redirect_target(&current, location, &self.rest_base, self.fixed_query);
                // The redirect body is never read; dropping the response
                // closes the connection.
                drop(response);
                let target = target.map_err(ReviewHostError::Redirect)?;
                followed = followed.saturating_add(1);
                if followed > MAX_REDIRECTS {
                    return Err(ReviewHostError::Redirect(RedirectRefusal::TooMany));
                }
                current = target;
                continue;
            }
            return read_response(request.limit, response, deadline, cancel).await;
        }
    }

    fn http_client(&self, state: &Arc<ResolveState>) -> Result<Client, ReviewHostError> {
        Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .referer(false)
            .https_only(!self.policy.allow_http)
            .tls_version_min(reqwest::tls::Version::TLS_1_2)
            .connect_timeout(self.policy.connect_timeout.min(self.policy.deadline))
            .pool_max_idle_per_host(0)
            .dns_resolver(PinningResolver::with_limit(
                Arc::clone(state),
                self.scope,
                Arc::clone(&self.lookups),
            ))
            .build()
            .map_err(|_| ReviewHostError::Internal)
    }

    /// Send one GET with the fixed headers and the token.
    ///
    /// The send goes through `send_skipping_reused_ports` (ADR-0078), as the
    /// web fetch's does, and it is safe for a GET.
    async fn send(
        &self,
        client: &Client,
        url: &Url,
        request: &ReviewRequest,
        user_agent: &HeaderValue,
        deadline: Instant,
    ) -> Result<Response, reqwest::Error> {
        let (token_name, token_value) = &self.token;
        crate::connect::send_skipping_reused_ports(deadline, |remaining| {
            client
                .get(url.clone())
                .timeout(remaining)
                .header(USER_AGENT, user_agent.clone())
                .header(ACCEPT, request.accept.clone())
                .header(ACCEPT_ENCODING, HeaderValue::from_static("identity"))
                .header(token_name.clone(), token_value.clone())
        })
        .await
    }
}

impl std::fmt::Debug for ReviewHostClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ReviewHostClient")
            .field("kind", &self.kind)
            .field(
                "rest_origin",
                &self.rest_base.origin().ascii_serialization(),
            )
            .field("token", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// The address scope a host kind resolves under: global unicast for a cloud
/// kind, and also private ranges for a kind whose base URL the operator typed.
const fn scope_for(kind: ReviewHostKind) -> AddressScope {
    if kind.is_self_hosted() {
        AddressScope::GlobalOrPrivate
    } else {
        AddressScope::Global
    }
}

/// Await `future` under the request deadline, watching `cancel`.
///
/// The future is polled in short slices and is never restarted. It is dropped
/// when the token is set or the deadline passes, which closes any connection
/// it held.
async fn guarded<F: Future>(
    future: F,
    deadline: Instant,
    cancel: &CancelToken,
) -> Result<F::Output, ReviewHostError> {
    let mut future = std::pin::pin!(future);
    loop {
        if cancel.is_cancelled() {
            return Err(ReviewHostError::Cancelled);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ReviewHostError::Timeout);
        }
        if let Ok(output) = tokio::time::timeout(CANCEL_POLL.min(remaining), future.as_mut()).await
        {
            return Ok(output);
        }
    }
}

/// Resolve a `Location` against the current URL and require the REST origin.
///
/// The origin comparison covers scheme, host, and port, so a redirect from
/// `https` to `http`, to another port, or to another name is refused and the
/// token never leaves. The scheme is compared as well: the origin of a
/// `blob:` URL is the origin of the URL it wraps, so the origin alone would
/// accept `blob:https://host/x` as this host.
///
/// A target with a user name or a password is refused. The origin ignores
/// both, and the transport would add them as a second `Authorization` header
/// beside the configured token.
///
/// A host that fixes a query value (Azure DevOps's `api-version`) keeps it on
/// every hop: a target that lacks it gains it, and one that repeats the key or
/// names another value is refused. The joined target obeys the same length
/// bound as a first request, however short its `Location` was.
fn redirect_target(
    current: &Url,
    location: &HeaderValue,
    rest_base: &Url,
    fixed_query: Option<(&str, &str)>,
) -> Result<Url, RedirectRefusal> {
    let location = location.to_str().map_err(|_| RedirectRefusal::Invalid)?;
    if location.len() > MAX_LOCATION_BYTES {
        return Err(RedirectRefusal::Invalid);
    }
    let mut target = current
        .join(location)
        .map_err(|_| RedirectRefusal::Invalid)?;
    if target.origin() != rest_base.origin() || target.scheme() != rest_base.scheme() {
        return Err(RedirectRefusal::CrossOrigin);
    }
    if !target.username().is_empty() || target.password().is_some() {
        return Err(RedirectRefusal::Credentials);
    }
    if let Some((key, value)) = fixed_query {
        let missing = {
            let mut found = target.query_pairs().filter(|(name, _)| name == key);
            match (found.next(), found.next()) {
                (None, _) => true,
                (Some((_, kept)), None) if kept == value => false,
                _ => return Err(RedirectRefusal::Invalid),
            }
        };
        if missing {
            target.query_pairs_mut().append_pair(key, value);
        }
    }
    if target.as_str().len() > MAX_URL_BYTES {
        return Err(RedirectRefusal::Invalid);
    }
    Ok(target)
}

/// Turn a failed send into a typed error.
///
/// A resolver refusal is recorded in `state` and also sits in the error chain.
/// Any other connect failure is a TLS failure when no I/O error is in the
/// chain, which is how `native-tls` handshake errors reach the caller; that
/// split is a heuristic over error text that is never shown.
fn classify_send_error(error: &reqwest::Error, state: &ResolveState) -> ReviewHostError {
    match state.failure().or_else(|| chain_resolve_error(error)) {
        Some(ResolveError::Blocked) => return ReviewHostError::AddressRefused,
        Some(ResolveError::Lookup) => return ReviewHostError::DnsFailed,
        None => {}
    }
    if error.is_timeout() {
        return ReviewHostError::Timeout;
    }
    if error.is_connect() {
        return if chain_has_io_error(error) {
            ReviewHostError::ConnectFailed
        } else {
            ReviewHostError::TlsFailed
        };
    }
    ReviewHostError::Transport
}

/// Refuse any `Content-Encoding` other than identity. The request asks for
/// identity and no decompression feature is compiled in, so an encoded body
/// would be raw compressed bytes.
fn encoding_is_identity(headers: &HeaderMap) -> bool {
    headers.get_all(CONTENT_ENCODING).iter().all(|value| {
        value
            .to_str()
            .is_ok_and(|text| text.trim().eq_ignore_ascii_case("identity"))
    })
}

/// The response headers an adapter may read.
///
/// A header that lists values (`Link`) may arrive as several field lines, so
/// its lines are joined in order with a comma, which is what one line would
/// hold. Every other header keeps its first line. A value over
/// [`MAX_KEPT_HEADER_BYTES`], joined or not, or one that is not text, is left
/// out whole.
fn kept_headers(headers: &HeaderMap) -> Vec<(&'static str, String)> {
    KEPT_HEADERS
        .iter()
        .filter_map(|name| {
            let value = if LIST_HEADERS.contains(name) {
                let lines = headers
                    .get_all(*name)
                    .iter()
                    .map(|line| line.to_str().ok().map(str::trim))
                    .collect::<Option<Vec<_>>>()?;
                if lines.is_empty() {
                    return None;
                }
                lines.join(", ")
            } else {
                headers.get(*name)?.to_str().ok()?.trim().to_owned()
            };
            (value.len() <= MAX_KEPT_HEADER_BYTES).then_some((*name, value))
        })
        .collect()
}

async fn read_response(
    limit: BodyLimit,
    mut response: Response,
    deadline: Instant,
    cancel: &CancelToken,
) -> Result<ReviewResponse, ReviewHostError> {
    if !encoding_is_identity(response.headers()) {
        return Err(ReviewHostError::UnsupportedEncoding);
    }
    let max = limit.read_bytes();
    if limit == BodyLimit::Json
        && response
            .content_length()
            .is_some_and(|declared| declared > u64::try_from(max).unwrap_or(u64::MAX))
    {
        return Err(ReviewHostError::ResponseTooLarge);
    }
    let status = response.status().as_u16();
    let headers = kept_headers(response.headers());

    let mut body: Vec<u8> = Vec::new();
    loop {
        let chunk = guarded(response.chunk(), deadline, cancel)
            .await?
            .map_err(|error| {
                if error.is_timeout() {
                    ReviewHostError::Timeout
                } else {
                    ReviewHostError::BodyReadFailed
                }
            })?;
        let Some(chunk) = chunk else { break };
        let room = max.saturating_sub(body.len());
        if chunk.len() > room {
            match limit {
                BodyLimit::Json => return Err(ReviewHostError::ResponseTooLarge),
                BodyLimit::File => {
                    body.extend_from_slice(chunk.get(..room).unwrap_or_default());
                    break;
                }
            }
        }
        body.extend_from_slice(&chunk);
        // The one byte past the limit proves a file is too large. Waiting for
        // the end of the stream could turn a stalled server into a timeout.
        if limit == BodyLimit::File && body.len() >= max {
            break;
        }
    }
    // Dropping the response closes the connection, including after a cut.
    drop(response);
    Ok(ReviewResponse {
        status,
        headers,
        body,
        limit,
    })
}

#[cfg(test)]
mod tests;

//! Sign in with GitHub through the OAuth device flow, for a `github` review
//! host (ADR-0148).
//!
//! The operator registers an OAuth app on github.com with **Enable Device
//! Flow** ticked and gives OMGCode its client ID, which is not a secret. A
//! sign-in asks GitHub for a device code ([`request_device_code`]), shows the
//! operator the user code, opens [`VERIFICATION_ADDRESS`], and polls the token
//! endpoint at GitHub's interval ([`wait_for_tokens`]) until the operator
//! approves, refuses, or the code expires. The account the token belongs to is
//! read through the review host client ([`read_account`]).
//!
//! The tokens live in the host's two protected slots ([`record`]). GitHub
//! issues expiring tokens to OAuth apps registered from 2027-01-05, and to
//! older apps that opted in: such a token lasts eight hours and comes with a
//! single-use refresh token. [`refresh_if_due`] replaces it before it runs
//! out, with no client secret, which GitHub documents for tokens the device
//! flow issued. A token without a refresh token never expires and is never
//! refreshed.
//!
//! Every address is a constant on `github.com`, so nothing here sends a
//! request to an address a server or the webview chose: GitHub's
//! `verification_uri` must be exactly [`VERIFICATION_ADDRESS`] or the sign-in
//! stops. Error texts are fixed and never quote GitHub, a parameter, or a
//! token.

pub mod record;

use std::path::Path;
use std::time::{Duration, Instant};

use bytes::Bytes;
use omgcode_platform::credentials::{Secret, Zeroizing};
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use serde::Deserialize;
use thiserror::Error;

use super::chatgpt::{SessionLock, SlotStore, now_seconds};
use super::{CONNECT_TIMEOUT, ProviderError, read_error_body, send_request};
use crate::review_host::{BodyLimit, ReviewHostClient, ReviewHostError, ReviewRequest};
use crate::storage::parse_strict_json;
use crate::turn::CancelToken;
use record::{StoredGitHubTokens, load_current, store_next};

/// Where a device code is requested.
pub const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
/// Where a device code or a refresh token is exchanged for tokens.
pub const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
/// The page where the operator types the user code. GitHub's answer must name
/// exactly this address.
pub const VERIFICATION_ADDRESS: &str = "https://github.com/login/device";
/// The one scope requested: read and write access to every public and private
/// repository the account can reach, as the operator asked (ADR-0148).
pub const SCOPE: &str = "repo";
/// The page where the operator revokes an OAuth app's access. GitHub offers
/// no revocation that works without the app's client secret.
pub const REVOKE_PAGE_PREFIX: &str = "https://github.com/settings/connections/applications/";
/// The longest client ID, in bytes.
pub const MAX_CLIENT_ID_BYTES: usize = 64;
/// The longest token, in bytes: the review host token limit.
pub const MAX_TOKEN_BYTES: usize = crate::review_host::MAX_TOKEN_BYTES;
/// Refresh a token with less than this many seconds left. A review or a turn
/// that starts after a refresh check has at least this long before its token
/// runs out.
pub const REFRESH_MARGIN: u64 = 60 * 60;
/// A stored token with less than this many seconds left is not used.
pub const USE_MARGIN: u64 = 60;

/// One request's deadline.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// GitHub's documented default device code lifetime is 900 seconds. A longer
/// one is cut to this, so a sign-in waits at most half an hour.
const MAX_CODE_LIFETIME: u64 = 30 * 60;
/// The shortest and longest poll interval, in seconds. GitHub's documented
/// interval is 5.
const MIN_INTERVAL: u64 = 5;
const MAX_INTERVAL: u64 = 60;
/// What GitHub adds to the interval with each `slow_down`.
const SLOW_DOWN_STEP: u64 = 5;
/// The longest device code, in bytes. GitHub documents 40 characters.
const MAX_DEVICE_CODE_BYTES: usize = 256;
/// The longest access token lifetime accepted. GitHub documents 28,800
/// seconds.
const MAX_EXPIRES_IN: u64 = 24 * 60 * 60;
/// The longest refresh token lifetime accepted. GitHub documents 15,897,600
/// seconds, six months.
const MAX_REFRESH_EXPIRES_IN: u64 = 400 * 24 * 60 * 60;
/// The most scopes and the longest scope kept.
const MAX_SCOPES: usize = 32;
const MAX_SCOPE_BYTES: usize = 64;
/// How often a pause looks at its cancel token.
const PAUSE_STEP: Duration = Duration::from_millis(50);

/// The device flow's addresses. Production code can only use
/// [`DeviceEndpoints::github`]; tests point both at a loopback server.
#[derive(Clone, Debug)]
pub struct DeviceEndpoints {
    device_code: Url,
    token: Url,
    https_only: bool,
}

impl DeviceEndpoints {
    /// GitHub's documented addresses.
    ///
    /// # Panics
    ///
    /// Never: the addresses are constants that parse.
    #[must_use]
    pub fn github() -> Self {
        let parse = |text: &str| Url::parse(text).expect("a constant GitHub address parses");
        Self {
            device_code: parse(DEVICE_CODE_URL),
            token: parse(TOKEN_URL),
            https_only: true,
        }
    }

    /// Both addresses on one loopback test server.
    #[cfg(test)]
    pub(crate) fn loopback(base: &str) -> Self {
        let parse = |path: &str| Url::parse(&format!("{base}{path}")).expect("test address");
        Self {
            device_code: parse("/login/device/code"),
            token: parse("/login/oauth/access_token"),
            https_only: false,
        }
    }
}

/// Why a GitHub sign-in or refresh failed. The texts are fixed and never
/// quote GitHub, a parameter, or a token.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum GitHubSignInError {
    /// The operator cancelled.
    #[error("the GitHub sign-in was cancelled")]
    Cancelled,
    /// The code expired before the operator approved it.
    #[error("the GitHub code expired before it was approved; start the sign-in again")]
    Expired,
    /// The operator refused the request on GitHub.
    #[error("the GitHub sign-in was refused on GitHub")]
    AccessDenied,
    /// The OAuth app does not allow the device flow.
    #[error(
        "the OAuth app does not allow the device flow; tick Enable Device Flow in the app's settings on GitHub"
    )]
    DeviceFlowDisabled,
    /// GitHub did not accept the client ID.
    #[error("GitHub did not accept the client ID; check it against the OAuth app's settings")]
    ClientRefused,
    /// GitHub refused the request for another documented reason.
    #[error("GitHub refused the sign-in request")]
    Refused,
    /// GitHub answered with a failure status.
    #[error("GitHub answered with HTTP status {0}")]
    HttpStatus(u16),
    /// GitHub's answer was not the documented shape.
    #[error("GitHub returned an answer that is not the documented shape")]
    Malformed,
    /// GitHub could not be reached.
    #[error("GitHub could not be reached")]
    Transport,
    /// The system browser could not be started.
    #[error("the system browser could not be opened for the GitHub sign-in")]
    Browser,
    /// The account behind the token could not be read.
    #[error("the GitHub account that approved the sign-in could not be read")]
    AccountUnreadable,
    /// The stored sign-in was refused, has expired, or was ended; the operator
    /// must sign in again.
    #[error("the GitHub sign-in has ended; sign in with GitHub again")]
    SignInRequired,
    /// The stored token has run out and was not refreshed in time.
    #[error(
        "the GitHub token has expired; it is refreshed before each turn and review, or sign in with GitHub again"
    )]
    TokenExpired,
    /// The protected token store or the session lock could not be used.
    #[error("the GitHub sign-in's protected token store could not be used")]
    TokenStore,
    /// A refresh request was sent and its outcome was not recorded, so the
    /// stored access token may be one GitHub has ended.
    #[error(
        "a GitHub token refresh did not finish; the next review or tool turn tries it again, or sign in again"
    )]
    RefreshUnfinished,
    /// GitHub issued a token without the `repo` scope the sign-in asked for.
    #[error(
        "GitHub granted the token without the repo scope; check the OAuth app and sign in again"
    )]
    ScopeMissing,
    /// A token poll was sent and its answer was missing, cut short, or not
    /// an OAuth refusal, so GitHub may have issued a token that never
    /// arrived.
    #[error(
        "GitHub's answer to a token request was missing or unusable, so it may have issued a token that was not received"
    )]
    TokenUncertain,
}

impl GitHubSignInError {
    /// A stable code for front ends and tests.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Expired => "github_code_expired",
            Self::AccessDenied => "access_denied",
            Self::DeviceFlowDisabled => "device_flow_disabled",
            Self::ClientRefused => "github_client_refused",
            Self::Refused => "github_refused",
            Self::HttpStatus(_) => "http_status",
            Self::Malformed => "malformed_response",
            Self::Transport => "transport",
            Self::Browser => "browser_unavailable",
            Self::AccountUnreadable => "github_account_unreadable",
            Self::SignInRequired => "signin_required",
            Self::TokenExpired => "github_token_expired",
            Self::TokenStore => "token_store_unavailable",
            Self::ScopeMissing => "github_scope_missing",
            Self::RefreshUnfinished => "github_refresh_unfinished",
            Self::TokenUncertain => "github_token_uncertain",
        }
    }
}

const fn provider_to_sign_in(error: &ProviderError) -> GitHubSignInError {
    match error {
        ProviderError::Cancelled => GitHubSignInError::Cancelled,
        _ => GitHubSignInError::Transport,
    }
}

/// Whether `text` can be an OAuth app's client ID: 1 to
/// [`MAX_CLIENT_ID_BYTES`] ASCII letters, digits, dots, hyphens, and
/// underscores. GitHub's client IDs are such text (for example `Ov23li` and 14
/// more characters); anything else is refused before a request is made.
#[must_use]
pub fn valid_client_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_CLIENT_ID_BYTES
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// Whether `text` can be a GitHub login: 1 to 39 ASCII letters, digits, and
/// hyphens.
#[must_use]
pub fn valid_login(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 39
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Whether `text` can be a granted scope: 1 to 64 bytes of lower-case ASCII
/// letters, digits, `:`, and `_`, as GitHub's documented scopes are.
#[must_use]
pub fn valid_scope(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_SCOPE_BYTES
        && text.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b':' | b'_')
        })
}

/// Whether `text` is a user code as GitHub documents it: eight upper-case
/// letters or digits with a hyphen in the middle.
#[must_use]
pub fn valid_user_code(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 9
        && bytes.iter().enumerate().all(|(index, byte)| {
            if index == 4 {
                *byte == b'-'
            } else {
                byte.is_ascii_uppercase() || byte.is_ascii_digit()
            }
        })
}

/// A device code GitHub issued. The device code zeroes itself on drop and
/// `Debug` redacts it; the user code is shown to the operator.
pub struct DeviceCode {
    device_code: Zeroizing<String>,
    user_code: String,
    expires_in: u64,
    interval: u64,
    /// When the code expires, counted from when its answer arrived, so time
    /// spent opening the browser comes out of its lifetime.
    deadline: Instant,
}

impl DeviceCode {
    /// The code the operator types on [`VERIFICATION_ADDRESS`].
    #[must_use]
    pub fn user_code(&self) -> &str {
        &self.user_code
    }

    /// How long the codes stay valid, in seconds, at most half an hour.
    #[must_use]
    pub const fn expires_in(&self) -> u64 {
        self.expires_in
    }
}

impl std::fmt::Debug for DeviceCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceCode")
            .field("user_code", &self.user_code)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

/// The tokens of one sign-in or refresh. Both tokens zero themselves on drop.
pub struct GitHubTokens {
    /// The bearer token for API and Git requests.
    pub access_token: Zeroizing<String>,
    /// The single-use refresh token of an expiring token, if any.
    pub refresh_token: Option<Zeroizing<String>>,
    /// When the access token expires, in seconds since the Unix epoch. `None`
    /// for a token that does not expire.
    pub expires_at: Option<u64>,
    /// When the refresh token expires, if GitHub said.
    pub refresh_expires_at: Option<u64>,
    /// The granted scopes, as GitHub reported them.
    pub scopes: Vec<String>,
}

impl std::fmt::Debug for GitHubTokens {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitHubTokens")
            .field("refreshable", &self.refresh_token.is_some())
            .field("expires_at", &self.expires_at)
            .field("refresh_expires_at", &self.refresh_expires_at)
            .field("scopes", &self.scopes)
            .finish_non_exhaustive()
    }
}

/// The account a token belongs to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitHubAccount {
    /// GitHub's numeric user identifier, which a rename does not change.
    pub id: u64,
    /// The login at the time of the sign-in, for display.
    pub login: String,
}

/// Ask GitHub for a device code for `client_id` with the [`SCOPE`] scope.
///
/// # Errors
///
/// [`GitHubSignInError::ClientRefused`] or
/// [`GitHubSignInError::DeviceFlowDisabled`] when GitHub says so, and the
/// other variants for a failed request or an answer that is not the
/// documented shape, including a `verification_uri` other than
/// [`VERIFICATION_ADDRESS`].
pub fn request_device_code(
    endpoints: &DeviceEndpoints,
    client_id: &str,
    cancel: &CancelToken,
) -> Result<DeviceCode, GitHubSignInError> {
    if !valid_client_id(client_id) {
        return Err(GitHubSignInError::ClientRefused);
    }
    let form = form_body(&[("client_id", client_id), ("scope", SCOPE)]);
    if cancel.is_cancelled() {
        return Err(GitHubSignInError::Cancelled);
    }
    let (status, body) = exchange(
        endpoints,
        &endpoints.device_code,
        form,
        REQUEST_TIMEOUT,
        cancel,
    )?;
    let mut answer = parse_answer(status, body.as_deref().map(Vec::as_slice))?;
    if let Some(code) = answer.error.take() {
        return Err(oauth_refusal(&code));
    }
    if !(200..300).contains(&status) {
        return Err(GitHubSignInError::HttpStatus(status));
    }
    let device_code = answer
        .device_code
        .take()
        .ok_or(GitHubSignInError::Malformed)?;
    let user_code = answer
        .user_code
        .take()
        .ok_or(GitHubSignInError::Malformed)?;
    let verification = answer
        .verification_uri
        .take()
        .ok_or(GitHubSignInError::Malformed)?;
    let expires_in = answer
        .expires_in
        .filter(|seconds| *seconds > 0)
        .ok_or(GitHubSignInError::Malformed)?;
    let interval = answer.interval.unwrap_or(MIN_INTERVAL);
    if device_code.is_empty()
        || device_code.len() > MAX_DEVICE_CODE_BYTES
        || !device_code.bytes().all(|byte| byte.is_ascii_graphic())
        || !valid_user_code(&user_code)
        || verification != VERIFICATION_ADDRESS
    {
        return Err(GitHubSignInError::Malformed);
    }
    let expires_in = expires_in.min(MAX_CODE_LIFETIME);
    Ok(DeviceCode {
        device_code,
        user_code,
        expires_in,
        interval: interval.clamp(MIN_INTERVAL, MAX_INTERVAL),
        // At most half an hour ahead, which every clock can represent.
        deadline: Instant::now() + Duration::from_secs(expires_in),
    })
}

/// How a wait pauses between polls. Production code uses [`pause`]; tests
/// pass one that returns at once.
pub type Pause<'a> = &'a dyn Fn(Duration, &CancelToken) -> Result<(), GitHubSignInError>;

/// Sleep for `duration` in short steps, stopping early when `cancel` is set.
/// A duration too long for the clock to represent waits until `cancel` is
/// set.
///
/// # Errors
///
/// [`GitHubSignInError::Cancelled`] when `cancel` is set.
pub fn pause(duration: Duration, cancel: &CancelToken) -> Result<(), GitHubSignInError> {
    let end = Instant::now().checked_add(duration);
    loop {
        if cancel.is_cancelled() {
            return Err(GitHubSignInError::Cancelled);
        }
        let step = match end {
            Some(end) => {
                let now = Instant::now();
                if now >= end {
                    return Ok(());
                }
                PAUSE_STEP.min(end - now)
            }
            None => PAUSE_STEP,
        };
        std::thread::sleep(step);
    }
}

/// Poll for the tokens of `code` until the operator approves or refuses it,
/// the code expires, or `cancel` is set. Each poll waits GitHub's interval
/// first, and a `slow_down` lengthens it by five seconds, or to the interval
/// the answer names if that is longer, up to one minute. The code's lifetime
/// counts from when GitHub issued it, and no wait or request runs past it.
///
/// # Errors
///
/// [`GitHubSignInError::Expired`] when the code's lifetime passes between
/// polls or GitHub answers that it expired,
/// [`GitHubSignInError::AccessDenied`] and the other refusals for an OAuth
/// error answer, [`GitHubSignInError::Cancelled`] for a cancel between polls,
/// and [`GitHubSignInError::TokenUncertain`] for any other failure once a
/// poll was sent, a cancel or the code's end cutting it short included,
/// since GitHub may then have issued a token.
pub fn wait_for_tokens(
    endpoints: &DeviceEndpoints,
    client_id: &str,
    code: &DeviceCode,
    pause: Pause<'_>,
    cancel: &CancelToken,
) -> Result<GitHubTokens, GitHubSignInError> {
    let deadline = code.deadline;
    let left = || deadline.saturating_duration_since(Instant::now());
    let mut interval = code.interval;
    loop {
        if left().is_zero() {
            return Err(GitHubSignInError::Expired);
        }
        pause(Duration::from_secs(interval).min(left()), cancel)?;
        if left().is_zero() {
            return Err(GitHubSignInError::Expired);
        }
        let form = form_body(&[
            ("client_id", client_id),
            ("device_code", &code.device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ]);
        if cancel.is_cancelled() {
            return Err(GitHubSignInError::Cancelled);
        }
        // From here GitHub may issue the token in its answer. Only an OAuth
        // error answer shows it did not; a failed or cut-short request, a
        // body that could not be read before the code's end, a failed status,
        // or an answer that is not the documented shape may have carried one.
        let limit = REQUEST_TIMEOUT.min(left());
        let (status, body) = exchange(endpoints, &endpoints.token, form, limit, cancel)
            .map_err(|_| GitHubSignInError::TokenUncertain)?;
        let mut answer = parse_answer(status, body.as_deref().map(Vec::as_slice))
            .map_err(|_| GitHubSignInError::TokenUncertain)?;
        match answer.error.take().as_deref() {
            None => {
                return checked_tokens(status, &mut answer, now_seconds())
                    .map_err(|_| GitHubSignInError::TokenUncertain);
            }
            Some("authorization_pending") => {}
            Some("slow_down") => {
                let stepped = interval.saturating_add(SLOW_DOWN_STEP);
                interval = answer
                    .interval
                    .map_or(stepped, |named| named.max(stepped))
                    .clamp(MIN_INTERVAL, MAX_INTERVAL);
            }
            // The table names `expired_token`; its text says `token_expired`.
            Some("expired_token" | "token_expired") => return Err(GitHubSignInError::Expired),
            Some(other) => return Err(oauth_refusal(other)),
        }
    }
}

/// Exchange a refresh token for a new token pair. GitHub spends the refresh
/// token and the old access token at once.
///
/// # Errors
///
/// [`GitHubSignInError::SignInRequired`] when GitHub refuses the refresh
/// token, and the other variants for a failed request or an answer that is
/// not the documented shape. An answer without a new refresh token is
/// malformed, since the old one is spent.
pub fn refresh(
    endpoints: &DeviceEndpoints,
    client_id: &str,
    refresh_token: &str,
    cancel: &CancelToken,
) -> Result<GitHubTokens, GitHubSignInError> {
    if cancel.is_cancelled() {
        return Err(GitHubSignInError::Cancelled);
    }
    send_refresh(endpoints, client_id, refresh_token, cancel)
}

/// Send the refresh request at once: the caller has checked `cancel`, so a
/// [`GitHubSignInError::Cancelled`] from here cut a request that may have
/// been sent.
fn send_refresh(
    endpoints: &DeviceEndpoints,
    client_id: &str,
    refresh_token: &str,
    cancel: &CancelToken,
) -> Result<GitHubTokens, GitHubSignInError> {
    let form = form_body(&[
        ("client_id", client_id),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ]);
    let (status, body) = exchange(endpoints, &endpoints.token, form, REQUEST_TIMEOUT, cancel)?;
    let mut answer = parse_answer(status, body.as_deref().map(Vec::as_slice))?;
    match answer.error.take().as_deref() {
        None => {}
        Some("bad_refresh_token" | "invalid_grant") => {
            return Err(GitHubSignInError::SignInRequired);
        }
        Some(other) => return Err(oauth_refusal(other)),
    }
    let tokens = checked_tokens(status, &mut answer, now_seconds())?;
    if tokens.refresh_token.is_none() {
        return Err(GitHubSignInError::Malformed);
    }
    Ok(tokens)
}

/// Read the account `client`'s token belongs to, from `GET /user` on
/// `api.github.com`.
///
/// # Errors
///
/// [`GitHubSignInError::Cancelled`], or
/// [`GitHubSignInError::AccountUnreadable`] for any failure, with no host
/// text.
pub fn read_account(
    client: &ReviewHostClient,
    cancel: &CancelToken,
) -> Result<GitHubAccount, GitHubSignInError> {
    let request = ReviewRequest::get(&["user"], BodyLimit::Json)
        .map_err(|_| GitHubSignInError::AccountUnreadable)?;
    let response = client.get(&request, cancel).map_err(|error| match error {
        ReviewHostError::Cancelled => GitHubSignInError::Cancelled,
        _ => GitHubSignInError::AccountUnreadable,
    })?;
    if response.status() != 200 {
        return Err(GitHubSignInError::AccountUnreadable);
    }
    let value =
        parse_strict_json(response.body()).map_err(|_| GitHubSignInError::AccountUnreadable)?;
    let id = value
        .get("id")
        .and_then(serde_json::Value::as_u64)
        .filter(|id| *id > 0)
        .ok_or(GitHubSignInError::AccountUnreadable)?;
    let login = value
        .get("login")
        .and_then(serde_json::Value::as_str)
        .filter(|login| valid_login(login))
        .ok_or(GitHubSignInError::AccountUnreadable)?;
    Ok(GitHubAccount {
        id,
        login: login.to_owned(),
    })
}

/// What [`refresh_if_due`] did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefreshOutcome {
    /// The token has more than [`REFRESH_MARGIN`] left, or never expires.
    NotDue,
    /// A new token pair was stored.
    Refreshed,
}

/// The sign-in a host's binding names: the slots' identifier and the
/// registration both slots must carry.
#[derive(Clone, Copy, Debug)]
pub struct SignInSlots<'a> {
    /// The bound credential identifier, which names the first slot.
    pub binding_id: &'a omgcode_platform::credentials::CredentialId,
    /// The OAuth app's client ID.
    pub client_id: &'a str,
    /// The GitHub account's numeric identifier.
    pub account_id: u64,
}

/// Refresh the sign-in's token when fewer than [`REFRESH_MARGIN`] seconds are
/// left, or when an earlier refresh did not finish. The session lock is held
/// across the request, so two processes never spend the same refresh token,
/// and the caller must hold no settings lock: a reader of the token takes the
/// settings lock first and then this one.
///
/// A refresh marker is written durably before the request is sent, because
/// GitHub ends the old pair when it answers. Readers refuse the old token
/// while it is there. It is removed once the new pair is stored, once an
/// OAuth error answer to a refresh that started without it shows GitHub kept
/// the old pair (see `kept_the_pair`), or when a cancel stops that refresh
/// before its request; a request with no answer, a failed status with no
/// OAuth answer, an OAuth error code OMGCode does not name, a spent refresh
/// token, a pair that could not be stored, or any refusal of a retry leaves
/// it.
///
/// # Errors
///
/// [`GitHubSignInError::SignInRequired`] for an ended sign-in, a refused or
/// expired refresh token, or a new pair that could not be stored;
/// [`GitHubSignInError::ScopeMissing`] for a new pair that names scopes
/// without `repo`; [`GitHubSignInError::TokenStore`] for a store, lock, or
/// marker that cannot be used; and the request's other failures.
pub fn refresh_if_due(
    storage_root: &Path,
    store: &dyn SlotStore,
    endpoints: &DeviceEndpoints,
    slots: SignInSlots<'_>,
    cancel: &CancelToken,
) -> Result<RefreshOutcome, GitHubSignInError> {
    let lock = SessionLock::acquire(storage_root, slots.binding_id, cancel)
        .map_err(|_| lock_failure(cancel))?;
    if lock
        .is_signed_out()
        .map_err(|_| GitHubSignInError::TokenStore)?
    {
        return Err(GitHubSignInError::SignInRequired);
    }
    let current = load_current(store, slots)?;
    // A refresh that did not finish may have spent the pair on GitHub, so it
    // is tried again whether or not the token is due.
    let unfinished = lock
        .is_refreshing()
        .map_err(|_| GitHubSignInError::TokenStore)?;
    let now = now_seconds();
    let due = current
        .tokens
        .expires_at
        .is_some_and(|expires_at| expires_at <= now.saturating_add(REFRESH_MARGIN));
    if !unfinished && !due {
        return Ok(RefreshOutcome::NotDue);
    }
    let refresh_token = current
        .tokens
        .refresh_token
        .as_ref()
        .ok_or(GitHubSignInError::SignInRequired)?;
    if current
        .tokens
        .refresh_expires_at
        .is_some_and(|refresh_expires_at| refresh_expires_at <= now)
    {
        // The refresh token is dead; nothing can renew this sign-in. The
        // refresh marker, if any, stays if this cannot be written.
        let _ = lock.mark_signed_out();
        return Err(GitHubSignInError::SignInRequired);
    }
    if cancel.is_cancelled() {
        return Err(GitHubSignInError::Cancelled);
    }
    lock.mark_refreshing()
        .map_err(|_| GitHubSignInError::TokenStore)?;
    // This is the last check before the request: a cancel seen here stops
    // the refresh with nothing sent, so a marker this refresh wrote is
    // removed. Nothing checks `cancel` again before the request is sent, so a
    // cancel the request reports may have cut one GitHub received, and the
    // marker then stays.
    if cancel.is_cancelled() {
        if !unfinished {
            let _ = lock.clear_refreshing();
        }
        return Err(GitHubSignInError::Cancelled);
    }
    let mut fresh = match send_refresh(endpoints, slots.client_id, refresh_token, cancel) {
        Ok(fresh) => fresh,
        Err(error) => {
            if kept_the_pair(error) && !unfinished {
                // GitHub answered and kept the old pair, so readers may use
                // it again. A retry's refusal does not show what became of
                // the earlier request, which may have spent the pair, so a
                // marker that was already there stays until a pair is stored.
                let _ = lock.clear_refreshing();
            } else if error == GitHubSignInError::SignInRequired {
                // The refresh token is dead; nothing can renew this sign-in.
                // The refresh marker stays even if this one cannot be written.
                let _ = lock.mark_signed_out();
            }
            return Err(error);
        }
    };
    // The old pair is spent from here. An answer that names scopes without
    // `repo` narrowed the grant the operator confirmed, so it is not stored
    // and the sign-in ends; one that names none keeps the recorded scopes.
    if fresh.scopes.is_empty() {
        fresh.scopes.clone_from(&current.tokens.scopes);
    } else if !fresh.scopes.iter().any(|scope| scope == SCOPE) {
        // The refresh marker stays if the sign-out marker cannot be written.
        let _ = lock.mark_signed_out();
        return Err(GitHubSignInError::ScopeMissing);
    }
    // A pair that cannot be stored ends the sign-in under the lock. The
    // refresh marker stays either way, so no reader gets the ended token even
    // if the sign-out marker cannot be written.
    if store_next(store, slots, &current, &fresh).is_err() {
        let _ = lock.mark_signed_out();
        return Err(GitHubSignInError::SignInRequired);
    }
    // Until the marker is removed readers refuse the new token too, and the
    // next refresh renews it again.
    lock.clear_refreshing()
        .map_err(|_| GitHubSignInError::TokenStore)?;
    drop(lock);
    Ok(RefreshOutcome::Refreshed)
}

/// Whether a failed refresh shows that GitHub answered and kept the old pair:
/// an OAuth error answer that refuses the client before any token is looked
/// at, `incorrect_client_credentials` or `device_flow_disabled`. Anything
/// else may have spent it: a request with no answer, a failed status with no
/// OAuth answer, which a proxy may send after GitHub handled the request, a
/// success answer that could not be used, or an OAuth error code OMGCode does
/// not name, whose meaning it cannot know.
const fn kept_the_pair(error: GitHubSignInError) -> bool {
    matches!(
        error,
        GitHubSignInError::ClientRefused | GitHubSignInError::DeviceFlowDisabled
    )
}

/// The sign-in's current access token, read with no request. The session
/// lock is taken, so a refresh that is running finishes first and the token
/// returned is the one GitHub honours.
///
/// # Errors
///
/// [`GitHubSignInError::SignInRequired`] for an ended sign-in or a refresh
/// token past its recorded expiry,
/// [`GitHubSignInError::RefreshUnfinished`] while a refresh's outcome is not
/// recorded, [`GitHubSignInError::TokenExpired`] for a token with less than
/// [`USE_MARGIN`] seconds left, and [`GitHubSignInError::TokenStore`] for a
/// store or lock that cannot be used.
pub fn stored_access_token(
    storage_root: &Path,
    store: &dyn SlotStore,
    slots: SignInSlots<'_>,
) -> Result<Secret, GitHubSignInError> {
    let lock = SessionLock::acquire(storage_root, slots.binding_id, &CancelToken::new())
        .map_err(|_| GitHubSignInError::TokenStore)?;
    if lock
        .is_signed_out()
        .map_err(|_| GitHubSignInError::TokenStore)?
    {
        return Err(GitHubSignInError::SignInRequired);
    }
    let current: StoredGitHubTokens = load_current(store, slots)?;
    let now = now_seconds();
    // A refresh token past its recorded expiry ends the sign-in, whether or
    // not a refresh managed to write the signed-out marker, and whether or
    // not a refresh marker remains: no refresh can renew it, so the answer
    // is to sign in again rather than to wait for one.
    if current
        .tokens
        .refresh_expires_at
        .is_some_and(|refresh_expires_at| refresh_expires_at <= now)
    {
        return Err(GitHubSignInError::SignInRequired);
    }
    // GitHub may have ended this token in a refresh whose new pair was not
    // stored.
    if lock
        .is_refreshing()
        .map_err(|_| GitHubSignInError::TokenStore)?
    {
        return Err(GitHubSignInError::RefreshUnfinished);
    }
    if current
        .tokens
        .expires_at
        .is_some_and(|expires_at| expires_at <= now.saturating_add(USE_MARGIN))
    {
        return Err(GitHubSignInError::TokenExpired);
    }
    Secret::new(current.tokens.access_token.as_bytes().to_vec())
        .map_err(|_| GitHubSignInError::TokenStore)
}

/// End a sign-in whose binding's replacement or removal is recorded: wait for
/// a refresh that is running, then write the session's sign-out marker, so
/// no later refresh reads or writes its slots. The caller deletes both slots
/// while it holds the returned lock.
///
/// # Errors
///
/// [`GitHubSignInError::TokenStore`] when the lock cannot be taken or the
/// marker cannot be written. The caller then keeps both slots: deleting them
/// without the marker could let a waiting refresh write a token afterwards.
pub fn end_session(
    storage_root: &Path,
    binding_id: &omgcode_platform::credentials::CredentialId,
) -> Result<SessionLock, GitHubSignInError> {
    let lock = SessionLock::acquire(storage_root, binding_id, &CancelToken::new())
        .map_err(|_| GitHubSignInError::TokenStore)?;
    lock.mark_signed_out()
        .map_err(|_| GitHubSignInError::TokenStore)?;
    Ok(lock)
}

fn lock_failure(cancel: &CancelToken) -> GitHubSignInError {
    // `SessionLock::acquire` reports through the ChatGPT error type, so the
    // cancel token says whether it stopped for a cancel or a lock failure.
    if cancel.is_cancelled() {
        GitHubSignInError::Cancelled
    } else {
        GitHubSignInError::TokenStore
    }
}

fn oauth_refusal(code: &str) -> GitHubSignInError {
    match code {
        "access_denied" => GitHubSignInError::AccessDenied,
        "device_flow_disabled" => GitHubSignInError::DeviceFlowDisabled,
        "incorrect_client_credentials" => GitHubSignInError::ClientRefused,
        "expired_token" | "token_expired" => GitHubSignInError::Expired,
        _ => GitHubSignInError::Refused,
    }
}

/// Check a token answer.
fn checked_tokens(
    status: u16,
    answer: &mut Answer,
    now: u64,
) -> Result<GitHubTokens, GitHubSignInError> {
    if !(200..300).contains(&status) {
        return Err(GitHubSignInError::HttpStatus(status));
    }
    if !answer
        .token_type
        .as_deref()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("bearer"))
    {
        return Err(GitHubSignInError::Malformed);
    }
    let access_token = answer
        .access_token
        .take()
        .filter(|token| valid_token(token))
        .ok_or(GitHubSignInError::Malformed)?;
    let refresh_token = match answer.refresh_token.take() {
        Some(token) if valid_token(&token) => Some(token),
        Some(_) => return Err(GitHubSignInError::Malformed),
        None => None,
    };
    let expires_at = match answer.expires_in {
        Some(seconds) if (1..=MAX_EXPIRES_IN).contains(&seconds) => {
            Some(now.saturating_add(seconds))
        }
        Some(_) => return Err(GitHubSignInError::Malformed),
        None => None,
    };
    // An expiring token comes with a refresh token, and only an expiring one
    // does: either alone could never be renewed or never needs to be.
    if expires_at.is_some() != refresh_token.is_some() {
        return Err(GitHubSignInError::Malformed);
    }
    let refresh_expires_at = match answer.refresh_token_expires_in {
        Some(seconds) if (1..=MAX_REFRESH_EXPIRES_IN).contains(&seconds) => {
            Some(now.saturating_add(seconds))
        }
        Some(_) => return Err(GitHubSignInError::Malformed),
        None => None,
    };
    let scopes = parse_scopes(answer.scope.as_deref().unwrap_or(""))?;
    Ok(GitHubTokens {
        access_token,
        refresh_token,
        expires_at,
        refresh_expires_at,
        scopes,
    })
}

/// GitHub separates granted scopes with commas (`repo,gist`).
fn parse_scopes(text: &str) -> Result<Vec<String>, GitHubSignInError> {
    let scopes = text
        .split([',', ' '])
        .map(str::trim)
        .filter(|scope| !scope.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if scopes.len() > MAX_SCOPES || !scopes.iter().all(|scope| valid_scope(scope)) {
        return Err(GitHubSignInError::Malformed);
    }
    Ok(scopes)
}

fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_TOKEN_BYTES
        && token.bytes().all(|byte| byte.is_ascii_graphic())
}

/// One answer of either endpoint. GitHub answers a pending poll with HTTP 200
/// and an `error` field, so the status alone does not say whether a request
/// succeeded.
///
/// It is read straight from the zeroing response body: each secret moves into
/// [`Zeroizing`] as it is read, and a duplicate key, a wrong type, or trailing
/// data drops a partly read answer whose secrets are zeroed. `serde_json`
/// unescapes a string with an escape through a scratch buffer that is not
/// zeroed; GitHub's tokens need no escaping, so that is assumed not to happen,
/// as for the ChatGPT sign-in.
#[derive(Default)]
struct Answer {
    device_code: Option<Zeroizing<String>>,
    user_code: Option<String>,
    verification_uri: Option<String>,
    expires_in: Option<u64>,
    interval: Option<u64>,
    access_token: Option<Zeroizing<String>>,
    refresh_token: Option<Zeroizing<String>>,
    refresh_token_expires_in: Option<u64>,
    token_type: Option<String>,
    scope: Option<String>,
    error: Option<String>,
}

impl<'de> Deserialize<'de> for Answer {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct AnswerVisitor;
        impl<'de> serde::de::Visitor<'de> for AnswerVisitor {
            type Value = Answer;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a GitHub OAuth answer object without duplicate keys")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                // Every early return drops `answer`, which zeroes its secrets.
                let mut answer = Answer::default();
                let mut seen = std::collections::BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(serde::de::Error::custom("duplicate JSON object key"));
                    }
                    match key.as_str() {
                        "device_code" => answer.device_code = secret(&mut map)?,
                        "access_token" => answer.access_token = secret(&mut map)?,
                        "refresh_token" => answer.refresh_token = secret(&mut map)?,
                        "user_code" => answer.user_code = map.next_value()?,
                        "verification_uri" => answer.verification_uri = map.next_value()?,
                        "expires_in" => answer.expires_in = map.next_value()?,
                        "interval" => answer.interval = map.next_value()?,
                        "refresh_token_expires_in" => {
                            answer.refresh_token_expires_in = map.next_value()?;
                        }
                        "token_type" => answer.token_type = map.next_value()?,
                        "scope" => answer.scope = map.next_value()?,
                        "error" => answer.error = map.next_value()?,
                        _ => {
                            map.next_value::<crate::storage::StrictValue>()?;
                        }
                    }
                }
                Ok(answer)
            }
        }
        deserializer.deserialize_map(AnswerVisitor)
    }
}

/// Move a secret string straight into [`Zeroizing`] as it is read.
fn secret<'de, A>(map: &mut A) -> Result<Option<Zeroizing<String>>, A::Error>
where
    A: serde::de::MapAccess<'de>,
{
    map.next_value::<Option<String>>()
        .map(|text| text.map(Zeroizing::new))
}

/// Parse an answer. A failed status whose body is not an OAuth answer, such
/// as an empty or HTML 503 page, is reported by its status; a success must
/// parse. A recognised OAuth refusal is kept whatever the status.
fn parse_answer(status: u16, body: Option<&[u8]>) -> Result<Answer, GitHubSignInError> {
    // `from_slice` also refuses trailing data.
    let parsed = body.and_then(|body| serde_json::from_slice::<Answer>(body).ok());
    match parsed {
        Some(answer) => Ok(answer),
        None if (200..300).contains(&status) => Err(GitHubSignInError::Malformed),
        None => Err(GitHubSignInError::HttpStatus(status)),
    }
}

/// Encode a form body without placing secrets in a temporary URL.
fn form_body(pairs: &[(&str, &str)]) -> Zeroizing<String> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut body = Zeroizing::new(String::with_capacity(1024));
    for (index, (name, value)) in pairs.iter().enumerate() {
        if index > 0 {
            body.push('&');
        }
        for (position, text) in [*name, *value].into_iter().enumerate() {
            if position == 1 {
                body.push('=');
            }
            for byte in text.bytes() {
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                    body.push(char::from(byte));
                } else {
                    body.push('%');
                    body.push(char::from(HEX[usize::from(byte >> 4)]));
                    body.push(char::from(HEX[usize::from(byte & 0x0f)]));
                }
            }
        }
    }
    body
}

/// The client for one device-flow request: the shared builder's TLS 1.2
/// floor (ADR-0173), HTTPS only unless a loopback test says otherwise, no
/// proxy, no redirect, no retry, and a 30-second deadline.
fn device_client(endpoints: &DeviceEndpoints) -> reqwest::Result<Client> {
    crate::http_client::builder()
        .no_proxy()
        .https_only(endpoints.https_only)
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
}

/// An answer's status and its body, `None` when the body was too long.
type Answered = (u16, Option<Zeroizing<Vec<u8>>>);

/// Post one form on a single-thread runtime made for it, with no proxy, no
/// redirect, no retry, and a deadline of `limit`, at most 30 seconds, and
/// read at most 64 KiB of the answer. A longer body is returned as `None`.
///
/// Callers check `cancel` just before calling, so every request they decide
/// not to send is stopped there; a cancel seen in here may cut a request
/// that was already sent.
fn exchange(
    endpoints: &DeviceEndpoints,
    url: &Url,
    body: Zeroizing<String>,
    limit: Duration,
    cancel: &CancelToken,
) -> Result<Answered, GitHubSignInError> {
    let client = device_client(endpoints).map_err(|_| GitHubSignInError::Transport)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|_| GitHubSignInError::Transport)?;
    runtime.block_on(async {
        let build = |remaining: Duration| {
            client
                .post(url.clone())
                .timeout(remaining)
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .header(reqwest::header::ACCEPT, "application/json")
                .header(reqwest::header::USER_AGENT, "OMGCode")
                .body(Bytes::from_owner(Zeroizing::new(body.as_bytes().to_vec())))
        };
        let mut response = send_request(limit.min(REQUEST_TIMEOUT), build, cancel)
            .await
            .map_err(|error| provider_to_sign_in(&error))?;
        let status = response.status().as_u16();
        // A token answer holds both tokens; the reader zeroes it on every exit.
        let body = read_error_body(&mut response, cancel)
            .await
            .map_err(|error| provider_to_sign_in(&error))?;
        Ok((status, body))
    })
}

#[cfg(test)]
mod tests;

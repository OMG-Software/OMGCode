//! Check GitHub for a newer OMGCode and download one package (ADR-0162).
//!
//! Only the desktop shell calls this, and only while the operator has turned
//! **Check for updates** on. It is never a model tool, and nothing it reads
//! grants any authority.
//!
//! - [`check_latest`] sends one `GET` to GitHub's REST API for the release
//!   tagged `latest` of `OMG-Software/OMGCode`. The address is a constant:
//!   no caller, setting, or webview chooses it. Redirects are refused, and
//!   the body is bounded to 1 MiB. The version comes from the asset names,
//!   `omgcode-<version>-<platform>`, which every asset must agree on.
//! - [`download_package`] fetches `SHA256SUMS` and then one package of that
//!   release from `https://github.com/OMG-Software/OMGCode/releases/download/latest/`,
//!   following at most five redirects, each to HTTPS on the default port of
//!   `github.com`, `objects.githubusercontent.com`, or
//!   `release-assets.githubusercontent.com`. The package name is one the
//!   release listed and the name grammar accepted. The bytes go to a new
//!   file beside the destination; the size must equal the size the release
//!   reported and the SHA-256 the line `SHA256SUMS` gives, and only then is
//!   the file renamed onto the destination. It is never opened, unpacked,
//!   or run.
//!
//! `SHA256SUMS` comes from the same release, over the same TLS connection
//! trust, so the check finds a damaged or swapped download, not a release
//! that was itself replaced: the packages are unsigned. The client uses no
//! proxy (as the package fetch and the review client do), no cookie, no
//! credential, and no retry. TLS is the platform's, at version 1.2 or later.
//! The addresses are not pinned to a scope, as the web fetch's are, because
//! the hosts are fixed public names and TLS names them.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use reqwest::header::{ACCEPT, CONTENT_LENGTH, HeaderValue, LOCATION, USER_AGENT};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode, Url};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::web_fetch::address::{AddressScope, LookupLimit, PinningResolver, ResolveState};

mod release;

pub use release::{
    HostPlatform, HostSystem, LatestRelease, MAX_PACKAGE_BYTES, PackageKind, PackageVersion,
    ReleasePackage, linux_release_name, recommended,
};

use release::{MAX_SUMS_BYTES, SUMS_NAME, checksum_for, parse_release, split_name};

/// GitHub's REST address for the rolling release.
const RELEASE_API_URL: &str =
    "https://api.github.com/repos/OMG-Software/OMGCode/releases/tags/latest";
/// The folder every package of the rolling release is downloaded from.
const DOWNLOAD_BASE_URL: &str = "https://github.com/OMG-Software/OMGCode/releases/download/latest/";
/// The hosts a download may be redirected to: GitHub and its release-asset
/// storage.
const DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
/// The REST API version the request asks for.
const API_VERSION: &str = "2022-11-28";
/// Largest release JSON read. A release with a few dozen assets is a few
/// tens of KiB.
const MAX_RELEASE_BYTES: u64 = 1024 * 1024;
/// Most redirects one download follows.
const MAX_REDIRECTS: usize = 5;
/// Longest `Location` accepted.
const MAX_LOCATION_BYTES: usize = 8 * 1024;
/// The deadline of one check.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// The deadline of one download, `SHA256SUMS` included.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// The deadline of each connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Name lookups the update check may have running at once in the whole
/// process, counting those that outlived the check that started them.
const MAX_LOOKUPS: usize = 2;

/// The one lookup limit every production source shares. A system lookup
/// cannot be stopped, so a check that ends at its deadline leaves its lookup
/// running; the limit counts it until the system call returns, so repeated
/// checks against a stalled resolver hold at most [`MAX_LOOKUPS`] threads.
fn process_lookups() -> Arc<LookupLimit> {
    static LOOKUPS: OnceLock<Arc<LookupLimit>> = OnceLock::new();
    Arc::clone(LOOKUPS.get_or_init(|| Arc::new(LookupLimit::new(MAX_LOOKUPS))))
}

/// A controlled update-check or download failure. Each has a stable code and
/// a message that holds no path, URL, or response text.
#[derive(Debug, Error)]
pub enum UpdateError {
    /// The request could not be sent or the connection failed.
    #[error("GitHub could not be reached")]
    Transport,
    /// GitHub answered with a status other than success.
    #[error("GitHub answered with HTTP status {0}")]
    Status(u16),
    /// A redirect was refused: from the API, to another host or scheme, or
    /// one too many.
    #[error("GitHub sent a redirect that is not followed")]
    Redirect,
    /// The release did not have the expected shape.
    #[error("the release could not be read: {0}")]
    ReleaseUnreadable(&'static str),
    /// A response was larger than its bound.
    #[error("GitHub sent more data than expected")]
    TooLarge,
    /// `SHA256SUMS` lists no usable digest for the package.
    #[error("SHA256SUMS lists no digest for the package")]
    ChecksumMissing,
    /// The downloaded bytes do not have the listed SHA-256.
    #[error("the download does not match its SHA-256 in SHA256SUMS")]
    ChecksumMismatch,
    /// The download's size differs from the size the release reported.
    #[error("the download's size differs from the release's")]
    SizeMismatch,
    /// The package name is not one the release offers.
    #[error("the release offers no package of that name")]
    UnknownPackage,
    /// The destination cannot be written.
    #[error("the file could not be saved: {0}")]
    Write(#[source] io::Error),
    /// The deadline passed.
    #[error("GitHub did not answer in time")]
    TimedOut,
    /// The request runtime could not start.
    #[error("the update check could not start")]
    Runtime,
}

impl UpdateError {
    /// The stable code the desktop shell reports.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Transport => "update_unreachable",
            Self::Status(_) => "update_status",
            Self::Redirect => "update_redirect_refused",
            Self::ReleaseUnreadable(_) => "update_release_unreadable",
            Self::TooLarge => "update_too_large",
            Self::ChecksumMissing => "update_checksum_missing",
            Self::ChecksumMismatch => "update_checksum_mismatch",
            Self::SizeMismatch => "update_size_mismatch",
            Self::UnknownPackage => "update_unknown_package",
            Self::Write(_) => "update_write_failed",
            Self::TimedOut => "update_timed_out",
            Self::Runtime => "update_runtime",
        }
    }

    /// The message, which never holds a path: a write failure gives its
    /// error kind only.
    #[must_use]
    pub fn display_message(&self) -> String {
        match self {
            Self::Write(error) => format!("the file could not be saved ({})", error.kind()),
            other => other.to_string(),
        }
    }
}

/// Where releases come from. Production code can only make
/// [`UpdateSource::github`]; tests point a loopback source at a fixture.
#[derive(Clone, Debug)]
pub struct UpdateSource {
    api_url: Url,
    download_base: Url,
    download_hosts: Vec<String>,
    /// Only a loopback test source allows `http`.
    allow_http: bool,
    check_timeout: Duration,
    download_timeout: Duration,
    /// The running name lookups, shared by every production source.
    lookups: Arc<LookupLimit>,
}

impl UpdateSource {
    /// The `OMG-Software/OMGCode` release on GitHub.
    ///
    /// # Errors
    ///
    /// [`UpdateError::Runtime`] if a constant address does not parse, which
    /// a test rules out.
    pub fn github() -> Result<Self, UpdateError> {
        Ok(Self {
            api_url: Url::parse(RELEASE_API_URL).map_err(|_| UpdateError::Runtime)?,
            download_base: Url::parse(DOWNLOAD_BASE_URL).map_err(|_| UpdateError::Runtime)?,
            download_hosts: DOWNLOAD_HOSTS
                .iter()
                .map(|host| (*host).to_owned())
                .collect(),
            allow_http: false,
            check_timeout: CHECK_TIMEOUT,
            download_timeout: DOWNLOAD_TIMEOUT,
            lookups: process_lookups(),
        })
    }

    /// A loopback fixture at `base`, such as `http://127.0.0.1:1234/`,
    /// serving `api/latest` and `download/<name>`.
    #[cfg(test)]
    fn loopback(base: &Url, timeout: Duration) -> Self {
        Self {
            api_url: base.join("api/latest").expect("api url"),
            download_base: base.join("download/").expect("download base"),
            download_hosts: vec![base.host_str().expect("host").to_owned()],
            allow_http: true,
            check_timeout: timeout,
            download_timeout: timeout,
            lookups: Arc::new(LookupLimit::new(MAX_LOOKUPS)),
        }
    }

    fn client(&self, deadline: Duration) -> Result<Client, UpdateError> {
        Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .referer(false)
            .https_only(!self.allow_http)
            .tls_version_min(reqwest::tls::Version::TLS_1_2)
            .connect_timeout(CONNECT_TIMEOUT.min(deadline))
            .pool_max_idle_per_host(0)
            // Bounded lookups, as the review-host client has, and only
            // global unicast addresses: GitHub has no other.
            .dns_resolver(PinningResolver::with_limit(
                Arc::new(ResolveState::default()),
                AddressScope::Global,
                Arc::clone(&self.lookups),
            ))
            .build()
            .map_err(|_| UpdateError::Runtime)
    }

    /// Whether a redirect may go to `target`.
    fn allows_redirect(&self, target: &Url) -> bool {
        let scheme_ok =
            target.scheme() == "https" || (self.allow_http && target.scheme() == "http");
        scheme_ok
            && target.username().is_empty()
            && target.password().is_none()
            && (self.allow_http || target.port().is_none())
            && target
                .host_str()
                .is_some_and(|host| self.download_hosts.iter().any(|allowed| allowed == host))
    }

    /// The address of `name` in the release's download folder. The name is
    /// checked here again, since any caller can build a [`LatestRelease`]:
    /// it must be `SHA256SUMS` or follow the package name grammar, which
    /// allows no `/`, `?`, `#`, `%`, `:`, or `..`. The result must still be
    /// directly inside the folder, on an allowed host, before any request.
    fn package_url(&self, name: &str) -> Result<Url, UpdateError> {
        if name != SUMS_NAME && split_name(name).is_none() {
            return Err(UpdateError::UnknownPackage);
        }
        let url = self
            .download_base
            .join(name)
            .map_err(|_| UpdateError::UnknownPackage)?;
        let inside = url.as_str().strip_prefix(self.download_base.as_str()) == Some(name);
        if inside && self.allows_redirect(&url) {
            Ok(url)
        } else {
            Err(UpdateError::UnknownPackage)
        }
    }
}

/// Largest `os-release` file read.
const MAX_OS_RELEASE_BYTES: u64 = 64 * 1024;

impl HostSystem {
    /// The running system: its platform and architecture from the build,
    /// and on Linux the distribution release from `/etc/os-release`, or
    /// `/usr/lib/os-release` when that is missing. A file that cannot be
    /// read, or is over 64 KiB, gives no release, so no package is
    /// recommended and the operator chooses.
    #[must_use]
    pub fn detect() -> Self {
        let platform = if cfg!(target_os = "windows") {
            Some(HostPlatform::Windows)
        } else if cfg!(target_os = "linux") {
            Some(HostPlatform::Linux)
        } else {
            None
        };
        let linux_release = (platform == Some(HostPlatform::Linux))
            .then(|| {
                ["/etc/os-release", "/usr/lib/os-release"]
                    .into_iter()
                    .find_map(|path| read_small_text(Path::new(path)))
            })
            .flatten()
            .and_then(|text| linux_release_name(&text));
        Self {
            platform,
            x86_64: cfg!(target_arch = "x86_64"),
            linux_release,
        }
    }
}

/// A UTF-8 file of at most [`MAX_OS_RELEASE_BYTES`], or `None`.
fn read_small_text(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let file = File::open(path).ok()?;
    let mut text = String::new();
    file.take(MAX_OS_RELEASE_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (u64::try_from(text.len()).ok()? <= MAX_OS_RELEASE_BYTES).then_some(text)
}

/// One downloaded and checked package.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DownloadReport {
    /// Bytes written.
    pub bytes: u64,
    /// The SHA-256 the bytes have, which `SHA256SUMS` listed.
    pub sha256: String,
}

/// Ask GitHub for the newest release. Blocks the calling thread for at most
/// 30 seconds; call it off any async executor.
///
/// # Errors
///
/// Any [`UpdateError`] except the download ones.
pub fn check_latest(source: &UpdateSource) -> Result<LatestRelease, UpdateError> {
    let deadline = Instant::now() + source.check_timeout;
    let body = run(async {
        let client = source.client(source.check_timeout)?;
        let response = get(&client, source, &source.api_url, deadline, false).await?;
        read_bounded(response, MAX_RELEASE_BYTES, deadline).await
    })?;
    parse_release(&body)
}

/// Download `package` of `release` to `destination`, replacing a file there,
/// after its size and SHA-256 check out. Blocks for at most 15 minutes.
///
/// The bytes are written to a new hidden file in the destination's folder,
/// which is removed on every failure this function sees. A process that
/// ends during the download leaves that file behind.
///
/// # Errors
///
/// [`UpdateError::UnknownPackage`] when `release` does not list the
/// package, [`UpdateError::Write`] when the destination has no folder or the
/// file cannot be written, and the transfer and check failures.
pub fn download_package(
    source: &UpdateSource,
    release: &LatestRelease,
    name: &str,
    destination: &Path,
) -> Result<DownloadReport, UpdateError> {
    let package = release.package(name).ok_or(UpdateError::UnknownPackage)?;
    let folder = destination
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .ok_or_else(|| UpdateError::Write(io::Error::from(io::ErrorKind::InvalidInput)))?;
    let deadline = Instant::now() + source.download_timeout;
    let sums_url = source.package_url(SUMS_NAME)?;
    let package_url = source.package_url(&package.name)?;
    let temporary = folder.join(format!(".omgcode-update-{}.part", Uuid::new_v4()));
    let runtime = runtime()?;
    // The network steps run on the runtime one at a time; every file
    // operation runs here, outside it, on this blocking thread.
    let outcome = (|| {
        let (expected, response) = runtime.block_on(async {
            let client = source.client(source.download_timeout)?;
            let sums = get(&client, source, &sums_url, deadline, true).await?;
            let sums = read_bounded(sums, MAX_SUMS_BYTES, deadline).await?;
            let expected =
                checksum_for(&sums, &package.name).ok_or(UpdateError::ChecksumMissing)?;
            let response = get(&client, source, &package_url, deadline, true).await?;
            Ok::<_, UpdateError>((expected, response))
        })?;
        let mut file = create_new(&temporary)?;
        let written = write_body(&runtime, response, &mut file, package.size, deadline);
        drop(file);
        let (bytes, sha256) = written?;
        if bytes != package.size {
            return Err(UpdateError::SizeMismatch);
        }
        if sha256 != expected {
            return Err(UpdateError::ChecksumMismatch);
        }
        Ok(DownloadReport { bytes, sha256 })
    })();
    // A DNS lookup still running on the blocking pool after the deadline is
    // left to end by itself instead of holding this call open.
    runtime.shutdown_background();
    let report = match outcome {
        Ok(report) => report,
        Err(error) => {
            remove_quietly(&temporary);
            return Err(error);
        }
    };
    if let Err(error) = fs::rename(&temporary, destination) {
        remove_quietly(&temporary);
        return Err(UpdateError::Write(error));
    }
    Ok(report)
}

/// Run one request future on a runtime of its own, and shut the runtime
/// down without waiting for a DNS lookup that outlived the deadline.
fn run<T>(work: impl Future<Output = Result<T, UpdateError>>) -> Result<T, UpdateError> {
    let runtime = runtime()?;
    let result = runtime.block_on(work);
    runtime.shutdown_background();
    result
}

/// A single-threaded runtime for this call's requests only.
fn runtime() -> Result<Runtime, UpdateError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|_| UpdateError::Runtime)
}

/// Send one `GET`, following redirects to the download hosts when
/// `follow_redirects` is set, and return the final successful response.
async fn get(
    client: &Client,
    source: &UpdateSource,
    url: &Url,
    deadline: Instant,
    follow_redirects: bool,
) -> Result<Response, UpdateError> {
    let user_agent = HeaderValue::from_str(&format!(
        "OMGCode/{} (update check)",
        env!("CARGO_PKG_VERSION")
    ))
    .map_err(|_| UpdateError::Runtime)?;
    let mut current = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let build = |remaining: Duration| {
            client
                .get(current.as_str())
                .timeout(remaining)
                .header(USER_AGENT, user_agent.clone())
                .header(
                    ACCEPT,
                    "application/vnd.github+json, application/octet-stream",
                )
                .header("X-GitHub-Api-Version", API_VERSION)
        };
        let send = crate::connect::send_skipping_reused_ports(deadline, build);
        let remaining = deadline.saturating_duration_since(Instant::now());
        let response = match tokio::time::timeout(remaining, send).await {
            Ok(Ok(response)) => response,
            Ok(Err(error)) if error.is_timeout() => return Err(UpdateError::TimedOut),
            Ok(Err(_)) => return Err(UpdateError::Transport),
            Err(_) => return Err(UpdateError::TimedOut),
        };
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        if !is_redirect(status) {
            return Err(UpdateError::Status(status.as_u16()));
        }
        if !follow_redirects {
            return Err(UpdateError::Redirect);
        }
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .filter(|value| value.len() <= MAX_LOCATION_BYTES)
            .ok_or(UpdateError::Redirect)?;
        let target = current.join(location).map_err(|_| UpdateError::Redirect)?;
        if !source.allows_redirect(&target) {
            return Err(UpdateError::Redirect);
        }
        current = target;
    }
    Err(UpdateError::Redirect)
}

const fn is_redirect(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

/// A `Content-Length` larger than `limit` refuses the body before it is
/// read.
fn declared_too_large(response: &Response, limit: u64) -> bool {
    response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|length| length > limit)
}

/// The next body chunk before `deadline`.
async fn next_chunk(
    response: &mut Response,
    deadline: Instant,
) -> Result<Option<bytes::Bytes>, UpdateError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    match tokio::time::timeout(remaining, response.chunk()).await {
        Ok(Ok(chunk)) => Ok(chunk),
        Ok(Err(error)) if error.is_timeout() => Err(UpdateError::TimedOut),
        Ok(Err(_)) => Err(UpdateError::Transport),
        Err(_) => Err(UpdateError::TimedOut),
    }
}

/// Read a whole body of at most `limit` bytes.
async fn read_bounded(
    mut response: Response,
    limit: u64,
    deadline: Instant,
) -> Result<Vec<u8>, UpdateError> {
    if declared_too_large(&response, limit) {
        return Err(UpdateError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = next_chunk(&mut response, deadline).await? {
        let total = u64::try_from(body.len())
            .ok()
            .and_then(|length| length.checked_add(u64::try_from(chunk.len()).ok()?))
            .ok_or(UpdateError::TooLarge)?;
        if total > limit {
            return Err(UpdateError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Stream a body of at most `limit` bytes into `file`, flushed to disk, and
/// return its length and SHA-256. Each chunk is read on `runtime`; the file
/// is written outside it, on the calling blocking thread.
fn write_body(
    runtime: &Runtime,
    mut response: Response,
    file: &mut File,
    limit: u64,
    deadline: Instant,
) -> Result<(u64, String), UpdateError> {
    if declared_too_large(&response, limit) {
        return Err(UpdateError::SizeMismatch);
    }
    let mut hasher = Sha256::new();
    let mut bytes = 0_u64;
    while let Some(chunk) = runtime.block_on(next_chunk(&mut response, deadline))? {
        bytes = u64::try_from(chunk.len())
            .ok()
            .and_then(|length| bytes.checked_add(length))
            .filter(|total| *total <= limit)
            .ok_or(UpdateError::SizeMismatch)?;
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(UpdateError::Write)?;
    }
    file.sync_all().map_err(UpdateError::Write)?;
    Ok((bytes, hex(&hasher.finalize())))
}

/// Create the temporary download file, failing if anything is at its name.
/// On Unix only the operator can read or write it, and the rename keeps that
/// mode; on Windows it inherits the chosen folder's permissions.
fn create_new(path: &Path) -> Result<File, UpdateError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(UpdateError::Write)
}

/// Remove a temporary file this module created. A failure leaves a hidden
/// `.part` file that holds no secret; the operator may delete it.
fn remove_quietly(path: &Path) {
    // The caller reports the original failure; a file left behind is
    // harmless.
    let _ = fs::remove_file(path);
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a `String` cannot fail.
        let _ = write!(&mut text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests;

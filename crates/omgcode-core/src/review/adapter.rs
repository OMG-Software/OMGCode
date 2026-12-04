//! What a host kind must answer, and the one place requests are paced.
//!
//! An adapter turns a host's REST documentation into the few facts a review
//! needs. It never writes a file, never decides an outcome, and sends no
//! request except through [`HostHttp`], which counts each one against the
//! fetch's budget, retries only what a host asks to be retried, and stops at
//! once when the operator cancels.

use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;

use super::error::ReviewError;
use super::model::{DiffRefs, FileStatus, ReportedPaths};
use crate::review_host::{ReviewHostClient, ReviewRequest, ReviewResponse};
use crate::turn::CancelToken;

/// The most times one request is retried after the host asked for it.
pub const MAX_RETRIES: u32 = 5;
/// The longest a retry waits. A host that asks for more is treated as rate
/// limited, and the step fails with `review_host_rate_limited`.
pub const MAX_RETRY_WAIT: Duration = Duration::from_secs(60);
/// The wait after the first retryable server error; it doubles each time.
pub const BACKOFF_UNIT: Duration = Duration::from_secs(1);
/// How often a wait looks at the cancel token.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// Which version of a file a request reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    /// The version at the base commit, in the target repository.
    Base,
    /// The version at the head commit, in the source repository.
    Head,
}

/// The facts of a pull request before any file is read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PullRequestInfo {
    /// The title, untrusted.
    pub title: String,
    /// The description, untrusted; empty when there is none.
    pub description: String,
    /// The author's name, untrusted.
    pub author: String,
    /// The state, such as `open`, `closed`, or `merged`.
    pub state: String,
    /// The repository the pull request targets.
    pub target_repository: String,
    /// The repository the head commit is in.
    pub source_repository: String,
    /// The commit the host's own diff compares the head with.
    pub base_commit: String,
    /// The head commit.
    pub head_commit: String,
    /// The number of changed files the host reports.
    pub total_files: Option<u32>,
    /// GitLab's diff refs.
    pub diff_refs: Option<DiffRefs>,
}

/// The repositories and commits a version request names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Commits {
    /// The target repository.
    pub target_repository: String,
    /// The source repository.
    pub source_repository: String,
    /// The base commit.
    pub base_commit: String,
    /// The head commit.
    pub head_commit: String,
}

impl Commits {
    /// The repository and commit one side reads.
    pub fn of(&self, side: Side) -> (&str, &str) {
        match side {
            Side::Base => (&self.target_repository, &self.base_commit),
            Side::Head => (&self.source_repository, &self.head_commit),
        }
    }
}

impl From<&PullRequestInfo> for Commits {
    fn from(info: &PullRequestInfo) -> Self {
        Self {
            target_repository: info.target_repository.clone(),
            source_repository: info.source_repository.clone(),
            base_commit: info.base_commit.clone(),
            head_commit: info.head_commit.clone(),
        }
    }
}

/// One changed file as the host listed it. Paths are exactly the host's text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawFile {
    /// What the pull request did to the file.
    pub status: FileStatus,
    /// The path before the change; absent for an added file.
    pub old_path: Option<String>,
    /// The path after the change; absent for a deleted file.
    pub new_path: Option<String>,
    /// The path fields exactly as the host sent them, for a host whose posting
    /// call needs the pair even for an added or a deleted file (GitLab). `None`
    /// for every other host.
    pub reported: Option<ReportedPaths>,
}

/// The changed files the host listed, in its order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChangedList {
    /// At most the limit the caller gave.
    pub files: Vec<RawFile>,
    /// Whether the host lists more files than `files` holds.
    pub more: bool,
}

/// The head tree: the file paths and whether the host gave all of them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TreeListing {
    /// The path of each file, link, or submodule entry, in the host's order
    /// and exactly as the host reported it, up to the entry limit.
    pub paths: Vec<String>,
    /// Whether the host returned every entry.
    pub complete: bool,
}

/// What reading one version gave.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Fetched {
    /// The file's bytes, at most 1 MiB.
    Bytes(Vec<u8>),
    /// The file is over 1 MiB.
    TooLarge,
    /// The entry is a symbolic link; the text is its target.
    Link(String),
    /// The entry is a submodule; the text is its commit.
    Submodule(String),
}

/// What a blob request gave.
#[derive(Debug, Eq, PartialEq)]
pub enum BlobBytes {
    /// The bytes, at most 1 MiB.
    Bytes(Vec<u8>),
    /// The blob is over 1 MiB.
    TooLarge,
}

/// Whether `text` is a full lowercase hexadecimal commit or object name.
pub fn valid_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether `text` is `owner/name`, each part 1 to 100 bytes of letters, digits,
/// `.`, `_`, and `-`, and neither `.` nor `..`.
pub fn valid_repository(text: &str) -> bool {
    let Some((owner, name)) = text.split_once('/') else {
        return false;
    };
    let part = |part: &str| {
        (1..=100).contains(&part.len())
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    };
    part(owner) && part(name)
}

/// One host kind's answers.
pub trait ReviewAdapter {
    /// The pull request's facts.
    ///
    /// # Errors
    ///
    /// A [`ReviewError`] with a stable code.
    fn pull_request(&mut self) -> Result<PullRequestInfo, ReviewError>;

    /// The changed files, in the host's order, at most `limit` of them.
    ///
    /// # Errors
    ///
    /// A [`ReviewError`] with a stable code.
    fn changed_files(
        &mut self,
        info: &PullRequestInfo,
        limit: usize,
    ) -> Result<ChangedList, ReviewError>;

    /// The head tree, at most `limit` entries.
    ///
    /// # Errors
    ///
    /// A [`ReviewError`] with a stable code.
    fn head_tree(&mut self, commits: &Commits, limit: usize) -> Result<TreeListing, ReviewError>;

    /// One version of one file.
    ///
    /// # Errors
    ///
    /// A [`ReviewError`] with a stable code; `Status(404)` when the path is
    /// not in that commit.
    fn fetch_version(
        &mut self,
        commits: &Commits,
        side: Side,
        path: &str,
    ) -> Result<Fetched, ReviewError>;

    /// Requests sent so far, retries included.
    fn requests_sent(&self) -> u32;
}

/// The one place a request is sent. It counts every attempt, retries only a
/// rate limit or a gateway failure, waits no longer than [`MAX_RETRY_WAIT`],
/// and never retries a request whose outcome could change something (there is
/// none: every request is a `GET`).
pub struct HostHttp<'a> {
    client: &'a ReviewHostClient,
    cancel: &'a CancelToken,
    sent: u32,
    limit: u32,
    backoff_unit: Duration,
    max_wait: Duration,
}

impl<'a> HostHttp<'a> {
    /// A sender that stops after `limit` requests.
    pub const fn new(client: &'a ReviewHostClient, cancel: &'a CancelToken, limit: u32) -> Self {
        Self {
            client,
            cancel,
            sent: 0,
            limit,
            backoff_unit: BACKOFF_UNIT,
            max_wait: MAX_RETRY_WAIT,
        }
    }

    /// Shorten the waits, so a test does not sleep. Tests only.
    #[cfg(test)]
    pub(crate) const fn with_waits(mut self, backoff_unit: Duration, max_wait: Duration) -> Self {
        self.backoff_unit = backoff_unit;
        self.max_wait = max_wait;
        self
    }

    /// Requests sent so far, retries included.
    pub const fn sent(&self) -> u32 {
        self.sent
    }

    /// Whether another request fits the budget.
    pub const fn has_budget(&self) -> bool {
        self.sent < self.limit
    }

    /// Send `request` and return a successful (2xx) response.
    ///
    /// # Errors
    ///
    /// [`ReviewError::RequestBudget`] when the budget is used up,
    /// [`ReviewError::Cancelled`], [`ReviewError::RateLimited`], the client's
    /// error, or [`ReviewError::Status`] for any other status.
    pub fn get(&mut self, request: &ReviewRequest) -> Result<ReviewResponse, ReviewError> {
        let mut retries = 0_u32;
        loop {
            if self.cancel.is_cancelled() {
                return Err(ReviewError::Cancelled);
            }
            if self.sent >= self.limit {
                return Err(ReviewError::RequestBudget);
            }
            self.sent += 1;
            let response = self.client.get(request, self.cancel)?;
            let status = response.status();
            if (200..300).contains(&status) {
                return Ok(response);
            }
            let Some(wait) = self.retry_wait(&response, retries) else {
                return Err(match status {
                    429 => ReviewError::RateLimited,
                    other => ReviewError::Status(other),
                });
            };
            if retries >= MAX_RETRIES || wait > self.max_wait {
                return Err(ReviewError::RateLimited);
            }
            retries += 1;
            self.wait(wait)?;
        }
    }

    /// Send `request` and parse the body as JSON.
    ///
    /// # Errors
    ///
    /// As [`Self::get`], and [`ReviewError::Malformed`] for a body that is not
    /// the expected JSON.
    pub fn get_json<T: DeserializeOwned>(
        &mut self,
        request: &ReviewRequest,
    ) -> Result<T, ReviewError> {
        let response = self.get(request)?;
        serde_json::from_slice(response.body()).map_err(|_| ReviewError::Malformed)
    }

    /// How long to wait before retrying a refused response, or `None` when the
    /// status is not one a host asks a client to retry.
    fn retry_wait(&self, response: &ReviewResponse, retries: u32) -> Option<Duration> {
        let status = response.status();
        let asked = response
            .header("retry-after")
            .and_then(|value| value.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let limited = response
            .header("x-ratelimit-remaining")
            .is_some_and(|value| value.trim() == "0");
        match status {
            429 => Some(asked.unwrap_or_else(|| self.backoff(retries))),
            403 if asked.is_some() || limited => {
                Some(asked.unwrap_or_else(|| self.secondary_wait(response, retries)))
            }
            502..=504 => Some(asked.unwrap_or_else(|| self.backoff(retries))),
            _ => None,
        }
    }

    /// The wait for a primary rate limit: until `x-ratelimit-reset`, which is
    /// seconds since the epoch, or the backoff when the header is missing.
    fn secondary_wait(&self, response: &ReviewResponse, retries: u32) -> Duration {
        let reset = response
            .header("x-ratelimit-reset")
            .and_then(|value| value.trim().parse::<u64>().ok());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|elapsed| elapsed.as_secs());
        match (reset, now) {
            (Some(reset), Some(now)) => {
                Duration::from_secs(reset.saturating_sub(now).saturating_add(1))
            }
            _ => self.backoff(retries),
        }
    }

    fn backoff(&self, retries: u32) -> Duration {
        self.backoff_unit
            .saturating_mul(1_u32.checked_shl(retries).unwrap_or(u32::MAX))
    }

    /// Sleep in short steps so a cancel is seen within a moment.
    fn wait(&self, total: Duration) -> Result<(), ReviewError> {
        let until = Instant::now() + total;
        loop {
            if self.cancel.is_cancelled() {
                return Err(ReviewError::Cancelled);
            }
            let now = Instant::now();
            if now >= until {
                return Ok(());
            }
            std::thread::sleep((until - now).min(CANCEL_POLL));
        }
    }
}

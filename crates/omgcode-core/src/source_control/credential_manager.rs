//! The Git Credential Manager client (ADR-0149, items 3 and 4).
//!
//! OMGCode starts GCM outside the sandbox, as the operator, only from trusted
//! code: to log an account in after a native confirmation, and to read a
//! logged-in account's token before a credentialed run, a review start, or a
//! review turn. GCM is checked as `git` is ([`super::binaries`]) before every
//! start. It speaks Git's credential protocol on standard input and output;
//! OMGCode sends the account's protocol, host, path (Azure DevOps Services
//! only), and username, and reads the username and token back.
//!
//! A read is non-interactive (`GCM_INTERACTIVE=never`) and bounded to 30
//! seconds; a login may show GCM's own window for up to 10 minutes. Output is
//! bounded to 64 KiB and held in zeroing buffers. No OMGCode lock is held
//! while GCM runs: callers read the account under the settings lock, release
//! it, call this module, and then load through
//! [`crate::control::ControlStore::load_review_host`], which accepts the token
//! only for the account and username it was read for.
//!
//! Removing an account never erases GCM's credential: GCM shares it with the
//! operator's own Git.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use thiserror::Error;
use uuid::Uuid;

use super::binaries::{Untrusted, check_credential_manager};
use crate::control::{
    CredentialManagerLogin, CredentialManagerToken, ReviewHostStatus, Secret, Zeroizing,
    valid_git_username,
};
use crate::review_host::{ReviewHostEndpoint, ReviewHostKind, validate_review_token};
use crate::turn::CancelToken;

/// How long a non-interactive read may take.
pub const READ_DEADLINE: Duration = Duration::from_secs(30);
/// How long a login, which waits for the operator, may take.
pub const LOGIN_DEADLINE: Duration = Duration::from_secs(600);
/// The most bytes GCM's answer may hold.
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
/// The most bytes of GCM's error output kept to explain a failure.
const MAX_DETAIL_CHARS: usize = 300;
/// How often a running GCM is polled for exit, cancellation, and deadline.
const POLL: Duration = Duration::from_millis(50);
/// How long the output readers may take after GCM exits.
const DRAIN: Duration = Duration::from_secs(2);
/// The fields of GCM's answer that a store request passes back.
const STORED_FIELDS: [&[u8]; 3] = [
    b"password=",
    b"password_expiry_utc=",
    b"oauth_refresh_token=",
];

/// Why GCM could not log in or return a token. No message holds a token.
#[derive(Debug, Error)]
pub enum CredentialManagerError {
    /// No GCM program was found where Git for Windows or GCM's own installer
    /// puts it, or on `PATH`.
    #[error(
        "Git Credential Manager was not found; install Git for Windows, or Git Credential Manager in a folder only administrators can change"
    )]
    NotFound,
    /// A GCM program was found and failed the binary checks.
    #[error("Git Credential Manager cannot be trusted: {0}")]
    Untrusted(#[from] Untrusted),
    /// GCM could not be started.
    #[error("Git Credential Manager could not be started: {0}")]
    Start(#[source] std::io::Error),
    /// GCM did not finish in time and was stopped.
    #[error("Git Credential Manager did not finish in time")]
    TimedOut,
    /// The caller cancelled, and GCM was stopped.
    #[error("the Git Credential Manager request was cancelled")]
    Cancelled,
    /// GCM ended with a failure. `detail` is GCM's own first error line,
    /// bounded, for the operator.
    #[error("Git Credential Manager returned no credential: {detail}")]
    Failed {
        /// GCM's first error line, without control characters.
        detail: String,
    },
    /// GCM's answer was not a username and token OMGCode can use.
    #[error("Git Credential Manager returned {0}")]
    Invalid(&'static str),
    /// GCM returned another username than the account's login.
    #[error("Git Credential Manager returned another account than this login")]
    OtherAccount,
}

impl CredentialManagerError {
    /// The stable code a command or a refused run reports:
    /// `credential_manager_unavailable` when GCM cannot be used at all,
    /// `cancelled`, and otherwise `signin_required`, which the operator fixes
    /// by logging the account in again.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NotFound | Self::Untrusted(_) | Self::Start(_) => {
                "credential_manager_unavailable"
            }
            Self::Cancelled => "cancelled",
            Self::TimedOut | Self::Failed { .. } | Self::Invalid(_) | Self::OtherAccount => {
                "signin_required"
            }
        }
    }
}

/// What a read needs from a logged-in account, copied from its record under
/// the settings lock so GCM runs without it.
#[derive(Clone, Debug)]
pub struct CredentialManagerAccount {
    host_id: Uuid,
    name: String,
    endpoint: ReviewHostEndpoint,
    username: String,
}

impl CredentialManagerAccount {
    /// The account's GCM login, or `None` when OMGCode stores its token.
    pub fn of(status: &ReviewHostStatus) -> Option<Self> {
        status.credential_manager().map(|login| Self {
            host_id: status.id(),
            name: status.name().to_owned(),
            endpoint: status.endpoint().clone(),
            username: login.username().to_owned(),
        })
    }

    /// The account's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The account's identifier.
    pub const fn host_id(&self) -> Uuid {
        self.host_id
    }
}

/// A checked GCM program.
#[derive(Clone, Debug)]
pub struct CredentialManager {
    program: PathBuf,
}

impl CredentialManager {
    /// Find GCM where Git for Windows or GCM's installer puts it, then on
    /// `PATH`, and check it. The first program found that passes is used; if
    /// every program found fails, the first failure is returned.
    ///
    /// # Errors
    ///
    /// [`CredentialManagerError::NotFound`] or
    /// [`CredentialManagerError::Untrusted`].
    pub fn locate() -> Result<Self, CredentialManagerError> {
        let mut first_failure = None;
        for candidate in candidates() {
            if !candidate.is_file() {
                continue;
            }
            match check_credential_manager(&candidate) {
                Ok(program) => return Ok(Self { program }),
                Err(error) => {
                    first_failure.get_or_insert(error);
                }
            }
        }
        Err(first_failure.map_or(CredentialManagerError::NotFound, Into::into))
    }

    /// A program the caller already checked. Tests only.
    #[cfg(test)]
    pub(crate) const fn unchecked(program: PathBuf) -> Self {
        Self { program }
    }

    /// Log in to `endpoint` through GCM's own window, then ask GCM to keep
    /// the credential, as Git does after a request succeeds. `username`
    /// names the account to log in as, which adds a second account of a host
    /// GCM already holds one for. `again` first asks GCM to forget that
    /// username's credential, so a token the host no longer accepts is not
    /// returned again; when that erase fails, nothing else runs.
    ///
    /// # Errors
    ///
    /// See [`CredentialManagerError`].
    pub fn log_in(
        &self,
        endpoint: &ReviewHostEndpoint,
        username: Option<&str>,
        again: bool,
        cancel: &CancelToken,
    ) -> Result<CredentialManagerLogin, CredentialManagerError> {
        if username.is_some_and(|name| !valid_git_username(name)) {
            return Err(CredentialManagerError::Invalid("an invalid username"));
        }
        let query = request(endpoint, username)?;
        if again && username.is_some() {
            // GCM reports success for an erase that finds nothing (observed
            // with GCM 2.6.1), so a failure means the old credential may
            // remain, and the login would return it as if it were new.
            self.call("erase", &query, false, READ_DEADLINE, cancel)?;
        }
        let answer = self.call("get", &query, true, LOGIN_DEADLINE, cancel)?;
        let (found, token) = parse(&answer)?;
        if username.is_some_and(|name| name != found) {
            return Err(CredentialManagerError::OtherAccount);
        }
        let login = CredentialManagerLogin::new(&found)
            .map_err(|_| CredentialManagerError::Invalid("an invalid username"))?;
        drop(token);
        // The store request names the account GCM returned and passes back
        // the credential fields of its answer, as Git does.
        let mut store = request(endpoint, Some(&found))?;
        let without_end = store.len().saturating_sub(1);
        store.truncate(without_end);
        for line in answer.split(|byte| *byte == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if STORED_FIELDS.iter().any(|prefix| line.starts_with(prefix)) {
                store.extend_from_slice(line);
                store.push(b'\n');
            }
        }
        store.push(b'\n');
        self.call("store", &store, false, READ_DEADLINE, cancel)?;
        Ok(login)
    }

    /// Read the token of a logged-in account without any window.
    ///
    /// # Errors
    ///
    /// See [`CredentialManagerError`]. A token for another username is
    /// [`CredentialManagerError::OtherAccount`].
    pub fn read(
        &self,
        account: &CredentialManagerAccount,
        cancel: &CancelToken,
    ) -> Result<CredentialManagerToken, CredentialManagerError> {
        let query = request(&account.endpoint, Some(&account.username))?;
        let answer = self.call("get", &query, false, READ_DEADLINE, cancel)?;
        let (found, token) = parse(&answer)?;
        if found != account.username {
            return Err(CredentialManagerError::OtherAccount);
        }
        Ok(CredentialManagerToken::new(account.host_id, found, token))
    }

    /// Run one GCM action with `input` on standard input and return its
    /// standard output.
    fn call(
        &self,
        action: &str,
        input: &[u8],
        interactive: bool,
        deadline: Duration,
        cancel: &CancelToken,
    ) -> Result<Zeroizing<Vec<u8>>, CredentialManagerError> {
        // Nothing starts after a cancellation.
        if cancel.is_cancelled() {
            return Err(CredentialManagerError::Cancelled);
        }
        let mut command = Command::new(&self.program);
        command
            .arg(action)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GIT_TERMINAL_PROMPT", "0");
        if !interactive {
            command.env("GCM_INTERACTIVE", "never");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window; GCM's own window still shows for a login.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(CredentialManagerError::Start)?;
        let input = Zeroizing::new(input.to_vec());
        let stdin = child.stdin.take();
        let writer = thread::spawn(move || {
            if let Some(mut stdin) = stdin {
                // A GCM that exits without reading closes the pipe; its exit
                // status reports that.
                let _written = stdin.write_all(&input);
            }
        });
        let stdout = read_bounded(child.stdout.take(), MAX_OUTPUT_BYTES + 1);
        let stderr = read_bounded(child.stderr.take(), 4 * 1024);
        let status = wait(&mut child, deadline, cancel);
        let _joined = writer.join();
        let output = stdout.recv_timeout(DRAIN).unwrap_or_default();
        let errors = stderr.recv_timeout(DRAIN).unwrap_or_default();
        let status = status?;
        if !status {
            return Err(CredentialManagerError::Failed {
                detail: detail(&errors),
            });
        }
        if output.len() > MAX_OUTPUT_BYTES {
            return Err(CredentialManagerError::Invalid(
                "an answer that is too long",
            ));
        }
        Ok(output)
    }
}

/// Where GCM is looked for, in order.
fn candidates() -> Vec<PathBuf> {
    let mut found = Vec::new();
    #[cfg(windows)]
    {
        for variable in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = std::env::var_os(variable).map(PathBuf::from) {
                for tree in super::binaries::WINDOWS_GIT_TREES {
                    found.push(
                        root.join("Git")
                            .join(tree)
                            .join("bin")
                            .join("git-credential-manager.exe"),
                    );
                }
                found.push(
                    root.join("Git Credential Manager")
                        .join("git-credential-manager.exe"),
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        for folder in ["/usr/local/bin", "/usr/bin", "/usr/local/share/gcm-core"] {
            found.push(std::path::Path::new(folder).join("git-credential-manager"));
        }
    }
    let name = if cfg!(windows) {
        "git-credential-manager.exe"
    } else {
        "git-credential-manager"
    };
    if let Some(path) = std::env::var_os("PATH") {
        found.extend(std::env::split_paths(&path).map(|folder| folder.join(name)));
    }
    found
}

/// The credential protocol request for `endpoint`: the protocol and host of
/// its first web root, the organization as the path for Azure DevOps
/// Services (whose GCM provider reads it there), and the username if any. It
/// ends with the blank line that ends a request.
fn request(
    endpoint: &ReviewHostEndpoint,
    username: Option<&str>,
) -> Result<Zeroizing<Vec<u8>>, CredentialManagerError> {
    let root = endpoint
        .web_roots()
        .first()
        .and_then(|root| reqwest::Url::parse(root).ok())
        .ok_or(CredentialManagerError::Invalid(
            "no address for this account",
        ))?;
    let host = root.host_str().ok_or(CredentialManagerError::Invalid(
        "no address for this account",
    ))?;
    let mut text = format!("protocol={}\nhost={host}", root.scheme());
    if let Some(port) = root.port() {
        text.push_str(&format!(":{port}"));
    }
    text.push('\n');
    if endpoint.kind() == ReviewHostKind::AzureDevOps
        && let Some(organization) = endpoint.organization()
    {
        text.push_str(&format!("path={organization}\n"));
    }
    if let Some(username) = username {
        text.push_str(&format!("username={username}\n"));
    }
    text.push('\n');
    Ok(Zeroizing::new(text.into_bytes()))
}

/// The username and token in GCM's answer.
fn parse(answer: &[u8]) -> Result<(String, Secret), CredentialManagerError> {
    let mut username = None;
    let mut password = None;
    for line in answer.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(value) = line.strip_prefix(b"username=") {
            username = Some(value);
        } else if let Some(value) = line.strip_prefix(b"password=") {
            password = Some(value);
        }
    }
    let username = username
        .and_then(|value| std::str::from_utf8(value).ok())
        .filter(|value| valid_git_username(value))
        .ok_or(CredentialManagerError::Invalid("no usable username"))?;
    let token = password
        .filter(|value| !value.is_empty())
        .ok_or(CredentialManagerError::Invalid("no token"))?;
    let token = Secret::new(token.to_vec())
        .map_err(|_| CredentialManagerError::Invalid("a token OMGCode cannot hold"))?;
    validate_review_token(&token)
        .map_err(|_| CredentialManagerError::Invalid("a token that cannot be sent"))?;
    Ok((username.to_owned(), token))
}

/// Read at most `limit` bytes of `stream` into a zeroing buffer on another
/// thread, and drain the rest.
fn read_bounded<R: Read + Send + 'static>(
    stream: Option<R>,
    limit: usize,
) -> mpsc::Receiver<Zeroizing<Vec<u8>>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut kept = Zeroizing::new(Vec::new());
        if let Some(mut stream) = stream {
            let mut chunk = Zeroizing::new(vec![0_u8; 4096]);
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        let room = limit.saturating_sub(kept.len());
                        kept.extend_from_slice(chunk.get(..read.min(room)).unwrap_or_default());
                    }
                }
            }
        }
        let _sent = sender.send(kept);
    });
    receiver
}

/// Wait for `child`; stop it at the deadline or on cancellation. Returns
/// whether it exited successfully.
fn wait(
    child: &mut Child,
    deadline: Duration,
    cancel: &CancelToken,
) -> Result<bool, CredentialManagerError> {
    let until = Instant::now() + deadline;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) => {}
            Err(error) => {
                stop(child);
                return Err(CredentialManagerError::Start(error));
            }
        }
        if cancel.is_cancelled() {
            stop(child);
            return Err(CredentialManagerError::Cancelled);
        }
        if Instant::now() >= until {
            stop(child);
            return Err(CredentialManagerError::TimedOut);
        }
        thread::sleep(POLL);
    }
}

fn stop(child: &mut Child) {
    // A child that already exited cannot be killed; waiting reaps it.
    let _killed = child.kill();
    let _reaped = child.wait();
}

/// GCM's first non-empty error line, without control characters, bounded.
fn detail(errors: &[u8]) -> String {
    let text = String::from_utf8_lossy(errors);
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no reason was given");
    line.chars()
        .filter(|character| !character.is_control())
        .take(MAX_DETAIL_CHARS)
        .collect()
}

#[cfg(test)]
mod tests;

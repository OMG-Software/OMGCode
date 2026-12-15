//! **Check for updates** (ADR-0161).
//!
//! The operator turns the check on in the `settings` window; it is off until
//! they do. While it is on, the `main` window asks at start and every few
//! minutes, and the service contacts GitHub at most once every
//! [`AUTOMATIC_INTERVAL`]; **Check now** in `settings` asks at once. When the
//! newest release names a later version than this build, the `main` window
//! shows a notice that offers this platform's packages. **Download…** opens a
//! native save dialog, and core downloads the chosen package there, checked
//! against its size and `SHA256SUMS`. Nothing is opened, unpacked, or
//! installed: the operator installs the file.
//!
//! The webview names a package only by a name from the last check's list,
//! and core builds every address. A window cannot choose a host, a URL, or a
//! path.
//!
//! The switch and the one dismissed version are kept in
//! `<data_root>/desktop-v1/updates.json`, beside the chat preferences. They
//! grant nothing, so they take no settings revision, no audit event, and no
//! confirmation. A missing or unusable file means the check is off. The last
//! check's result is kept in memory only.
//!
//! # Locks
//!
//! `updates` guards the in-memory result and the file's read-modify-write
//! cycles. It is held for that bookkeeping and that file only, never across
//! a request, a dialog, or a download, and never with another service lock.
//! `update_busy` lets one check or download run at a time; a second is
//! refused with `busy`, or for the `main` window's automatic check, answered
//! with the last result.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use omgcode_core::turn::display_safe_line;
use omgcode_core::update_check::{
    self, DownloadReport, HostSystem, LatestRelease, PackageVersion, UpdateError, UpdateSource,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::DesktopService;
use super::error::DesktopError;
use super::preferences::{DIRECTORY, LoadError, read_bounded, write_atomic};
use super::settings_changes::SettingsPrompt;

/// The file's name under [`DIRECTORY`].
const FILE_NAME: &str = "updates.json";
/// The only file format version this build reads and writes.
const VERSION: u32 = 1;
/// Largest file read. It holds a flag and one version.
const MAX_FILE_BYTES: u64 = 4 * 1024;
/// Least time between two automatic checks, counted from the start of the
/// earlier one, failed or not.
pub const AUTOMATIC_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// The file's on-disk shape.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdatesFile {
    version: u32,
    check_for_updates: bool,
    /// The version whose notice the operator dismissed in `main`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dismissed_version: Option<String>,
}

/// The saved choices.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Choices {
    check_for_updates: bool,
    dismissed: Option<PackageVersion>,
}

/// Read the saved choices. A missing file, or one that cannot be used, is
/// the default: off, nothing dismissed.
fn load(data_root: &Path) -> Choices {
    let parsed = read_bounded(&data_root.join(DIRECTORY).join(FILE_NAME), MAX_FILE_BYTES).and_then(
        |bytes| {
            bytes
                .map(|bytes| serde_json::from_slice::<UpdatesFile>(&bytes))
                .transpose()
                .map_err(|_| LoadError::Format)
        },
    );
    match parsed {
        Ok(Some(file)) if file.version == VERSION => Choices {
            check_for_updates: file.check_for_updates,
            dismissed: file
                .dismissed_version
                .as_deref()
                .and_then(PackageVersion::parse),
        },
        _ => Choices::default(),
    }
}

fn save(data_root: &Path, choices: &Choices) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(&UpdatesFile {
        version: VERSION,
        check_for_updates: choices.check_for_updates,
        dismissed_version: choices.dismissed.map(|version| version.to_string()),
    })?;
    write_atomic(&data_root.join(DIRECTORY), FILE_NAME, &bytes)
}

/// The network side of the check. Production uses GitHub; tests replace it.
#[derive(Clone, Copy)]
pub(super) struct UpdateBackend {
    pub(super) check: fn() -> Result<LatestRelease, UpdateError>,
    pub(super) download: fn(&LatestRelease, &str, &Path) -> Result<DownloadReport, UpdateError>,
    pub(super) host: fn() -> HostSystem,
}

impl UpdateBackend {
    /// GitHub and the running system.
    pub(super) const fn github() -> Self {
        Self {
            check: github_check,
            download: github_download,
            host: HostSystem::detect,
        }
    }
}

fn github_check() -> Result<LatestRelease, UpdateError> {
    update_check::check_latest(&UpdateSource::github()?)
}

fn github_download(
    release: &LatestRelease,
    name: &str,
    destination: &Path,
) -> Result<DownloadReport, UpdateError> {
    update_check::download_package(&UpdateSource::github()?, release, name, destination)
}

/// What the last check found, kept in memory.
enum Outcome {
    Found(LatestRelease),
    Failed { code: &'static str, message: String },
}

/// The in-memory state behind the `updates` lock.
#[derive(Default)]
pub(super) struct UpdateMemory {
    /// Advanced each time the check is turned off, so a check that was
    /// already running when it was turned off records nothing.
    generation: u64,
    /// When the last check started, failed or not.
    last_attempt: Option<Instant>,
    /// When the last check ended, for display.
    checked_at: Option<OffsetDateTime>,
    outcome: Option<Outcome>,
}

/// What the update check shows: the switch, this build's version, and the
/// last result.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct UpdateView {
    /// Whether **Check for updates** is on.
    pub enabled: bool,
    /// This build's version.
    pub current_version: &'static str,
    /// The state of the last check.
    pub state: UpdateState,
    /// The version the release names, after a check that read it.
    pub latest_version: Option<String>,
    /// When the last check ended, RFC 3339 in UTC.
    pub checked_at: Option<String>,
    /// While `available`, the packages for this platform, the recommended
    /// one first.
    pub packages: Vec<UpdatePackageView>,
    /// Whether the operator dismissed the notice for `latest_version`.
    pub dismissed: bool,
    /// While `failed`, the stable code and a message without a path.
    pub error: Option<UpdateErrorView>,
}

/// The state of the update check.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    /// The check is off.
    Off,
    /// The check is on, and no check has finished in this process.
    NotChecked,
    /// The release is this version or an earlier one.
    UpToDate,
    /// The release names a later version.
    Available,
    /// The last check failed.
    Failed,
}

/// One package the notice offers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct UpdatePackageView {
    /// The release's file name, which is also the name the download command
    /// takes.
    pub name: String,
    /// Its size in bytes.
    pub size: u64,
    /// Whether it suits this system best: the Windows archive, or the
    /// package named for this Linux distribution release.
    pub recommended: bool,
}

/// A failed check's code and message.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct UpdateErrorView {
    pub code: &'static str,
    pub message: String,
}

/// The switch for **Check for updates**.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateCheckSetRequest {
    pub enabled: bool,
}

/// The package to download, by name from the last check's list.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateDownloadRequest {
    pub name: String,
}

/// The version whose notice to dismiss.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateDismissRequest {
    pub version: String,
}

/// A finished download.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct UpdateDownloadResult {
    /// The name of the saved file, display-safe. Its folder is the one the
    /// operator chose and is not returned.
    pub file_name: String,
    /// The SHA-256 the file has, which `SHA256SUMS` listed.
    pub sha256: String,
    /// Bytes saved.
    pub bytes: u64,
}

/// Longest package name or version a request may carry.
const MAX_REQUEST_TEXT_BYTES: usize = 256;

impl DesktopService {
    /// `settings` only. The update check's switch and last result.
    #[must_use]
    pub fn settings_updates(&self) -> UpdateView {
        self.update_view()
    }

    /// `settings` only. Turn **Check for updates** on or off. It grants
    /// nothing and contacts nothing; turning it off forgets the last result
    /// but keeps when the last check started, so turning it off and on again
    /// does not bring the next automatic check forward.
    ///
    /// # Errors
    ///
    /// `preferences` when the file cannot be written, `internal` for a
    /// poisoned lock.
    pub fn settings_set_update_check(
        &self,
        request: UpdateCheckSetRequest,
    ) -> Result<UpdateView, DesktopError> {
        {
            let mut memory = self
                .inner
                .updates
                .lock()
                .map_err(|_| DesktopError::poisoned())?;
            let mut choices = load(&self.inner.data_root);
            choices.check_for_updates = request.enabled;
            save(&self.inner.data_root, &choices).map_err(|_| DesktopError::preferences())?;
            if !request.enabled {
                *memory = UpdateMemory {
                    generation: memory.generation.wrapping_add(1),
                    last_attempt: memory.last_attempt,
                    ..UpdateMemory::default()
                };
            }
        }
        Ok(self.update_view())
    }

    /// `settings` only. **Check now**: ask GitHub at once, and show the
    /// notice again in `main` even if its version was dismissed.
    ///
    /// # Errors
    ///
    /// `update_check_off` while the check is off, `busy` while a check or
    /// download runs, `preferences` when the dismissal cannot be cleared,
    /// `internal` for a poisoned lock. A failed check is not an error: the
    /// view reports it.
    pub fn settings_check_for_updates(&self) -> Result<UpdateView, DesktopError> {
        // Taken first, so a refused request leaves the dismissal as it was.
        let _busy = BusyGuard::take(&self.inner.update_busy)?;
        {
            let _memory = self
                .inner
                .updates
                .lock()
                .map_err(|_| DesktopError::poisoned())?;
            let mut choices = load(&self.inner.data_root);
            if !choices.check_for_updates {
                return Err(DesktopError::update_check_off());
            }
            if choices.dismissed.take().is_some() {
                save(&self.inner.data_root, &choices).map_err(|_| DesktopError::preferences())?;
            }
        }
        self.run_check(false)?;
        Ok(self.update_view())
    }

    /// `main` only. The automatic check: ask GitHub when the check is on and
    /// the last check started at least [`AUTOMATIC_INTERVAL`] ago, and
    /// answer with the result. While the check is off, or another check or a
    /// download runs, or the interval has not passed, nothing is sent and
    /// the last result is the answer.
    ///
    /// # Errors
    ///
    /// `internal` for a poisoned lock.
    pub fn update_check(&self) -> Result<UpdateView, DesktopError> {
        // The busy flag first: whether the interval has passed is decided
        // only by the one caller that may start a check.
        if let Ok(_busy) = BusyGuard::take(&self.inner.update_busy) {
            self.run_check(true)?;
        }
        Ok(self.update_view())
    }

    /// `main` only. Hide the notice for `version` until a check finds
    /// another one or **Check now** runs.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a version that is not the one found,
    /// `preferences` when the file cannot be written, `internal` for a
    /// poisoned lock.
    pub fn update_dismiss(
        &self,
        request: &UpdateDismissRequest,
    ) -> Result<UpdateView, DesktopError> {
        {
            let memory = self
                .inner
                .updates
                .lock()
                .map_err(|_| DesktopError::poisoned())?;
            let found = match &memory.outcome {
                Some(Outcome::Found(release)) => Some(release.version),
                _ => None,
            };
            let named = (request.version.len() <= MAX_REQUEST_TEXT_BYTES)
                .then(|| PackageVersion::parse(&request.version))
                .flatten();
            if named.is_none() || named != found {
                return Err(DesktopError::invalid_request(
                    "That version is not the one the update check found.",
                ));
            }
            let mut choices = load(&self.inner.data_root);
            choices.dismissed = named;
            save(&self.inner.data_root, &choices).map_err(|_| DesktopError::preferences())?;
        }
        Ok(self.update_view())
    }

    /// `main` only. Download one package of the newer release to a file the
    /// operator chooses in a native save dialog, after its size and SHA-256
    /// check out. Blocks until the dialog closes and the download ends, at
    /// most 15 minutes. The file is not opened or installed.
    ///
    /// # Errors
    ///
    /// `update_check_off` while the check is off; `invalid_request` for a
    /// name the last check did not offer for this platform, or when no newer
    /// release was found; `busy` while a check or download runs; `cancelled`
    /// when the dialog is closed; the `update_*` codes of a failed download;
    /// `internal` for a poisoned lock.
    pub fn update_download(
        &self,
        request: &UpdateDownloadRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<UpdateDownloadResult, DesktopError> {
        if !load(&self.inner.data_root).check_for_updates {
            return Err(DesktopError::update_check_off());
        }
        let _busy = BusyGuard::take(&self.inner.update_busy)?;
        // Checked before the dialog, so a name never offered opens none.
        self.offered_release(&request.name)?;
        let start = directories::UserDirs::new()
            .and_then(|folders| folders.download_dir().map(Path::to_path_buf));
        let Some(destination) = prompt.pick_save_file(&request.name, start.as_deref()) else {
            return Err(DesktopError::cancelled());
        };
        // The operator may have turned the check off, or a new check may have
        // replaced the release, while the dialog was open.
        if !load(&self.inner.data_root).check_for_updates {
            return Err(DesktopError::update_check_off());
        }
        let release = self.offered_release(&request.name)?;
        let report = (self.inner.update_backend.download)(&release, &request.name, &destination)
            .map_err(|error| DesktopError::update(&error))?;
        Ok(UpdateDownloadResult {
            file_name: file_name_display(&destination),
            sha256: report.sha256,
            bytes: report.bytes,
        })
    }

    /// The release of the last check, if it is newer than this build and
    /// offers `name` for this platform.
    fn offered_release(&self, name: &str) -> Result<LatestRelease, DesktopError> {
        let refused =
            || DesktopError::invalid_request("The update check offers no package of that name.");
        if name.len() > MAX_REQUEST_TEXT_BYTES {
            return Err(refused());
        }
        let memory = self
            .inner
            .updates
            .lock()
            .map_err(|_| DesktopError::poisoned())?;
        let Some(Outcome::Found(release)) = &memory.outcome else {
            return Err(refused());
        };
        let host = (self.inner.update_backend.host)();
        let offered = is_newer(release)
            && release
                .packages_for_host(&host)
                .iter()
                .any(|package| package.name == name);
        if offered {
            Ok(release.clone())
        } else {
            Err(refused())
        }
    }

    /// Run one check and record its result. In one locked step it decides
    /// whether to start, with the check on and, when `automatic`, the
    /// interval passed, records the attempt, and notes the generation; a
    /// check turned off while it ran is not cancelled, but its result is
    /// dropped. The caller holds the busy flag.
    fn run_check(&self, automatic: bool) -> Result<(), DesktopError> {
        let generation = {
            let mut memory = self
                .inner
                .updates
                .lock()
                .map_err(|_| DesktopError::poisoned())?;
            let waiting = automatic
                && memory
                    .last_attempt
                    .is_some_and(|started| started.elapsed() < AUTOMATIC_INTERVAL);
            if waiting || !load(&self.inner.data_root).check_for_updates {
                return Ok(());
            }
            memory.last_attempt = Some(Instant::now());
            memory.generation
        };
        let outcome = match (self.inner.update_backend.check)() {
            Ok(release) => Outcome::Found(release),
            Err(error) => Outcome::Failed {
                code: error.code(),
                message: error.display_message(),
            },
        };
        let mut memory = self
            .inner
            .updates
            .lock()
            .map_err(|_| DesktopError::poisoned())?;
        if memory.generation == generation {
            memory.outcome = Some(outcome);
            memory.checked_at = Some(OffsetDateTime::now_utc());
        }
        Ok(())
    }

    /// The view from the file and the last result. A poisoned lock reads as
    /// no result.
    fn update_view(&self) -> UpdateView {
        let current_version = env!("CARGO_PKG_VERSION");
        let memory = self.inner.updates.lock();
        let choices = load(&self.inner.data_root);
        let mut view = UpdateView {
            enabled: choices.check_for_updates,
            current_version,
            state: UpdateState::Off,
            latest_version: None,
            checked_at: None,
            packages: Vec::new(),
            dismissed: false,
            error: None,
        };
        if !choices.check_for_updates {
            return view;
        }
        view.state = UpdateState::NotChecked;
        let Ok(memory) = memory else {
            return view;
        };
        view.checked_at = memory
            .checked_at
            .and_then(|time| time.format(&Rfc3339).ok());
        match &memory.outcome {
            None => {}
            Some(Outcome::Failed { code, message }) => {
                view.state = UpdateState::Failed;
                view.error = Some(UpdateErrorView {
                    code,
                    message: message.clone(),
                });
            }
            Some(Outcome::Found(release)) => {
                view.latest_version = Some(release.version.to_string());
                if is_newer(release) {
                    view.state = UpdateState::Available;
                    view.dismissed = choices.dismissed == Some(release.version);
                    view.packages = package_views(release, &(self.inner.update_backend.host)());
                } else {
                    view.state = UpdateState::UpToDate;
                }
            }
        }
        view
    }
}

/// Whether `release` is later than this build. A build whose own version
/// does not parse is never offered anything.
fn is_newer(release: &LatestRelease) -> bool {
    PackageVersion::current().is_some_and(|current| release.version > current)
}

/// The packages for this platform and architecture, the recommended one
/// first.
fn package_views(release: &LatestRelease, host: &HostSystem) -> Vec<UpdatePackageView> {
    let offered = release.packages_for_host(host);
    let best = update_check::recommended(&offered, host).map(|package| package.name.as_str());
    let mut views: Vec<UpdatePackageView> = offered
        .iter()
        .map(|package| UpdatePackageView {
            name: package.name.clone(),
            size: package.size,
            recommended: Some(package.name.as_str()) == best,
        })
        .collect();
    views.sort_by_key(|view| !view.recommended);
    views
}

/// The chosen file's name for display, never its folder.
fn file_name_display(path: &Path) -> String {
    path.file_name()
        .map(|name| display_safe_line(&name.to_string_lossy()))
        .unwrap_or_default()
}

/// Holds the one-check-or-download flag and clears it on every path.
struct BusyGuard<'a>(&'a AtomicBool);

impl<'a> BusyGuard<'a> {
    fn take(flag: &'a AtomicBool) -> Result<Self, DesktopError> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self(flag))
            .map_err(|_| DesktopError::busy())
    }
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests;

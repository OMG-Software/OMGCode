//! Tests for the update check (ADR-0162).
//!
//! No test reaches GitHub: every service here replaces the backend with
//! functions that count their calls on the test's own thread.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use omgcode_core::update_check::{
    DownloadReport, HostPlatform, HostSystem, LatestRelease, PackageKind, PackageVersion,
    ReleasePackage, UpdateError,
};

use super::super::settings_changes::{Confirmation, FolderPurpose, SettingsPrompt};
use super::super::{DesktopConfig, DesktopService};
use super::*;
use crate::TokenSource;
use crate::test_support::private_data_root;

type Hook = Box<dyn FnOnce()>;

thread_local! {
    static CHECKS: Cell<usize> = const { Cell::new(0) };
    /// Run inside the next `newer_after_hook` check, as if the operator acted
    /// while the request was in flight.
    static DURING_CHECK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    static DOWNLOADS: RefCell<Vec<(String, PathBuf)>> = const { RefCell::new(Vec::new()) };
}

const FEDORA_RPM: &str = "omgcode-999.0.0-fedora45-x86_64.rpm";
const UBUNTU_ARCHIVE: &str = "omgcode-999.0.0-ubuntu-x86_64.tar.gz";
const WINDOWS_ARCHIVE: &str = "omgcode-999.0.0-windows-x86_64.zip";

fn package(name: &str, kind: PackageKind) -> ReleasePackage {
    ReleasePackage {
        name: name.to_owned(),
        size: 42,
        kind,
    }
}

fn release(version: &str) -> LatestRelease {
    LatestRelease {
        version: PackageVersion::parse(version).expect("version"),
        packages: vec![
            package(WINDOWS_ARCHIVE, PackageKind::WindowsArchive),
            package(UBUNTU_ARCHIVE, PackageKind::LinuxArchive),
            package(FEDORA_RPM, PackageKind::Rpm),
        ],
    }
}

fn newer() -> Result<LatestRelease, UpdateError> {
    CHECKS.set(CHECKS.get() + 1);
    Ok(release("999.0.0"))
}

fn newer_after_hook() -> Result<LatestRelease, UpdateError> {
    if let Some(hook) = DURING_CHECK.take() {
        hook();
    }
    newer()
}

fn same() -> Result<LatestRelease, UpdateError> {
    CHECKS.set(CHECKS.get() + 1);
    Ok(release(env!("CARGO_PKG_VERSION")))
}

fn failing() -> Result<LatestRelease, UpdateError> {
    CHECKS.set(CHECKS.get() + 1);
    Err(UpdateError::Status(503))
}

fn saved(_: &LatestRelease, name: &str, destination: &Path) -> Result<DownloadReport, UpdateError> {
    DOWNLOADS.with_borrow_mut(|calls| calls.push((name.to_owned(), destination.to_owned())));
    Ok(DownloadReport {
        bytes: 42,
        sha256: "a".repeat(64),
    })
}

fn mismatched(
    _: &LatestRelease,
    name: &str,
    destination: &Path,
) -> Result<DownloadReport, UpdateError> {
    DOWNLOADS.with_borrow_mut(|calls| calls.push((name.to_owned(), destination.to_owned())));
    Err(UpdateError::ChecksumMismatch)
}

fn fedora() -> HostSystem {
    HostSystem {
        platform: Some(HostPlatform::Linux),
        x86_64: true,
        linux_release: Some("fedora45".to_owned()),
    }
}

fn fedora_on_arm() -> HostSystem {
    HostSystem {
        x86_64: false,
        ..fedora()
    }
}

/// A save dialog that answers with one path and records what it offered.
struct SavePrompt {
    answer: Option<PathBuf>,
    offered: RefCell<Vec<String>>,
}

impl SavePrompt {
    fn answering(answer: Option<PathBuf>) -> Self {
        Self {
            answer,
            offered: RefCell::new(Vec::new()),
        }
    }
}

impl SettingsPrompt for SavePrompt {
    fn pick_folder(&self, _: FolderPurpose, _: Option<&Path>) -> Option<PathBuf> {
        None
    }

    fn pick_save_file(&self, file_name: &str, _: Option<&Path>) -> Option<PathBuf> {
        self.offered.borrow_mut().push(file_name.to_owned());
        self.answer.clone()
    }

    fn confirm(&self, _: &Confirmation) -> bool {
        false
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    data: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        CHECKS.set(0);
        DOWNLOADS.with_borrow_mut(Vec::clear);
        let directory = tempfile::tempdir().expect("temporary directory");
        let data = directory.path().join("data");
        private_data_root(&data);
        Self {
            _directory: directory,
            data,
        }
    }

    fn service(&self, backend: UpdateBackend) -> DesktopService {
        let mut service = DesktopService::open(DesktopConfig {
            data_root: self.data.clone(),
            // Never contacted: no turn is sent.
            endpoint: "http://127.0.0.1:9/v1".into(),
            token_source: TokenSource::Active,
            stream: false,
            claude_code: crate::desktop::ClaudeCodeHost::default(),
        })
        .expect("desktop service");
        let inner = Arc::get_mut(&mut service.inner).expect("a service no one else holds");
        inner.update_backend = backend;
        service
    }

    fn file(&self) -> PathBuf {
        self.data.join(DIRECTORY).join(FILE_NAME)
    }
}

fn backend(check: fn() -> Result<LatestRelease, UpdateError>) -> UpdateBackend {
    UpdateBackend {
        check,
        download: saved,
        host: fedora,
    }
}

fn turned_on(fixture: &Fixture, backend: UpdateBackend) -> DesktopService {
    let service = fixture.service(backend);
    let view = service
        .settings_set_update_check(UpdateCheckSetRequest { enabled: true })
        .expect("turned on");
    assert!(view.enabled);
    assert_eq!(view.state, UpdateState::NotChecked);
    service
}

#[test]
fn the_check_is_off_by_default_and_contacts_nothing() {
    let fixture = Fixture::new();
    let service = fixture.service(backend(newer));
    let view = service.update_check().expect("view");
    assert!(!view.enabled);
    assert_eq!(view.state, UpdateState::Off);
    assert_eq!(view.current_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(CHECKS.get(), 0);
    assert!(!fixture.file().exists());
    assert_eq!(
        service
            .settings_check_for_updates()
            .expect_err("off")
            .code(),
        "update_check_off"
    );
    assert_eq!(CHECKS.get(), 0);
}

#[test]
fn a_newer_release_is_offered_with_the_recommended_package_first() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    let view = service.update_check().expect("checked");
    assert_eq!(CHECKS.get(), 1);
    assert_eq!(view.state, UpdateState::Available);
    assert_eq!(view.latest_version.as_deref(), Some("999.0.0"));
    assert!(view.checked_at.is_some());
    assert!(!view.dismissed);
    let names: Vec<(&str, bool)> = view
        .packages
        .iter()
        .map(|package| (package.name.as_str(), package.recommended))
        .collect();
    // Linux packages only, the Fedora 45 package first.
    assert_eq!(names, [(FEDORA_RPM, true), (UBUNTU_ARCHIVE, false)]);
}

#[test]
fn the_automatic_check_waits_for_its_interval() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(failing));
    let view = service.update_check().expect("checked");
    assert_eq!(view.state, UpdateState::Failed);
    let error = view.error.expect("error");
    assert_eq!(error.code, "update_status");
    assert!(error.message.contains("503"));
    // A failure also waits for the interval.
    let again = service.update_check().expect("cached");
    assert_eq!(again.state, UpdateState::Failed);
    assert_eq!(CHECKS.get(), 1);
    // Check now does not wait.
    service.settings_check_for_updates().expect("checked now");
    assert_eq!(CHECKS.get(), 2);
}

#[test]
fn the_same_version_is_up_to_date() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(same));
    let view = service.settings_check_for_updates().expect("checked");
    assert_eq!(view.state, UpdateState::UpToDate);
    assert_eq!(
        view.latest_version.as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert!(view.packages.is_empty());
}

#[test]
fn a_running_check_or_download_is_not_joined() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    service.inner.update_busy.store(true, Ordering::Release);
    assert_eq!(
        service
            .settings_check_for_updates()
            .expect_err("busy")
            .code(),
        "busy"
    );
    // The automatic check answers with the last result instead.
    assert_eq!(
        service.update_check().expect("view").state,
        UpdateState::NotChecked
    );
    assert_eq!(CHECKS.get(), 0);
    service.inner.update_busy.store(false, Ordering::Release);
}

#[test]
fn turning_the_check_off_forgets_its_result() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    service.update_check().expect("checked");
    let view = service
        .settings_set_update_check(UpdateCheckSetRequest { enabled: false })
        .expect("off");
    assert_eq!(view.state, UpdateState::Off);
    assert!(view.packages.is_empty());
    // Turning it on again starts from no result.
    let view = service
        .settings_set_update_check(UpdateCheckSetRequest { enabled: true })
        .expect("on");
    assert_eq!(view.state, UpdateState::NotChecked);
    // It keeps the interval: the automatic check does not ask again yet.
    assert_eq!(
        service.update_check().expect("not due").state,
        UpdateState::NotChecked
    );
    assert_eq!(CHECKS.get(), 1);
}

#[test]
fn a_check_that_ends_after_the_switch_went_off_records_nothing() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer_after_hook));
    let same_service = DesktopService {
        inner: Arc::clone(&service.inner),
    };
    // The operator turns the check off and on again while GitHub answers.
    DURING_CHECK.set(Some(Box::new(move || {
        for enabled in [false, true] {
            same_service
                .settings_set_update_check(UpdateCheckSetRequest { enabled })
                .expect("switched");
        }
    })));
    let view = service.update_check().expect("checked");
    assert_eq!(CHECKS.get(), 1);
    assert_eq!(view.state, UpdateState::NotChecked);
    assert!(view.checked_at.is_none());
    // The attempt still counts: switching off and on does not bring the
    // next automatic check forward, but Check now asks at once.
    assert_eq!(
        service.update_check().expect("not due").state,
        UpdateState::NotChecked
    );
    assert_eq!(CHECKS.get(), 1);
    assert_eq!(
        service
            .settings_check_for_updates()
            .expect("checked now")
            .state,
        UpdateState::Available
    );
    assert_eq!(CHECKS.get(), 2);
}

#[test]
fn a_refused_check_now_keeps_the_dismissal() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    service.update_check().expect("checked");
    service
        .update_dismiss(&UpdateDismissRequest {
            version: "999.0.0".to_owned(),
        })
        .expect("dismissed");
    service.inner.update_busy.store(true, Ordering::Release);
    assert_eq!(
        service
            .settings_check_for_updates()
            .expect_err("busy")
            .code(),
        "busy"
    );
    service.inner.update_busy.store(false, Ordering::Release);
    assert!(service.update_check().expect("view").dismissed);
}

/// A save dialog during which the operator turns the check off.
struct SwitchingOffPrompt {
    service: DesktopService,
    answer: PathBuf,
}

impl SettingsPrompt for SwitchingOffPrompt {
    fn pick_folder(&self, _: FolderPurpose, _: Option<&Path>) -> Option<PathBuf> {
        None
    }

    fn pick_save_file(&self, _: &str, _: Option<&Path>) -> Option<PathBuf> {
        self.service
            .settings_set_update_check(UpdateCheckSetRequest { enabled: false })
            .expect("switched off");
        Some(self.answer.clone())
    }

    fn confirm(&self, _: &Confirmation) -> bool {
        false
    }
}

#[test]
fn turning_the_check_off_during_the_save_dialog_downloads_nothing() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    service.update_check().expect("checked");
    let prompt = SwitchingOffPrompt {
        service: DesktopService {
            inner: Arc::clone(&service.inner),
        },
        answer: fixture.data.join("x"),
    };
    let error = service
        .update_download(
            &UpdateDownloadRequest {
                name: FEDORA_RPM.to_owned(),
            },
            &prompt,
        )
        .expect_err("off");
    assert_eq!(error.code(), "update_check_off");
    DOWNLOADS.with_borrow(|calls| assert!(calls.is_empty()));
}

#[test]
fn a_host_of_another_architecture_is_offered_nothing() {
    let fixture = Fixture::new();
    let service = turned_on(
        &fixture,
        UpdateBackend {
            host: fedora_on_arm,
            ..backend(newer)
        },
    );
    let view = service.update_check().expect("checked");
    assert_eq!(view.state, UpdateState::Available);
    assert!(view.packages.is_empty());
    let prompt = SavePrompt::answering(Some(fixture.data.join("x")));
    for name in [FEDORA_RPM, UBUNTU_ARCHIVE] {
        assert_eq!(
            service
                .update_download(
                    &UpdateDownloadRequest {
                        name: name.to_owned()
                    },
                    &prompt
                )
                .expect_err("not for this host")
                .code(),
            "invalid_request"
        );
    }
    assert!(prompt.offered.borrow().is_empty());
    DOWNLOADS.with_borrow(|calls| assert!(calls.is_empty()));
}

#[test]
fn the_switch_is_saved_and_an_unusable_file_is_off() {
    let fixture = Fixture::new();
    turned_on(&fixture, backend(newer));
    let reopened = fixture.service(backend(newer));
    assert!(reopened.settings_updates().enabled);
    for contents in [
        "not json",
        r#"{"version":2,"check_for_updates":true}"#,
        r#"{"version":1,"check_for_updates":true,"extra":1}"#,
    ] {
        std::fs::write(fixture.file(), contents).expect("written");
        assert!(!reopened.settings_updates().enabled, "{contents} is off");
        assert_eq!(
            reopened.update_check().expect("view").state,
            UpdateState::Off
        );
    }
    assert_eq!(CHECKS.get(), 0);
}

#[test]
fn a_dismissed_version_stays_dismissed_until_check_now() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    service.update_check().expect("checked");
    let wrong = UpdateDismissRequest {
        version: "998.0.0".to_owned(),
    };
    assert_eq!(
        service
            .update_dismiss(&wrong)
            .expect_err("not found")
            .code(),
        "invalid_request"
    );
    let found = UpdateDismissRequest {
        version: "999.0.0".to_owned(),
    };
    assert!(service.update_dismiss(&found).expect("dismissed").dismissed);
    // A new process keeps the dismissal for the same version.
    let reopened = fixture.service(backend(newer));
    assert!(reopened.update_check().expect("checked").dismissed);
    // Check now shows the notice again.
    assert!(
        !reopened
            .settings_check_for_updates()
            .expect("checked")
            .dismissed
    );
}

#[test]
fn a_package_is_downloaded_where_the_operator_chose() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    service.update_check().expect("checked");
    let destination = fixture.data.join("chosen").join(FEDORA_RPM);
    let prompt = SavePrompt::answering(Some(destination.clone()));
    let result = service
        .update_download(
            &UpdateDownloadRequest {
                name: FEDORA_RPM.to_owned(),
            },
            &prompt,
        )
        .expect("downloaded");
    assert_eq!(result.file_name, FEDORA_RPM);
    assert_eq!(result.bytes, 42);
    assert_eq!(*prompt.offered.borrow(), [FEDORA_RPM]);
    DOWNLOADS.with_borrow(|calls| {
        assert_eq!(*calls, [(FEDORA_RPM.to_owned(), destination)]);
    });
    // The flag is released.
    assert!(!service.inner.update_busy.load(Ordering::Acquire));
}

#[test]
fn only_an_offered_package_is_downloaded() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    let prompt = SavePrompt::answering(Some(fixture.data.join("x")));
    let request = |name: &str| UpdateDownloadRequest {
        name: name.to_owned(),
    };
    // Nothing was checked yet.
    assert_eq!(
        service
            .update_download(&request(FEDORA_RPM), &prompt)
            .expect_err("unchecked")
            .code(),
        "invalid_request"
    );
    service.update_check().expect("checked");
    for name in [WINDOWS_ARCHIVE, "SHA256SUMS", "../x", "", &"a".repeat(300)] {
        assert_eq!(
            service
                .update_download(&request(name), &prompt)
                .expect_err("not offered")
                .code(),
            "invalid_request",
            "{name}"
        );
    }
    assert!(prompt.offered.borrow().is_empty());
    DOWNLOADS.with_borrow(|calls| assert!(calls.is_empty()));
}

#[test]
fn a_release_that_is_not_newer_offers_nothing_to_download() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(same));
    service.update_check().expect("checked");
    let prompt = SavePrompt::answering(Some(fixture.data.join("x")));
    let error = service
        .update_download(
            &UpdateDownloadRequest {
                name: FEDORA_RPM.to_owned(),
            },
            &prompt,
        )
        .expect_err("not newer");
    assert_eq!(error.code(), "invalid_request");
}

#[test]
fn a_cancelled_dialog_or_a_failed_download_saves_nothing() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    service.update_check().expect("checked");
    let request = UpdateDownloadRequest {
        name: FEDORA_RPM.to_owned(),
    };
    let cancelled = SavePrompt::answering(None);
    assert_eq!(
        service
            .update_download(&request, &cancelled)
            .expect_err("cancelled")
            .code(),
        "cancelled"
    );
    DOWNLOADS.with_borrow(|calls| assert!(calls.is_empty()));

    let failing = fixture.service(UpdateBackend {
        check: newer,
        download: mismatched,
        host: fedora,
    });
    failing.update_check().expect("checked");
    let prompt = SavePrompt::answering(Some(fixture.data.join("x")));
    let error = failing
        .update_download(&request, &prompt)
        .expect_err("mismatch");
    assert_eq!(error.code(), "update_checksum_mismatch");
    assert!(!failing.inner.update_busy.load(Ordering::Acquire));
}

#[test]
fn a_download_needs_the_check_on() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    service.update_check().expect("checked");
    service
        .settings_set_update_check(UpdateCheckSetRequest { enabled: false })
        .expect("off");
    let prompt = SavePrompt::answering(Some(fixture.data.join("x")));
    let error = service
        .update_download(
            &UpdateDownloadRequest {
                name: FEDORA_RPM.to_owned(),
            },
            &prompt,
        )
        .expect_err("off");
    assert_eq!(error.code(), "update_check_off");
    assert!(prompt.offered.borrow().is_empty());
}

#[test]
fn the_view_serializes_with_snake_case_states() {
    let fixture = Fixture::new();
    let service = turned_on(&fixture, backend(newer));
    let value = serde_json::to_value(service.update_check().expect("view")).expect("json");
    assert_eq!(value["state"], "available");
    assert_eq!(value["packages"][0]["recommended"], true);
    let mut keys: Vec<&str> = value
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "checked_at",
            "current_version",
            "dismissed",
            "enabled",
            "error",
            "latest_version",
            "packages",
            "state"
        ]
    );
}

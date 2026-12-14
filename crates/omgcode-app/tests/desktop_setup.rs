//! The first-run setup guide's marker in the desktop service (ADR-0152). Each
//! test uses a private data root; no model is contacted.

mod common;

use std::fs;
use std::path::Path;

use omgcode_app::TokenSource;
use omgcode_app::desktop::{ClaudeCodeHost, DesktopConfig, DesktopService};
use omgcode_core::control::ControlStore;

use common::{Fixture, unused_endpoint};

fn service(data: &Path) -> DesktopService {
    DesktopService::open(DesktopConfig {
        data_root: data.to_path_buf(),
        endpoint: unused_endpoint(),
        token_source: TokenSource::Environment,
        stream: false,
        claude_code: ClaudeCodeHost::default(),
    })
    .expect("open desktop service")
}

fn marker(data: &Path) -> std::path::PathBuf {
    data.join("desktop-v1").join("setup.json")
}

#[test]
fn a_new_data_root_needs_setup_and_the_answer_is_made_under_the_store_lock() {
    let fixture = Fixture::bare();
    let service = service(&fixture.data);
    assert!(!service.setup_finished().expect("answer"));
    // The launch check creates the empty store it decides under, as the
    // window's first read would.
    assert_eq!(
        ControlStore::open_existing(&fixture.data)
            .expect("open")
            .expect("created")
            .revision(),
        0
    );
    // The answer is recorded, and the overview reports the same.
    assert!(marker(&fixture.data).is_file());
    assert!(
        !service
            .settings_overview()
            .expect("overview")
            .setup_finished
    );
}

#[test]
fn a_configured_data_root_is_already_set_up() {
    let fixture = Fixture::new();
    let service = service(&fixture.data);
    assert!(service.setup_finished().expect("answer"));
    assert!(
        service
            .settings_overview()
            .expect("overview")
            .setup_finished
    );
}

#[test]
fn the_first_answer_holds_once_the_guide_configures_the_store() {
    let fixture = Fixture::bare();
    let service = service(&fixture.data);
    assert!(!service.setup_finished().expect("answer"));
    let mut control = ControlStore::open(&fixture.data).expect("store");
    control
        .set_development_root(&fixture.development, control.revision())
        .expect("root");
    drop(control);
    assert!(!service.setup_finished().expect("answer"));
    assert!(
        !service
            .settings_overview()
            .expect("overview")
            .setup_finished
    );
}

#[test]
fn finishing_records_the_marker_and_changes_no_settings_revision() {
    let fixture = Fixture::bare();
    let service = service(&fixture.data);
    let before = service.settings_overview().expect("overview");
    assert!(!before.setup_finished);
    let after = service.settings_finish_setup().expect("finish");
    assert!(after.setup_finished);
    assert_eq!(after.revision, before.revision);
    assert_eq!(
        fs::read_to_string(marker(&fixture.data)).expect("marker"),
        r#"{"version":1,"finished":true}"#
    );
    assert!(service.setup_finished().expect("answer"));
    // Finishing again is not an error.
    assert!(
        service
            .settings_finish_setup()
            .expect("finish again")
            .setup_finished
    );
}

#[test]
fn a_finish_that_cannot_be_written_is_reported_as_setup() {
    let fixture = Fixture::bare();
    let service = service(&fixture.data);
    // A directory at the marker's name cannot be replaced by a file.
    fs::create_dir_all(marker(&fixture.data)).expect("blocking directory");
    let refused = service
        .settings_finish_setup()
        .expect_err("the write is refused");
    assert_eq!(refused.code(), "setup");
    // An unusable marker counts as finished, so the guide does not open.
    assert!(service.setup_finished().expect("answer"));
}

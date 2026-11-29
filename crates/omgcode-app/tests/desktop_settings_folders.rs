//! Folders granted to a workspace from outside it, changed from the desktop
//! `settings` window (ADR-0118 decision 9). A scripted prompt stands in for the
//! native dialogs, as in `desktop_settings_execution`.
//!
//! The tests cover the window's rules: a request carries no path and no name,
//! adding opens the folder dialog and then a confirmation that names the
//! folder and the operations, widening confirms while narrowing and removal do
//! not, and a change made while the operator decides is refused. Core's own
//! folder rules are tested in `omgcode-core`. An accepted `execute` grant
//! applies a real access-control change on Windows, which another test
//! covers, so here `execute` is confirmed or declined on Windows and applied
//! elsewhere.

mod common;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use omgcode_app::TokenSource;
use omgcode_app::desktop::{
    Confirmation, DesktopConfig, DesktopError, DesktopService, FolderAddRequest, FolderPurpose,
    FolderRemoveRequest, FolderSetRequest, SettingsOverview, SettingsPrompt,
};
use omgcode_core::control::{CONTAINER_GRANTS_SUPPORTED, ControlStore, FolderAccess};
use serde_json::json;
use uuid::Uuid;

use common::{Fixture, text_of, wire};

#[derive(Debug, PartialEq)]
enum Asked {
    Folder(FolderPurpose, Option<PathBuf>),
    Confirm(Confirmation),
}

/// Returns scripted folders and answers in order. Running out of either fails
/// the test, so an unexpected dialog is caught.
#[derive(Default)]
struct ScriptedPrompt {
    folders: RefCell<VecDeque<Option<PathBuf>>>,
    answers: RefCell<VecDeque<bool>>,
    asked: RefCell<Vec<Asked>>,
    /// Runs while the confirmation is open, to change state meanwhile.
    during_confirm: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl ScriptedPrompt {
    fn new() -> Self {
        Self::default()
    }

    fn folder(self, folder: Option<&Path>) -> Self {
        self.folders
            .borrow_mut()
            .push_back(folder.map(Path::to_path_buf));
        self
    }

    fn answer(self, confirmed: bool) -> Self {
        self.answers.borrow_mut().push_back(confirmed);
        self
    }

    fn meanwhile(self, action: impl FnOnce() + 'static) -> Self {
        *self.during_confirm.borrow_mut() = Some(Box::new(action));
        self
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.take()
    }

    fn confirmations(&self) -> Vec<Confirmation> {
        self.asked()
            .into_iter()
            .filter_map(|asked| match asked {
                Asked::Confirm(confirmation) => Some(confirmation),
                Asked::Folder(..) => None,
            })
            .collect()
    }
}

impl SettingsPrompt for ScriptedPrompt {
    fn pick_folder(&self, purpose: FolderPurpose, start: Option<&Path>) -> Option<PathBuf> {
        self.asked
            .borrow_mut()
            .push(Asked::Folder(purpose, start.map(Path::to_path_buf)));
        self.folders
            .borrow_mut()
            .pop_front()
            .expect("an unexpected folder dialog")
    }

    fn confirm(&self, confirmation: &Confirmation) -> bool {
        self.asked
            .borrow_mut()
            .push(Asked::Confirm(confirmation.clone()));
        if let Some(action) = self.during_confirm.borrow_mut().take() {
            action();
        }
        self.answers
            .borrow_mut()
            .pop_front()
            .expect("an unexpected confirmation")
    }
}

fn service(data: &Path) -> DesktopService {
    DesktopService::open(DesktopConfig {
        data_root: data.to_path_buf(),
        endpoint: "http://127.0.0.1:1234/v1".to_owned(),
        token_source: TokenSource::Environment,
        stream: false,
        claude_code: omgcode_app::desktop::ClaudeCodeHost::default(),
    })
    .expect("open desktop service")
}

fn open(data: &Path) -> ControlStore {
    ControlStore::open_existing(data)
        .expect("open")
        .expect("store exists")
}

fn current_revision(data: &Path) -> u64 {
    open(data).revision()
}

fn code(result: Result<SettingsOverview, DesktopError>) -> &'static str {
    result.expect_err("the change is refused").code()
}

/// A folder outside the development root and the data root.
fn outside(fixture: &Fixture, name: &str) -> PathBuf {
    let folder = fixture
        .data
        .parent()
        .expect("temporary root")
        .join("granted")
        .join(name);
    fs::create_dir_all(&folder).expect("granted folder");
    folder
}

/// Register one workspace with core's primitive (which grants no container
/// access); returns its identifier and folder.
fn with_workspace(fixture: &Fixture) -> (Uuid, PathBuf) {
    let project = fixture.development.join("project");
    fs::create_dir_all(&project).expect("project");
    let mut store = open(&fixture.data);
    let revision = store.revision();
    let id = *store
        .register_workspace(&project, revision)
        .expect("registered")
        .id()
        .as_uuid();
    (id, project)
}

fn add(revision: u64, workspace: Uuid, read: bool, write: bool, execute: bool) -> FolderAddRequest {
    wire(json!({
        "revision": revision,
        "workspace_id": workspace,
        "read": read,
        "write": write,
        "execute": execute,
    }))
}

fn set(revision: u64, grant: Uuid, read: bool, write: bool, execute: bool) -> FolderSetRequest {
    wire(json!({
        "revision": revision,
        "grant_id": grant,
        "read": read,
        "write": write,
        "execute": execute,
    }))
}

fn remove(revision: u64, grant: Uuid) -> FolderRemoveRequest {
    wire(json!({ "revision": revision, "grant_id": grant }))
}

/// The workspace's granted folders as `(identifier, name, access)`.
fn recorded(data: &Path, workspace: Uuid) -> Vec<(Uuid, String, FolderAccess)> {
    let store = open(data);
    let id = store
        .registered_workspace(workspace)
        .expect("workspace")
        .id();
    store
        .granted_folders(id)
        .map(|grant| {
            (
                *grant.id().as_uuid(),
                grant.name().to_owned(),
                grant.access(),
            )
        })
        .collect()
}

/// Grant `folder` through the service, accepting the dialogs.
fn grant(
    service: &DesktopService,
    data: &Path,
    workspace: Uuid,
    folder: &Path,
    access: (bool, bool, bool),
) -> Uuid {
    let prompt = ScriptedPrompt::new().folder(Some(folder)).answer(true);
    service
        .settings_add_granted_folder(
            add(
                current_revision(data),
                workspace,
                access.0,
                access.1,
                access.2,
            ),
            &prompt,
        )
        .expect("folder granted");
    recorded(data, workspace).last().expect("one grant").0
}

#[test]
fn a_request_carries_no_path_and_refuses_unknown_fields() {
    let workspace = Uuid::new_v4();
    for extra in ["path", "name", "directory", "folder"] {
        let mut add = json!({
            "revision": 1, "workspace_id": workspace,
            "read": true, "write": false, "execute": false,
        });
        add[extra] = json!("C:/secrets");
        assert!(serde_json::from_value::<FolderAddRequest>(add).is_err());
        let mut set = json!({
            "revision": 1, "grant_id": workspace,
            "read": true, "write": false, "execute": false,
        });
        set[extra] = json!("C:/secrets");
        assert!(serde_json::from_value::<FolderSetRequest>(set).is_err());
        let mut remove = json!({ "revision": 1, "grant_id": workspace });
        remove[extra] = json!("C:/secrets");
        assert!(serde_json::from_value::<FolderRemoveRequest>(remove).is_err());
    }
}

#[test]
fn adding_asks_for_a_folder_then_confirms_it_with_the_operations_and_records_it() {
    let fixture = Fixture::new();
    let (workspace, project) = with_workspace(&fixture);
    let folder = outside(&fixture, "reference");
    let service = service(&fixture.data);
    let prompt = ScriptedPrompt::new().folder(Some(&folder)).answer(true);

    let overview = service
        .settings_add_granted_folder(
            add(
                current_revision(&fixture.data),
                workspace,
                true,
                true,
                false,
            ),
            &prompt,
        )
        .expect("granted");

    let asked = prompt.asked();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert_eq!(asked[0], Asked::Folder(FolderPurpose::GrantedFolder, None));
    let Asked::Confirm(confirmation) = &asked[1] else {
        panic!("a confirmation follows the dialog: {asked:?}");
    };
    let message = &confirmation.message;
    assert!(
        message.contains(&folder.to_string_lossy().into_owned()),
        "{message}"
    );
    // The workspace is shown as recorded, in its canonical spelling, which can
    // differ from the temporary path's (a short 8.3 user folder on a Windows
    // runner), so it is matched by its own name. The folder the dialog returned
    // is shown exactly as returned.
    let project_name = project.file_name().expect("a name").to_string_lossy();
    assert!(message.contains(project_name.as_ref()), "{message}");
    assert!(
        message.contains("Allowed operations: read, write."),
        "{message}"
    );
    assert!(message.contains("outside the workspace"), "{message}");
    assert!(!message.contains("execute:"), "{message}");

    let grants = recorded(&fixture.data, workspace);
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].2, FolderAccess::new(true, true, false));
    // The overview lists it, with display text and flags only.
    let listed = &overview.workspaces[0].granted_folders;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, grants[0].0);
    assert_eq!(listed[0].name, grants[0].1);
    assert!(listed[0].read && listed[0].write && !listed[0].execute);
    assert!(
        listed[0].folder_display.contains(
            &folder
                .file_name()
                .expect("name")
                .to_string_lossy()
                .into_owned()
        )
    );
}

#[test]
fn an_execute_confirmation_names_the_permission_change_only_where_the_sandbox_has_one() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let folder = outside(&fixture, "tools");
    let service = service(&fixture.data);
    let before = current_revision(&fixture.data);
    // Declined, so nothing is applied on any platform.
    let prompt = ScriptedPrompt::new().folder(Some(&folder)).answer(false);

    assert_eq!(
        code(
            service.settings_add_granted_folder(add(before, workspace, true, false, true), &prompt)
        ),
        "cancelled"
    );

    let confirmations = prompt.confirmations();
    assert_eq!(confirmations.len(), 1);
    let message = &confirmations[0].message;
    assert!(message.contains("- execute:"), "{message}");
    assert_eq!(
        message.contains("permissions on disk"),
        CONTAINER_GRANTS_SUPPORTED,
        "{message}"
    );
    assert_eq!(current_revision(&fixture.data), before);
    assert!(recorded(&fixture.data, workspace).is_empty());
}

#[cfg(not(windows))]
#[test]
fn an_accepted_execute_grant_is_recorded_and_changes_no_permissions_on_this_platform() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let folder = outside(&fixture, "tools");
    let service = service(&fixture.data);
    let id = grant(
        &service,
        &fixture.data,
        workspace,
        &folder,
        (true, true, true),
    );
    let grants = recorded(&fixture.data, workspace);
    assert_eq!(grants[0].0, id);
    assert_eq!(grants[0].2, FolderAccess::new(true, true, true));
}

#[test]
fn declining_the_confirmation_or_closing_the_dialog_adds_nothing() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let folder = outside(&fixture, "reference");
    let service = service(&fixture.data);
    let before = current_revision(&fixture.data);

    let declined = ScriptedPrompt::new().folder(Some(&folder)).answer(false);
    assert_eq!(
        code(
            service
                .settings_add_granted_folder(add(before, workspace, true, false, false), &declined)
        ),
        "cancelled"
    );
    assert_eq!(declined.confirmations().len(), 1);

    let closed = ScriptedPrompt::new().folder(None);
    assert_eq!(
        code(
            service
                .settings_add_granted_folder(add(before, workspace, true, false, false), &closed)
        ),
        "cancelled"
    );
    assert!(
        closed.confirmations().is_empty(),
        "no confirmation follows a closed dialog"
    );
    assert_eq!(current_revision(&fixture.data), before);
    assert!(recorded(&fixture.data, workspace).is_empty());
}

#[test]
fn a_stale_revision_an_unknown_workspace_or_no_operation_opens_no_dialog() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let service = service(&fixture.data);
    let revision = current_revision(&fixture.data);
    // No folder or answer is scripted: any dialog would fail the test.
    let silent = ScriptedPrompt::new();

    assert_eq!(
        code(service.settings_add_granted_folder(
            add(revision - 1, workspace, true, false, false),
            &silent
        )),
        "stale_revision"
    );
    assert_eq!(
        code(service.settings_add_granted_folder(
            add(revision, Uuid::new_v4(), true, false, false),
            &silent
        )),
        "unknown_workspace"
    );
    assert_eq!(
        code(
            service.settings_add_granted_folder(
                add(revision, workspace, false, false, false),
                &silent
            )
        ),
        "invalid_request"
    );
    assert!(silent.asked().is_empty());
    assert_eq!(current_revision(&fixture.data), revision);
}

#[test]
fn a_workspace_that_holds_the_most_folders_is_refused_before_any_dialog() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    {
        let mut store = open(&fixture.data);
        let id = store
            .registered_workspace(workspace)
            .expect("workspace")
            .id();
        for index in 0..16 {
            let folder = outside(&fixture, &format!("folder-{index}"));
            let revision = store.revision();
            store
                .add_granted_folder(
                    id,
                    &folder,
                    None,
                    FolderAccess::new(true, false, false),
                    revision,
                )
                .expect("granted");
        }
    }
    let service = service(&fixture.data);
    let silent = ScriptedPrompt::new();
    let refused = service
        .settings_add_granted_folder(
            add(
                current_revision(&fixture.data),
                workspace,
                true,
                false,
                false,
            ),
            &silent,
        )
        .expect_err("refused");
    assert_eq!(refused.code(), "invalid_request");
    assert!(
        refused.message().contains("at most 16"),
        "{}",
        refused.message()
    );
    assert!(silent.asked().is_empty());
}

#[test]
fn core_refusals_surface_as_a_display_safe_error_and_record_nothing() {
    let fixture = Fixture::new();
    let (workspace, project) = with_workspace(&fixture);
    let service = service(&fixture.data);
    let before = current_revision(&fixture.data);

    // The workspace folder itself is refused by core after both dialogs.
    let prompt = ScriptedPrompt::new().folder(Some(&project)).answer(true);
    let error = service
        .settings_add_granted_folder(add(before, workspace, true, false, false), &prompt)
        .expect_err("refused");
    assert_eq!(error.code(), "control");
    assert!(
        error.message().contains("must not be the workspace"),
        "{}",
        error.message()
    );
    assert_eq!(prompt.confirmations().len(), 1);

    // A folder that does not exist is refused without the operating system's text.
    let missing = fixture
        .data
        .parent()
        .expect("root")
        .join("granted")
        .join("missing");
    let prompt = ScriptedPrompt::new().folder(Some(&missing)).answer(true);
    let error = service
        .settings_add_granted_folder(add(before, workspace, true, false, false), &prompt)
        .expect_err("refused");
    assert_eq!(error.code(), "control");
    assert_eq!(current_revision(&fixture.data), before);
    assert!(recorded(&fixture.data, workspace).is_empty());
}

#[test]
fn a_second_folder_overlapping_the_first_is_refused_by_core() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let outer = outside(&fixture, "outer");
    let inner = outer.join("inner");
    fs::create_dir_all(&inner).expect("inner");
    let service = service(&fixture.data);
    grant(
        &service,
        &fixture.data,
        workspace,
        &outer,
        (true, false, false),
    );

    let prompt = ScriptedPrompt::new().folder(Some(&inner)).answer(true);
    let error = service
        .settings_add_granted_folder(
            add(
                current_revision(&fixture.data),
                workspace,
                true,
                false,
                false,
            ),
            &prompt,
        )
        .expect_err("refused");
    assert_eq!(error.code(), "control");
    assert!(error.message().contains("overlap"), "{}", error.message());
    assert_eq!(recorded(&fixture.data, workspace).len(), 1);
}

#[test]
fn a_change_made_while_the_operator_confirms_is_refused() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let folder = outside(&fixture, "reference");
    let other = fixture.development.join("other");
    fs::create_dir_all(&other).expect("other workspace folder");
    let data = fixture.data.clone();
    let service = service(&fixture.data);
    let revision = current_revision(&fixture.data);
    // The trusted CLI registers another workspace while the confirmation is open.
    let prompt = ScriptedPrompt::new()
        .folder(Some(&folder))
        .answer(true)
        .meanwhile(move || {
            let mut control = open(&data);
            let current = control.revision();
            control
                .register_workspace(&other, current)
                .expect("concurrent registration");
        });

    assert_eq!(
        code(
            service
                .settings_add_granted_folder(add(revision, workspace, true, false, false), &prompt)
        ),
        "stale_revision"
    );
    assert!(recorded(&fixture.data, workspace).is_empty());
}

#[test]
fn a_second_change_while_one_waits_for_the_operator_is_refused() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let folder = outside(&fixture, "reference");
    let service = Rc::new(service(&fixture.data));
    let inner = Rc::clone(&service);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&seen);
    let data = fixture.data.clone();
    let revision = current_revision(&fixture.data);
    let prompt = ScriptedPrompt::new()
        .folder(Some(&folder))
        .answer(false)
        .meanwhile(move || {
            let again = ScriptedPrompt::new();
            let current = current_revision(&data);
            let mut codes = sink.borrow_mut();
            codes.push(
                inner
                    .settings_add_granted_folder(
                        add(current, workspace, true, false, false),
                        &again,
                    )
                    .expect_err("refused")
                    .code(),
            );
            codes.push(
                inner
                    .settings_set_granted_folder_access(
                        set(current, Uuid::new_v4(), true, false, false),
                        &again,
                    )
                    .expect_err("refused")
                    .code(),
            );
            codes.push(
                inner
                    .settings_remove_granted_folder(remove(current, Uuid::new_v4()))
                    .expect_err("refused")
                    .code(),
            );
        });

    assert_eq!(
        code(
            service
                .settings_add_granted_folder(add(revision, workspace, true, false, false), &prompt)
        ),
        "cancelled"
    );
    assert_eq!(
        *seen.borrow(),
        vec!["settings_change_running"; 3],
        "each change is refused while one waits"
    );
    // The flag is cleared once the first change ends.
    let next = ScriptedPrompt::new().folder(Some(&folder)).answer(true);
    assert!(
        service
            .settings_add_granted_folder(add(revision, workspace, true, false, false), &next)
            .is_ok()
    );
}

#[test]
fn widening_a_folder_confirms_and_declining_changes_nothing() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let folder = outside(&fixture, "reference");
    let service = service(&fixture.data);
    let id = grant(
        &service,
        &fixture.data,
        workspace,
        &folder,
        (true, false, false),
    );
    let before = current_revision(&fixture.data);

    let declined = ScriptedPrompt::new().answer(false);
    assert_eq!(
        code(
            service
                .settings_set_granted_folder_access(set(before, id, true, true, false), &declined)
        ),
        "cancelled"
    );
    assert_eq!(
        recorded(&fixture.data, workspace)[0].2,
        FolderAccess::new(true, false, false)
    );
    assert_eq!(current_revision(&fixture.data), before);

    let accepted = ScriptedPrompt::new().answer(true);
    let overview = service
        .settings_set_granted_folder_access(set(before, id, true, true, false), &accepted)
        .expect("widened");
    let confirmations = accepted.confirmations();
    assert_eq!(confirmations.len(), 1);
    assert_eq!(confirmations[0].title, "Allow more on a granted folder");
    let message = &confirmations[0].message;
    assert!(message.contains("Now allowed: read."), "{message}");
    assert!(
        message.contains("Allowed after this change: read, write."),
        "{message}"
    );
    // A recorded folder is shown in its canonical spelling, which can differ
    // from the temporary path's, so it is matched by its own name.
    let folder_name = folder.file_name().expect("a name").to_string_lossy();
    assert!(message.contains(folder_name.as_ref()), "{message}");
    assert!(overview.workspaces[0].granted_folders[0].write);
    assert_eq!(
        recorded(&fixture.data, workspace)[0].2,
        FolderAccess::new(true, true, false)
    );
}

/// The same flags reach core, which finishes a native change that a failure
/// left undone, and no dialog opens because nothing widens. On Windows an
/// `execute` folder has a container grant; here it is lost behind the
/// folder's back and the same request restores it.
#[cfg(windows)]
#[test]
fn the_same_flags_repair_a_container_grant_that_is_missing() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let folder = outside(&fixture, "tools");
    let service = service(&fixture.data);
    let id = grant(
        &service,
        &fixture.data,
        workspace,
        &folder,
        (true, false, true),
    );
    {
        let mut store = open(&fixture.data);
        let grant_id = store.container_grants()[0].grant().id();
        store.revoke_container_grant(grant_id).expect("revoked");
        assert!(store.container_grants().is_empty());
    }
    // No answer is scripted: any dialog would fail the test.
    let silent = ScriptedPrompt::new();

    let revision = current_revision(&fixture.data);
    service
        .settings_set_granted_folder_access(set(revision, id, true, false, true), &silent)
        .expect("the same flags repair it");

    assert_eq!(open(&fixture.data).container_grants().len(), 1);
    service
        .settings_remove_granted_folder(remove(current_revision(&fixture.data), id))
        .expect("remove");
    assert!(open(&fixture.data).container_grants().is_empty());
}

#[test]
fn narrowing_removal_and_an_unchanged_set_open_no_dialog() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let first = outside(&fixture, "first");
    let second = outside(&fixture, "second");
    let service = service(&fixture.data);
    let one = grant(
        &service,
        &fixture.data,
        workspace,
        &first,
        (true, true, false),
    );
    let two = grant(
        &service,
        &fixture.data,
        workspace,
        &second,
        (true, false, false),
    );
    // No answer is scripted: any dialog would fail the test.
    let silent = ScriptedPrompt::new();

    // Unchanged: nothing is recorded.
    let revision = current_revision(&fixture.data);
    service
        .settings_set_granted_folder_access(set(revision, one, true, true, false), &silent)
        .expect("unchanged");
    assert_eq!(current_revision(&fixture.data), revision);

    // Narrowing applies at once.
    let overview = service
        .settings_set_granted_folder_access(set(revision, one, true, false, false), &silent)
        .expect("narrowed");
    assert!(!overview.workspaces[0].granted_folders[0].write);
    assert_eq!(
        recorded(&fixture.data, workspace)[0].2,
        FolderAccess::new(true, false, false)
    );

    // Removal applies at once and leaves the folder and its files.
    fs::write(first.join("keep.txt"), b"kept").expect("a file");
    let overview = service
        .settings_remove_granted_folder(remove(current_revision(&fixture.data), one))
        .expect("removed");
    assert_eq!(overview.workspaces[0].granted_folders.len(), 1);
    assert_eq!(overview.workspaces[0].granted_folders[0].id, two);
    assert!(first.join("keep.txt").exists());
    assert!(silent.asked().is_empty());
}

#[test]
fn a_set_with_no_operation_or_an_unknown_folder_is_refused_without_a_dialog() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let folder = outside(&fixture, "reference");
    let service = service(&fixture.data);
    let id = grant(
        &service,
        &fixture.data,
        workspace,
        &folder,
        (true, false, false),
    );
    let revision = current_revision(&fixture.data);
    let silent = ScriptedPrompt::new();

    assert_eq!(
        code(
            service.settings_set_granted_folder_access(
                set(revision, id, false, false, false),
                &silent
            )
        ),
        "invalid_request"
    );
    let unknown = service
        .settings_set_granted_folder_access(
            set(revision, Uuid::new_v4(), true, true, false),
            &silent,
        )
        .expect_err("refused");
    assert_eq!(unknown.code(), "control");
    assert!(
        unknown.message().contains("no such granted folder"),
        "{}",
        unknown.message()
    );
    assert_eq!(
        code(service.settings_remove_granted_folder(remove(revision, Uuid::new_v4()))),
        "control"
    );
    assert_eq!(
        code(
            service.settings_set_granted_folder_access(
                set(revision - 1, id, true, true, false),
                &silent
            )
        ),
        "stale_revision"
    );
    assert_eq!(
        code(service.settings_remove_granted_folder(remove(revision - 1, id))),
        "stale_revision"
    );
    assert!(silent.asked().is_empty());
    assert_eq!(recorded(&fixture.data, workspace).len(), 1);
}

#[test]
fn the_main_windows_workspace_list_does_not_carry_granted_folders() {
    let fixture = Fixture::new();
    let (workspace, _project) = with_workspace(&fixture);
    let folder = outside(&fixture, "reference-secret-name");
    let service = service(&fixture.data);
    grant(
        &service,
        &fixture.data,
        workspace,
        &folder,
        (true, false, false),
    );

    let list = service.workspace_list().expect("workspace list");
    let text = text_of(&list);
    assert!(!text.contains("granted"), "{text}");
    assert!(!text.contains("reference-secret-name"), "{text}");
    // The settings overview does list it, for the settings window only.
    let overview = service.settings_overview().expect("overview");
    assert!(text_of(&overview).contains("reference-secret-name"));
}

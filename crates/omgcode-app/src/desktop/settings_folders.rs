//! Folders granted to a workspace from outside it, changed from the `settings`
//! window (ADR-0118 decision 9).
//!
//! Each method calls the same `ControlStore` operation as the trusted CLI's
//! `workspace folder-add`, `folder-set`, and `folder-remove`, with the same
//! expected-revision check and the same validation, and records the same
//! event. The window adds no second rule:
//!
//! - **No request carries a path or a name.** A request names a workspace or a
//!   granted folder by identifier, three flags, and the settings revision.
//!   Rust opens the native folder dialog; core derives the folder's name.
//! - **Adding a folder takes two native steps.** The folder dialog, then a
//!   confirmation Rust composes from fixed words and display-safe values. It
//!   names the workspace and the folder, lists the operations, says that the
//!   folder is outside the workspace, and, where an `execute` grant changes
//!   the folder's permissions on disk (Windows), says so.
//! - **Widening is confirmed, narrowing is not.** Ticking a flag confirms.
//!   Clearing flags and removing a folder narrow access and apply without a
//!   dialog. A change that sets the flags a folder already has records
//!   nothing and shows nothing.
//! - **A granted folder grants nothing by itself.** The workspace's own
//!   `read`, `write`, and `execute` preferences still decide whether a model
//!   call is denied, asks, or runs (ADR-0063).
//!
//! As for every settings change, the store is released before a dialog and
//! the change is applied with the revision the operator saw, so a change made
//! meanwhile is refused as `stale_revision`. After a change that takes access
//! away, runs that held it are stopped and observed as for the CLI
//! (`runs_not_stopped` when one is not).

use omgcode_core::control::{
    CONTAINER_GRANTS_SUPPORTED, ControlError, ControlStore, FolderAccess, GrantedFolder,
    MAX_GRANTED_FOLDERS,
};
use omgcode_core::run;
use omgcode_core::turn::display_safe_line;
use serde::Deserialize;
use uuid::Uuid;

use super::DesktopService;
use super::error::DesktopError;
use super::settings_changes::{
    AlsoWithdrawn, ChangeGuard, Confirmation, FolderPurpose, SettingsPrompt, check_revision,
    confirm, shown,
};
use super::state::folder_of_directory;
use super::wire::SettingsOverview;

/// Arguments of `settings_add_granted_folder`. The folder comes from a native
/// dialog; the name is core's.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FolderAddRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A registered workspace.
    pub workspace_id: Uuid,
    /// The model may read and list files in the folder.
    pub read: bool,
    /// The model may create, edit, rename, and delete files in the folder.
    pub write: bool,
    /// Model commands may use the folder.
    pub execute: bool,
}

/// Arguments of `settings_set_granted_folder_access`: the operations the
/// folder allows from now on, replacing the recorded ones.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FolderSetRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// The granted folder's identifier, as the settings overview lists it.
    pub grant_id: Uuid,
    /// The model may read and list files in the folder.
    pub read: bool,
    /// The model may create, edit, rename, and delete files in the folder.
    pub write: bool,
    /// Model commands may use the folder.
    pub execute: bool,
}

/// Arguments of `settings_remove_granted_folder`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FolderRemoveRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// The granted folder's identifier, as the settings overview lists it.
    pub grant_id: Uuid,
}

/// The cause of a folder change whose access-control change failed. The
/// operating system's own text can name a path or an account and is never
/// shown.
const ACCESS_LIST_FAILED: &str = "The sandbox's access to the folder could not be changed or read back. Reload the settings to see what was recorded, then try again.";

impl DesktopError {
    /// A change that names no operation. Core refuses it too; this refusal
    /// comes before any dialog.
    fn no_folder_operation() -> Self {
        Self::invalid_request("Choose at least one of read, write, and execute.")
    }

    /// Map a granted-folder failure. Core's own refusals are display-safe;
    /// the operating system's text is not shown.
    fn from_folder(error: &ControlError) -> Self {
        match error {
            ControlError::Container(_) => {
                Self::execution("container_access_failed", ACCESS_LIST_FAILED)
            }
            other => Self::from_control(other),
        }
    }

    fn no_such_folder() -> Self {
        Self::from_control(&ControlError::GrantRefused("no such granted folder"))
    }
}

/// The access three flags name.
const fn access_of(read: bool, write: bool, execute: bool) -> FolderAccess {
    FolderAccess::new(read, write, execute)
}

/// One line per ticked operation, in fixed words.
fn operation_lines(access: FolderAccess) -> String {
    let mut lines = String::new();
    if access.read {
        lines.push_str("\n- read: the model may read and list every file in the folder.");
    }
    if access.write {
        lines.push_str(
            "\n- write: the model may create, change, rename, and delete files in the folder.",
        );
    }
    if access.execute {
        lines.push_str(if access.write {
            "\n- execute: the workspace's model commands may read, run, and change files in the folder."
        } else {
            "\n- execute: the workspace's model commands may read and run files in the folder."
        });
    }
    lines
}

/// What the grant does beyond the workspace's own settings.
const SCOPE_TEXT: &str = "The folder is outside the workspace. This lets the model see, and where write is allowed change, files there that the workspace does not hold, including files you may not have thought of. Each operation still follows the workspace's own read, write, and execute settings: a setting at deny stays denied, and one at prompt still asks you.";

/// The sentence a Windows `execute` grant adds, or nothing elsewhere. It
/// applies when the change gives the sandbox access it did not have: `execute`
/// is new, or `write` is new while `execute` stays.
fn sandbox_text(before: Option<FolderAccess>, after: FolderAccess) -> &'static str {
    let new_access = after.execute
        && before.is_none_or(|before| !before.execute || (after.write && !before.write));
    if CONTAINER_GRANTS_SUPPORTED && new_access {
        "\n\nExecute also changes this folder's permissions on disk. OMGCode runs the workspace's commands in its own AppContainer, a Windows sandbox that starts with no access to your files. The folder's access-control list gains an entry for that sandbox, when this account can change that list. The entry stays until you take away execute, remove the folder, or remove the workspace."
    } else {
        ""
    }
}

/// The native confirmation for adding `folder` to the workspace.
fn add_confirmation(workspace_folder: &str, folder: &str, access: FolderAccess) -> Confirmation {
    Confirmation {
        title: "Grant a folder outside the workspace",
        message: format!(
            "Let the workspace\n{workspace_folder}\nuse this folder outside it?\n{folder}\n\nAllowed operations: {access}.{}\n\n{SCOPE_TEXT}{}",
            operation_lines(access),
            sandbox_text(None, access),
        ),
    }
}

/// The native confirmation for widening one granted folder.
fn widen_confirmation(
    workspace_folder: &str,
    name: &str,
    folder: &str,
    before: FolderAccess,
    after: FolderAccess,
) -> Confirmation {
    Confirmation {
        title: "Allow more on a granted folder",
        message: format!(
            "Allow more operations on the folder {name} of the workspace\n{workspace_folder}?\n{folder}\n\nNow allowed: {before}.\nAllowed after this change: {after}.{}\n\n{SCOPE_TEXT}{}",
            operation_lines(after),
            sandbox_text(Some(before), after),
        ),
    }
}

/// The granted folder with this identifier, in any registered workspace.
fn find_grant(store: &ControlStore, grant_id: Uuid) -> Result<GrantedFolder, DesktopError> {
    store
        .workspaces()
        .flat_map(|workspace| store.granted_folders(workspace.id()))
        .find(|grant| *grant.id().as_uuid() == grant_id)
        .cloned()
        .ok_or_else(DesktopError::no_such_folder)
}

/// The display-safe folder of the workspace that holds `grant`.
fn workspace_folder_of(store: &ControlStore, grant: &GrantedFolder) -> String {
    store
        .registered_workspace(*grant.workspace_id().as_uuid())
        .map_or_else(
            || "a workspace that is no longer registered".to_owned(),
            |workspace| folder_of_directory(workspace.directory_path()),
        )
}

impl DesktopService {
    /// `settings` only. Open the native folder dialog and, after a native
    /// confirmation that names the workspace, the folder, and the operations,
    /// grant the folder to the workspace as `omgcode workspace folder-add`
    /// does, with the revision the window read. On Windows an `execute` grant
    /// also changes the folder's permissions for the workspace's sandbox, and
    /// the confirmation says so.
    ///
    /// # Errors
    ///
    /// `invalid_request` when no operation is chosen or the workspace holds
    /// the most folders; `unknown_workspace`; `cancelled` (a closed dialog or
    /// a declined confirmation); `stale_revision`; `settings_change_running`;
    /// `busy`; `control` with core's reason (the workspace folder itself, a
    /// broad folder, an overlap, a taken name); `container_access_failed`.
    pub fn settings_add_granted_folder(
        &self,
        request: FolderAddRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        let access = access_of(request.read, request.write, request.execute);
        if access.is_empty() {
            return Err(DesktopError::no_folder_operation());
        }
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let (workspace_id, workspace_folder) = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, request.revision)?;
            let workspace = store
                .registered_workspace(request.workspace_id)
                .ok_or_else(DesktopError::unknown_workspace)?;
            if store.granted_folders(workspace.id()).count() >= MAX_GRANTED_FOLDERS {
                return Err(DesktopError::invalid_request(format!(
                    "A workspace may hold at most {MAX_GRANTED_FOLDERS} granted folders. Remove one first."
                )));
            }
            (
                workspace.id(),
                folder_of_directory(workspace.directory_path()),
            )
        };
        let folder = prompt
            .pick_folder(FolderPurpose::GrantedFolder, None)
            .ok_or_else(DesktopError::cancelled)?;
        confirm(
            prompt,
            &add_confirmation(&workspace_folder, &shown(&folder), access),
        )?;
        self.apply_checked(|store| {
            store
                .add_granted_folder(workspace_id, &folder, None, access, request.revision)
                .map(|_| ())
                .map_err(|error| DesktopError::from_folder(&error))
        })
    }

    /// `settings` only. Replace the operations one granted folder allows, as
    /// `omgcode workspace folder-set` does, with the revision the window read.
    /// Ticking an operation is confirmed natively. Clearing operations
    /// applies without a dialog and stops the runs that held the access. Flags
    /// equal to the recorded ones record nothing, open no dialog, and finish a
    /// native change that a failure left undone.
    ///
    /// # Errors
    ///
    /// `invalid_request` when no operation is chosen (remove the folder
    /// instead); `control` for an unknown folder; `cancelled`;
    /// `stale_revision`; `settings_change_running`; `busy`;
    /// `container_access_failed`; `runs_not_stopped`; `runs_unchecked`.
    pub fn settings_set_granted_folder_access(
        &self,
        request: FolderSetRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        let access = access_of(request.read, request.write, request.execute);
        if access.is_empty() {
            return Err(DesktopError::no_folder_operation());
        }
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let (grant, confirmation) = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, request.revision)?;
            let grant = find_grant(&store, request.grant_id)?;
            // Flags equal to the recorded ones still go to core: it records
            // nothing when the sandbox's grant already matches, and finishes a
            // native change that an earlier failure left undone. Nothing
            // widens then, so no dialog opens.
            let confirmation = (!access.is_within(grant.access())).then(|| {
                widen_confirmation(
                    &workspace_folder_of(&store, &grant),
                    &display_safe_line(grant.name()),
                    &display_safe_line(&grant.directory_display()),
                    grant.access(),
                    access,
                )
            });
            (grant, confirmation)
        };
        if let Some(confirmation) = confirmation {
            confirm(prompt, &confirmation)?;
        }
        self.apply_reporting(|store| {
            stopping_runs(store, grant.workspace_id(), |store| {
                store
                    .set_granted_folder_access(grant.id(), access, request.revision)
                    .map(|_| ())
                    .map_err(|error| DesktopError::from_folder(&error))
            })
        })
    }

    /// `settings` only. Remove one granted folder, as `omgcode workspace
    /// folder-remove` does, with the revision the window read, and stop the
    /// runs that held it. Removing narrows access, so no dialog opens. The
    /// folder and its files are not touched.
    ///
    /// # Errors
    ///
    /// `control` for an unknown folder; `stale_revision`;
    /// `settings_change_running`; `busy`; `container_access_failed`;
    /// `runs_not_stopped`; `runs_unchecked`.
    pub fn settings_remove_granted_folder(
        &self,
        request: FolderRemoveRequest,
    ) -> Result<SettingsOverview, DesktopError> {
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let grant = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, request.revision)?;
            find_grant(&store, request.grant_id)?
        };
        self.apply_reporting(|store| {
            stopping_runs(store, grant.workspace_id(), |store| {
                store
                    .remove_granted_folder(grant.id(), request.revision)
                    .map(|_| ())
                    .map_err(|error| DesktopError::from_folder(&error))
            })
        })
    }
}

/// Make a change to a workspace's granted folders and name the runs it stops.
///
/// A change that takes away access a command could hold counts as a container
/// revocation (ADR-0118), which withdraws every run of the workspace, though
/// the settings alone do not show those runs as withdrawn. As the CLI does,
/// the workspace's pending runs are listed under the lock before the change,
/// and an unreadable journal is reported only afterwards. A change can revoke
/// the sandbox's access and then fail, so its error is handed back beside the
/// runs, to be reported after they are waited for.
fn stopping_runs(
    store: &mut ControlStore,
    workspace_id: omgcode_core::policy::WorkspaceId,
    change: impl FnOnce(&mut ControlStore) -> Result<(), DesktopError>,
) -> Result<(AlsoWithdrawn, Option<DesktopError>), DesktopError> {
    let revocations = store.grant_revocations(workspace_id);
    let runs = run::workspace_runs(store, workspace_id);
    let deferred = change(store).err();
    if store.grant_revocations(workspace_id) == revocations {
        // Nothing was revoked: a failure is plain, and no run is withdrawn.
        return match deferred {
            Some(error) => Err(error),
            None => Ok((AlsoWithdrawn::default(), None)),
        };
    }
    let withdrawn = match runs {
        Ok(runs) => AlsoWithdrawn {
            runs,
            unchecked: false,
        },
        Err(_) => AlsoWithdrawn {
            runs: Vec::new(),
            unchecked: true,
        },
    };
    Ok((withdrawn, deferred))
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ: FolderAccess = FolderAccess::new(true, false, false);
    const READ_WRITE: FolderAccess = FolderAccess::new(true, true, false);
    const EXECUTE: FolderAccess = FolderAccess::new(false, false, true);
    const ALL: FolderAccess = FolderAccess::new(true, true, true);

    #[test]
    fn the_add_confirmation_names_the_workspace_the_folder_and_the_operations() {
        let confirmation = add_confirmation("C:\\code\\app", "D:\\reference", READ_WRITE);
        assert_eq!(confirmation.title, "Grant a folder outside the workspace");
        let message = &confirmation.message;
        assert!(message.contains("C:\\code\\app"), "{message}");
        assert!(message.contains("D:\\reference"), "{message}");
        assert!(
            message.contains("Allowed operations: read, write."),
            "{message}"
        );
        assert!(message.contains("- read:") && message.contains("- write:"));
        assert!(!message.contains("- execute:"), "{message}");
        assert!(message.contains("outside the workspace"), "{message}");
        assert!(message.contains("including files you may not have thought of"));
        assert!(!message.contains("permissions on disk"), "{message}");
    }

    #[test]
    fn execute_is_described_in_each_form_and_the_permission_change_is_windows_only() {
        let alone = add_confirmation("w", "f", EXECUTE).message;
        assert!(alone.contains("may read and run files"), "{alone}");
        let with_write = add_confirmation("w", "f", ALL).message;
        assert!(
            with_write.contains("read, run, and change files"),
            "{with_write}"
        );
        for message in [&alone, &with_write] {
            assert_eq!(
                message.contains("permissions on disk"),
                CONTAINER_GRANTS_SUPPORTED,
                "{message}"
            );
        }
    }

    #[test]
    fn the_sandbox_sentence_follows_only_access_the_sandbox_did_not_have() {
        let says = |before, after| !sandbox_text(before, after).is_empty();
        if CONTAINER_GRANTS_SUPPORTED {
            assert!(says(None, EXECUTE));
            assert!(says(Some(READ), ALL));
            // Write is new while execute stays: the entry becomes read-write.
            assert!(says(Some(FolderAccess::new(false, false, true)), ALL));
            // Nothing new reaches the sandbox.
            assert!(!says(Some(ALL), ALL));
            assert!(!says(Some(READ), READ_WRITE));
            assert!(!says(None, READ));
        } else {
            assert!(!says(None, ALL));
            assert!(!says(Some(READ), ALL));
        }
    }

    #[test]
    fn the_widen_confirmation_names_the_folder_and_both_sets() {
        let confirmation = widen_confirmation("w", "docs", "D:\\docs", READ, READ_WRITE);
        assert_eq!(confirmation.title, "Allow more on a granted folder");
        let message = &confirmation.message;
        assert!(message.contains("docs"), "{message}");
        assert!(message.contains("D:\\docs"), "{message}");
        assert!(message.contains("Now allowed: read."), "{message}");
        assert!(
            message.contains("Allowed after this change: read, write."),
            "{message}"
        );
    }

    #[test]
    fn a_request_refuses_a_path_a_name_and_any_unknown_field() {
        let id = "00000000-0000-4000-8000-000000000001";
        for extra in ["path", "name", "directory", "folder"] {
            let add = format!(
                r#"{{"revision":1,"workspace_id":"{id}","read":true,"write":false,"execute":false,"{extra}":"x"}}"#
            );
            assert!(
                serde_json::from_str::<FolderAddRequest>(&add).is_err(),
                "{extra}"
            );
            let set = format!(
                r#"{{"revision":1,"grant_id":"{id}","read":true,"write":false,"execute":false,"{extra}":"x"}}"#
            );
            assert!(
                serde_json::from_str::<FolderSetRequest>(&set).is_err(),
                "{extra}"
            );
            let remove = format!(r#"{{"revision":1,"grant_id":"{id}","{extra}":"x"}}"#);
            assert!(
                serde_json::from_str::<FolderRemoveRequest>(&remove).is_err(),
                "{extra}"
            );
        }
    }

    #[test]
    fn an_access_list_failure_never_shows_the_operating_system_text() {
        let error =
            DesktopError::from_folder(&ControlError::Container(std::io::Error::other("OS-DETAIL")));
        assert_eq!(error.code(), "container_access_failed");
        assert!(!error.message().contains("OS-DETAIL"));
    }
}

//! Recorded, reversible AppContainer grants for workspace containers.
//!
//! Each workspace has one container identity, `OMGCode.Workspace.<id>`. A
//! grant gives that container read-execute access to a directory, or
//! read-write access to the workspace directory itself. The journal records
//! the intent before the ACL changes and the outcome after it, so a grant
//! whose outcome is unknown stays visible and revocable. Revocation is never
//! gated on a settings revision, and the journal keeps room for it. Removing
//! the last grant of a container also deletes its AppContainer profile.
//!
//! Grants are ACL entries, not a sandbox by themselves: only
//! `omgcode_platform::process::run_confined` runs a program in the container.
//! See `docs/execution.md` and ADR-0029.

use std::path::{Path, PathBuf};

use omgcode_platform::container::{
    self as platform, CONTAINER_GRANTS_SUPPORTED, ContainerAccess, ContainerName,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::folders::GrantedFolder;
use super::{
    Action, ControlError, ControlSnapshot, ControlStore, deserialize_workspace_id, valid_uuid,
};
use crate::policy::WorkspaceId;
use crate::workspace::DirectoryRecord;

/// Most grants, in any state, for one workspace container, which a
/// workspace shares with its session worktrees.
pub(super) const MAX_GRANTS_PER_WORKSPACE: usize = 32;
/// Most grants, in any state, across every workspace.
pub(super) const MAX_GRANTS: usize = 256;
/// Budget for one small grant outcome event (`applied`, `revoke requested`,
/// or `revoked`). Real events are about 300 bytes.
pub(super) const GRANT_EVENT_RESERVE_BYTES: usize = 512;
/// Longest accepted string SID. Container SIDs are about 90 characters.
const MAX_SID_CHARS: usize = 184;
const CONTAINER_PREFIX: &str = "OMGCode.Workspace.";

/// What a workspace's container needs before a run can read a toolchain
/// root, as the `settings` window's toolchain discovery shows it (ADR-0103).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RootGrantNeed {
    /// Not Windows: there are no container grants, and the Linux runner
    /// exposes profile roots itself.
    NotApplicable,
    /// The container can already read and execute it, because every
    /// application package can or a grant covers it.
    Readable,
    /// A read-execute grant is needed, and this account can change the
    /// folder's access-control list.
    NeedsGrant,
    /// A grant is needed, but this account cannot change the folder's
    /// access-control list. An administrator can, or a user-owned copy of the
    /// toolchain can be granted instead.
    NeedsAdministrator,
    /// The access-control list could not be read, for example because the
    /// folder is a link.
    Unknown,
}

/// Whether the container of `workspace_id` can read `path` now and, when it
/// cannot, whether this account could grant it. This only reads access-control
/// lists and opens the folder for the access a grant uses; nothing is changed
/// or recorded. The answer can change before a grant is attempted.
#[must_use]
pub fn root_grant_need(workspace_id: WorkspaceId, path: &Path) -> RootGrantNeed {
    if !CONTAINER_GRANTS_SUPPORTED {
        return RootGrantNeed::NotApplicable;
    }
    let Ok(name) = container_name(workspace_id) else {
        return RootGrantNeed::Unknown;
    };
    match platform::granted_access(path, &name) {
        Ok(Some(_)) => RootGrantNeed::Readable,
        Ok(None) => match platform::can_change_access(path) {
            Ok(true) => RootGrantNeed::NeedsGrant,
            Ok(false) => RootGrantNeed::NeedsAdministrator,
            Err(_) => RootGrantNeed::Unknown,
        },
        Err(_) => RootGrantNeed::Unknown,
    }
}

/// Access recorded for one grant.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerGrantAccess {
    /// Read, list, traverse, and execute.
    ReadExecute,
    /// Also create, write, rename, and delete. Only the workspace directory.
    ReadWrite,
}

impl From<ContainerGrantAccess> for ContainerAccess {
    fn from(value: ContainerGrantAccess) -> Self {
        match value {
            ContainerGrantAccess::ReadExecute => Self::ReadExecute,
            ContainerGrantAccess::ReadWrite => Self::ReadWrite,
        }
    }
}

impl From<ContainerAccess> for ContainerGrantAccess {
    fn from(value: ContainerAccess) -> Self {
        match value {
            ContainerAccess::ReadExecute => Self::ReadExecute,
            ContainerAccess::ReadWrite => Self::ReadWrite,
        }
    }
}

impl std::fmt::Display for ContainerGrantAccess {
    /// The spelling the CLI's `--access` option takes.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        ContainerAccess::from(*self).fmt(formatter)
    }
}

/// Where a grant is in its lifecycle.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerGrantState {
    /// The intent is recorded; the ACL change was not confirmed. The entry
    /// may or may not exist. Revoke it to be certain.
    Pending,
    /// The entry was written and read back.
    Active,
    /// Revocation was requested and not confirmed. Retry the revocation.
    Revoking,
}

/// One persisted grant. Paths keep their native encoding and must stay private.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerGrant {
    id: Uuid,
    #[serde(deserialize_with = "deserialize_workspace_id")]
    workspace_id: WorkspaceId,
    container: String,
    sid: String,
    directory: DirectoryRecord,
    access: ContainerGrantAccess,
    /// The granted folder that owns this entry. Older records can lack an owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder_id: Option<Uuid>,
}

impl ContainerGrant {
    /// Stable grant identifier used for revocation.
    pub const fn id(&self) -> Uuid {
        self.id
    }

    /// The workspace whose container holds this grant.
    pub const fn workspace_id(&self) -> WorkspaceId {
        self.workspace_id
    }

    /// The recorded access level.
    pub const fn access(&self) -> ContainerGrantAccess {
        self.access
    }

    /// Whether a granted folder owns this grant. Only that folder's changes
    /// revoke it (ADR-0118), never a profile's unassignment or removal.
    pub(super) const fn is_folder_owned(&self) -> bool {
        self.folder_id.is_some()
    }

    pub(super) fn belongs_to_folder(&self, folder_id: WorkspaceId) -> bool {
        self.folder_id.as_ref() == Some(folder_id.as_uuid())
    }

    /// The granted directory as recorded.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) const fn directory(&self) -> &DirectoryRecord {
        &self.directory
    }

    /// The granted directory as display-safe text. Never reopen a path from it.
    pub fn directory_display(&self) -> String {
        self.directory.display()
    }
}

/// A grant and its current state, as reported in status output.
#[derive(Clone, Debug, Serialize)]
pub struct ContainerGrantStatus {
    #[serde(flatten)]
    grant: ContainerGrant,
    state: ContainerGrantState,
}

impl ContainerGrantStatus {
    /// The recorded grant.
    pub const fn grant(&self) -> &ContainerGrant {
        &self.grant
    }

    /// Its lifecycle state.
    pub const fn state(&self) -> ContainerGrantState {
        self.state
    }
}

/// The result of a confirmed revocation.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ContainerRevocation {
    /// The revoked grant.
    pub grant_id: Uuid,
    /// Whether this was the container's last grant, so its profile was deleted.
    pub profile_deleted: bool,
}

/// The stable container name for one workspace: `OMGCode.Workspace.` and the
/// workspace ID as 32 hex digits, 50 characters in all.
pub fn container_name(workspace: WorkspaceId) -> Result<ContainerName, ControlError> {
    ContainerName::new(&format!(
        "{CONTAINER_PREFIX}{}",
        workspace.as_uuid().simple()
    ))
    .map_err(|_| ControlError::Invalid("workspace container name is invalid"))
}

/// Remove the container `name`'s entry from the recorded `directory`: at its
/// recorded path, or, when that fails, by its identity wherever on its drive
/// it is now. A directory its volume no longer holds has no entry left
/// (ADR-0181). No other directory is changed.
///
/// # Errors
///
/// The failure at the recorded path, when the directory was not found by its
/// identity and is not known to be deleted, or its entry was not removed.
pub(super) fn remove_entry(
    directory: &DirectoryRecord,
    name: &ContainerName,
) -> Result<(), ControlError> {
    let path = directory.live_path()?;
    let identity = directory.live_identity()?;
    let Err(error) = platform::revoke(&path, identity, name) else {
        return Ok(());
    };
    platform::revoke_by_identity(&path, identity, name)
        .map(|_| ())
        .map_err(|_| ControlError::Container(error))
}

impl ControlStore {
    /// Every recorded grant that has not been confirmed revoked.
    pub fn container_grants(&self) -> &[ContainerGrantStatus] {
        &self.snapshot.container_grants
    }

    /// Whether a grant of `workspace_id` is pending or being revoked. Until it
    /// settles, every run of the workspace is refused before it starts, a
    /// profile cannot be assigned to it (ADR-0107), and the `settings` window
    /// says so (ADR-0139).
    pub(crate) fn has_unsettled_grant(&self, workspace_id: WorkspaceId) -> bool {
        let owner = self.settings_owner(workspace_id);
        self.container_grants().iter().any(|status| {
            (status.grant().workspace_id() == workspace_id
                || status.grant().workspace_id() == owner)
                && status.state() != ContainerGrantState::Active
        })
    }

    /// How many container revocations were requested for `workspace_id`
    /// since the journal was created. A run compares this with the count
    /// when it started: any revocation of its workspace withdraws it, even
    /// one whose grant was added after the run started.
    pub fn grant_revocations(&self, workspace_id: WorkspaceId) -> u64 {
        // A worktree workspace runs in its parent's container (ADR-0164), so
        // a revocation of either withdraws its runs.
        let own = self
            .snapshot
            .grant_revocations
            .get(&workspace_id)
            .copied()
            .unwrap_or(0);
        let owner = self.settings_owner(workspace_id);
        if owner == workspace_id {
            return own;
        }
        own.saturating_add(
            self.snapshot
                .grant_revocations
                .get(&owner)
                .copied()
                .unwrap_or(0),
        )
    }

    /// Record a requested and applied grant without changing any ACL, for
    /// tests of code that reads grant state.
    #[cfg(test)]
    pub(crate) fn test_record_grant(
        &mut self,
        workspace_id: WorkspaceId,
        path: &Path,
        access: ContainerGrantAccess,
    ) -> Uuid {
        let id = self.test_record_pending_grant(workspace_id, path, access);
        self.test_apply_grant(id)
    }

    /// As [`Self::test_record_grant`], owned by the granted folder `folder`.
    #[cfg(test)]
    pub(crate) fn test_record_folder_grant(
        &mut self,
        workspace_id: WorkspaceId,
        path: &Path,
        access: ContainerGrantAccess,
        folder: WorkspaceId,
    ) -> Uuid {
        let id = self.test_record_grant_request(workspace_id, path, access, Some(folder));
        self.test_apply_grant(id)
    }

    #[cfg(test)]
    fn test_apply_grant(&mut self, id: Uuid) -> Uuid {
        self.append(
            Action::ContainerGrantApplied { grant_id: id },
            self.revision(),
        )
        .expect("applied");
        id
    }

    /// Record a requested grant whose access-control change was never
    /// confirmed, so it stays `pending`, without changing any ACL.
    #[cfg(test)]
    pub(crate) fn test_record_pending_grant(
        &mut self,
        workspace_id: WorkspaceId,
        path: &Path,
        access: ContainerGrantAccess,
    ) -> Uuid {
        self.test_record_grant_request(workspace_id, path, access, None)
    }

    #[cfg(test)]
    fn test_record_grant_request(
        &mut self,
        workspace_id: WorkspaceId,
        path: &Path,
        access: ContainerGrantAccess,
        folder: Option<WorkspaceId>,
    ) -> Uuid {
        let grant = ContainerGrant {
            id: Uuid::new_v4(),
            workspace_id,
            container: container_name(self.settings_owner(workspace_id))
                .expect("name")
                .as_str()
                .to_owned(),
            sid: "S-1-15-2-1-2-3-4-5-6-7".to_owned(),
            directory: DirectoryRecord::capture(path).expect("directory"),
            access,
            folder_id: folder.map(|id| *id.as_uuid()),
        };
        let id = grant.id;
        let revision = self.next_revision().expect("revision");
        self.append(Action::ContainerGrantRequested { grant }, revision)
            .expect("request");
        id
    }

    /// Record a requested and confirmed revocation without changing any ACL.
    #[cfg(test)]
    pub(crate) fn test_record_revocation(&mut self, grant_id: Uuid) {
        for action in [
            Action::ContainerRevokeRequested { grant_id },
            Action::ContainerGrantRevoked { grant_id },
        ] {
            self.append(action, self.revision()).expect("revocation");
        }
    }

    /// The workspace a recorded grant belongs to.
    pub fn container_grant_workspace(&self, grant_id: Uuid) -> Option<WorkspaceId> {
        self.snapshot
            .container_grants
            .iter()
            .find(|status| status.grant.id == grant_id)
            .map(|status| status.grant.workspace_id)
    }

    /// Grant the workspace container access to `path` and record it.
    ///
    /// Read-write grants are limited to the workspace directory. A read-execute
    /// grant must be the workspace, a directory inside it, or a directory
    /// outside the development root, and never overlaps application storage.
    /// The intent is synced before the ACL changes. If the change fails, the
    /// grant stays `pending` and must be revoked.
    pub fn grant_container_access(
        &mut self,
        workspace_id: WorkspaceId,
        path: &Path,
        access: ContainerGrantAccess,
        expected_revision: u64,
    ) -> Result<ContainerGrant, ControlError> {
        self.grant_confirmed_container_access(workspace_id, path, None, access, expected_revision)
    }

    /// As [`Self::grant_container_access`]. With `confirmed`, the directory
    /// the operator confirmed, the grant is refused before anything is
    /// recorded when the folder at `path` is no longer that directory, so the
    /// access-control change, which is bound to the directory captured here,
    /// reaches only the confirmed one.
    pub(crate) fn grant_confirmed_container_access(
        &mut self,
        workspace_id: WorkspaceId,
        path: &Path,
        confirmed: Option<&DirectoryRecord>,
        access: ContainerGrantAccess,
        expected_revision: u64,
    ) -> Result<ContainerGrant, ControlError> {
        self.grant_of_kind(
            GrantKind::Ordinary,
            workspace_id,
            path,
            confirmed,
            access,
            expected_revision,
        )
    }

    /// Grant the workspace container access to one granted folder (ADR-0118)
    /// and record it. The caller has validated the folder; this applies the
    /// grant checks except the rule that keeps ordinary grants inside the
    /// workspace, and refuses unless the folder at the path is still
    /// `folder`.
    pub(super) fn grant_folder_container_access(
        &mut self,
        folder: &GrantedFolder,
        access: ContainerGrantAccess,
        expected_revision: u64,
    ) -> Result<ContainerGrant, ControlError> {
        let path = folder.directory().live_path()?;
        self.grant_of_kind(
            GrantKind::GrantedFolder(folder.id()),
            folder.workspace_id(),
            &path,
            Some(folder.directory()),
            access,
            expected_revision,
        )
    }

    /// The container entry recorded for this workspace and directory, in any state.
    pub(super) fn container_grant_on(
        &self,
        workspace_id: WorkspaceId,
        directory: &DirectoryRecord,
    ) -> Option<&ContainerGrantStatus> {
        self.snapshot.container_grants.iter().find(|status| {
            status.grant.workspace_id == workspace_id
                && status.grant.directory.same_directory(directory)
        })
    }

    fn grant_of_kind(
        &mut self,
        kind: GrantKind,
        workspace_id: WorkspaceId,
        path: &Path,
        confirmed: Option<&DirectoryRecord>,
        access: ContainerGrantAccess,
        expected_revision: u64,
    ) -> Result<ContainerGrant, ControlError> {
        self.check_revision(expected_revision)?;
        let directory =
            self.prepare_grant(kind, workspace_id, path, access, &GrantBatch::default())?;
        if confirmed.is_some_and(|confirmed| !confirmed.same_directory(&directory)) {
            return Err(ControlError::GrantRefused(
                "a folder changed after its grant was confirmed; review the change again",
            ));
        }
        // A worktree workspace runs in its parent's container (ADR-0164).
        let name = container_name(self.settings_owner(workspace_id))?;
        let grant = ContainerGrant {
            id: Uuid::new_v4(),
            workspace_id,
            container: name.as_str().to_owned(),
            sid: platform::container_sid(&name).map_err(ControlError::Container)?,
            directory,
            access,
            folder_id: match kind {
                GrantKind::Ordinary => None,
                GrantKind::GrantedFolder(id) => Some(*id.as_uuid()),
            },
        };
        self.append(
            Action::ContainerGrantRequested {
                grant: grant.clone(),
            },
            self.next_revision()?,
        )?;
        let live = grant.directory.live_path()?;
        #[cfg(test)]
        if std::mem::take(&mut self.fail_next_grant) {
            return Err(ControlError::Container(std::io::Error::other(
                "injected grant failure",
            )));
        }
        platform::grant(
            &live,
            grant.directory.live_identity()?,
            &name,
            access.into(),
        )
        .map_err(ControlError::Container)?;
        self.append(
            Action::ContainerGrantApplied { grant_id: grant.id },
            self.revision(),
        )?;
        Ok(grant)
    }

    /// Apply the rules [`Self::grant_container_access`] checks before it
    /// records anything to granting each of `paths`, in order, to
    /// `workspace_id` with `access`, and record and change nothing: the
    /// workspace, each folder's storage and development-root scope, an
    /// existing grant on the same folder or an earlier one in the batch, and
    /// the grant limits counting the whole batch. The revision is not checked,
    /// and the answer can change before a grant is made.
    ///
    /// # Errors
    ///
    /// The index of the first folder core would refuse, with core's reason.
    pub fn check_container_grants(
        &self,
        workspace_id: WorkspaceId,
        paths: &[PathBuf],
        access: ContainerGrantAccess,
    ) -> Result<(), (usize, ControlError)> {
        let mut granted: Vec<(WorkspaceId, DirectoryRecord)> = Vec::with_capacity(paths.len());
        for (index, path) in paths.iter().enumerate() {
            let batch = GrantBatch {
                granted: &granted,
                ..GrantBatch::default()
            };
            let directory = self
                .prepare_grant(GrantKind::Ordinary, workspace_id, path, access, &batch)
                .map_err(|error| (index, error))?;
            granted.push((workspace_id, directory));
        }
        Ok(())
    }

    /// Capture the folder at `path` and apply every check a grant passes
    /// before its intent is recorded.
    fn prepare_grant(
        &self,
        kind: GrantKind,
        workspace_id: WorkspaceId,
        path: &Path,
        access: ContainerGrantAccess,
        batch: &GrantBatch<'_>,
    ) -> Result<DirectoryRecord, ControlError> {
        if !CONTAINER_GRANTS_SUPPORTED {
            return Err(ControlError::Container(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "container grants exist only on Windows",
            )));
        }
        let directory = DirectoryRecord::capture(path)?;
        self.check_grant_rules(kind, workspace_id, &directory, access, batch)?;
        Ok(directory)
    }

    /// The rules for a grant on `directory`, once the changes in `batch` are
    /// made. A repair plan uses them on every platform, so it plans no grant
    /// that would be refused after its revocations (ADR-0181).
    pub(super) fn check_grant_rules(
        &self,
        kind: GrantKind,
        workspace_id: WorkspaceId,
        directory: &DirectoryRecord,
        access: ContainerGrantAccess,
        batch: &GrantBatch<'_>,
    ) -> Result<(), ControlError> {
        let workspace = self
            .workspace(workspace_id)
            .ok_or(ControlError::UnknownWorkspace)?;
        match self.worktree(workspace_id) {
            Some(worktree) => self.check_worktree_scope(worktree)?,
            None => self.check_directory_scope(&workspace.directory)?,
        }
        self.check_storage_overlap(directory)?;
        // A worktree workspace runs in its parent's container and follows
        // its parent's grants. Its one grant of its own is read-write on its
        // folder, which creating it records (ADR-0164).
        if let Some(worktree) = self.worktree(workspace_id)
            && !(kind == GrantKind::Ordinary
                && access == ContainerGrantAccess::ReadWrite
                && worktree.directory().same_directory(directory))
        {
            return Err(ControlError::Worktree(
                super::WorktreeRefusal::FollowsParent,
            ));
        }
        // Workspaces that share a container share its access entries, so a
        // folder is granted once per container: revoking one record must not
        // remove access another still relies on.
        let owner = self.settings_owner(workspace_id);
        let held = || {
            self.snapshot
                .container_grants
                .iter()
                .map(|status| &status.grant)
                .filter(|grant| !batch.revoked.contains(&grant.id))
        };
        if held().any(|grant| {
            grant.workspace_id != workspace_id
                && self.settings_owner(grant.workspace_id) == owner
                && grant.directory.same_directory(directory)
        }) {
            return Err(ControlError::GrantRefused(
                "this directory already has a grant in the workspace's container, through its \
                 parent or one of its worktrees; revoke it first",
            ));
        }
        if kind == GrantKind::Ordinary {
            self.check_grant_scope(&workspace.directory, directory, access)?;
            if self
                .granted_folders(workspace_id)
                .any(|folder| folder.directory().same_directory(directory))
            {
                return Err(ControlError::GrantRefused(
                    "this directory is already a granted folder for the workspace; remove it first",
                ));
            }
        }
        if self.overlaps_claude_code_sign_in(directory, None)? {
            return Err(ControlError::GrantRefused(
                "a container grant must not overlap a Claude Code sign-in folder",
            ));
        }
        if held().any(|grant| {
            grant.workspace_id == workspace_id && grant.directory.same_directory(directory)
        }) {
            return Err(ControlError::GrantRefused(
                "this directory already has a grant for the workspace; revoke it first",
            ));
        }
        let in_container = || {
            batch
                .granted
                .iter()
                .filter(|(workspace, _)| self.settings_owner(*workspace) == owner)
        };
        if in_container().any(|(_, earlier)| earlier.same_directory(directory)) {
            return Err(ControlError::GrantRefused(
                "this directory is granted twice in one batch",
            ));
        }
        // The limit is the container's, which a workspace shares with its
        // session worktrees (ADR-0164).
        let container = held()
            .filter(|grant| self.settings_owner(grant.workspace_id) == owner)
            .count();
        if container + in_container().count() >= MAX_GRANTS_PER_WORKSPACE {
            return Err(ControlError::GrantRefused(
                "a workspace container can hold at most 32 grants; revoke one first",
            ));
        }
        if held().count() + batch.granted.len() >= MAX_GRANTS {
            return Err(ControlError::GrantRefused(
                "at most 256 container grants can be recorded; revoke one first",
            ));
        }
        Ok(())
    }

    /// Remove a recorded grant from its directory and record the outcome.
    ///
    /// This needs no settings revision and can run when the journal is
    /// otherwise full. A failed ACL change leaves the grant `revoking`; run the
    /// revocation again. Only the recorded directory is changed: at its path,
    /// or, on Windows NTFS, wherever on its drive it was moved (ADR-0181). One
    /// that was deleted took its entry with it, so its grant is recorded as
    /// revoked.
    pub fn revoke_container_grant(
        &mut self,
        grant_id: Uuid,
    ) -> Result<ContainerRevocation, ControlError> {
        self.ensure_healthy()?;
        let status = self
            .snapshot
            .container_grants
            .iter()
            .find(|status| status.grant.id == grant_id)
            .cloned()
            .ok_or(ControlError::UnknownGrant)?;
        let name = ContainerName::new(&status.grant.container)
            .map_err(|_| ControlError::Invalid("recorded container name is invalid"))?;
        if status.state != ContainerGrantState::Revoking {
            self.append(
                Action::ContainerRevokeRequested { grant_id },
                self.revision(),
            )?;
        }
        #[cfg(test)]
        if std::mem::take(&mut self.fail_next_revocation) {
            return Err(ControlError::Container(std::io::Error::other(
                "injected revocation failure",
            )));
        }
        remove_entry(&status.grant.directory, &name)?;
        self.append(Action::ContainerGrantRevoked { grant_id }, self.revision())?;
        let last = !self
            .snapshot
            .container_grants
            .iter()
            .any(|other| other.grant.container == status.grant.container);
        if last {
            platform::delete_profile(&name).map_err(ControlError::ProfileRemoval)?;
        }
        Ok(ContainerRevocation {
            grant_id,
            profile_deleted: last,
        })
    }

    /// Keep read-write grants on the workspace itself, and keep read grants
    /// from reaching other workspaces through the development root.
    pub(super) fn check_grant_scope(
        &self,
        workspace: &DirectoryRecord,
        directory: &DirectoryRecord,
        access: ContainerGrantAccess,
    ) -> Result<(), ControlError> {
        if access == ContainerGrantAccess::ReadWrite {
            if !workspace.same_directory(directory) {
                return Err(ControlError::GrantRefused(
                    "read-write container grants are limited to the workspace directory",
                ));
            }
            return Ok(());
        }
        let root = self
            .snapshot
            .development_root
            .as_ref()
            .ok_or(ControlError::NoRoot)?;
        let overlaps_root = root.contains(directory)? || directory.contains(root)?;
        if overlaps_root && !workspace.contains(directory)? {
            return Err(ControlError::GrantRefused(
                "read grants under the development root must stay inside the workspace",
            ));
        }
        Ok(())
    }

    /// Events and bytes that must stay free so every outstanding grant,
    /// workspace or Claude Code (ADR-0109), can still reach a confirmed
    /// revocation.
    pub(super) fn grant_reserve(snapshot: &ControlSnapshot) -> (usize, usize) {
        let workspace_events: usize = snapshot
            .container_grants
            .iter()
            .map(|status| match status.state {
                ContainerGrantState::Pending => 3,
                ContainerGrantState::Active => 2,
                ContainerGrantState::Revoking => 1,
            })
            .sum();
        let events =
            workspace_events.saturating_add(super::claude_code::grant_reserve_events(snapshot));
        (events, events.saturating_mul(GRANT_EVENT_RESERVE_BYTES))
    }
}

/// What the same batch changes before a grant is made.
#[derive(Clone, Copy, Default)]
pub(super) struct GrantBatch<'a> {
    /// The recorded grants it revokes.
    pub(super) revoked: &'a [Uuid],
    /// The folders it grants earlier, each with its workspace.
    pub(super) granted: &'a [(WorkspaceId, DirectoryRecord)],
}

/// Which scope rule a container grant is held to.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum GrantKind {
    /// A grant the operator asks for directly: read-write only on the
    /// workspace, and read-execute inside it or outside the development root.
    Ordinary,
    /// A grant for a folder granted to the workspace (ADR-0118). The folder
    /// has passed its own, stricter checks, so any folder it names may be
    /// read-execute or read-write.
    GrantedFolder(WorkspaceId),
}

/// Whether an action moves a grant toward revocation and may use the reserve.
pub(super) const fn uses_grant_reserve(action: &Action) -> bool {
    matches!(
        action,
        Action::ContainerGrantApplied { .. }
            | Action::ContainerRevokeRequested { .. }
            | Action::ContainerGrantRevoked { .. }
    ) || super::claude_code::uses_grant_reserve(action)
}

/// Validate and apply one grant action during replay or append preflight.
pub(super) fn apply(state: &mut ControlSnapshot, action: &Action) -> Result<(), ControlError> {
    match action {
        Action::ContainerGrantRequested { grant } => {
            let workspace = state
                .workspaces
                .iter()
                .find(|workspace| workspace.id == grant.workspace_id)
                .ok_or(ControlError::Invalid("grant for an unknown workspace"))?;
            // A workspace and its session worktrees share one container, its
            // grant limit, and its folders, which are granted once in it; a
            // worktree's only grant is read-write on its own folder, as the
            // writer requires (ADR-0164).
            let owner = state.settings_owner(grant.workspace_id);
            let per_container = state
                .container_grants
                .iter()
                .filter(|status| state.settings_owner(status.grant.workspace_id) == owner)
                .count();
            let worktree_grant_refused = state
                .worktrees
                .iter()
                .find(|record| record.id() == grant.workspace_id)
                .is_some_and(|record| {
                    grant.access != ContainerGrantAccess::ReadWrite
                        || grant.folder_id.is_some()
                        || !record.directory().same_directory(&grant.directory)
                });
            let matching_folder_with_access = |folder: &GrantedFolder| {
                folder.workspace_id() == grant.workspace_id
                    && folder.directory().same_directory(&grant.directory)
                    && folder.access().execute
                    && (grant.access != ContainerGrantAccess::ReadWrite || folder.access().write)
            };
            let scope_allows_access = if let Some(folder_id) = grant.folder_id {
                state.granted_folders.iter().any(|folder| {
                    *folder.id().as_uuid() == folder_id && matching_folder_with_access(folder)
                })
            } else {
                // Earlier external read-write records lack an owner. The
                // matching folder must still have allowed that access then.
                grant.access != ContainerGrantAccess::ReadWrite
                    || workspace.directory.same_directory(&grant.directory)
                    || state
                        .granted_folders
                        .iter()
                        .any(matching_folder_with_access)
            };
            if !valid_uuid(grant.id)
                || grant.container
                    != container_name(state.settings_owner(grant.workspace_id))?.as_str()
                || !valid_sid(&grant.sid)
                || !grant.directory.validate_shape()
                || !scope_allows_access
                || worktree_grant_refused
                || per_container >= MAX_GRANTS_PER_WORKSPACE
                || state.container_grants.len() >= MAX_GRANTS
                || state.container_grants.iter().any(|status| {
                    status.grant.id == grant.id
                        || (state.settings_owner(status.grant.workspace_id) == owner
                            && status.grant.directory.same_directory(&grant.directory))
                })
            {
                return Err(ControlError::Invalid(
                    "invalid or duplicate container grant",
                ));
            }
            state.container_grants.push(ContainerGrantStatus {
                grant: grant.clone(),
                state: ContainerGrantState::Pending,
            });
        }
        Action::ContainerGrantApplied { grant_id } => {
            transition(state, *grant_id, |current| {
                (current == ContainerGrantState::Pending).then_some(ContainerGrantState::Active)
            })?;
        }
        Action::ContainerRevokeRequested { grant_id } => {
            transition(state, *grant_id, |current| {
                (current != ContainerGrantState::Revoking).then_some(ContainerGrantState::Revoking)
            })?;
            let workspace_id = state
                .container_grants
                .iter()
                .find(|status| status.grant.id == *grant_id)
                .map(|status| status.grant.workspace_id)
                .ok_or(ControlError::Invalid("unknown container grant"))?;
            let count = state.grant_revocations.entry(workspace_id).or_insert(0);
            *count = count
                .checked_add(1)
                .ok_or(ControlError::Invalid("too many container revocations"))?;
        }
        Action::ContainerGrantRevoked { grant_id } => {
            let index = state
                .container_grants
                .iter()
                .position(|status| {
                    status.grant.id == *grant_id && status.state == ContainerGrantState::Revoking
                })
                .ok_or(ControlError::Invalid("revocation without a request"))?;
            state.container_grants.remove(index);
        }
        _ => {}
    }
    Ok(())
}

fn transition(
    state: &mut ControlSnapshot,
    grant_id: Uuid,
    next: impl FnOnce(ContainerGrantState) -> Option<ContainerGrantState>,
) -> Result<(), ControlError> {
    let status = state
        .container_grants
        .iter_mut()
        .find(|status| status.grant.id == grant_id)
        .ok_or(ControlError::Invalid("unknown container grant"))?;
    status.state = next(status.state).ok_or(ControlError::Invalid("invalid grant transition"))?;
    Ok(())
}

/// A container SID: `S-1-15-2-` followed by decimal sub-authorities.
pub(super) fn valid_sid(text: &str) -> bool {
    text.len() <= MAX_SID_CHARS
        && text.strip_prefix("S-1-15-2-").is_some_and(|rest| {
            rest.split('-')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        })
}

#[cfg(test)]
mod tests;

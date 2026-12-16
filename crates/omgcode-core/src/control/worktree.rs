//! Worktree workspaces and the worktree root (ADR-0164).
//!
//! A worktree workspace is a registration whose folder is a Git linked
//! worktree of another, ordinary workspace: its parent. Only core records one,
//! after it created the folder in the worktree root. The record keeps the
//! folder's identity, the parent, the branch, and the identity of the parent
//! repository's `.git` folder, which is the worktree's Git common folder.
//!
//! Settings follow the parent:
//!
//! - the child's permissions, `web_fetch` allowlist, and profile assignments
//!   are copies that [`sync_children`] derives again after every replayed
//!   event, so a change to the parent reaches every child with no event;
//! - granted folders, source control accounts, and skill overrides are read
//!   through [`ControlSnapshot::settings_owner`];
//! - an event that would change any of these on a child is refused.
//!
//! The broker scope of a worktree is its own folder, opened beneath its
//! current parent folder like a granted folder (ADR-0118), so it need not lie
//! in the development root. A record authorizes nothing by itself.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::folders::{BroadFolder, broad_folder};
use super::skill::SkillScope;
use super::{
    Action, ControlError, ControlSnapshot, ControlStore, FileScope, MAX_WORKSPACES,
    WorkspaceRegistration, deserialize_workspace_id,
};
use crate::policy::WorkspaceId;
use crate::workspace::DirectoryRecord;

/// The folder inside the development root that is the worktree root while
/// the operator has chosen none.
pub const DEFAULT_WORKTREE_FOLDER: &str = ".worktrees";
/// The longest branch name a record keeps, in bytes, as Git's own limit for
/// the model's branch tool (ADR-0134).
pub const MAX_WORKTREE_BRANCH_BYTES: usize = 200;
/// The name of the Git folder in a parent workspace.
const GIT_FOLDER: &str = ".git";

/// Why a worktree request was refused. Each has a stable code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorktreeRefusal {
    /// The setting belongs to the parent workspace and cannot be changed on
    /// a worktree workspace.
    FollowsParent,
    /// The workspace still has worktree workspaces.
    HasWorktrees,
    /// The parent is itself a worktree workspace.
    ParentIsWorktree,
    /// The parent workspace has no `.git` folder.
    ParentNotRepository,
    /// The worktree root would contain the development root.
    RootContainsDevelopmentRoot,
    /// The worktree root is a drive root, the home folder, or an ancestor of
    /// it, or the home folder cannot be found to tell.
    RootTooBroad,
    /// The worktree root overlaps a Claude Code sign-in folder.
    RootOverlapsSignIn,
    /// The default worktree root's name is taken by something that is not a
    /// plain folder.
    DefaultRootUnusable,
    /// The branch name is empty, too long, or has a control character.
    InvalidBranch,
    /// No worktree root is recorded, so there is nothing to reset.
    NoRecordedRoot,
}

impl WorktreeRefusal {
    /// The stable code the desktop and CLI report.
    pub const fn code(self) -> &'static str {
        match self {
            Self::FollowsParent => "worktree_follows_parent",
            Self::HasWorktrees => "workspace_has_worktrees",
            Self::ParentIsWorktree => "worktree_parent_is_worktree",
            Self::ParentNotRepository => "worktree_parent_not_repository",
            Self::RootContainsDevelopmentRoot => "worktree_root_contains_development_root",
            Self::RootTooBroad => "worktree_root_too_broad",
            Self::RootOverlapsSignIn => "worktree_root_overlaps_sign_in",
            Self::DefaultRootUnusable => "worktree_default_root_unusable",
            Self::InvalidBranch => "worktree_invalid_branch",
            Self::NoRecordedRoot => "worktree_root_not_recorded",
        }
    }

    /// A fixed sentence for the operator.
    pub const fn message(self) -> &'static str {
        match self {
            Self::FollowsParent => {
                "a worktree workspace follows its parent workspace's settings; change them on the parent"
            }
            Self::HasWorktrees => "the workspace still has worktree workspaces; remove them first",
            Self::ParentIsWorktree => "a worktree cannot be made from a worktree workspace",
            Self::ParentNotRepository => "the workspace folder has no .git folder",
            Self::RootContainsDevelopmentRoot => {
                "the worktree root must not contain the development root"
            }
            Self::RootTooBroad => {
                "the worktree root must not be a drive root or the home folder or one of its ancestors"
            }
            Self::RootOverlapsSignIn => {
                "the worktree root must not overlap a Claude Code sign-in folder"
            }
            Self::DefaultRootUnusable => {
                "the development root's .worktrees entry is not a plain folder; choose a worktree root"
            }
            Self::InvalidBranch => "the worktree branch name is not usable",
            Self::NoRecordedRoot => "no worktree root is recorded; the default is in use",
        }
    }
}

impl std::fmt::Display for WorktreeRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

/// One worktree workspace. Configuration and identity evidence, never
/// authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeRecord {
    #[serde(deserialize_with = "deserialize_workspace_id")]
    id: WorkspaceId,
    #[serde(deserialize_with = "deserialize_workspace_id")]
    parent_id: WorkspaceId,
    directory: DirectoryRecord,
    /// The parent repository's `.git` folder: the worktree's common folder.
    common_git: DirectoryRecord,
    /// The branch name, without `refs/heads/`.
    branch: String,
}

impl WorktreeRecord {
    /// The worktree workspace's identifier.
    pub const fn id(&self) -> WorkspaceId {
        self.id
    }

    /// The workspace the worktree was made from.
    pub const fn parent_id(&self) -> WorkspaceId {
        self.parent_id
    }

    /// The branch the worktree was created on, without `refs/heads/`.
    pub fn branch(&self) -> &str {
        &self.branch
    }

    /// The worktree folder's recorded record.
    pub(crate) const fn directory(&self) -> &DirectoryRecord {
        &self.directory
    }

    /// The parent repository's `.git` folder's recorded record.
    pub(crate) const fn common_git(&self) -> &DirectoryRecord {
        &self.common_git
    }

    /// The worktree folder as display text, never a key or a path to reopen.
    pub fn directory_display(&self) -> String {
        self.directory.display()
    }
}

/// Whether `branch` is acceptable in a record. Git's reference rules are
/// checked where the branch is made; this keeps a replayed record bounded.
fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= MAX_WORKTREE_BRANCH_BYTES
        && !branch.chars().any(char::is_control)
}

impl ControlSnapshot {
    /// The workspace whose settings apply to `id`: the parent of a worktree
    /// workspace, and `id` itself otherwise.
    pub(crate) fn settings_owner(&self, id: WorkspaceId) -> WorkspaceId {
        self.worktrees
            .iter()
            .find(|record| record.id == id)
            .map_or(id, |record| record.parent_id)
    }
}

impl ControlStore {
    /// Every worktree workspace, in creation order.
    pub fn worktrees(&self) -> impl Iterator<Item = &WorktreeRecord> {
        self.snapshot.worktrees.iter()
    }

    /// The record of one worktree workspace.
    pub fn worktree(&self, id: WorkspaceId) -> Option<&WorktreeRecord> {
        self.snapshot
            .worktrees
            .iter()
            .find(|record| record.id == id)
    }

    /// The workspaces that share `id`'s container: its settings owner and
    /// every session worktree of that owner, owner first (ADR-0164). A
    /// revocation of any of their grants can withdraw the runs of all.
    pub fn container_members(&self, id: WorkspaceId) -> Vec<WorkspaceId> {
        let owner = self.settings_owner(id);
        std::iter::once(owner)
            .chain(
                self.worktrees()
                    .filter(|record| record.parent_id() == owner)
                    .map(WorktreeRecord::id),
            )
            .collect()
    }

    /// The workspace whose settings apply to `id`: the parent of a worktree
    /// workspace, and `id` itself otherwise.
    pub fn settings_owner(&self, id: WorkspaceId) -> WorkspaceId {
        self.snapshot.settings_owner(id)
    }

    /// Refuse a settings change addressed to a worktree workspace.
    pub(crate) fn check_not_worktree(&self, id: WorkspaceId) -> Result<(), ControlError> {
        if self.worktree(id).is_some() {
            return Err(ControlError::Worktree(WorktreeRefusal::FollowsParent));
        }
        Ok(())
    }

    /// Whether the operator chose a worktree root. Without one the default,
    /// `<development root>/.worktrees`, is in use.
    pub const fn has_worktree_root(&self) -> bool {
        self.snapshot.worktree_root.is_some()
    }

    /// The worktree root in use as display text: the recorded one, or the
    /// default under the development root. `None` without either.
    pub fn worktree_root_display(&self) -> Option<String> {
        if let Some(root) = &self.snapshot.worktree_root {
            return Some(root.display());
        }
        let root = self.snapshot.development_root.as_ref()?;
        let path = root.path.to_path_buf().ok()?;
        Some(crate::turn::display_safe_line(
            &path.join(DEFAULT_WORKTREE_FOLDER).to_string_lossy(),
        ))
    }

    /// The worktree root in use as a native path, only to start a folder
    /// dialog. The path grants nothing and may not exist yet.
    pub fn worktree_root_path(&self) -> Option<PathBuf> {
        if let Some(root) = &self.snapshot.worktree_root {
            return root.path.to_path_buf().ok();
        }
        let root = self.snapshot.development_root.as_ref()?;
        root.path
            .to_path_buf()
            .ok()
            .map(|path| path.join(DEFAULT_WORKTREE_FOLDER))
    }

    /// Choose an existing folder as the worktree root.
    ///
    /// Existing worktrees stay where they are and stay usable. The folder
    /// must not overlap application storage or a Claude Code sign-in folder,
    /// contain the development root, or be a drive root or the home folder
    /// or one of its ancestors. It may lie inside the development root.
    ///
    /// # Errors
    ///
    /// `Conflict`, the capture's I/O error, `StorageOverlap`, `Worktree`, or
    /// a journal failure.
    pub fn set_worktree_root(
        &mut self,
        path: &Path,
        expected_revision: u64,
    ) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        let directory = DirectoryRecord::capture(path)?;
        self.check_worktree_root(&directory)?;
        if self.snapshot.worktree_root.as_ref() == Some(&directory) {
            return Ok(());
        }
        self.append(Action::WorktreeRootSet { directory }, self.next_revision()?)
    }

    /// Go back to the default worktree root. Existing worktrees stay usable.
    ///
    /// # Errors
    ///
    /// `Conflict`, `Worktree(NoRecordedRoot)`, or a journal failure.
    pub fn reset_worktree_root(&mut self, expected_revision: u64) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        if self.snapshot.worktree_root.is_none() {
            return Err(ControlError::Worktree(WorktreeRefusal::NoRecordedRoot));
        }
        self.append(Action::WorktreeRootCleared, self.next_revision()?)
    }

    /// The worktree root to create a worktree in, checked now.
    ///
    /// Without a recorded root, this creates `<development root>/.worktrees`
    /// when it does not exist, and records it, which advances the revision.
    /// An existing entry of that name must be a plain folder.
    ///
    /// # Errors
    ///
    /// `NoRoot`, `DirectoryChanged`, `Worktree`, an I/O error, or a journal
    /// failure.
    pub(crate) fn prepare_worktree_root(&mut self) -> Result<DirectoryRecord, ControlError> {
        self.ensure_healthy()?;
        if let Some(root) = self.snapshot.worktree_root.clone() {
            if !root.is_current()? {
                return Err(ControlError::DirectoryChanged);
            }
            self.check_worktree_root(&root)?;
            return Ok(root);
        }
        let development = self
            .snapshot
            .development_root
            .clone()
            .ok_or(ControlError::NoRoot)?;
        if !development.is_current()? {
            return Err(ControlError::DirectoryChanged);
        }
        let path = development.live_path()?.join(DEFAULT_WORKTREE_FOLDER);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => {
                return Err(ControlError::Worktree(WorktreeRefusal::DefaultRootUnusable));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match std::fs::create_dir(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error.into()),
        }
        let directory = DirectoryRecord::capture(&path)?;
        if !development.contains(&directory)? {
            return Err(ControlError::Worktree(WorktreeRefusal::DefaultRootUnusable));
        }
        self.check_worktree_root(&directory)?;
        self.append(
            Action::WorktreeRootSet {
                directory: directory.clone(),
            },
            self.next_revision()?,
        )?;
        Ok(directory)
    }

    /// The checks a worktree root must pass when chosen and before each use.
    fn check_worktree_root(&self, directory: &DirectoryRecord) -> Result<(), ControlError> {
        self.check_storage_overlap(directory)?;
        if let Some(development) = &self.snapshot.development_root
            && directory.contains(development)?
        {
            return Err(ControlError::Worktree(
                WorktreeRefusal::RootContainsDevelopmentRoot,
            ));
        }
        if broad_folder(&directory.live_path()?).is_some_and(|broad| {
            matches!(
                broad,
                BroadFolder::Root | BroadFolder::Home | BroadFolder::HomeUnknown
            )
        }) {
            return Err(ControlError::Worktree(WorktreeRefusal::RootTooBroad));
        }
        if self.overlaps_claude_code_sign_in(directory, None)? {
            return Err(ControlError::Worktree(WorktreeRefusal::RootOverlapsSignIn));
        }
        self.check_not_review_folder(directory)
    }

    /// The parent repository's `.git` folder of an ordinary workspace,
    /// captured now. It must be a folder, not a link or a file, directly in
    /// the workspace folder.
    pub(crate) fn parent_common_git(
        &self,
        parent: WorkspaceId,
    ) -> Result<DirectoryRecord, ControlError> {
        if self.worktree(parent).is_some() {
            return Err(ControlError::Worktree(WorktreeRefusal::ParentIsWorktree));
        }
        let workspace = self
            .workspace(parent)
            .ok_or(ControlError::UnknownWorkspace)?;
        self.check_directory_scope(&workspace.directory)?;
        let path = workspace.directory.live_path()?.join(GIT_FOLDER);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => {
                return Err(ControlError::Worktree(WorktreeRefusal::ParentNotRepository));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(ControlError::Worktree(WorktreeRefusal::ParentNotRepository));
            }
            Err(error) => return Err(error.into()),
        }
        let common = DirectoryRecord::capture(&path)?;
        if !workspace.directory.contains(&common)? {
            return Err(ControlError::DirectoryChanged);
        }
        Ok(common)
    }

    /// Record a worktree workspace for a folder core has just created.
    ///
    /// The folder must lie in `root`, the worktree root core prepared, and
    /// `common_git` must still be the parent's `.git` folder. The new
    /// registration follows the parent's settings at once.
    ///
    /// # Errors
    ///
    /// `Conflict`, `UnknownWorkspace`, `DirectoryChanged`, `Worktree`, an
    /// I/O error, or a journal failure.
    pub(crate) fn register_worktree(
        &mut self,
        parent: WorkspaceId,
        root: &DirectoryRecord,
        folder: &Path,
        common_git: &DirectoryRecord,
        branch: &str,
        expected_revision: u64,
    ) -> Result<WorkspaceRegistration, ControlError> {
        self.check_revision(expected_revision)?;
        if !valid_branch(branch) {
            return Err(ControlError::Worktree(WorktreeRefusal::InvalidBranch));
        }
        let current_common = self.parent_common_git(parent)?;
        if !current_common.same_directory(common_git) {
            return Err(ControlError::DirectoryChanged);
        }
        if !root.is_current()? {
            return Err(ControlError::DirectoryChanged);
        }
        self.check_worktree_root(root)?;
        let directory = DirectoryRecord::capture(folder)?;
        if !root.contains(&directory)? || root.same_directory(&directory) {
            return Err(ControlError::DirectoryChanged);
        }
        broker_name(&directory)?;
        if self.snapshot.workspaces.iter().any(|workspace| {
            workspace.directory.same_directory(&directory)
                || workspace.directory.path == directory.path
        }) {
            return Err(ControlError::DirectoryChanged);
        }
        let record = WorktreeRecord {
            id: WorkspaceId::fresh(),
            parent_id: parent,
            directory,
            common_git: current_common,
            branch: branch.to_owned(),
        };
        let id = record.id;
        self.append(
            Action::WorktreeRegistered { worktree: record },
            self.next_revision()?,
        )?;
        self.workspace(id)
            .cloned()
            .ok_or(ControlError::Invalid("a recorded worktree is missing"))
    }

    /// Recheck a worktree workspace: its folder and the parent's `.git` are
    /// still the recorded ones, the parent is registered and in scope, and
    /// nothing overlaps application storage.
    pub(crate) fn check_worktree_scope(&self, record: &WorktreeRecord) -> Result<(), ControlError> {
        let parent = self
            .workspace(record.parent_id)
            .ok_or(ControlError::UnknownWorkspace)?;
        // The folder's root is held to the rules a worktree root is set
        // under, on every use, as the root a replayed journal recorded may
        // not have been (ADR-0164).
        let folder = record.directory.live_path()?;
        let root = folder.parent().ok_or(ControlError::DirectoryChanged)?;
        self.check_worktree_root(&DirectoryRecord::capture(root)?)?;
        self.check_directory_scope(&parent.directory)?;
        if !record.directory.is_current()? || !record.common_git.is_current()? {
            return Err(ControlError::DirectoryChanged);
        }
        if !parent.directory.contains(&record.common_git)? {
            return Err(ControlError::DirectoryChanged);
        }
        self.check_storage_overlap(&record.directory)?;
        broker_name(&record.directory).map(|_| ())
    }

    /// The directory records the file layer opens for a worktree: its own
    /// record, and its current parent folder as the anchor the broker walks
    /// from, as for a granted folder.
    pub(crate) fn worktree_file_scope(
        &self,
        record: &WorktreeRecord,
    ) -> Result<FileScope, ControlError> {
        self.check_worktree_scope(record)?;
        let path = record.directory.live_path()?;
        let parent = path.parent().ok_or(ControlError::DirectoryChanged)?;
        Ok(FileScope {
            root: DirectoryRecord::capture(parent)?,
            workspace: record.directory.clone(),
        })
    }
}

/// The worktree folder's own name as a broker path, which the file layer
/// opens beneath the folder's parent.
fn broker_name(
    directory: &DirectoryRecord,
) -> Result<omgcode_platform::broker::RelativePath, ControlError> {
    let path = directory.live_path()?;
    let name = path.file_name().ok_or(ControlError::DirectoryChanged)?;
    omgcode_platform::broker::RelativePath::new(Path::new(name))
        .map_err(ControlError::WorkspacePath)
}

/// Refuse an event that changes a setting a worktree workspace takes from
/// its parent, on replay as on append.
pub(super) fn refuse_child_target(
    state: &ControlSnapshot,
    action: &Action,
) -> Result<(), ControlError> {
    let target = match action {
        Action::PermissionsChanged { workspace_id, .. }
        | Action::WebFetchHostAdded { workspace_id, .. }
        | Action::WebFetchHostRemoved { workspace_id, .. }
        | Action::ProfileAssigned { workspace_id, .. }
        | Action::ProfileUnassigned { workspace_id, .. }
        | Action::PackageCacheRootSet { workspace_id, .. } => Some(*workspace_id),
        Action::GrantedFolderAdded { grant } => Some(grant.workspace_id()),
        Action::SourceControlAccountSelected { selection } => Some(selection.workspace_id()),
        Action::SkillEnablementSet {
            scope: SkillScope::Workspace { workspace_id },
            ..
        } => Some(*workspace_id),
        _ => None,
    };
    if target.is_some_and(|id| state.worktrees.iter().any(|record| record.id == id)) {
        return Err(ControlError::Invalid(
            "a worktree workspace's settings follow its parent",
        ));
    }
    Ok(())
}

/// Validate and apply one worktree event during replay or append preflight.
pub(super) fn apply(state: &mut ControlSnapshot, action: &Action) -> Result<(), ControlError> {
    match action {
        Action::WorktreeRootSet { directory } => {
            if !directory.validate_shape() {
                return Err(ControlError::Invalid("invalid worktree root"));
            }
            state.worktree_root = Some(directory.clone());
        }
        Action::WorktreeRootCleared => {
            if state.worktree_root.take().is_none() {
                return Err(ControlError::Invalid(
                    "clearing an unrecorded worktree root",
                ));
            }
        }
        Action::WorktreeRegistered { worktree } => {
            let parent = state
                .workspaces
                .iter()
                .find(|workspace| workspace.id == worktree.parent_id)
                .ok_or(ControlError::Invalid("a worktree of an unknown workspace"))?;
            if state.development_root.is_none()
                || state.workspaces.len() >= MAX_WORKSPACES
                || !worktree.directory.validate_shape()
                || !worktree.common_git.validate_shape()
                || !valid_branch(&worktree.branch)
                || state
                    .worktrees
                    .iter()
                    .any(|record| record.id == worktree.parent_id)
                || state.workspaces.iter().any(|existing| {
                    existing.id == worktree.id
                        || existing.directory.path == worktree.directory.path
                        || existing.directory.same_directory(&worktree.directory)
                })
            {
                return Err(ControlError::Invalid(
                    "invalid or duplicate worktree registration",
                ));
            }
            if !recorded_in_place(state, parent, worktree) {
                return Err(ControlError::Invalid(
                    "a worktree registration outside its recorded places",
                ));
            }
            let registration = WorkspaceRegistration {
                id: worktree.id,
                directory: worktree.directory.clone(),
                permissions: parent.permissions,
                web_fetch_hosts: parent.web_fetch_hosts.clone(),
                profiles: parent.profiles.clone(),
            };
            state.workspaces.push(registration);
            state.worktrees.push(worktree.clone());
        }
        _ => return Err(ControlError::Invalid("not a worktree event")),
    }
    Ok(())
}

/// Whether a replayed worktree lies where registration puts one, by the
/// recorded canonical paths alone: its folder directly in the worktree root
/// recorded at the time, and its common folder inside the parent's folder.
/// Live identity, storage overlap, and scope are checked again on every use
/// ([`ControlStore::check_worktree_scope`]), since a folder may be gone when
/// the journal is replayed.
fn recorded_in_place(
    state: &ControlSnapshot,
    parent: &WorkspaceRegistration,
    worktree: &WorktreeRecord,
) -> bool {
    let Some(root) = state.worktree_root.as_ref() else {
        return false;
    };
    let (Ok(root), Ok(folder), Ok(common), Ok(parent)) = (
        root.live_path(),
        worktree.directory.live_path(),
        worktree.common_git.live_path(),
        parent.directory.live_path(),
    ) else {
        return false;
    };
    // The root's rules that recorded paths alone can show: it is not a drive
    // root and does not contain the development root. The home folder and
    // the sign-in folders need the environment and live folders, so every
    // use checks them ([`ControlStore::check_worktree_scope`]).
    let development_inside = state
        .development_root
        .as_ref()
        .and_then(|development| development.live_path().ok())
        .is_some_and(|development| development.starts_with(&root));
    folder.parent() == Some(root.as_path())
        && root.parent().is_some()
        && common.starts_with(&parent)
        && common != parent
        && !development_inside
}

/// Refuse to unregister a workspace that still has worktree workspaces, and
/// drop the worktree record of a worktree workspace that is unregistered.
pub(super) fn unregister(state: &mut ControlSnapshot, id: WorkspaceId) -> Result<(), ControlError> {
    if state.worktrees.iter().any(|record| record.parent_id == id) {
        return Err(ControlError::Invalid(
            "unregistering a workspace that has worktree workspaces",
        ));
    }
    state.worktrees.retain(|record| record.id != id);
    Ok(())
}

/// Copy every parent's permissions, `web_fetch` allowlist, and profile
/// assignments to its worktree workspaces. Runs after every event, so the
/// copies are derived state that no event writes.
pub(super) fn sync_children(state: &mut ControlSnapshot) {
    if state.worktrees.is_empty() {
        return;
    }
    for record in &state.worktrees {
        let Some(parent) = state
            .workspaces
            .iter()
            .find(|workspace| workspace.id == record.parent_id)
        else {
            continue;
        };
        let (permissions, hosts, profiles) = (
            parent.permissions,
            parent.web_fetch_hosts.clone(),
            parent.profiles.clone(),
        );
        if let Some(child) = state
            .workspaces
            .iter_mut()
            .find(|workspace| workspace.id == record.id)
        {
            child.permissions = permissions;
            child.web_fetch_hosts = hosts;
            child.profiles = profiles;
        }
    }
}

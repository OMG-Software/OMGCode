//! Folders outside a workspace that the operator granted to it (ADR-0118).
//!
//! A grant names one existing directory, a short name the model uses to
//! address it, and which of `read`, `write`, and `execute` apply. It is
//! configuration only. The workspace's own `read`, `write`, and `execute`
//! preferences still decide whether a call asks, runs, or is denied (ADR-0063);
//! a grant only widens *where* those preferences apply. A grant authorizes
//! nothing by itself: every file call and run opens the folder again through
//! the native layers, which re-check its recorded identity.
//!
//! A grant is validated when it is added, against the live filesystem: it must
//! not be a drive or filesystem root, the home folder or an ancestor of it,
//! application storage, the workspace itself or anything containing or inside
//! it, or overlap another folder the workspace already holds. Replay checks
//! shape and bounds only, because the filesystem cannot be replayed.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::container::{ContainerGrantAccess, ContainerGrantState, ContainerGrantStatus};
use super::{
    Action, ControlError, ControlSnapshot, ControlStore, FileScope, deserialize_workspace_id,
};
use crate::policy::{Access, PermissionSet, PolicyRequest, WorkspaceId};
use crate::workspace::DirectoryRecord;

/// The most folders one workspace may hold.
pub const MAX_GRANTED_FOLDERS: usize = 16;
/// The longest folder name, in ASCII characters.
pub const MAX_FOLDER_NAME_BYTES: usize = 32;

/// Which operations a granted folder allows.
///
/// All three flags are independent, and at least one must be set. `read`
/// admits the model's read and list tools, `write` the six file-write tools,
/// and `execute` makes the folder part of the sandbox where a model command
/// runs: readable and runnable, and writable as well when `write` is set
/// (ADR-0118). Every operation is still subject to the workspace preference of
/// the same name.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FolderAccess {
    /// The model may read and list files.
    pub read: bool,
    /// The model may create, edit, rename, and delete files.
    pub write: bool,
    /// Model commands may use the folder.
    pub execute: bool,
}

impl FolderAccess {
    /// A set from three flags.
    pub const fn new(read: bool, write: bool, execute: bool) -> Self {
        Self {
            read,
            write,
            execute,
        }
    }

    /// Whether no operation is allowed. A grant never holds such a set.
    pub const fn is_empty(self) -> bool {
        !self.read && !self.write && !self.execute
    }

    /// Whether every operation of `self` is also allowed by `other`.
    pub const fn is_within(self, other: Self) -> bool {
        (!self.read || other.read)
            && (!self.write || other.write)
            && (!self.execute || other.execute)
    }

    /// Whether a model command could use the folder with `self` but could not
    /// with `after`: it loses `execute`, or it loses `write` while it keeps
    /// `execute`. A running command that holds such access must stop.
    const fn commands_lose_access(self, after: Self) -> bool {
        self.execute && (!after.execute || (self.write && !after.write))
    }

    /// The container access a model command needs for this set on Windows:
    /// none without `execute`, read-execute with it, and read-write when
    /// `write` is also set (ADR-0118).
    pub(super) const fn container_access(self) -> Option<ContainerGrantAccess> {
        match (self.execute, self.write) {
            (false, _) => None,
            (true, false) => Some(ContainerGrantAccess::ReadExecute),
            (true, true) => Some(ContainerGrantAccess::ReadWrite),
        }
    }
}

impl fmt::Display for FolderAccess {
    /// The ticked operations in a fixed order, such as `read, write`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for (set, word) in [
            (self.read, "read"),
            (self.write, "write"),
            (self.execute, "execute"),
        ] {
            if set {
                if !first {
                    formatter.write_str(", ")?;
                }
                formatter.write_str(word)?;
                first = false;
            }
        }
        if first {
            formatter.write_str("none")?;
        }
        Ok(())
    }
}

/// One granted folder. Configuration, not a capability.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GrantedFolder {
    /// The scope identifier the file layer, approvals, audit records, and the
    /// folder's own checkpoint store use for this folder (ADR-0118). It is a
    /// workspace-shaped identifier, but no workspace has it.
    #[serde(deserialize_with = "deserialize_workspace_id")]
    id: WorkspaceId,
    #[serde(deserialize_with = "deserialize_workspace_id")]
    workspace_id: WorkspaceId,
    name: String,
    directory: DirectoryRecord,
    access: FolderAccess,
}

impl GrantedFolder {
    /// Stable identifier of this grant, also its file-layer scope identifier.
    pub const fn id(&self) -> WorkspaceId {
        self.id
    }

    /// The workspace that holds the grant.
    pub const fn workspace_id(&self) -> WorkspaceId {
        self.workspace_id
    }

    /// The name the model and the operator use for the folder, unique within
    /// the workspace and compared without regard to case.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Which operations the folder allows.
    pub const fn access(&self) -> FolderAccess {
        self.access
    }

    /// The recorded folder identity. A caller must open the folder through the
    /// native layers, which re-check this record.
    pub(crate) const fn directory(&self) -> &DirectoryRecord {
        &self.directory
    }

    /// The recorded folder as display-safe text. For people to read only;
    /// never an authorization key and never a path to reopen.
    pub fn directory_display(&self) -> String {
        self.directory.display()
    }
}

impl ControlStore {
    /// Every folder granted to one workspace, in the order granted.
    pub fn granted_folders(
        &self,
        workspace_id: WorkspaceId,
    ) -> impl Iterator<Item = &GrantedFolder> {
        // A worktree workspace has its parent's folders (ADR-0164).
        let owner = self.settings_owner(workspace_id);
        self.snapshot
            .granted_folders
            .iter()
            .filter(move |grant| grant.workspace_id == owner)
    }

    /// One granted folder by identifier, in any workspace.
    pub fn granted_folder(&self, grant_id: WorkspaceId) -> Option<&GrantedFolder> {
        self.snapshot
            .granted_folders
            .iter()
            .find(|grant| grant.id == grant_id)
    }

    /// Whether `name` is an allowed granted-folder name: 1 to 32 ASCII letters,
    /// digits, `-`, `_`, or `.`, starting with a letter or digit. A model's
    /// `folder` argument is checked with this before it is resolved.
    pub(crate) fn is_valid_folder_name(name: &str) -> bool {
        valid_name(name)
    }

    /// One workspace's granted folder by name, compared without regard to case.
    pub fn granted_folder_named(
        &self,
        workspace_id: WorkspaceId,
        name: &str,
    ) -> Option<&GrantedFolder> {
        self.granted_folders(workspace_id)
            .find(|grant| grant.name.eq_ignore_ascii_case(name))
    }

    /// Grant a workspace one folder outside it.
    ///
    /// `name` is the short name the model addresses the folder by. When it is
    /// `None` the name comes from the folder's own name, reduced to the
    /// allowed characters and made unique. This advances the settings
    /// revision. A desktop caller confirms with the operator first (ADR-0060).
    ///
    /// # Errors
    ///
    /// Refuses a stale revision, an unknown workspace, an access set with
    /// nothing in it, a workspace that holds 16 folders, a folder that is not
    /// an existing directory, an invalid or taken name, and the folders the
    /// module description lists.
    pub fn add_granted_folder(
        &mut self,
        workspace_id: WorkspaceId,
        path: &Path,
        name: Option<&str>,
        access: FolderAccess,
        expected_revision: u64,
    ) -> Result<GrantedFolder, ControlError> {
        self.check_revision(expected_revision)?;
        self.check_not_worktree(workspace_id)?;
        let workspace_directory = self
            .workspace(workspace_id)
            .ok_or(ControlError::UnknownWorkspace)?
            .directory
            .clone();
        if access.is_empty() {
            return Err(ControlError::GrantRefused(
                "a folder grant needs read, write, or execute",
            ));
        }
        if self.granted_folders(workspace_id).count() >= MAX_GRANTED_FOLDERS {
            return Err(ControlError::GrantRefused(
                "a workspace may hold at most 16 granted folders",
            ));
        }
        let directory = DirectoryRecord::capture(path)?;
        // The broad check comes first: a drive root or the home folder also
        // contains application storage, and its own reason is the clearer one.
        check_not_broad(&directory)?;
        // Application storage holds the review folders, and its own reason is
        // the clearer one for the data directory, which holds the root before
        // the first review has created it; the review check follows it.
        self.check_storage_overlap(&directory)?;
        self.check_not_review_folder(&directory)?;
        // A Claude Code connection's sign-in folder holds its credentials. A
        // granted folder must not reach it, whatever its flags (ADR-0109).
        if self.overlaps_claude_code_sign_in(&directory, None)? {
            return Err(ControlError::GrantRefused(
                "a granted folder must not overlap a Claude Code sign-in folder",
            ));
        }
        broker_name(&directory.live_path()?)?;
        if directory.contains(&workspace_directory)? || workspace_directory.contains(&directory)? {
            return Err(ControlError::GrantRefused(
                "a granted folder must not be the workspace, contain it, or lie inside it",
            ));
        }
        for existing in self.granted_folders(workspace_id) {
            if existing.directory.contains(&directory)?
                || directory.contains(&existing.directory)?
            {
                return Err(ControlError::GrantRefused(
                    "a granted folder must not overlap another folder of the workspace",
                ));
            }
        }
        let name = match name {
            Some(requested) => {
                if !valid_name(requested) {
                    return Err(ControlError::GrantRefused(
                        "a folder name is 1 to 32 ASCII letters, digits, '-', '_' or '.', starting with a letter or digit",
                    ));
                }
                if self.granted_folder_named(workspace_id, requested).is_some() {
                    return Err(ControlError::GrantRefused(
                        "the workspace already has a folder with this name",
                    ));
                }
                requested.to_owned()
            }
            None => self.unique_name(workspace_id, &directory)?,
        };
        // A folder and an ordinary container grant cannot share a directory.
        if omgcode_platform::container::CONTAINER_GRANTS_SUPPORTED
            && self.container_grant_on(workspace_id, &directory).is_some()
        {
            return Err(ControlError::GrantRefused(
                "this directory already has a container grant for the workspace; revoke it first",
            ));
        }
        let grant = GrantedFolder {
            id: WorkspaceId::fresh(),
            workspace_id,
            name,
            directory,
            access,
        };
        self.append(
            Action::GrantedFolderAdded {
                grant: grant.clone(),
            },
            self.next_revision()?,
        )?;
        // On Windows a command reaches the folder only through a recorded
        // container grant, and a read-write grant is accepted only for a folder
        // that is recorded, so the folder comes first. When the grant is
        // refused or fails, the grant this attempt recorded is revoked, since a
        // `pending` one would refuse every command of the workspace, and then
        // the folder is removed again so none is left listed with `execute` and
        // no access. If either step cannot be done, that error is returned and
        // the folder stays listed, so the removal can be run again.
        if omgcode_platform::container::CONTAINER_GRANTS_SUPPORTED
            && let Some(container_access) = access.container_access()
        {
            let revision = self.revision();
            if let Err(error) =
                self.grant_folder_container_access(&grant, container_access, revision)
            {
                if let Some(held) = self.folder_container_grant(&grant, access)? {
                    self.revoke_container_grant(held.grant().id())?;
                }
                self.append(
                    Action::GrantedFolderRemoved { grant_id: grant.id },
                    self.next_revision()?,
                )?;
                return Err(error);
            }
        }
        Ok(grant)
    }

    /// Change which operations one granted folder allows. Nothing is recorded
    /// when the set is unchanged. Narrowing makes a model command that held
    /// the lost access stop; widening is confirmed by a desktop caller first.
    ///
    /// # Errors
    ///
    /// Refuses a stale revision, an unknown grant, and an empty set; remove
    /// the grant instead.
    pub fn set_granted_folder_access(
        &mut self,
        grant_id: WorkspaceId,
        access: FolderAccess,
        expected_revision: u64,
    ) -> Result<GrantedFolder, ControlError> {
        self.check_revision(expected_revision)?;
        let existing = self
            .granted_folder(grant_id)
            .ok_or(ControlError::GrantRefused("no such granted folder"))?
            .clone();
        if access.is_empty() {
            return Err(ControlError::GrantRefused(
                "a folder grant needs read, write, or execute; remove it instead",
            ));
        }
        // Check for a legacy unowned grant before recording a change.
        let held = self.folder_container_grant(&existing, access)?;
        if existing.access == access && container_matches(held, access) {
            return Ok(existing);
        }
        // The record never claims less than the native grant gives. Widening
        // records first, so a crash after it leaves a command refused for lack
        // of access, never one that can do more than was recorded; narrowing
        // changes the native grant first for the same reason.
        let widening = container_rank(access) >= container_rank(existing.access);
        let record = |store: &mut Self| -> Result<(), ControlError> {
            if existing.access != access {
                store.append(
                    Action::GrantedFolderAccessChanged { grant_id, access },
                    store.next_revision()?,
                )?;
            }
            Ok(())
        };
        if widening {
            record(self)?;
            self.reconcile_container(&existing, access)?;
        } else {
            self.reconcile_container(&existing, access)?;
            record(self)?;
        }
        Ok(GrantedFolder { access, ..existing })
    }

    /// Remove one granted folder. The folder and its files are untouched. A
    /// model command that could use it stops.
    ///
    /// # Errors
    ///
    /// Refuses a stale revision and an unknown grant.
    pub fn remove_granted_folder(
        &mut self,
        grant_id: WorkspaceId,
        expected_revision: u64,
    ) -> Result<GrantedFolder, ControlError> {
        self.check_revision(expected_revision)?;
        let existing = self
            .granted_folder(grant_id)
            .ok_or(ControlError::GrantRefused("no such granted folder"))?
            .clone();
        // The container grant goes first: a revocation that fails leaves the
        // folder listed, so the removal can be run again.
        self.reconcile_container(&existing, FolderAccess::default())?;
        self.append(
            Action::GrantedFolderRemoved { grant_id },
            self.next_revision()?,
        )?;
        Ok(existing)
    }

    /// Find the native grant owned by this folder. Legacy journal entries
    /// without an owner need an explicit revocation before changing command
    /// access. A file-only folder can be removed independently of such an entry.
    fn folder_container_grant(
        &self,
        folder: &GrantedFolder,
        after: FolderAccess,
    ) -> Result<Option<&ContainerGrantStatus>, ControlError> {
        if !omgcode_platform::container::CONTAINER_GRANTS_SUPPORTED {
            return Ok(None);
        }
        let Some(held) = self.container_grant_on(folder.workspace_id, &folder.directory) else {
            return Ok(None);
        };
        if held.grant().belongs_to_folder(folder.id) {
            return Ok(Some(held));
        }
        if folder.access.execute || after.execute {
            return Err(ControlError::GrantRefused(
                "this directory already has a container grant without this folder's ownership; revoke it first",
            ));
        }
        Ok(None)
    }

    /// Bring a granted folder's container grant in line with `after` on
    /// Windows, where a command reaches a folder only through one. A grant
    /// that differs is revoked, which stops a running command that held it,
    /// and the wanted one is granted. Nothing else happens elsewhere. The
    /// step is safe to run again after a failure: it acts on what is held.
    fn reconcile_container(
        &mut self,
        folder: &GrantedFolder,
        after: FolderAccess,
    ) -> Result<(), ControlError> {
        if !omgcode_platform::container::CONTAINER_GRANTS_SUPPORTED {
            return Ok(());
        }
        let held = self.folder_container_grant(folder, after)?;
        if container_matches(held, after) {
            return Ok(());
        }
        // A grant that is not `active`, or not the wanted level, is revoked:
        // a `pending` or `revoking` one is not known to give the access.
        if let Some(held) = held {
            self.revoke_container_grant(held.grant().id())?;
        }
        if let Some(access) = after.container_access() {
            let revision = self.revision();
            self.grant_folder_container_access(folder, access, revision)?;
        }
        Ok(())
    }

    /// A name for `directory` taken from its own final component.
    fn unique_name(
        &self,
        workspace_id: WorkspaceId,
        directory: &DirectoryRecord,
    ) -> Result<String, ControlError> {
        let live = directory.live_path()?;
        let base = live
            .file_name()
            .map(|name| sanitize_name(&name.to_string_lossy()))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| String::from("folder"));
        for attempt in 1..=MAX_GRANTED_FOLDERS + 1 {
            let candidate = if attempt == 1 {
                base.clone()
            } else {
                let suffix = format!("-{attempt}");
                let keep = MAX_FOLDER_NAME_BYTES - suffix.len();
                format!("{}{suffix}", &base[..base.len().min(keep)])
            };
            if self
                .granted_folder_named(workspace_id, &candidate)
                .is_none()
            {
                return Ok(candidate);
            }
        }
        Err(ControlError::LimitReached)
    }
}

/// What the file layer needs from a scope identifier: which workspace owns it
/// and which preferences apply (ADR-0118).
impl ControlStore {
    /// The workspace that owns a file-layer scope, and the preferences that
    /// apply to it. A workspace's scope is itself with its own preferences. A
    /// granted folder's scope is its workspace with `read`, `write`, and
    /// `execute` denied wherever the folder does not allow them, so the
    /// workspace's `deny`, `prompt`, and `allow` still decide how a permitted
    /// operation proceeds. `None` for an identifier that names neither.
    pub(crate) fn scope_permissions(
        &self,
        scope: WorkspaceId,
    ) -> Option<(WorkspaceId, PermissionSet)> {
        if let Some(workspace) = self.workspace(scope) {
            return Some((workspace.id, workspace.permissions));
        }
        if let Some(review) = self.review_workspace(scope) {
            // An open review is its own owner with fixed preferences, and a
            // closed one has none (ADR-0144).
            return self
                .review_scope_permissions(review.id())
                .filter(|_| review.is_active());
        }
        let folder = self.granted_folder(scope)?;
        let owner = self.workspace(folder.workspace_id)?;
        let mut permissions = owner.permissions;
        if !folder.access.read {
            permissions.read = Access::Deny;
        }
        if !folder.access.write {
            permissions.write = Access::Deny;
        }
        if !folder.access.execute {
            permissions.execute = Access::Deny;
        }
        Some((owner.id, permissions))
    }

    /// Translate a request that names a file-layer scope into the request the
    /// policy evaluator understands, which names the owning workspace, with
    /// the preferences that apply to the scope.
    ///
    /// `bound` is the workspace the session is bound to. A session worktree
    /// has its parent's granted folders (ADR-0164), so a folder of the parent
    /// used from the worktree is judged as the worktree's own, with the same
    /// preferences, which the worktree shares with its parent.
    pub(crate) fn scope_request(
        &self,
        request: &PolicyRequest,
        bound: WorkspaceId,
    ) -> (PolicyRequest, Option<PermissionSet>) {
        match self.scope_permissions(request.workspace_id) {
            Some((owner, permissions)) => {
                let inherited = owner != bound
                    && self.granted_folder(request.workspace_id).is_some()
                    && self
                        .worktree(bound)
                        .is_some_and(|worktree| worktree.parent_id() == owner);
                (
                    PolicyRequest {
                        workspace_id: if inherited { bound } else { owner },
                        ..*request
                    },
                    Some(permissions),
                )
            }
            None => (*request, None),
        }
    }

    /// Recheck that a scope's directory is still where its record says: the
    /// workspace under the development root, or the granted folder current and
    /// apart from application storage.
    pub(crate) fn check_scope_directory(&self, scope: WorkspaceId) -> Result<(), ControlError> {
        if let Some(worktree) = self.worktree(scope) {
            return self.check_worktree_scope(worktree);
        }
        if let Some(workspace) = self.workspace(scope) {
            return self.check_directory_scope(&workspace.directory);
        }
        if let Some(review) = self.review_workspace(scope) {
            return self.check_review_directory(review);
        }
        let folder = self
            .granted_folder(scope)
            .ok_or(ControlError::UnknownWorkspace)?;
        if !folder.directory.is_current()? {
            return Err(ControlError::DirectoryChanged);
        }
        self.check_storage_overlap(&folder.directory)
    }

    /// The directory records the file layer opens for a granted folder: the
    /// folder's own record, and its parent captured now as the anchor the
    /// broker walks from. Only the folder's identity is recorded; the broker
    /// refuses a folder whose identity or creation time differs, so the
    /// parent's identity adds no authority.
    pub(crate) fn folder_file_scope(
        &self,
        folder: &GrantedFolder,
    ) -> Result<FileScope, ControlError> {
        self.ensure_healthy()?;
        self.check_scope_directory(folder.id)?;
        let path = folder.directory.live_path()?;
        broker_name(&path)?;
        let parent = path.parent().ok_or(ControlError::GrantRefused(
            "a granted folder must not be a filesystem or drive root",
        ))?;
        Ok(FileScope {
            root: DirectoryRecord::capture(parent)?,
            workspace: folder.directory.clone(),
        })
    }
}

/// The name the broker walks from the folder's parent to the folder. It must
/// pass the broker's own name rules, which refuse the reserved `.OMGCode` name
/// and Windows device names.
fn broker_name(path: &Path) -> Result<omgcode_platform::broker::RelativePath, ControlError> {
    let name = path.file_name().ok_or(ControlError::GrantRefused(
        "a granted folder must not be a filesystem or drive root",
    ))?;
    omgcode_platform::broker::RelativePath::new(Path::new(name))
        .map_err(ControlError::WorkspacePath)
}

/// A pending or revoking grant cannot satisfy the requested access.
fn container_matches(held: Option<&ContainerGrantStatus>, wanted: FolderAccess) -> bool {
    !omgcode_platform::container::CONTAINER_GRANTS_SUPPORTED
        || match (held, wanted.container_access()) {
            (None, None) => true,
            (Some(held), Some(wanted)) => {
                held.state() == ContainerGrantState::Active && held.grant().access() == wanted
            }
            _ => false,
        }
}

/// How much of the sandbox a set of flags gives, for ordering a change: none,
/// read-execute, or read-write.
const fn container_rank(access: FolderAccess) -> u8 {
    match access.container_access() {
        None => 0,
        Some(ContainerGrantAccess::ReadExecute) => 1,
        Some(ContainerGrantAccess::ReadWrite) => 2,
    }
}

/// Refuse a folder that would hand over a whole drive or the user's home.
fn check_not_broad(directory: &DirectoryRecord) -> Result<(), ControlError> {
    match broad_folder(&directory.live_path()?) {
        None => Ok(()),
        Some(BroadFolder::Root) => Err(ControlError::GrantRefused(
            "a granted folder must not be a filesystem or drive root",
        )),
        Some(BroadFolder::Home) => Err(ControlError::GrantRefused(
            "a granted folder must not be the home folder or one of its ancestors",
        )),
        Some(BroadFolder::HomeUnknown) => Err(ControlError::GrantRefused(
            "the home folder cannot be found, so a folder cannot be checked against it",
        )),
    }
}

/// Why a folder is too broad to grant a sandbox: it would hand over a whole
/// drive or the operator's home, or the home folder needed to tell cannot be
/// found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BroadFolder {
    /// A filesystem or drive root.
    Root,
    /// The home folder or one of its ancestors.
    Home,
    /// The home folder is unset or cannot be opened, so the folder may be it
    /// or one of its ancestors. Refused rather than allowed.
    HomeUnknown,
}

/// Whether `path` is too broad to grant a sandbox (see [`BroadFolder`]). The
/// one check behind every grant that names a folder outside a workspace:
/// granted folders (ADR-0118), Claude Code folders (ADR-0109), and the Git
/// worker's folder (ADR-0139). The home folder is `USERPROFILE` on Windows
/// and `HOME` elsewhere, canonicalised; when it is unset or cannot be opened,
/// every folder but a root is [`BroadFolder::HomeUnknown`].
pub(crate) fn broad_folder(path: &Path) -> Option<BroadFolder> {
    let home_variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = std::env::var_os(home_variable).and_then(|home| std::fs::canonicalize(home).ok());
    broad_folder_against(path, home)
}

/// [`broad_folder`] against `home`, the canonical home folder, or `None` when
/// it cannot be found. `path` and `home` are compared in one form, the
/// drive-letter form on Windows, so a `\\?\` path and a plain one agree.
pub(super) fn broad_folder_against(path: &Path, home: Option<PathBuf>) -> Option<BroadFolder> {
    let path = comparable(path.to_path_buf());
    if path.parent().is_none() {
        return Some(BroadFolder::Root);
    }
    let Some(home) = home else {
        return Some(BroadFolder::HomeUnknown);
    };
    comparable(home)
        .starts_with(&path)
        .then_some(BroadFolder::Home)
}

/// `path` in the drive-letter form on Windows when it has one, else as given.
fn comparable(path: PathBuf) -> PathBuf {
    crate::run::native_form(path.clone()).unwrap_or(path)
}

/// Whether `name` is an allowed folder name: 1 to 32 ASCII letters, digits,
/// `-`, `_`, or `.`, starting with a letter or digit.
fn valid_name(name: &str) -> bool {
    name.len() <= MAX_FOLDER_NAME_BYTES
        && name
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Reduce a folder's own name to the allowed characters: other characters
/// become `-`, leading punctuation goes, and the result is cut to 32.
fn sanitize_name(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = replaced.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    trimmed.chars().take(MAX_FOLDER_NAME_BYTES).collect()
}

/// Validate and apply one folder action during replay or append preflight.
///
/// Only the shape and the bounds are checked: the filesystem cannot be
/// replayed. A narrowing that a model command could notice bumps the
/// workspace's revocation count, which a running command watches.
pub(super) fn apply(state: &mut ControlSnapshot, action: &Action) -> Result<(), ControlError> {
    match action {
        Action::GrantedFolderAdded { grant } => {
            let workspace_known = state
                .workspaces
                .iter()
                .any(|workspace| workspace.id == grant.workspace_id);
            let held = state
                .granted_folders
                .iter()
                .filter(|existing| existing.workspace_id == grant.workspace_id)
                .count();
            if !workspace_known
                || !valid_name(&grant.name)
                || grant.access.is_empty()
                || !grant.directory.validate_shape()
                || held >= MAX_GRANTED_FOLDERS
                || state.granted_folders.iter().any(|existing| {
                    existing.id == grant.id
                        || (existing.workspace_id == grant.workspace_id
                            && existing.name.eq_ignore_ascii_case(&grant.name))
                })
            {
                return Err(ControlError::Invalid("invalid or duplicate folder grant"));
            }
            state.granted_folders.push(grant.clone());
        }
        Action::GrantedFolderAccessChanged { grant_id, access } => {
            let grant = state
                .granted_folders
                .iter_mut()
                .find(|grant| grant.id == *grant_id)
                .ok_or(ControlError::Invalid("changing an unknown folder grant"))?;
            if access.is_empty() {
                return Err(ControlError::Invalid("an empty folder access"));
            }
            let workspace_id = grant.workspace_id;
            let lost = grant.access.commands_lose_access(*access);
            grant.access = *access;
            if lost {
                bump_revocations(state, workspace_id);
            }
        }
        Action::GrantedFolderRemoved { grant_id } => {
            let index = state
                .granted_folders
                .iter()
                .position(|grant| grant.id == *grant_id)
                .ok_or(ControlError::Invalid("removing an unknown folder grant"))?;
            if state
                .container_grants
                .iter()
                .any(|status| status.grant().belongs_to_folder(*grant_id))
            {
                return Err(ControlError::Invalid(
                    "removing a folder before revoking its container grant",
                ));
            }
            let removed = state.granted_folders.remove(index);
            // The folder's checkpoint record goes with the grant, as a
            // workspace's does with its registration (ADR-0081). The `.OMGCode`
            // folder itself stays in the granted folder.
            state
                .workspace_stores
                .retain(|status| status.workspace_id != removed.id);
            if removed.access.execute {
                bump_revocations(state, removed.workspace_id);
            }
        }
        _ => return Err(ControlError::Invalid("not a folder grant action")),
    }
    Ok(())
}

/// Count one more revocation for the workspace, so a command that started
/// earlier sees that access it may rely on has gone.
fn bump_revocations(state: &mut ControlSnapshot, workspace_id: WorkspaceId) {
    let count = state.grant_revocations.entry(workspace_id).or_insert(0);
    *count = count.saturating_add(1);
}

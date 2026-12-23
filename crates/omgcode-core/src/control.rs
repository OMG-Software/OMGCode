//! Trusted local settings and audit journal. No method executes a workspace tool.
//!
//! Callers must keep the application data directory outside development roots.
//! Settings are user input, never model tools. Directory checks here detect
//! ordinary replacement and configuration mistakes; they are not an I/O broker.

use std::collections::{BTreeMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};
use uuid::{Uuid, Version};

use crate::policy::{
    self, Access, DecisionReason, Operation, PermissionSet, PolicyDecision, PolicyRequest,
    SessionBinding, WorkspaceId, WriteToolAccess,
};
use crate::storage::{self, LockedFile, StorageError};
use crate::workspace::DirectoryRecord;

mod approval;
mod assignment;
mod claude_code;
mod container;
mod credential;
mod folders;
mod git_identity;
mod package;
mod profile;
mod provider;
mod repair;
mod review_host;
mod review_workspace;
mod skill;
mod skill_package;
mod source_control;
mod subscription;
mod web_hosts;
mod worktree;

pub use approval::{
    ApprovalBinding, ApprovalDecision, ApprovalDeclaration, ApprovalOperation, ApprovalRequest,
    ApprovalState, ApprovalStatus, MAX_APPROVAL_SUMMARY_BYTES, MAX_APPROVAL_TTL_SECS,
    MAX_PENDING_APPROVALS, MIN_APPROVAL_TTL_SECS, now_unix,
};

pub use assignment::{
    AssignmentFailure, FolderGrant, PlannedFolder, ProfileAccessPlan, ProfileAssignment,
    RegisteredWorkspace, Revocations, SkippedGrant, Unregistration,
};
pub use claude_code::{
    CLAUDE_CODE_PROGRAM_NAME, CLAUDE_CODE_TURN_STOP_WAIT, ClaudeCodeDeclaration, ClaudeCodeGrant,
    ClaudeCodeGrantRole, ClaudeCodeGrantStatus, ClaudeCodePaths, ClaudeCodeRevocation,
    ClaudeCodeRevokeFailure, ClaudeCodeSetup, ClaudeCodeWatch, MAX_TURN_RECORDS,
    acknowledge_claude_code_cleanup, claude_code_container, claude_code_program_candidates,
    claude_code_runtime_folder, wait_for_claude_code_turns,
};
pub(crate) use claude_code::{Recheck, TurnRecord, WatchCursor};
pub use container::{
    ContainerGrant, ContainerGrantAccess, ContainerGrantState, ContainerGrantStatus,
    ContainerRevocation, RootGrantNeed, container_name, root_grant_need,
};
pub use credential::{
    CredentialBackend, CredentialBinding, CredentialError, CredentialId, CredentialStore,
    CredentialStoreStatus, LoadedProviderConnection, MAX_SECRET_BYTES, OrphanedCredential,
    ProviderConnection, ProviderCredentialError, ProviderCredentialRemoval, ProviderCredentialSet,
    ProviderCredentialUseError, ProviderProfileRemoval, Secret, Zeroizing,
    delete_unbound_credential, probe_credential_store,
};
pub(crate) use folders::broad_folder;
pub use folders::{FolderAccess, GrantedFolder, MAX_FOLDER_NAME_BYTES, MAX_GRANTED_FOLDERS};
/// Whether this platform can record and apply container grants.
pub use git_identity::{
    GitIdentity, MAX_GIT_IDENTITY_EMAIL_CHARS, MAX_GIT_IDENTITY_NAME_CHARS,
    MIN_GIT_IDENTITY_EMAIL_CHARS,
};
pub use omgcode_platform::container::CONTAINER_GRANTS_SUPPORTED;
/// Operator-confirmed removal of extra grants from the data folder (ADR-0073).
pub use omgcode_platform::private_store::{
    ExtraGrant, RootAccess, RootRepairError, inspect_root_access, remove_extra_root_grants,
};
/// Tests only: let a package test send a credential to its plain-HTTP loopback
/// fixture (ADR-0178).
#[cfg(test)]
pub(crate) use package::allow_plain_http_credentials_on_this_thread;
pub use package::{
    LoadedPackageCredential, MAX_PACKAGE_ORIGIN_BYTES, MAX_PACKAGE_ORIGINS,
    MAX_PACKAGE_OUTPUT_BYTES, MAX_PACKAGE_PROFILES, PackageAuth, PackageCredentialError,
    PackageCredentialRemoval, PackageCredentialSet, PackageCredentialStatus,
    PackageCredentialUseError, PackageFetchFailure, PackageFetchFinish, PackageFetchOutcome,
    PackageFetchStart, PackageOrigin, PackageProfile, PackageProfileDeclaration,
    PackageProfileRemoval, PackageProfileStatus, PackageScheme, parse_origin, valid_output_name,
};
pub use profile::{
    MAX_PROFILE_NAME_CHARS, MAX_PROFILE_PATH_ENTRIES, MAX_PROFILE_ROOTS, MAX_PROFILE_VARIABLES,
    MAX_PROFILES, MAX_VARIABLE_NAME_BYTES, MAX_VARIABLE_VALUE_BYTES, ProfileDeclaration,
    ProfilePlatform, ProfileStatus, ProfileVariable, RESERVED_VARIABLES, ToolchainProfile,
    is_reserved_variable, valid_profile_name,
};
pub use provider::{
    MAX_PROVIDER_ENDPOINT_BYTES, MAX_PROVIDER_PROFILES, ProviderAuth, ProviderEndpoint,
    ProviderKind, ProviderProfile, ProviderProfileDeclaration, ProviderProfileStatus,
};
pub use repair::{
    AccessRepairOutcome, AccessRepairPlan, PlannedConnection, PlannedGrant, PlannedRevocation,
    RepairFailure, RepairSkip, SkippedRepair, UnreplacedGrant,
};
pub use review_host::{
    AccountLoggedIn, CredentialManagerLogin, CredentialManagerToken, GitHubSignIn,
    LoadedReviewHost, MAX_REVIEW_HOSTS, NewReviewHost, ReviewHostAdded, ReviewHostCredentialError,
    ReviewHostRecord, ReviewHostRemoval, ReviewHostStatus, ReviewHostTokenSet, ReviewHostUnbinding,
    ReviewHostUseError, refresh_github_sign_in_of_host, refresh_github_sign_ins_for_workspace,
    valid_git_username,
};
pub use source_control::{LegacyGhTokenBinding, SourceControlSelected, SourceControlSelection};

pub use review_workspace::{
    MAX_ACTIVE_REVIEWS, REVIEWS_DIRECTORY, ReviewCloseReason, ReviewFolderState, ReviewWorkspace,
    SCRATCH_DIRECTORY,
};

pub use web_hosts::{
    MAX_WEB_FETCH_HOSTS, MAX_WEB_HOST_BYTES, ReviewedHost, WebHostPattern, WebHostRefusal,
};

pub use subscription::{SubscriptionConnection, SubscriptionRegistration, SubscriptionSignOut};
pub use worktree::{
    DEFAULT_WORKTREE_FOLDER, MAX_WORKTREE_BRANCH_BYTES, WorktreeRecord, WorktreeRefusal,
};

pub use skill::{
    MAX_SKILL_ALLOWED_TOOLS, MAX_SKILL_ALLOWED_TOOLS_BYTES, MAX_SKILL_COMPATIBILITY_CHARS,
    MAX_SKILL_DESCRIPTION_CHARS, MAX_SKILL_FILES, MAX_SKILL_LICENSE_CHARS, MAX_SKILL_MD_BYTES,
    MAX_SKILL_METADATA_ENTRIES, MAX_SKILL_METADATA_KEY_CHARS, MAX_SKILL_METADATA_VALUE_CHARS,
    MAX_SKILL_PACKAGE_BYTES, MAX_SKILL_SOURCE_BYTES, SkillEnablement, SkillRecord, SkillRefusal,
    SkillRegistration, SkillScope, SkillSetting, SkillStatus, SkillWorkspaceOverride,
};
pub use skill_package::{
    EnabledSkill, ImportedSkill, RemovedSkill, SkillOperationError, UpdatedSkill,
};

const FILE_NAME: &str = "control-v1.jsonl";
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_EVENT_BYTES: usize = 64 * 1024;
const MAX_EVENTS: usize = 4096;
const MAX_WORKSPACES: usize = 256;
// Permission events have fixed IDs, timestamps, and four boolean preferences.
// Leave a conservative budget for that bounded record before admitting file I/O.
const PERMISSION_EVENT_RESERVE_BYTES: usize = 2048;
// A `skill_removed` event holds three UUIDs, a timestamp, and two integers.
// Each registered skill keeps one such event free, so a full journal can
// always withdraw it (`skill_reserve_tests` checks the bound).
const SKILL_REMOVAL_RESERVE_BYTES: usize = 512;

/// A settings, validation, locking, or durability failure.
#[derive(Debug, Error)]
pub enum ControlError {
    /// Preserve the operating-system cause without treating it as absence.
    #[error("control journal I/O failed: {0}")]
    Io(#[from] io::Error),
    /// Existing state is invalid. It is never repaired or reset automatically.
    #[error("invalid control journal: {0}")]
    Invalid(&'static str),
    /// Another caller owns the journal lock.
    #[error("control journal is already open")]
    Busy,
    /// The caller used an obsolete settings revision.
    #[error("settings revision conflict: expected {expected}, current {actual}")]
    Conflict { expected: u64, actual: u64 },
    /// Configuration requires an explicit development root.
    #[error("development root has not been configured")]
    NoRoot,
    /// A requested workspace is not registered.
    #[error("workspace is not registered")]
    UnknownWorkspace,
    /// A `web_fetch` host pattern or allowlist change was refused. See
    /// [`WebHostRefusal::as_str`].
    #[error("web fetch host refused: {0}")]
    WebHost(WebHostRefusal),
    /// The selected directory is unavailable, replaced, or outside the root.
    #[error("workspace directory is unavailable or outside the configured root")]
    DirectoryChanged,
    /// Application storage must not be visible within a development root.
    #[error("development root and application data directories must not overlap")]
    StorageOverlap,
    /// The workspace name beneath the root cannot be used by the bounded broker.
    #[error("workspace path beneath the development root is unsupported by the file broker: {0}")]
    WorkspacePath(#[source] io::Error),
    /// A bounded settings or journal capacity has been reached.
    #[error("control journal capacity reached")]
    LimitReached,
    /// A previous write or sync had an uncertain outcome.
    #[error("control journal writer is poisoned")]
    Poisoned,
    /// A container grant or revocation could not be applied or confirmed.
    /// The journal keeps the grant visible and revocable.
    #[error("container access change failed: {0}")]
    Container(#[source] io::Error),
    /// The last grant was revoked and recorded, but the container profile
    /// could not be deleted.
    #[error("the grant was revoked, but the container profile could not be deleted: {0}")]
    ProfileRemoval(#[source] io::Error),
    /// No recorded container grant has this identifier.
    #[error("container grant is not recorded")]
    UnknownGrant,
    /// The requested container grant is outside the allowed scope.
    #[error("container grant refused: {0}")]
    GrantRefused(&'static str),
    /// No recorded toolchain profile has this name.
    #[error("toolchain profile is not recorded")]
    UnknownProfile,
    /// The requested toolchain profile is invalid or outside the allowed scope.
    #[error("toolchain profile refused: {0}")]
    ProfileRefused(&'static str),
    /// No recorded package-network profile has this name.
    #[error("package-network profile is not recorded")]
    UnknownPackageProfile,
    /// The requested package-network profile is invalid.
    #[error("package-network profile refused: {0}")]
    PackageProfileRefused(&'static str),
    /// The commit identity was refused. The reason is fixed text.
    #[error("Git commit identity refused: {0}")]
    GitIdentity(&'static str),
    /// A worktree root or worktree workspace request was refused (ADR-0164).
    /// See [`WorktreeRefusal::code`].
    #[error("worktree refused: {0}")]
    Worktree(WorktreeRefusal),
    /// The requested package cache root is invalid or overlaps protected data.
    #[error("package cache root refused: {0}")]
    PackageCacheRefused(&'static str),
    /// No recorded provider profile has this name.
    #[error("provider profile is not recorded")]
    UnknownProvider,
    /// The requested provider profile is invalid.
    #[error("provider profile refused: {0}")]
    ProviderRefused(&'static str),
    /// No recorded review host has this name.
    #[error("review host is not recorded")]
    UnknownReviewHost,
    /// The requested review host or token was refused. The reason is fixed
    /// text and never contains a token.
    #[error("review host refused: {0}")]
    ReviewHostRefused(&'static str),
    /// The review is closed: nothing starts or dispatches for it (ADR-0144).
    #[error("the review is closed")]
    ReviewClosed,
    /// A review request was refused. The reason is fixed text.
    #[error("review refused: {0}")]
    ReviewRefused(&'static str),
    /// A skill registry request was refused. See [`SkillRefusal::code`].
    #[error("skill refused: {0}")]
    Skill(SkillRefusal),
    /// No approval in the approval journal's live window has this identifier.
    #[error("approval is not recorded")]
    UnknownApproval,
    /// The approval request, decision, or consumption is not valid.
    #[error("approval refused: {0}")]
    ApprovalRefused(&'static str),
    /// The approval journal (ADR-0140) is invalid, full, or poisoned. It is
    /// never repaired automatically.
    #[error("approval journal unavailable: {0}")]
    ApprovalJournal(&'static str),
    /// A change that withdrew a Claude Code connection is recorded, but a
    /// running turn of the connection did not end within the wait.
    #[error(
        "the change is recorded, but a running Claude Code turn of this connection did not end within {} seconds; end that `omgcode` command, then check that no `claude` process of the connection remains, including its MCP relays and their descendants",
        CLAUDE_CODE_TURN_STOP_WAIT.as_secs()
    )]
    ClaudeCodeTurnsRunning,
    /// A turn of the Claude Code connection with this profile identifier
    /// left its record: its process tree was not observed ended, or the
    /// OMGCode process that ran it ended first, so its processes may remain.
    /// Every wait for the connection's turns fails until the operator
    /// acknowledges it.
    #[error(
        "the change is recorded, but a Claude Code turn of this connection was not observed to end with its whole process tree; check that no `claude` process of the connection remains, including its MCP relays and their descendants, then run `workspace claude-code-acknowledge {0}`; keep the record while that cannot be confirmed"
    )]
    ClaudeCodeCleanupUnconfirmed(uuid::Uuid),
    /// An acknowledgement found a running turn of the Claude Code connection
    /// holding its turn lock; nothing was changed.
    #[error(
        "a turn of this Claude Code connection holds its turn lock, so nothing was acknowledged; the lock is released when that turn ends or, for a turn whose end was not confirmed, when the `omgcode` process running it exits"
    )]
    ClaudeCodeTurnLockHeld,
    /// A turn record of the Claude Code connection with this profile
    /// identifier cannot be read, so the sign-in folder it reserves is
    /// unknown.
    #[error(
        "a turn record of the Claude Code connection {0} cannot be read, so the sign-in folder it reserves is unknown; check that no `claude` process of that connection remains, including its MCP relays and their descendants, then run `workspace claude-code-acknowledge {0}`; keep the record while that cannot be confirmed"
    )]
    ClaudeCodeTurnRecordUnreadable(uuid::Uuid),
    /// A removed Claude Code connection's turn whose end was not confirmed
    /// reserves an overlapping sign-in folder, or one that moved since.
    #[error(
        "the folder overlaps the sign-in folder of the removed Claude Code connection {0}, whose turn was not observed to end, or that folder moved since the turn started; check that no `claude` process of that connection remains, including its MCP relays and their descendants, then run `workspace claude-code-acknowledge {0}`; keep the record while that cannot be confirmed"
    )]
    ClaudeCodeSignInReserved(uuid::Uuid),
    /// A turn of the Claude Code connection with this profile identifier,
    /// running or not observed to end, can read an overlapping folder
    /// through its program or relay folder, or that folder moved since.
    #[error(
        "the folder overlaps the program or relay folder of a turn of the Claude Code connection {0}, which is running or was not observed to end, or that folder moved since the turn started; wait for the turn to end, or check that no `claude` process of that connection remains, including its MCP relays and their descendants, then run `workspace claude-code-acknowledge {0}`; keep the record while that cannot be confirmed"
    )]
    ClaudeCodeScopeReserved(uuid::Uuid),
    /// The Claude Code turn records are full: no turn can record another,
    /// and beyond them no sign-in folder can be proven free of them.
    #[error(
        "the Claude Code turn records are full ({} kept across every connection), so no turn can start, and beyond that many no sign-in folder can be proven free of them; for each connection, check that no `claude` process of it remains, including its MCP relays and their descendants, then run `workspace claude-code-acknowledge <profile id>`; keep a connection's records while that cannot be confirmed",
        claude_code::MAX_TURN_RECORDS
    )]
    ClaudeCodeTurnRecordsFull,
}

impl From<StorageError> for ControlError {
    /// Preserve I/O causes and lock conflicts when crossing the storage boundary.
    fn from(value: StorageError) -> Self {
        match value {
            StorageError::Io(error) => Self::Io(error),
            StorageError::Invalid(reason) => Self::Invalid(reason),
            StorageError::Busy => Self::Busy,
        }
    }
}

/// Saved workspace identity and user preferences. This is not a capability.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceRegistration {
    #[serde(deserialize_with = "deserialize_workspace_id")]
    id: WorkspaceId,
    directory: DirectoryRecord,
    permissions: PermissionSet,
    /// The `web_fetch` host allowlist. Derived from `WebFetchHost*` events on
    /// replay, so a registration event neither writes nor reads it.
    #[serde(skip)]
    web_fetch_hosts: Vec<WebHostPattern>,
    /// The toolchain profiles the workspace may run, in assignment order
    /// (ADR-0107). Derived from `Profile*ssigned` events on replay.
    #[serde(skip)]
    profiles: Vec<Uuid>,
}

impl WorkspaceRegistration {
    /// Stable project identity. Historical journal metadata cannot grant access.
    pub const fn id(&self) -> WorkspaceId {
        self.id
    }

    /// Current preferences, not an execution grant.
    pub const fn permissions(&self) -> PermissionSet {
        self.permissions
    }

    /// The directory recorded at registration, as a native path.
    ///
    /// This is a recorded value, not proof that the directory still exists or
    /// is the one that was registered. A caller must open it through the
    /// session or file layers, which re-validate the live identity, the
    /// development root, and the permissions. The path alone grants nothing.
    /// Returns `None` when the record was written with another operating
    /// system's path encoding.
    pub fn directory_path(&self) -> Option<PathBuf> {
        self.directory.path.to_path_buf().ok()
    }

    /// The recorded directory, with its identity.
    #[cfg_attr(all(not(windows), not(test)), expect(dead_code))]
    pub(crate) const fn directory_record(&self) -> &DirectoryRecord {
        &self.directory
    }

    /// The recorded directory as display text.
    ///
    /// The text is lossy and has control, invisible, and bidirectional
    /// formatting characters replaced by visible escapes (see
    /// [`crate::turn::display_safe_line`]). It is for people to read. Never use
    /// it as an authorization key or to reopen the directory; use
    /// [`Self::id`] and [`Self::directory_path`].
    pub fn directory_display(&self) -> String {
        self.directory_path().map_or_else(
            || String::from("(path not representable on this system)"),
            |path| crate::turn::display_safe_line(&path.to_string_lossy()),
        )
    }
}

/// Reject malformed persisted IDs before constructing typed workspace metadata.
fn deserialize_workspace_id<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<WorkspaceId, D::Error> {
    WorkspaceId::from_uuid(Uuid::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

/// A bounded, owned view of configured state. Paths retain their native encoding.
#[derive(Clone, Debug, Serialize)]
pub struct ControlSnapshot {
    store_id: Uuid,
    revision: u64,
    development_root: Option<DirectoryRecord>,
    /// The operator's worktree root (ADR-0164). `None` means the default,
    /// `<development root>/.worktrees`, until the first worktree records it.
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree_root: Option<DirectoryRecord>,
    #[serde(serialize_with = "serialize_workspace_views")]
    workspaces: Vec<WorkspaceRegistration>,
    configuration_only: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    container_grants: Vec<ContainerGrantStatus>,
    /// Grants to Claude Code connection containers (ADR-0109), apart from
    /// workspace grants because they belong to a provider profile.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    claude_code_grants: Vec<ClaudeCodeGrantStatus>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    profiles: Vec<ProfileStatus>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    package_profiles: Vec<PackageProfileStatus>,
    /// Operator-selected fetched-package roots, one per workspace, outside
    /// application storage and the development root.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    package_cache_roots: Vec<PackageCacheRootStatus>,
    /// Folders outside a workspace that the operator granted to it, with the
    /// operations each allows (ADR-0118). Configuration, never authority.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    granted_folders: Vec<GrantedFolder>,
    /// Worktree workspaces and their parents (ADR-0164). Each is also in
    /// `workspaces`. Configuration, never authority.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    worktrees: Vec<WorktreeRecord>,
    /// Each workspace's bound `.OMGCode` checkpoint folder (ADR-0070). A
    /// record is identity evidence for comparison, never authority.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    workspace_stores: Vec<WorkspaceStoreStatus>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    provider_profiles: Vec<ProviderProfileStatus>,
    /// Registered review hosts (ADR-0143). A record is configuration and a
    /// token binding, never authority and never a token.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    review_hosts: Vec<ReviewHostStatus>,
    /// Review workspaces, open and closed (ADR-0144). A record is
    /// configuration, never authority.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    review_workspaces: Vec<ReviewWorkspace>,
    /// The source control accounts each workspace selects (ADR-0149).
    /// Configuration, never authority and never a token.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    source_control_selections: Vec<SourceControlSelection>,
    /// The recorded local provider profile a desktop process started without
    /// a connection argument uses (ADR-0064). `None` means the default
    /// endpoint. It always names a profile in `provider_profiles`.
    #[serde(skip_serializing_if = "Option::is_none")]
    active_provider: Option<Uuid>,
    /// The host identifier every ChatGPT sign-in from this data root sends
    /// (ADR-0093), recorded by the first sign-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    subscription_host: Option<String>,
    /// The application's Git commit identity (ADR-0134). Configuration only.
    #[serde(skip_serializing_if = "Option::is_none")]
    git_identity: Option<GitIdentity>,
    /// Imported skills. A record is configuration, never authority.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skills: Vec<SkillRecord>,
    /// Skill enablement settings; an absent entry means inherit or disabled.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skill_enablement: Vec<SkillEnablement>,
    /// Approval records that a settings log written before ADR-0140 holds.
    /// History only: live records are in the approval journal.
    #[serde(skip)]
    legacy_approvals: Vec<approval::ApprovalRecord>,
    /// Container revocations requested per workspace since the journal was
    /// created. Derived on replay and never serialized; run watchers compare
    /// it with the count when their run started.
    #[serde(skip)]
    grant_revocations: BTreeMap<WorkspaceId, u64>,
    /// `model_tools` true-to-false changes per workspace since the journal
    /// was created. Derived on replay and never serialized; run watchers
    /// compare it with the count when their run started.
    #[serde(skip)]
    model_tool_revocations: BTreeMap<WorkspaceId, u64>,
    /// Enablement changes per skill, in any scope, since the journal was
    /// created. Derived on replay and never serialized; a turn compares it
    /// with the count when it loaded the skill.
    #[serde(skip)]
    skill_enablement_changes: BTreeMap<Uuid, u64>,
}

/// One workspace's bound checkpoint folder.
#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceStoreStatus {
    workspace_id: WorkspaceId,
    directory: DirectoryRecord,
}

/// One workspace's selected fetched-package cache root.
#[derive(Clone, Debug, Serialize)]
pub struct PackageCacheRootStatus {
    workspace_id: WorkspaceId,
    directory: DirectoryRecord,
    revision: u64,
}

/// Operator-facing workspace view that reports every preference explicitly.
///
/// Persisted records omit a disabled `model_tools` flag for compatibility;
/// status output must still show that it is disabled.
#[derive(Serialize)]
struct WorkspaceView<'a> {
    id: WorkspaceId,
    directory: &'a DirectoryRecord,
    permissions: PermissionView<'a>,
    /// The assigned toolchain profiles, by identifier (ADR-0107).
    #[serde(skip_serializing_if = "<[Uuid]>::is_empty")]
    assigned_profiles: &'a [Uuid],
}

/// Every preference, including denied optional ones and unrestricted
/// per-tool write limits.
#[derive(Serialize)]
struct PermissionView<'a> {
    read: Access,
    write: Access,
    execute: Access,
    task_network: Access,
    model_tools: bool,
    host_services: Access,
    web_fetch: Access,
    web_fetch_hosts: &'a [WebHostPattern],
    git: Access,
    write_tools: WriteToolAccess,
}

fn serialize_workspace_views<S: serde::Serializer>(
    workspaces: &[WorkspaceRegistration],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(workspaces.iter().map(|workspace| {
        let permissions = workspace.permissions;
        WorkspaceView {
            id: workspace.id,
            directory: &workspace.directory,
            permissions: PermissionView {
                read: permissions.read,
                write: permissions.write,
                execute: permissions.execute,
                task_network: permissions.task_network,
                model_tools: permissions.model_tools,
                host_services: permissions.host_services,
                web_fetch: permissions.web_fetch,
                web_fetch_hosts: &workspace.web_fetch_hosts,
                git: permissions.git,
                write_tools: permissions.write_tools,
            },
            assigned_profiles: &workspace.profiles,
        }
    }))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "type",
    content = "payload",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum Action {
    Created,
    RootSet {
        directory: DirectoryRecord,
    },
    /// The operator chose a worktree root, or core recorded the default when
    /// it created it (ADR-0164).
    WorktreeRootSet {
        directory: DirectoryRecord,
    },
    /// The operator went back to the default worktree root.
    WorktreeRootCleared,
    /// Core created a worktree folder and registered it as a worktree
    /// workspace of its parent (ADR-0164).
    WorktreeRegistered {
        worktree: WorktreeRecord,
    },
    WorkspaceRegistered {
        registration: WorkspaceRegistration,
    },
    /// One registration was removed together with the settings that name it
    /// (ADR-0081). Nothing on disk is changed.
    WorkspaceUnregistered {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
    },
    PermissionsChanged {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
        permissions: PermissionSet,
    },
    /// One host pattern joined a workspace's `web_fetch` allowlist.
    WebFetchHostAdded {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
        pattern: WebHostPattern,
    },
    /// One host pattern left a workspace's `web_fetch` allowlist.
    WebFetchHostRemoved {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
        pattern: WebHostPattern,
    },
    PolicyChecked {
        binding_store_id: Uuid,
        binding_session_id: Uuid,
        request_session_id: Uuid,
        #[serde(deserialize_with = "deserialize_workspace_id")]
        binding_workspace_id: WorkspaceId,
        #[serde(deserialize_with = "deserialize_workspace_id")]
        target_workspace_id: WorkspaceId,
        binding_revision: u64,
        operation: Operation,
        reason: DecisionReason,
    },
    ContainerGrantRequested {
        grant: ContainerGrant,
    },
    ContainerGrantApplied {
        grant_id: Uuid,
    },
    ContainerRevokeRequested {
        grant_id: Uuid,
    },
    ContainerGrantRevoked {
        grant_id: Uuid,
    },
    /// The intent to grant a Claude Code connection's container one folder
    /// (ADR-0109), synced before the ACL change.
    ClaudeCodeGrantRequested {
        grant: ClaudeCodeGrant,
    },
    ClaudeCodeGrantApplied {
        grant_id: Uuid,
    },
    ClaudeCodeRevokeRequested {
        grant_id: Uuid,
    },
    ClaudeCodeGrantRevoked {
        grant_id: Uuid,
    },
    ProfileAdded {
        profile: ToolchainProfile,
    },
    ProfileRemoved {
        profile_id: Uuid,
    },
    /// The workspace may run this toolchain profile (ADR-0107).
    ProfileAssigned {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
        profile_id: Uuid,
    },
    /// The workspace no longer runs this toolchain profile.
    ProfileUnassigned {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
        profile_id: Uuid,
    },
    PackageProfileAdded {
        profile: PackageProfile,
    },
    PackageProfileRemoved {
        profile_id: Uuid,
        /// The credentials whose bindings this removal also ends. Absent in
        /// earlier journals and for a profile with no binding.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            with = "credential::id_list_text"
        )]
        credential_ids: Vec<CredentialId>,
    },
    PackageCredentialBound {
        profile_id: Uuid,
        /// The profile origin's canonical text ([`PackageOrigin::render`]).
        origin: String,
        auth: PackageAuth,
        binding: CredentialBinding,
    },
    PackageCredentialRemoved {
        profile_id: Uuid,
        origin: String,
        #[serde(with = "credential::id_text")]
        credential_id: CredentialId,
    },
    PackageFetchStarted {
        start: PackageFetchStart,
    },
    PackageFetchFinished {
        finish: PackageFetchFinish,
    },
    /// The operator granted a workspace one folder outside it (ADR-0118).
    GrantedFolderAdded {
        grant: GrantedFolder,
    },
    /// The operations one granted folder allows changed.
    GrantedFolderAccessChanged {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        grant_id: WorkspaceId,
        access: FolderAccess,
    },
    /// One granted folder was removed. The folder is left in place.
    GrantedFolderRemoved {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        grant_id: WorkspaceId,
    },
    PackageCacheRootSet {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
        directory: DirectoryRecord,
    },
    PackageCacheRootCleared {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
    },
    /// A workspace's `.OMGCode` checkpoint folder was created or adopted
    /// (ADR-0070). Operational state; it keeps the settings revision.
    WorkspaceStoreBound {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
        directory: DirectoryRecord,
    },
    /// The operator abandoned a workspace's checkpoint folder. The folder is
    /// left in place; the next write needs it moved, deleted, or empty.
    WorkspaceStoreForgotten {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
    },
    ProviderProfileAdded {
        profile: ProviderProfile,
    },
    ProviderProfileRemoved {
        profile_id: Uuid,
        /// The credential whose binding this removal also ends, if any.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "credential::optional_id_text"
        )]
        credential_id: Option<CredentialId>,
    },
    /// The active local connection changed (ADR-0064). `None` returns to the
    /// default endpoint.
    ActiveProviderSelected {
        profile_id: Option<Uuid>,
    },
    /// The application's Git commit identity was set (ADR-0134).
    GitIdentitySet {
        name: String,
        email: String,
    },
    /// The application's Git commit identity was removed.
    GitIdentityCleared,
    ProviderCredentialBound {
        profile_id: Uuid,
        binding: CredentialBinding,
    },
    ProviderCredentialRemoved {
        profile_id: Uuid,
        #[serde(with = "credential::id_text")]
        credential_id: CredentialId,
    },
    /// A ChatGPT sign-in completed (ADR-0093). Sign-out is
    /// `ProviderCredentialRemoved`.
    ProviderSubscriptionBound {
        profile_id: Uuid,
        binding: CredentialBinding,
        registration: SubscriptionRegistration,
    },
    /// A review host, which is also a source control account, was registered
    /// with its credential (ADR-0143, ADR-0149): a stored token's binding or a
    /// Git Credential Manager login, never both.
    ReviewHostAdded {
        host: ReviewHostRecord,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        binding: Option<CredentialBinding>,
        /// Present when the binding names a GitHub sign-in's token slots
        /// rather than a pasted token (ADR-0148).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sign_in: Option<GitHubSignIn>,
        /// Present when GCM keeps the token and nothing is stored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential_manager: Option<CredentialManagerLogin>,
        /// The username Git's HTTPS sign-in sends with a stored token.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        username: Option<String>,
    },
    /// A review host's credential was replaced.
    ReviewHostTokenBound {
        host_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        binding: Option<CredentialBinding>,
        /// As for `ReviewHostAdded`; a binding without it is a pasted token.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sign_in: Option<GitHubSignIn>,
        /// As for `ReviewHostAdded`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential_manager: Option<CredentialManagerLogin>,
        /// As for `ReviewHostAdded`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        username: Option<String>,
    },
    /// A review host and its credential were removed, together with every
    /// review bound to it. A stored token's native item is deleted
    /// afterwards; a GCM login names none.
    ReviewHostRemoved {
        host_id: Uuid,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "credential::optional_id_text"
        )]
        credential_id: Option<CredentialId>,
        /// The open reviews this removal closes: exactly the reviews bound
        /// to the host (ADR-0144).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        closed_reviews: Vec<Uuid>,
    },
    /// A workspace's toolchain profile was bound to a `github` review host's
    /// token (ADR-0147). ADR-0149 ended these bindings: replay ignores it.
    GhTokenBound {
        binding: LegacyGhTokenBinding,
    },
    /// A workspace profile's token binding ended. Replay ignores it.
    GhTokenUnbound {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
        profile_id: Uuid,
    },
    /// A workspace selected a source control account, replacing any account
    /// of the same endpoint it selected (ADR-0149).
    SourceControlAccountSelected {
        selection: SourceControlSelection,
    },
    /// A workspace's selection of a source control account ended.
    SourceControlAccountDeselected {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        workspace_id: WorkspaceId,
        host_id: Uuid,
    },
    /// A review workspace was created for a fetched review folder
    /// (ADR-0144). It changes no setting, so the revision stays.
    ReviewWorkspaceCreated {
        review: ReviewWorkspace,
    },
    /// A review closed. From this record nothing starts or dispatches for it.
    ReviewWorkspaceClosed {
        #[serde(deserialize_with = "deserialize_workspace_id")]
        review_id: WorkspaceId,
        reason: ReviewCloseReason,
    },
    SkillAdded(SkillRecord),
    SkillRemoved {
        skill_id: Uuid,
    },
    /// A registered skill's package was replaced by a new import under the
    /// same name and purpose. Its enablement settings move to the new
    /// identifier (ADR-0168).
    SkillReplaced {
        previous_skill_id: Uuid,
        record: SkillRecord,
    },
    SkillEnablementSet {
        skill_id: Uuid,
        scope: SkillScope,
        setting: SkillSetting,
    },
    ApprovalRequested {
        request: ApprovalRequest,
    },
    ApprovalDecided {
        approval_id: Uuid,
        decision: ApprovalDecision,
        /// The operator's acknowledgement that other writers are stopped.
        /// Absent in earlier journals and for every non-`file_write` decision.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        writers_stopped: bool,
    },
    ApprovalConsumed {
        approval_id: Uuid,
    },
}

/// One persisted settings/audit event, never prompts or dedicated credential fields.
/// Native path metadata can itself contain secrets and must remain private.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AuditEntry {
    schema_version: u32,
    store_id: Uuid,
    event_id: Uuid,
    sequence: u64,
    timestamp: String,
    revision: u64,
    action: Action,
}

/// Single-writer settings authority for trusted local callers.
///
/// The lock lasts until drop. Every acknowledged mutation/check is synced. An
/// uncertain write poisons this object. It must not be held over provider I/O.
pub struct ControlStore {
    file: LockedFile,
    data_directory: DirectoryRecord,
    snapshot: ControlSnapshot,
    entries: Vec<AuditEntry>,
    bytes: usize,
    poisoned: bool,
    /// The approval journal (ADR-0140), opened at the first approval call of
    /// this hold and kept until the store is dropped.
    approvals: std::sync::OnceLock<approval::ApprovalJournal>,
    /// Serialises the first open of the approval journal, whose exclusive
    /// lock a second concurrent open through this store would find busy.
    approvals_opening: std::sync::Mutex<()>,
    /// The approval journal's bounds; tests shrink them to reach rotation.
    #[cfg(test)]
    approval_limits: approval::Limits,
    #[cfg(test)]
    fail_next_sync: bool,
    /// Fail the next container revocation's access-control change, after
    /// its request is recorded, as a real failure would.
    #[cfg(test)]
    pub(crate) fail_next_revocation: bool,
    /// Fail the next container grant's access-control change, after its
    /// request is recorded, as a real failure would.
    #[cfg(test)]
    fail_next_grant: bool,
}

/// Descriptive directory records. Only the broker's live checks can authorize I/O.
pub(crate) struct FileScope {
    pub(crate) root: DirectoryRecord,
    pub(crate) workspace: DirectoryRecord,
}

/// How long [`ControlStore::open_existing_waiting`] waits for another holder.
pub const CONTROL_BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
const CONTROL_BUSY_POLL: std::time::Duration = std::time::Duration::from_millis(20);

impl ControlStore {
    /// Get current records after configuration checks; this does not mint a permit.
    pub(crate) fn file_scope(&self, workspace_id: WorkspaceId) -> Result<FileScope, ControlError> {
        self.ensure_healthy()?;
        if let Some(folder) = self.granted_folder(workspace_id) {
            return self.folder_file_scope(folder);
        }
        if let Some(review) = self.review_workspace(workspace_id) {
            return self.review_file_scope(review);
        }
        if let Some(worktree) = self.worktree(workspace_id) {
            return self.worktree_file_scope(worktree);
        }
        let workspace = self
            .workspace(workspace_id)
            .ok_or(ControlError::UnknownWorkspace)?;
        self.check_directory_scope(&workspace.directory)?;
        self.check_broker_scope_path(&workspace.directory)?;
        let root = self
            .snapshot
            .development_root
            .as_ref()
            .ok_or(ControlError::NoRoot)?;
        Ok(FileScope {
            root: root.clone(),
            workspace: workspace.directory.clone(),
        })
    }

    /// Locate private operation audit storage without exposing it as a task target.
    pub(crate) fn file_audit_context(&self) -> Result<(std::path::PathBuf, Uuid), ControlError> {
        self.ensure_healthy()?;
        if !self.data_directory.is_current()? {
            return Err(ControlError::DirectoryChanged);
        }
        Ok((self.data_directory.live_path()?, self.snapshot.store_id))
    }

    /// Supply expected private-root identity for comparison with the actual
    /// opened handle. This metadata grants no workspace or storage authority.
    pub(crate) fn replacement_context(&self) -> Result<(DirectoryRecord, Uuid), ControlError> {
        self.file_audit_context()?;
        Ok((self.data_directory.clone(), self.snapshot.store_id))
    }

    /// The bound `.OMGCode` checkpoint folder of one workspace, if any.
    /// Identity evidence for comparison with an opened handle; never a grant.
    pub(crate) fn workspace_store(&self, workspace_id: WorkspaceId) -> Option<&DirectoryRecord> {
        self.snapshot
            .workspace_stores
            .iter()
            .find(|status| status.workspace_id == workspace_id)
            .map(|status| &status.directory)
    }

    /// Record a workspace's newly created or adopted checkpoint folder.
    ///
    /// The folder must be the workspace directory's direct `.OMGCode` child
    /// on the same volume. A workspace has at most one bound folder.
    pub(crate) fn bind_workspace_store(
        &mut self,
        workspace_id: WorkspaceId,
        directory: DirectoryRecord,
    ) -> Result<(), ControlError> {
        // The scope is a workspace, a granted folder (ADR-0118), or an open
        // review (ADR-0144); each one's checkpoint folder is the scope
        // directory's own `.OMGCode`.
        let scope_directory = match self.workspace(workspace_id) {
            Some(workspace) => workspace.directory.clone(),
            None => match self.granted_folder(workspace_id) {
                Some(folder) => folder.directory().clone(),
                None => self
                    .require_active_review(workspace_id)?
                    .directory()
                    .clone(),
            },
        };
        let expected = scope_directory
            .live_path()?
            .join(omgcode_platform::broker::RESERVED_STORE_NAME);
        // Both folders are compared as they are now, filesystem ID included,
        // so a scope whose recorded device number a reboot changed still
        // binds its own folder (ADR-0170), and the scope must itself be the
        // recorded folder.
        let scope_now = DirectoryRecord::capture(&scope_directory.live_path()?)?;
        if directory.live_path()? != expected
            || !scope_directory.same_directory(&scope_now)
            || !directory.same_volume(&scope_now)
        {
            return Err(ControlError::Invalid(
                "a checkpoint folder must be the workspace's own .OMGCode folder",
            ));
        }
        self.append(
            Action::WorkspaceStoreBound {
                workspace_id,
                directory,
            },
            self.revision(),
        )
    }

    /// Abandon a workspace's bound checkpoint folder. Nothing on disk is
    /// changed. Returns whether a folder was bound.
    pub fn forget_workspace_store(
        &mut self,
        workspace_id: WorkspaceId,
    ) -> Result<bool, ControlError> {
        if self.workspace(workspace_id).is_none()
            && self.granted_folder(workspace_id).is_none()
            && self.review_workspace(workspace_id).is_none()
        {
            return Err(ControlError::UnknownWorkspace);
        }
        if self.workspace_store(workspace_id).is_none() {
            return Ok(false);
        }
        self.append(
            Action::WorkspaceStoreForgotten { workspace_id },
            self.revision(),
        )?;
        Ok(true)
    }

    /// The control journal path inside `data_directory`. Its length changes
    /// with every recorded settings change.
    pub(crate) fn journal_path(data_directory: &Path) -> std::path::PathBuf {
        data_directory.join(FILE_NAME)
    }

    /// Open or initialize `<data_directory>/control-v1.jsonl` under an exclusive lock.
    /// Existing empty, malformed, or incomplete files cause an error without repair.
    pub fn open(data_directory: &Path) -> Result<Self, ControlError> {
        storage::create_private_directories(data_directory)?;
        match storage::open_locked_file(&data_directory.join(FILE_NAME), true) {
            Ok(file) => {
                let mut store = Self::empty(file, data_directory)?;
                store.append(Action::Created, 0)?;
                storage::sync_parent_directory(data_directory)?;
                Ok(store)
            }
            Err(StorageError::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists => {
                Self::open_existing(data_directory)?.ok_or_else(|| {
                    ControlError::Io(io::Error::new(
                        io::ErrorKind::NotFound,
                        "control journal disappeared",
                    ))
                })
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Open existing state without creating directories or files. Only absence is `None`.
    pub fn open_existing(data_directory: &Path) -> Result<Option<Self>, ControlError> {
        Ok(Self::open_existing_since(data_directory, usize::MAX)?.map(|(store, _)| store))
    }

    /// Open existing state like [`Self::open_existing`], waiting up to
    /// [`CONTROL_BUSY_WAIT`] while another holder releases the lock.
    ///
    /// Concurrent turns, a turn waiting on an approval (ADR-0063), and the
    /// approvals window each hold the store only briefly, so a short wait
    /// avoids failing an operation for contention alone. Every other error,
    /// and `Busy` after the wait, is returned as is.
    pub fn open_existing_waiting(data_directory: &Path) -> Result<Option<Self>, ControlError> {
        Self::open_existing_waiting_observed(data_directory, &mut || {})
    }

    /// Open existing state like [`Self::open_existing_waiting`], calling
    /// `on_busy` after each attempt that found the store held and before
    /// waiting to try again, so a caller can tell that it is waiting.
    pub fn open_existing_waiting_observed(
        data_directory: &Path,
        on_busy: &mut dyn FnMut(),
    ) -> Result<Option<Self>, ControlError> {
        let started = std::time::Instant::now();
        loop {
            match Self::open_existing(data_directory) {
                Err(ControlError::Busy) if started.elapsed() < CONTROL_BUSY_WAIT => {
                    on_busy();
                    std::thread::sleep(CONTROL_BUSY_POLL);
                }
                other => return other,
            }
        }
    }

    /// Open existing settings like [`Self::open_existing`], and also return
    /// the state after each event from index `from` on, oldest first.
    ///
    /// A run's watcher checks every one of these states, not only the last,
    /// so a change that withdrew its run and was undone before the watcher
    /// read the settings still stops the run (ADR-0061). The change's own
    /// event is the evidence, so nothing else has to be written.
    pub(crate) fn open_existing_since(
        data_directory: &Path,
        from: usize,
    ) -> Result<Option<(Self, Vec<ControlSnapshot>)>, ControlError> {
        let path = data_directory.join(FILE_NAME);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.is_file() => {
                return Err(ControlError::Invalid("control path is not a regular file"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(ControlError::Io(error)),
        }
        // Existing state that disappears or fails validation must not become
        // an implicit legacy-mode selection. Handle checks still follow below.
        let mut file = storage::open_locked_file(&path, false)?;
        let mut bytes = Vec::new();
        Read::by_ref(&mut *file)
            .take(u64::try_from(MAX_BYTES + 1).map_err(|_| ControlError::LimitReached)?)
            .read_to_end(&mut bytes)?;
        if bytes.is_empty() || bytes.len() > MAX_BYTES || !bytes.ends_with(b"\n") {
            return Err(ControlError::Invalid(
                "empty, oversized, or incomplete journal",
            ));
        }
        let mut store = Self::empty(file, data_directory)?;
        let mut history = Vec::new();
        let mut event_ids = HashSet::new();
        let complete = bytes
            .strip_suffix(b"\n")
            .ok_or(ControlError::Invalid("incomplete journal"))?;
        for line in complete.split(|byte| *byte == b'\n') {
            if line.is_empty() || line.len() >= MAX_EVENT_BYTES || store.entries.len() >= MAX_EVENTS
            {
                return Err(ControlError::Invalid("invalid event size or count"));
            }
            let value = storage::parse_strict_json(line)
                .map_err(|_| ControlError::Invalid("invalid or duplicate JSON keys"))?;
            let entry: AuditEntry = serde_json::from_value(value)
                .map_err(|_| ControlError::Invalid("unsupported event shape"))?;
            if !event_ids.insert(entry.event_id) {
                return Err(ControlError::Invalid("duplicate event identifier"));
            }
            if store.entries.is_empty() {
                store.snapshot.store_id = entry.store_id;
            }
            Self::apply(&mut store.snapshot, &entry, store.entries.len())?;
            if store.entries.len() >= from {
                history.push(store.snapshot.clone());
            }
            store.entries.push(entry);
        }
        store.bytes = bytes.len();
        Ok(Some((store, history)))
    }

    /// The number of recorded events. A run takes it under the control lock
    /// when it starts, and its watcher checks every state recorded after it.
    pub(crate) fn event_count(&self) -> usize {
        self.entries.len()
    }

    /// Call `check` with this store as it stood in `state`, a state that
    /// [`Self::open_existing_since`] returned, then restore the live state.
    pub(crate) fn as_of<R>(&mut self, state: ControlSnapshot, check: impl FnOnce(&Self) -> R) -> R {
        let live = std::mem::replace(&mut self.snapshot, state);
        let result = check(self);
        self.snapshot = live;
        result
    }

    /// Capture trusted storage identity before initialization or validated replay.
    fn empty(file: LockedFile, data_directory: &Path) -> Result<Self, ControlError> {
        Ok(Self {
            file,
            data_directory: DirectoryRecord::capture(data_directory)?,
            snapshot: ControlSnapshot {
                store_id: Uuid::new_v4(),
                revision: 0,
                development_root: None,
                worktree_root: None,
                workspaces: Vec::new(),
                configuration_only: true,
                container_grants: Vec::new(),
                claude_code_grants: Vec::new(),
                profiles: Vec::new(),
                package_profiles: Vec::new(),
                package_cache_roots: Vec::new(),
                granted_folders: Vec::new(),
                worktrees: Vec::new(),
                workspace_stores: Vec::new(),
                provider_profiles: Vec::new(),
                review_hosts: Vec::new(),
                review_workspaces: Vec::new(),
                source_control_selections: Vec::new(),
                active_provider: None,
                subscription_host: None,
                git_identity: None,
                skills: Vec::new(),
                skill_enablement: Vec::new(),
                legacy_approvals: Vec::new(),
                grant_revocations: BTreeMap::new(),
                model_tool_revocations: BTreeMap::new(),
                skill_enablement_changes: BTreeMap::new(),
            },
            entries: Vec::new(),
            bytes: 0,
            poisoned: false,
            approvals: std::sync::OnceLock::new(),
            approvals_opening: std::sync::Mutex::new(()),
            #[cfg(test)]
            approval_limits: approval::DEFAULT_LIMITS,
            #[cfg(test)]
            fail_next_sync: false,
            #[cfg(test)]
            fail_next_revocation: false,
            #[cfg(test)]
            fail_next_grant: false,
        })
    }

    /// The approval journal's bounds (ADR-0140).
    fn approval_limits(&self) -> approval::Limits {
        #[cfg(test)]
        {
            self.approval_limits
        }
        #[cfg(not(test))]
        {
            approval::DEFAULT_LIMITS
        }
    }

    /// Shrink the approval journal's bounds before its first use in this hold.
    #[cfg(test)]
    pub(in crate::control) fn set_approval_limits_for_test(&mut self, limits: approval::Limits) {
        self.approval_limits = limits;
    }

    /// Return saved state without granting access to its paths.
    pub fn snapshot(&self) -> ControlSnapshot {
        self.snapshot.clone()
    }
    /// Current global configuration revision. Audit-only checks do not change it.
    pub const fn revision(&self) -> u64 {
        self.snapshot.revision
    }
    /// How many `model_tools` true-to-false changes this workspace has
    /// recorded. A model-origin run compares this with the count at start so
    /// a disable followed by a re-enable still stops it.
    pub(crate) fn model_tool_revocations(&self, workspace_id: WorkspaceId) -> u64 {
        // A worktree workspace's `model_tools` is its parent's (ADR-0164).
        let owner = self.settings_owner(workspace_id);
        self.snapshot
            .model_tool_revocations
            .get(&owner)
            .copied()
            .unwrap_or(0)
    }
    /// How many enablement changes this skill has recorded in any scope. A
    /// turn compares this with the count when it loaded the skill, so a
    /// disable followed by a re-enable still withdraws it.
    pub(crate) fn skill_enablement_changes(&self, skill_id: Uuid) -> u64 {
        self.snapshot
            .skill_enablement_changes
            .get(&skill_id)
            .copied()
            .unwrap_or(0)
    }
    /// Whether the user has explicitly selected a development root.
    pub const fn has_development_root(&self) -> bool {
        self.snapshot.development_root.is_some()
    }

    /// The selected development root as display-safe text, if one is set.
    /// For people to read only; never reopen a path from it.
    pub fn development_root_display(&self) -> Option<String> {
        self.snapshot
            .development_root
            .as_ref()
            .map(DirectoryRecord::display)
    }

    /// The selected development root's recorded native path, if one is set
    /// and representable on this platform.
    ///
    /// It is the trusted selection, not a capability: a caller may use it as
    /// the starting folder of a native folder dialog, but must not open files
    /// through it or return it to a webview. Access still goes through a
    /// binding and the broker.
    pub fn development_root_path(&self) -> Option<PathBuf> {
        self.snapshot
            .development_root
            .as_ref()
            .and_then(|directory| directory.path.to_path_buf().ok())
    }

    /// One workspace's selected package cache root as display-safe text, if
    /// one is set. For people to read only; never reopen a path from it.
    pub fn package_cache_root_display(&self, workspace_id: WorkspaceId) -> Option<String> {
        self.package_cache_root(workspace_id)
            .map(DirectoryRecord::display)
    }

    /// Select the fetched-package cache directory for one workspace. It must
    /// exist, must not overlap application storage, must not overlap the
    /// development root, and must not overlap another workspace's cache root.
    pub fn set_package_cache_root(
        &mut self,
        workspace_id: WorkspaceId,
        path: &Path,
        expected_revision: u64,
    ) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        self.check_not_worktree(workspace_id)?;
        if self.workspace(workspace_id).is_none() {
            return Err(ControlError::UnknownWorkspace);
        }
        let directory = DirectoryRecord::capture(path)?;
        self.check_storage_overlap(&directory)?;
        let development = self
            .snapshot
            .development_root
            .as_ref()
            .ok_or(ControlError::NoRoot)?;
        if development.contains(&directory)? || directory.contains(development)? {
            return Err(ControlError::PackageCacheRefused(
                "the package cache root must not overlap the development root",
            ));
        }
        for existing in &self.snapshot.package_cache_roots {
            if existing.workspace_id != workspace_id
                && (existing.directory.contains(&directory)?
                    || directory.contains(&existing.directory)?)
            {
                return Err(ControlError::PackageCacheRefused(
                    "package cache roots must not overlap another workspace's root",
                ));
            }
        }
        if self.snapshot.package_cache_roots.iter().any(|existing| {
            existing.workspace_id == workspace_id && existing.directory.same_directory(&directory)
        }) {
            return Ok(());
        }
        self.refuse_foreign_cache_grant(workspace_id, &directory)?;
        if omgcode_platform::container::CONTAINER_GRANTS_SUPPORTED
            && let Some(previous) = self.package_cache_root(workspace_id).cloned()
        {
            for grant in self.cache_root_grants(workspace_id, &previous)? {
                self.revoke_container_grant(grant)?;
            }
        }
        self.append(
            Action::PackageCacheRootSet {
                workspace_id,
                directory,
            },
            self.next_revision()?,
        )?;
        Ok(())
    }

    /// Clear one workspace's package cache root. This advances the settings
    /// revision only when a root was recorded. Cached files are left in place.
    pub fn clear_package_cache_root(
        &mut self,
        workspace_id: WorkspaceId,
        expected_revision: u64,
    ) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        if self.workspace(workspace_id).is_none() {
            return Err(ControlError::UnknownWorkspace);
        }
        let Some(previous) = self.package_cache_root(workspace_id).cloned() else {
            return Ok(());
        };
        if omgcode_platform::container::CONTAINER_GRANTS_SUPPORTED {
            for grant in self.cache_root_grants(workspace_id, &previous)? {
                self.revoke_container_grant(grant)?;
            }
        }
        self.append(
            Action::PackageCacheRootCleared { workspace_id },
            self.next_revision()?,
        )?;
        Ok(())
    }

    /// Read-execute grants of this workspace that cover `root`, or the cache
    /// itself, in either direction. A cache-root transition must revoke them
    /// before the new selection takes effect.
    fn cache_root_grants(
        &self,
        workspace_id: WorkspaceId,
        root: &DirectoryRecord,
    ) -> Result<Vec<Uuid>, ControlError> {
        let mut grants = Vec::new();
        for status in self.container_grants() {
            let grant = status.grant();
            if grant.workspace_id() != workspace_id
                || grant.access() != ContainerGrantAccess::ReadExecute
            {
                continue;
            }
            let directory = grant.directory();
            if !directory.is_current()? {
                // The recorded path may have moved with the ACL still
                // attached. Include it so revocation fails closed rather
                // than silently leaving access behind.
                grants.push(grant.id());
                continue;
            }
            if directory.same_directory(root)
                || directory.contains(root)?
                || root.contains(directory)?
            {
                grants.push(grant.id());
            }
        }
        Ok(grants)
    }

    /// Refuse a root that another workspace's container can already read.
    fn refuse_foreign_cache_grant(
        &self,
        workspace_id: WorkspaceId,
        root: &DirectoryRecord,
    ) -> Result<(), ControlError> {
        for status in self.container_grants() {
            let grant = status.grant();
            if grant.workspace_id() == workspace_id
                || grant.access() != ContainerGrantAccess::ReadExecute
            {
                continue;
            }
            let directory = grant.directory();
            if !directory.is_current()? {
                // A stale record may describe a directory that was renamed
                // and still carries this container's ACL. We cannot prove
                // separation, so refuse the selection.
                return Err(ControlError::PackageCacheRefused(
                    "a foreign container grant record is stale; revoke it before selecting a cache root",
                ));
            }
            if directory.same_directory(root)
                || directory.contains(root)?
                || root.contains(directory)?
            {
                return Err(ControlError::PackageCacheRefused(
                    "another workspace's container already has access to this directory",
                ));
            }
        }
        Ok(())
    }

    /// The selected package cache root for one workspace, if any.
    pub(crate) fn package_cache_root(&self, workspace_id: WorkspaceId) -> Option<&DirectoryRecord> {
        self.snapshot
            .package_cache_roots
            .iter()
            .find(|status| status.workspace_id == workspace_id)
            .map(|status| &status.directory)
    }
    /// Iterate every registered workspace in registration order.
    ///
    /// The order is the settings journal's replay order, so it is
    /// deterministic for one store state. The registrations are descriptive
    /// settings, not capabilities; listing one grants no access.
    pub fn workspaces(&self) -> impl Iterator<Item = &WorkspaceRegistration> {
        self.snapshot.workspaces.iter()
    }

    /// Look up descriptive workspace metadata by its stable identifier.
    pub fn workspace(&self, id: WorkspaceId) -> Option<&WorkspaceRegistration> {
        self.snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.id == id)
    }

    /// Find the registration whose stable ID equals an untrusted recorded UUID.
    ///
    /// A journal's recorded workspace UUID can only select an existing
    /// registration. The returned ID and preferences come from these settings,
    /// and the lookup grants nothing.
    pub fn registered_workspace(&self, recorded: Uuid) -> Option<&WorkspaceRegistration> {
        self.snapshot
            .workspaces
            .iter()
            .find(|workspace| *workspace.id.as_uuid() == recorded)
    }

    /// Recheck a registered workspace's identity and scope without creating a binding.
    ///
    /// # Errors
    ///
    /// The workspace is gone, changed, or outside the current scope.
    pub fn validate_registered_workspace(&self, id: WorkspaceId) -> Result<(), ControlError> {
        self.ensure_healthy()?;
        self.check_registered_workspace_scope(id)
    }

    fn check_registered_workspace_scope(&self, id: WorkspaceId) -> Result<(), ControlError> {
        if let Some(review) = self.review_workspace(id) {
            return self.check_review_directory(review);
        }
        if let Some(worktree) = self.worktree(id) {
            return self.check_worktree_scope(worktree);
        }
        let workspace = self.workspace(id).ok_or(ControlError::UnknownWorkspace)?;
        self.check_directory_scope(&workspace.directory)?;
        self.check_broker_scope_path(&workspace.directory)
    }

    /// Select an existing development root outside application storage.
    /// Root changes invalidate every session binding through the global revision.
    pub fn set_development_root(
        &mut self,
        path: &Path,
        expected_revision: u64,
    ) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        let directory = DirectoryRecord::capture(path)?;
        self.check_storage_overlap(&directory)?;
        if self.snapshot.development_root.as_ref() == Some(&directory) {
            return Ok(());
        }
        if self.overlaps_claude_code_sign_in(&directory, None)? {
            return Err(ControlError::GrantRefused(
                "the development root must not overlap a Claude Code sign-in folder; remove that connection with `workspace provider-profile-remove` first",
            ));
        }
        self.append(Action::RootSet { directory }, self.next_revision()?)
    }

    /// Register an existing directory beneath the current root, or reuse its ID.
    /// Replaced paths cannot inherit the previous directory's preferences.
    pub fn register_workspace(
        &mut self,
        path: &Path,
        expected_revision: u64,
    ) -> Result<WorkspaceRegistration, ControlError> {
        self.check_revision(expected_revision)?;
        let directory = DirectoryRecord::capture(path)?;
        self.check_directory_scope(&directory)?;
        self.check_broker_scope_path(&directory)?;
        self.check_not_review_folder(&directory)?;
        for workspace in &self.snapshot.workspaces {
            if workspace.directory.same_directory(&directory) {
                if !workspace.directory.is_current()? {
                    return Err(ControlError::DirectoryChanged);
                }
                return Ok(workspace.clone());
            }
            if workspace.directory.path == directory.path {
                return Err(ControlError::DirectoryChanged);
            }
        }
        let registration = WorkspaceRegistration {
            id: WorkspaceId::fresh(),
            directory,
            permissions: PermissionSet::new_workspace(),
            web_fetch_hosts: Vec::new(),
            profiles: Vec::new(),
        };
        self.append(
            Action::WorkspaceRegistered {
                registration: registration.clone(),
            },
            self.next_revision()?,
        )?;
        Ok(registration)
    }

    /// Remove one registration and every setting that names it (ADR-0081).
    ///
    /// The event drops the workspace's preferences, its `web_fetch` host
    /// allowlist, its package cache root selection, its skill workspace overrides, and its bound checkpoint
    /// folder record. The workspace directory and its `.OMGCode` folder are
    /// never touched, and sessions recorded in the workspace stay in the
    /// journals. Approval, package-fetch, and policy records stay as history;
    /// the revision change makes every outstanding approval unusable.
    /// Registering the same folder again assigns a new identifier.
    ///
    /// Refuses while any container grant, in any state, names the workspace,
    /// so no ACL is stranded; the operator surfaces use
    /// [`Self::unregister_workspace_with_access`], which revokes them first
    /// (ADR-0107). The event also drops the workspace's profile assignments.
    /// The caller holds the settings lock, and removes the workspace's
    /// instructions file itself under the preferences lock.
    pub fn unregister_workspace(
        &mut self,
        id: WorkspaceId,
        expected_revision: u64,
    ) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        self.check_removable(id)?;
        self.append(
            Action::WorkspaceUnregistered { workspace_id: id },
            self.next_revision()?,
        )
    }

    /// Whether [`Self::unregister_workspace`] would accept this workspace,
    /// apart from the revision: it must be registered and no container grant,
    /// in any state, may name it. A caller checks this before it asks the
    /// operator to confirm.
    pub fn check_removable(&self, id: WorkspaceId) -> Result<(), ControlError> {
        if self.workspace(id).is_none() {
            return Err(ControlError::UnknownWorkspace);
        }
        if self.worktrees().any(|record| record.parent_id() == id) {
            return Err(ControlError::Worktree(WorktreeRefusal::HasWorktrees));
        }
        if self
            .snapshot
            .container_grants
            .iter()
            .any(|status| status.grant().workspace_id() == id)
        {
            return Err(ControlError::GrantRefused(
                "the workspace has a container grant; revoke it before unregistering",
            ));
        }
        Ok(())
    }

    /// Change preferences with an explicit compare-and-set revision.
    pub fn set_permissions(
        &mut self,
        id: WorkspaceId,
        permissions: PermissionSet,
        expected_revision: u64,
    ) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        self.check_not_worktree(id)?;
        let workspace = self.workspace(id).ok_or(ControlError::UnknownWorkspace)?;
        if workspace.permissions == permissions {
            return Ok(());
        }
        self.append(
            Action::PermissionsChanged {
                workspace_id: id,
                permissions,
            },
            self.next_revision()?,
        )
    }

    /// Return at most 100 most recent audit records, in original order.
    pub fn audit(&self, limit: usize) -> Result<Vec<AuditEntry>, ControlError> {
        if !(1..=100).contains(&limit) {
            return Err(ControlError::Invalid("audit limit must be 1 through 100"));
        }
        Ok(self
            .entries
            .iter()
            .skip(self.entries.len().saturating_sub(limit))
            .cloned()
            .collect())
    }

    /// Create a process-local 15-minute binding after current directory checks.
    /// The caller must supply a trusted session selection, not a journal grant.
    pub fn bind_session(
        &self,
        session_id: Uuid,
        id: WorkspaceId,
    ) -> Result<SessionBinding, ControlError> {
        self.ensure_healthy()?;
        if !valid_uuid(session_id) {
            return Err(ControlError::Invalid("session ID must be version 4"));
        }
        self.check_registered_workspace_scope(id)?;
        Ok(SessionBinding::new(
            self.snapshot.store_id,
            session_id,
            id,
            self.revision(),
        ))
    }

    /// Audit a configuration-only result before returning it. Execution is always denied.
    pub fn evaluate(
        &mut self,
        binding: &SessionBinding,
        request: &PolicyRequest,
    ) -> Result<PolicyDecision, ControlError> {
        let decision = self.check_file_policy(binding, request)?;
        // The decision was made for the scope's owner (ADR-0118, ADR-0144), so
        // that is the target the audit records.
        let (scoped, _) = self.scope_request(request, binding.workspace_id());
        self.append(
            Action::PolicyChecked {
                binding_store_id: binding.store_id(),
                binding_session_id: binding.session_id(),
                request_session_id: request.session_id,
                binding_workspace_id: binding.workspace_id(),
                target_workspace_id: scoped.workspace_id,
                binding_revision: binding.revision(),
                operation: request.operation,
                reason: decision.reason(),
            },
            self.revision(),
        )?;
        Ok(decision)
    }

    /// Check current preferences without consuming settings-journal capacity.
    ///
    /// Only the broker uses this operational check. It still needs native scope
    /// verification and a separate durable operation intent before target I/O.
    /// The public diagnostic `evaluate` command continues to append its audit.
    pub(crate) fn check_file_policy(
        &self,
        binding: &SessionBinding,
        request: &PolicyRequest,
    ) -> Result<PolicyDecision, ControlError> {
        self.ensure_healthy()?;
        if !valid_uuid(request.session_id) {
            return Err(ControlError::Invalid("session ID must be version 4"));
        }
        // A granted folder's scope is judged by its owning workspace's
        // preferences, with the operations the folder lacks denied (ADR-0118).
        let scope = request.workspace_id;
        let (request, permissions) = self.scope_request(request, binding.workspace_id());
        let permissions = permissions.filter(|_| self.check_scope_directory(scope).is_ok());
        let decision = policy::evaluate(
            self.snapshot.store_id,
            self.revision(),
            permissions,
            binding,
            &request,
        );
        // A full settings log must not leave usable file authority that the
        // operator cannot revoke. Keep a conservative bounded permission-event
        // budget available before admitting target I/O; actual changes still
        // pass the ordinary exact append preflight.
        if decision.configured_allowed() && !self.permission_change_fits() {
            return Err(ControlError::LimitReached);
        }
        Ok(decision)
    }

    /// Whether a permission-narrowing event still fits beside the reserves
    /// `append` keeps for outstanding grants and registered skills.
    fn permission_change_fits(&self) -> bool {
        let (grant_events, grant_bytes) = Self::grant_reserve(&self.snapshot);
        let skill_events = self.snapshot.skills.len();
        let skill_bytes = skill_events.saturating_mul(SKILL_REMOVAL_RESERVE_BYTES);
        let (host_events, host_bytes) = review_host::removal_reserve(&self.snapshot);
        let (review_events, review_bytes) = review_workspace::closing_reserve(&self.snapshot);
        let (binding_events, binding_bytes) = source_control::deselect_reserve(&self.snapshot);
        let events = self
            .entries
            .len()
            .checked_add(1)
            .and_then(|count| count.checked_add(grant_events))
            .and_then(|count| count.checked_add(skill_events))
            .and_then(|count| count.checked_add(host_events))
            .and_then(|count| count.checked_add(review_events))
            .and_then(|count| count.checked_add(binding_events));
        let bytes = self
            .bytes
            .checked_add(PERMISSION_EVENT_RESERVE_BYTES)
            .and_then(|size| size.checked_add(grant_bytes))
            .and_then(|size| size.checked_add(skill_bytes))
            .and_then(|size| size.checked_add(host_bytes))
            .and_then(|size| size.checked_add(review_bytes))
            .and_then(|size| size.checked_add(binding_bytes));
        events.is_some_and(|count| count <= MAX_EVENTS)
            && bytes.is_some_and(|size| size <= MAX_BYTES)
    }

    /// Validate an explicitly selected archive directory outside development data.
    /// The caller holds this control writer until archival and directory sync end.
    pub(crate) fn file_archive_directory(
        &self,
        path: &Path,
    ) -> Result<std::path::PathBuf, ControlError> {
        self.file_audit_context()?;
        let directory = DirectoryRecord::capture(path)?;
        if self.data_directory.contains(&directory)? || directory.contains(&self.data_directory)? {
            return Err(ControlError::StorageOverlap);
        }
        if let Some(root) = &self.snapshot.development_root {
            if !root.is_current()? {
                return Err(ControlError::DirectoryChanged);
            }
            if root.contains(&directory)? || directory.contains(root)? {
                return Err(ControlError::StorageOverlap);
            }
        }
        directory.live_path().map_err(ControlError::Io)
    }

    /// Reject a scope the broker cannot traverse before it is registered or bound.
    fn check_broker_scope_path(&self, directory: &DirectoryRecord) -> Result<(), ControlError> {
        let root = self
            .snapshot
            .development_root
            .as_ref()
            .ok_or(ControlError::NoRoot)?;
        let root_path = root.live_path()?;
        let workspace_path = directory.live_path()?;
        let relative = workspace_path.strip_prefix(&root_path).map_err(|_| {
            ControlError::WorkspacePath(io::Error::new(
                io::ErrorKind::InvalidInput,
                "workspace name cannot be derived beneath root",
            ))
        })?;
        omgcode_platform::broker::RelativePath::new(relative)
            .map(|_| ())
            .map_err(ControlError::WorkspacePath)
    }

    /// Require a current storage record before interpreting negative ancestry checks.
    fn check_storage_overlap(&self, directory: &DirectoryRecord) -> Result<(), ControlError> {
        if !self.data_directory.is_current()? {
            return Err(ControlError::DirectoryChanged);
        }
        if directory.contains(&self.data_directory)? || self.data_directory.contains(directory)? {
            return Err(ControlError::StorageOverlap);
        }
        Ok(())
    }

    /// Recheck storage separation and current root membership without granting I/O.
    fn check_directory_scope(&self, directory: &DirectoryRecord) -> Result<(), ControlError> {
        let root = self
            .snapshot
            .development_root
            .as_ref()
            .ok_or(ControlError::NoRoot)?;
        self.check_storage_overlap(root)?;
        if !directory.is_current()? || !root.contains(directory)? {
            return Err(ControlError::DirectoryChanged);
        }
        Ok(())
    }

    /// Prevent any further mutation or binding after an uncertain journal append.
    fn ensure_healthy(&self) -> Result<(), ControlError> {
        if self.poisoned {
            Err(ControlError::Poisoned)
        } else {
            Ok(())
        }
    }
    /// Reject stale trusted settings commands before filesystem checks or writes.
    fn check_revision(&self, expected: u64) -> Result<(), ControlError> {
        self.ensure_healthy()?;
        if expected != self.revision() {
            return Err(ControlError::Conflict {
                expected,
                actual: self.revision(),
            });
        }
        Ok(())
    }
    /// Reserve a new configuration revision without allowing counter wraparound.
    fn next_revision(&self) -> Result<u64, ControlError> {
        self.revision()
            .checked_add(1)
            .ok_or(ControlError::LimitReached)
    }

    /// Preflight the complete next state, then publish it only after durable append.
    fn append(&mut self, action: Action, revision: u64) -> Result<(), ControlError> {
        self.ensure_healthy()?;
        if self.entries.len() >= MAX_EVENTS {
            return Err(ControlError::LimitReached);
        }
        let entry = AuditEntry {
            schema_version: 1,
            store_id: self.snapshot.store_id,
            event_id: Uuid::new_v4(),
            sequence: u64::try_from(self.entries.len()).map_err(|_| ControlError::LimitReached)?,
            timestamp: OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|_| ControlError::Invalid("clock cannot be encoded"))?,
            revision,
            action,
        };
        let mut next = self.snapshot.clone();
        Self::apply(&mut next, &entry, self.entries.len())?;
        let mut encoded = serde_json::to_vec(&entry)
            .map_err(|_| ControlError::Invalid("event cannot be encoded"))?;
        encoded.push(b'\n');
        let bytes = self
            .bytes
            .checked_add(encoded.len())
            .ok_or(ControlError::LimitReached)?;
        if encoded.len() > MAX_EVENT_BYTES || bytes > MAX_BYTES {
            return Err(ControlError::LimitReached);
        }
        // Keep room for every outstanding grant to reach a confirmed
        // revocation, so a full journal never strands container access. Grant
        // actions may use that reserve.
        let (grant_events, grant_bytes) = if container::uses_grant_reserve(&entry.action) {
            (0, 0)
        } else {
            Self::grant_reserve(&next)
        };
        // Keep room to remove every skill the next state registers, so a full
        // journal never leaves a skill that cannot be withdrawn. A removal
        // drops its own skill from `next` and so uses its reserved slot.
        let skill_events = next.skills.len();
        let skill_bytes = skill_events.saturating_mul(SKILL_REMOVAL_RESERVE_BYTES);
        // The same holds for review hosts: a removal drops its own host from
        // `next`, so it uses the slot that host reserved.
        let (host_events, host_bytes) = review_host::removal_reserve(&next);
        // And for open reviews: a closing drops its own review from the open
        // count, so it uses the slot that review reserved.
        let (review_events, review_bytes) = review_workspace::closing_reserve(&next);
        // And for source control selections: a deselection drops its own
        // selection from `next`, so it uses the slot it reserved (ADR-0149).
        let (binding_events, binding_bytes) = source_control::deselect_reserve(&next);
        let events_after = self
            .entries
            .len()
            .checked_add(1)
            .and_then(|count| count.checked_add(grant_events))
            .and_then(|count| count.checked_add(skill_events))
            .and_then(|count| count.checked_add(host_events))
            .and_then(|count| count.checked_add(review_events))
            .and_then(|count| count.checked_add(binding_events));
        let bytes_after = bytes
            .checked_add(grant_bytes)
            .and_then(|size| size.checked_add(skill_bytes))
            .and_then(|size| size.checked_add(host_bytes))
            .and_then(|size| size.checked_add(review_bytes))
            .and_then(|size| size.checked_add(binding_bytes));
        if events_after.is_none_or(|count| count > MAX_EVENTS)
            || bytes_after.is_none_or(|size| size > MAX_BYTES)
        {
            return Err(ControlError::LimitReached);
        }
        let result = self
            .file
            .seek(SeekFrom::End(0))
            .and_then(|_| self.file.write_all(&encoded))
            .and_then(|()| self.sync());
        if let Err(error) = result {
            self.poisoned = true;
            return Err(ControlError::Io(error));
        }
        self.snapshot = next;
        self.entries.push(entry);
        self.bytes = bytes;
        Ok(())
    }

    /// Sync appended bytes; tests can model failure after a successful write.
    fn sync(&self) -> io::Result<()> {
        #[cfg(test)]
        if self.fail_next_sync {
            return Err(io::Error::other("injected control sync failure"));
        }
        self.file.sync_all()
    }

    /// Validate one delta against the preceding state, for replay and append preflight.
    /// Filesystem observations and expired bindings are never restored from this log.
    fn apply(
        state: &mut ControlSnapshot,
        entry: &AuditEntry,
        count: usize,
    ) -> Result<(), ControlError> {
        let timestamp = OffsetDateTime::parse(&entry.timestamp, &Rfc3339)
            .map_err(|_| ControlError::Invalid("invalid timestamp"))?;
        if entry.schema_version != 1
            || !valid_uuid(entry.store_id)
            || !valid_uuid(entry.event_id)
            || entry.store_id != state.store_id
            || entry.sequence != u64::try_from(count).map_err(|_| ControlError::LimitReached)?
            || timestamp.offset() != UtcOffset::UTC
        {
            return Err(ControlError::Invalid("invalid envelope or sequence"));
        }
        // Grant outcomes and revocations remove or confirm authority that a
        // revisioned request already recorded, so they keep the revision.
        let configuration_change = !matches!(
            entry.action,
            Action::Created
                | Action::PolicyChecked { .. }
                | Action::ContainerGrantApplied { .. }
                | Action::ContainerRevokeRequested { .. }
                | Action::ContainerGrantRevoked { .. }
                | Action::ClaudeCodeGrantApplied { .. }
                | Action::ClaudeCodeRevokeRequested { .. }
                | Action::ClaudeCodeGrantRevoked { .. }
                | Action::PackageFetchStarted { .. }
                | Action::PackageFetchFinished { .. }
                | Action::ApprovalRequested { .. }
                | Action::ApprovalDecided { .. }
                | Action::ApprovalConsumed { .. }
                | Action::WorkspaceStoreBound { .. }
                | Action::WorkspaceStoreForgotten { .. }
                | Action::ReviewWorkspaceCreated { .. }
                | Action::ReviewWorkspaceClosed { .. }
        );
        let revision = if configuration_change {
            state
                .revision
                .checked_add(1)
                .ok_or(ControlError::LimitReached)?
        } else {
            state.revision
        };
        if entry.revision != revision || (count == 0) != matches!(entry.action, Action::Created) {
            return Err(ControlError::Invalid("invalid revision or initial event"));
        }
        worktree::refuse_child_target(state, &entry.action)?;
        match &entry.action {
            Action::Created => {}
            Action::RootSet { directory } => {
                if !directory.validate_shape() {
                    return Err(ControlError::Invalid("invalid root directory"));
                }
                state.development_root = Some(directory.clone());
            }
            Action::WorktreeRootSet { .. }
            | Action::WorktreeRootCleared
            | Action::WorktreeRegistered { .. } => worktree::apply(state, &entry.action)?,
            Action::WorkspaceRegistered { registration } => {
                // Earlier builds recorded the conservative default (before
                // ADR-0119), ADR-0119's initial set, or ADR-0129's here.
                if state.development_root.is_none()
                    || state.workspaces.len() >= MAX_WORKSPACES
                    || !registration.directory.validate_shape()
                    || (registration.permissions != PermissionSet::new_workspace()
                        && registration.permissions != PermissionSet::new_workspace_0129()
                        && registration.permissions != PermissionSet::new_workspace_0119()
                        && registration.permissions != PermissionSet::default())
                    || state.workspaces.iter().any(|existing| {
                        existing.id == registration.id
                            || existing.directory.path == registration.directory.path
                            || existing.directory.same_directory(&registration.directory)
                    })
                {
                    return Err(ControlError::Invalid(
                        "invalid or duplicate workspace registration",
                    ));
                }
                state.workspaces.push(registration.clone());
            }
            Action::WorkspaceUnregistered { workspace_id } => {
                let index = state
                    .workspaces
                    .iter()
                    .position(|workspace| workspace.id == *workspace_id)
                    .ok_or(ControlError::Invalid("unregistering an unknown workspace"))?;
                if state
                    .container_grants
                    .iter()
                    .any(|status| status.grant().workspace_id() == *workspace_id)
                {
                    return Err(ControlError::Invalid(
                        "unregistering a workspace that has a container grant",
                    ));
                }
                worktree::unregister(state, *workspace_id)?;
                state.workspaces.remove(index);
                state
                    .package_cache_roots
                    .retain(|status| status.workspace_id != *workspace_id);
                // The workspace's granted folders go with it, and so do their
                // checkpoint records (ADR-0118). The folders stay on disk.
                let folder_scopes: Vec<WorkspaceId> = state
                    .granted_folders
                    .iter()
                    .filter(|grant| grant.workspace_id() == *workspace_id)
                    .map(GrantedFolder::id)
                    .collect();
                state.workspace_stores.retain(|status| {
                    status.workspace_id != *workspace_id
                        && !folder_scopes.contains(&status.workspace_id)
                });
                state
                    .granted_folders
                    .retain(|grant| grant.workspace_id() != *workspace_id);
                state.grant_revocations.remove(workspace_id);
                state.model_tool_revocations.remove(workspace_id);
                skill::drop_workspace_overrides(state, *workspace_id);
            }
            Action::PermissionsChanged {
                workspace_id,
                permissions,
            } => {
                let workspace = state
                    .workspaces
                    .iter_mut()
                    .find(|workspace| workspace.id == *workspace_id)
                    .ok_or(ControlError::Invalid("unknown permission workspace"))?;
                if workspace.permissions.model_tools && !permissions.model_tools {
                    *state
                        .model_tool_revocations
                        .entry(*workspace_id)
                        .or_default() += 1;
                }
                workspace.permissions = *permissions;
            }
            Action::PolicyChecked {
                binding_store_id,
                binding_session_id,
                request_session_id,
                binding_workspace_id,
                target_workspace_id,
                binding_revision,
                operation,
                reason,
            } => {
                if !valid_uuid(*binding_store_id)
                    || !valid_uuid(*binding_session_id)
                    || !valid_uuid(*request_session_id)
                {
                    return Err(ControlError::Invalid("invalid audit identifiers"));
                }
                // Only enabled results assert a positive policy fact. Expiry and
                // filesystem availability cannot be reconstructed during replay.
                if *reason == DecisionReason::Enabled
                    && (*binding_store_id != state.store_id
                        || binding_session_id != request_session_id
                        || binding_workspace_id != target_workspace_id
                        || *binding_revision != state.revision
                        || !(state.workspaces.iter().any(|workspace| {
                            workspace.id == *target_workspace_id
                                && workspace.permissions.allows(*operation)
                        }) || state.review_workspaces.iter().any(|review| {
                            review.id() == *target_workspace_id
                                && review.is_active()
                                && PermissionSet::review_workspace().allows(*operation)
                        })))
                {
                    return Err(ControlError::Invalid("inconsistent enabled policy audit"));
                }
            }
            Action::ContainerGrantRequested { .. }
            | Action::ContainerGrantApplied { .. }
            | Action::ContainerRevokeRequested { .. }
            | Action::ContainerGrantRevoked { .. } => container::apply(state, &entry.action)?,
            Action::ClaudeCodeGrantRequested { .. }
            | Action::ClaudeCodeGrantApplied { .. }
            | Action::ClaudeCodeRevokeRequested { .. }
            | Action::ClaudeCodeGrantRevoked { .. } => claude_code::apply(state, &entry.action)?,
            Action::ProfileAdded { .. } | Action::ProfileRemoved { .. } => {
                profile::apply(state, &entry.action, revision)?;
            }
            Action::ProfileAssigned { .. } | Action::ProfileUnassigned { .. } => {
                assignment::apply(state, &entry.action)?;
            }
            Action::WebFetchHostAdded { .. } | Action::WebFetchHostRemoved { .. } => {
                web_hosts::apply(state, &entry.action)?;
            }
            Action::PackageProfileAdded { .. }
            | Action::PackageProfileRemoved { .. }
            | Action::PackageCredentialBound { .. }
            | Action::PackageCredentialRemoved { .. }
            | Action::PackageFetchStarted { .. }
            | Action::PackageFetchFinished { .. } => {
                package::apply(state, &entry.action, revision)?;
            }
            Action::PackageCacheRootSet {
                workspace_id,
                directory,
            } => {
                if !directory.validate_shape()
                    || !state
                        .workspaces
                        .iter()
                        .any(|workspace| workspace.id == *workspace_id)
                {
                    return Err(ControlError::Invalid("invalid package cache root"));
                }
                if let Some(existing) = state
                    .package_cache_roots
                    .iter_mut()
                    .find(|status| status.workspace_id == *workspace_id)
                {
                    existing.directory = directory.clone();
                    existing.revision = revision;
                } else {
                    state.package_cache_roots.push(PackageCacheRootStatus {
                        workspace_id: *workspace_id,
                        directory: directory.clone(),
                        revision,
                    });
                }
            }
            Action::PackageCacheRootCleared { workspace_id } => {
                let index = state
                    .package_cache_roots
                    .iter()
                    .position(|status| status.workspace_id == *workspace_id)
                    .ok_or(ControlError::Invalid(
                        "clearing an unknown package cache root",
                    ))?;
                state.package_cache_roots.remove(index);
            }
            Action::WorkspaceStoreBound {
                workspace_id,
                directory,
            } => {
                if !directory.validate_shape()
                    || !(state
                        .workspaces
                        .iter()
                        .any(|workspace| workspace.id == *workspace_id)
                        || state
                            .granted_folders
                            .iter()
                            .any(|folder| folder.id() == *workspace_id)
                        || state
                            .review_workspaces
                            .iter()
                            .any(|review| review.id() == *workspace_id && review.is_active()))
                    || state
                        .workspace_stores
                        .iter()
                        .any(|status| status.workspace_id == *workspace_id)
                {
                    return Err(ControlError::Invalid("invalid workspace checkpoint store"));
                }
                state.workspace_stores.push(WorkspaceStoreStatus {
                    workspace_id: *workspace_id,
                    directory: directory.clone(),
                });
            }
            Action::WorkspaceStoreForgotten { workspace_id } => {
                let index = state
                    .workspace_stores
                    .iter()
                    .position(|status| status.workspace_id == *workspace_id)
                    .ok_or(ControlError::Invalid(
                        "forgetting an unknown workspace checkpoint store",
                    ))?;
                state.workspace_stores.remove(index);
            }
            Action::GrantedFolderAdded { .. }
            | Action::GrantedFolderAccessChanged { .. }
            | Action::GrantedFolderRemoved { .. } => folders::apply(state, &entry.action)?,
            Action::ProviderProfileAdded { .. }
            | Action::ProviderProfileRemoved { .. }
            | Action::ActiveProviderSelected { .. } => {
                provider::apply(state, &entry.action, revision)?;
            }
            Action::GitIdentitySet { .. } | Action::GitIdentityCleared => {
                git_identity::apply(state, &entry.action)?;
            }
            Action::ProviderCredentialBound { .. } | Action::ProviderCredentialRemoved { .. } => {
                credential::apply(state, &entry.action)?;
            }
            Action::ProviderSubscriptionBound { .. } => {
                subscription::apply(state, &entry.action)?;
            }
            Action::ReviewHostAdded { .. }
            | Action::ReviewHostTokenBound { .. }
            | Action::ReviewHostRemoved { .. } => review_host::apply(state, &entry.action)?,
            Action::ReviewWorkspaceCreated { .. } | Action::ReviewWorkspaceClosed { .. } => {
                review_workspace::apply(state, &entry.action)?;
            }
            Action::GhTokenBound { .. }
            | Action::GhTokenUnbound { .. }
            | Action::SourceControlAccountSelected { .. }
            | Action::SourceControlAccountDeselected { .. } => {
                source_control::apply(state, &entry.action)?;
            }
            Action::SkillAdded(_) | Action::SkillRemoved { .. } | Action::SkillReplaced { .. } => {
                skill::apply(state, &entry.action)?;
            }
            Action::SkillEnablementSet { skill_id, .. } => {
                skill::apply(state, &entry.action)?;
                let changes = state.skill_enablement_changes.entry(*skill_id).or_insert(0);
                *changes = changes.saturating_add(1);
            }
            Action::ApprovalRequested { .. }
            | Action::ApprovalDecided { .. }
            | Action::ApprovalConsumed { .. } => {
                approval::apply_legacy(state, &entry.action, revision)?;
            }
        }
        // A selection ends with its workspace or account (ADR-0149),
        // whichever event ended it.
        source_control::prune(state);
        // A worktree workspace's permissions, hosts, and profiles are copies
        // of its parent's, derived again after every event (ADR-0164).
        worktree::sync_children(state);
        state.revision = revision;
        Ok(())
    }
}

/// Restrict store, event, and session metadata to non-nil version 4 identifiers.
fn valid_uuid(value: Uuid) -> bool {
    !value.is_nil() && value.get_version() == Some(Version::Random)
}

#[cfg(test)]
mod skill_reserve_tests;

#[cfg(test)]
mod unregister_tests;
#[cfg(test)]
mod worktree_tests;

#[cfg(test)]
mod folders_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};

    /// Read through the owner because Windows rejects reads from a second handle.
    fn persisted_bytes(store: &mut ControlStore) -> Vec<u8> {
        store
            .file
            .seek(SeekFrom::Start(0))
            .expect("seek owned handle");
        let mut bytes = Vec::new();
        store
            .file
            .read_to_end(&mut bytes)
            .expect("read owned handle");
        bytes
    }

    /// A waiting open reports each attempt that found the store held, and
    /// opens it once the holder lets it go.
    #[test]
    fn a_waiting_open_reports_each_busy_attempt() {
        let directory = tempfile::tempdir().expect("private temporary directory");
        let data = directory.path().join("data");
        let mut held = Some(ControlStore::open(&data).expect("control store"));
        let mut busy = 0;
        let opened = ControlStore::open_existing_waiting_observed(&data, &mut || {
            busy += 1;
            held = None;
        })
        .expect("open")
        .expect("existing store");
        assert_eq!(busy, 1);
        assert!(held.is_none());
        drop(opened);
        let mut quiet = 0;
        ControlStore::open_existing_waiting_observed(&data, &mut || quiet += 1)
            .expect("open")
            .expect("existing store");
        assert_eq!(quiet, 0);
    }

    /// A checkpoint folder binds to a workspace whose recorded device number
    /// a reboot changed, while a folder outside the workspace is still
    /// refused (ADR-0170).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_checkpoint_folder_binds_after_the_workspace_device_number_changed() {
        let directory = tempfile::tempdir().expect("private temporary directory");
        let data = directory.path().join("data");
        let root = directory.path().join("projects");
        let path = root.join("work");
        fs::create_dir_all(&path).expect("workspace");
        let mut store = ControlStore::open(&data).expect("control store");
        store.set_development_root(&root, 0).expect("root");
        let id = store.register_workspace(&path, 1).expect("workspace").id();
        let recorded = &mut store.snapshot.workspaces[0].directory;
        recorded.volume = recorded.volume.wrapping_add(1);
        let other = directory
            .path()
            .join(omgcode_platform::broker::RESERVED_STORE_NAME);
        fs::create_dir(&other).expect("other folder");
        assert!(matches!(
            store.bind_workspace_store(id, DirectoryRecord::capture(&other).expect("other")),
            Err(ControlError::Invalid(_))
        ));
        let stored = path.join(omgcode_platform::broker::RESERVED_STORE_NAME);
        fs::create_dir(&stored).expect("checkpoint folder");

        store
            .bind_workspace_store(id, DirectoryRecord::capture(&stored).expect("record"))
            .expect("bound");
    }

    /// Exhausted settings cannot leave operational authority that cannot be revoked.
    #[test]
    fn operational_checks_refuse_when_settings_have_no_permission_change_capacity() {
        let directory = tempfile::tempdir().expect("private temporary directory");
        let data = directory.path().join("data");
        let root = directory.path().join("projects");
        fs::create_dir(&root).expect("development root");
        let mut store = ControlStore::open(&data).expect("control store");
        store.set_development_root(&root, 0).expect("root");
        let workspace = store.register_workspace(&root, 1).expect("workspace");
        let session_id = Uuid::new_v4();
        let binding = store
            .bind_session(session_id, workspace.id())
            .expect("binding");
        let request = PolicyRequest {
            session_id,
            workspace_id: workspace.id(),
            operation: Operation::Read,
        };
        assert!(
            store
                .check_file_policy(&binding, &request)
                .expect("healthy policy")
                .configured_allowed()
        );
        let bytes = store.bytes;
        store.bytes = MAX_BYTES - 1;
        assert!(matches!(
            store.check_file_policy(&binding, &request),
            Err(ControlError::LimitReached)
        ));
        store.bytes = bytes;
        let initial = store.entries[0].clone();
        store.entries.resize(MAX_EVENTS, initial);
        assert!(matches!(
            store.check_file_policy(&binding, &request),
            Err(ControlError::LimitReached)
        ));
    }

    /// A cache-root change must find grants that covered the old root and
    /// refuse a new root another workspace can already read.
    #[test]
    fn cache_root_changes_select_covering_grants_and_refuse_foreign_access() {
        let directory = tempfile::tempdir().expect("private temporary directory");
        let data = directory.path().join("data");
        let root = directory.path().join("projects");
        fs::create_dir_all(root.join("first")).expect("development root");
        fs::create_dir_all(root.join("second")).expect("development root");
        let mut store = ControlStore::open(&data).expect("control store");
        store.set_development_root(&root, 0).expect("root");
        let first = store
            .register_workspace(&root.join("first"), 1)
            .expect("first workspace")
            .id();
        let second = store
            .register_workspace(&root.join("second"), store.revision())
            .expect("second workspace")
            .id();
        let cache = directory.path().join("cache");
        fs::create_dir(&cache).expect("cache root");
        let nested = cache.join("nested");
        fs::create_dir(&nested).expect("nested cache root");
        let foreign = store.test_record_grant(second, &cache, ContainerGrantAccess::ReadExecute);
        let nested_record = DirectoryRecord::capture(&nested).expect("nested record");
        assert!(matches!(
            store.refuse_foreign_cache_grant(first, &nested_record),
            Err(ControlError::PackageCacheRefused(_))
        ));
        let own = store.test_record_grant(first, &cache, ContainerGrantAccess::ReadExecute);
        let grants = store
            .cache_root_grants(first, &nested_record)
            .expect("covering grants");
        assert!(grants.contains(&own), "{grants:?}");
        assert!(!grants.contains(&foreign), "{grants:?}");
    }

    /// A renamed directory keeps its ACL, so a stale foreign grant cannot
    /// prove separation and must refuse the selection.
    #[test]
    fn a_stale_foreign_grant_refuses_a_cache_root_selection() {
        let directory = tempfile::tempdir().expect("private temporary directory");
        let data = directory.path().join("data");
        let root = directory.path().join("projects");
        fs::create_dir_all(root.join("first")).expect("development root");
        fs::create_dir_all(root.join("second")).expect("development root");
        let mut store = ControlStore::open(&data).expect("control store");
        store.set_development_root(&root, 0).expect("root");
        let first = store
            .register_workspace(&root.join("first"), 1)
            .expect("first workspace")
            .id();
        let second = store
            .register_workspace(&root.join("second"), store.revision())
            .expect("second workspace")
            .id();
        let cache = directory.path().join("cache");
        fs::create_dir(&cache).expect("cache root");
        let own = store.test_record_grant(first, &cache, ContainerGrantAccess::ReadExecute);
        let _foreign = store.test_record_grant(second, &cache, ContainerGrantAccess::ReadExecute);
        let moved = directory.path().join("moved-cache");
        fs::rename(&cache, &moved).expect("move granted cache");
        let selected = moved.join("selected");
        fs::create_dir(&selected).expect("selected root");
        let selected_record = DirectoryRecord::capture(&selected).expect("selected record");
        assert!(matches!(
            store.refuse_foreign_cache_grant(first, &selected_record),
            Err(ControlError::PackageCacheRefused(_))
        ));
        let grants = store
            .cache_root_grants(first, &selected_record)
            .expect("covering grants");
        assert!(
            grants.contains(&own),
            "a stale owner grant must be revoked: {grants:?}"
        );
    }

    /// A failed write must leave acknowledged state unchanged and disable the writer.
    #[test]
    fn write_failure_preserves_state_and_poisons_future_settings() {
        let directory = tempfile::tempdir().expect("private temporary directory");
        let data = directory.path().join("data");
        let root = directory.path().join("projects");
        fs::create_dir(&root).expect("development root");
        let mut store = ControlStore::open(&data).expect("control store");
        let before = persisted_bytes(&mut store);
        *store.file = File::open(data.join(FILE_NAME)).expect("read-only fault handle");

        assert!(matches!(
            store.set_development_root(&root, 0),
            Err(ControlError::Io(_))
        ));
        assert_eq!(store.revision(), 0);
        assert!(!store.has_development_root());
        assert_eq!(
            fs::read(data.join(FILE_NAME)).expect("unchanged bytes"),
            before
        );
        assert!(matches!(
            store.set_development_root(&root, 0),
            Err(ControlError::Poisoned)
        ));
    }

    /// Bytes can reach disk before sync fails, but no unaudited result may escape.
    #[test]
    fn failed_audit_sync_returns_no_decision_and_poisons_writer() {
        let directory = tempfile::tempdir().expect("private temporary directory");
        let data = directory.path().join("data");
        let root = directory.path().join("projects");
        fs::create_dir(&root).expect("development root");
        let mut store = ControlStore::open(&data).expect("control store");
        store.set_development_root(&root, 0).expect("root setting");
        let workspace = store.register_workspace(&root, 1).expect("workspace");
        let session = Uuid::new_v4();
        let binding = store
            .bind_session(session, workspace.id())
            .expect("live binding");
        let request = PolicyRequest {
            session_id: session,
            workspace_id: workspace.id(),
            operation: Operation::Read,
        };
        let before_bytes = store.file.metadata().expect("file metadata").len();
        let before_audit = store.audit(100).expect("audit").len();
        store.fail_next_sync = true;

        assert!(matches!(
            store.evaluate(&binding, &request),
            Err(ControlError::Io(_))
        ));
        assert!(store.file.metadata().expect("metadata after write").len() > before_bytes);
        assert_eq!(store.revision(), 2);
        assert_eq!(
            store.audit(100).expect("unacknowledged event absent").len(),
            before_audit
        );
        assert!(matches!(
            store.evaluate(&binding, &request),
            Err(ControlError::Poisoned)
        ));
        assert!(matches!(
            store.bind_session(session, workspace.id()),
            Err(ControlError::Poisoned)
        ));
    }

    /// Replay must reject tampered envelopes without repairing the original bytes.
    #[test]
    fn replay_rejects_sequence_revision_and_duplicate_event_ids_without_changes() {
        for corruption in ["sequence", "revision", "event_id", "store_id", "timestamp"] {
            let directory = tempfile::tempdir().expect("private temporary directory");
            let data = directory.path().join("data");
            let root = directory.path().join("root");
            fs::create_dir(&root).expect("root");
            let mut store = ControlStore::open(&data).expect("store");
            store.set_development_root(&root, 0).expect("root setting");
            let mut entries = store.entries.clone();
            drop(store);
            let first_id = entries.first().expect("created event").event_id;
            let second = entries.get_mut(1).expect("root event");
            match corruption {
                "sequence" => second.sequence = 4,
                "revision" => second.revision = 0,
                "event_id" => second.event_id = first_id,
                "store_id" => second.store_id = Uuid::new_v4(),
                "timestamp" => second.timestamp = "invalid".into(),
                _ => panic!("fixed test case"),
            }
            let mut bytes = Vec::new();
            for entry in entries {
                bytes.extend(serde_json::to_vec(&entry).expect("event JSON"));
                bytes.push(b'\n');
            }
            fs::write(data.join(FILE_NAME), &bytes).expect("corrupted fixture");
            assert!(ControlStore::open(&data).is_err(), "{corruption}");
            assert_eq!(
                fs::read(data.join(FILE_NAME)).expect("fixture preserved"),
                bytes
            );
        }
    }

    /// Replay returns the state after each event since a given one, and a
    /// store can be read as of one of them and then restored. A value that a
    /// later event undid is still visible in its own state (ADR-0061).
    #[test]
    fn replay_returns_each_state_since_an_event() {
        let directory = tempfile::tempdir().expect("private temporary directory");
        let data = directory.path().join("data");
        let root = directory.path().join("projects");
        fs::create_dir(&root).expect("development root");
        let mut store = ControlStore::open(&data).expect("store");
        store.set_development_root(&root, 0).expect("root");
        let id = store.register_workspace(&root, 1).expect("workspace").id();
        let before = store.workspace(id).expect("registered").permissions();
        let from = store.event_count();
        let changed = PermissionSet {
            execute: if before.execute.permits() {
                Access::Deny
            } else {
                Access::Prompt
            },
            ..before
        };
        store
            .set_permissions(id, changed, store.revision())
            .expect("change");
        store
            .set_permissions(id, before, store.revision())
            .expect("undo");
        drop(store);
        let (mut store, history) = ControlStore::open_existing_since(&data, from)
            .expect("replay")
            .expect("settings exist");
        assert_eq!(store.event_count(), from + 2);
        let seen: Vec<Access> = history
            .into_iter()
            .map(|state| {
                store.as_of(state, |control| {
                    control
                        .workspace(id)
                        .expect("registered")
                        .permissions()
                        .execute
                })
            })
            .collect();
        assert_eq!(seen, [changed.execute, before.execute]);
        let live = store.workspace(id).expect("registered").permissions();
        assert_eq!(live.execute, before.execute, "the live state is restored");
        let count = store.event_count();
        drop(store);
        let (_, none) = ControlStore::open_existing_since(&data, count)
            .expect("replay")
            .expect("settings exist");
        assert!(none.is_empty());
    }

    /// Exhausted capacities reject mutations rather than discard settings or audit.
    #[test]
    fn byte_event_and_audit_limits_fail_without_mutating_state() {
        let directory = tempfile::tempdir().expect("private temporary directory");
        let data = directory.path().join("data");
        let root = directory.path().join("root");
        fs::create_dir(&root).expect("root");
        let mut store = ControlStore::open(&data).expect("store");
        let before = persisted_bytes(&mut store);
        assert!(store.audit(0).is_err());
        assert!(store.audit(101).is_err());
        store.bytes = MAX_BYTES;
        assert!(matches!(
            store.set_development_root(&root, 0),
            Err(ControlError::LimitReached)
        ));
        assert_eq!(store.revision(), 0);
        assert_eq!(persisted_bytes(&mut store), before);
        store.bytes = before.len();
        let initial = store.entries.first().expect("initial event").clone();
        store.entries.resize(MAX_EVENTS, initial);
        assert!(matches!(
            store.set_development_root(&root, 0),
            Err(ControlError::LimitReached)
        ));
        assert_eq!(persisted_bytes(&mut store), before);
    }
}

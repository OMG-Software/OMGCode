//! One repair of every sandbox grant OMGCode needs (ADR-0181).
//!
//! A container grant belongs to a folder's identity, not its path. A release
//! extracted to a new folder, a deleted or moved folder, a grant left
//! `pending` or `revoking`, and an access-control list changed outside
//! OMGCode each leave a workspace whose runs or Git worker are refused. The
//! repair plans, for every registered workspace, its session worktrees, and
//! every Claude Code connection, which recorded grants to
//! revoke and which needed ones to make. The operator confirms the plan, and
//! [`ControlStore::repair_access`] plans again and refuses a different one.
//!
//! It widens nothing beyond what registering a workspace, assigning a
//! profile, granting a folder, and granting the Git worker's folder already
//! ask for, and every change goes through the same grant and revoke methods.

use std::io;
use std::path::{Path, PathBuf};

use omgcode_platform::container::{
    self as platform, CONTAINER_GRANTS_SUPPORTED, ContainerAccess, RecordedDirectory,
};
use uuid::Uuid;

use super::claude_code::{
    ClaudeCodeGrant, ClaudeCodeGrantRole, ClaudeCodeGrantStatus, claude_code_container,
};
use super::container::{
    ContainerGrantAccess, ContainerGrantState, ContainerGrantStatus, GrantBatch, GrantKind,
    container_name,
};
use super::folders::broad_folder;
use super::{ControlError, ControlStore, ProfilePlatform, Revocations, WorkspaceRegistration};
use crate::policy::WorkspaceId;
use crate::workspace::DirectoryRecord;

/// The most grants and revocations one plan holds, so that one confirmation
/// can name them. A workspace and its worktrees are planned together, so the
/// first of them may exceed it.
const MAX_REPAIR_STEPS: usize = 40;
/// The two programs of an OMGCode release, which name an earlier one's folder.
const RELEASE_PROGRAMS: [&str; 2] = ["omgcode", "omgcode-desktop"];

/// A grant the repair would make.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlannedGrant {
    workspace_id: WorkspaceId,
    path: PathBuf,
    record: DirectoryRecord,
    access: ContainerGrantAccess,
    /// The granted folder (ADR-0118) that owns the grant.
    folder: Option<WorkspaceId>,
    chosen: bool,
}

impl PlannedGrant {
    /// Whether the operator chose the folder and nothing but the grant being
    /// replaced records it.
    #[must_use]
    pub const fn chosen(&self) -> bool {
        self.chosen
    }

    /// The workspace whose container gets the access.
    #[must_use]
    pub const fn workspace_id(&self) -> WorkspaceId {
        self.workspace_id
    }

    /// The access.
    #[must_use]
    pub const fn access(&self) -> ContainerGrantAccess {
        self.access
    }

    /// The folder as display-safe text. Never reopen a path from it.
    #[must_use]
    pub fn display(&self) -> String {
        self.record.display()
    }
}

/// A recorded grant the repair would revoke.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlannedRevocation {
    grant_id: Uuid,
    workspace_id: WorkspaceId,
    display: String,
}

impl PlannedRevocation {
    /// The workspace whose container loses the grant.
    #[must_use]
    pub const fn workspace_id(&self) -> WorkspaceId {
        self.workspace_id
    }

    /// The folder as display-safe text. Never reopen a path from it.
    #[must_use]
    pub fn display(&self) -> &str {
        &self.display
    }
}

/// A Claude Code connection whose folder grants the repair would make, after
/// revoking the ones it holds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlannedConnection {
    profile_id: Uuid,
    name: String,
    program_folder: String,
    /// The running release's folder, with the identity the operator confirms.
    release: DirectoryRecord,
    release_folder: String,
    sign_in_folder: String,
    holds_grants: bool,
}

impl PlannedConnection {
    /// The connection's identifier, for
    /// [`super::wait_for_claude_code_turns`].
    #[must_use]
    pub const fn profile_id(&self) -> Uuid {
        self.profile_id
    }

    /// The connection's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The folders outside application storage that its container gets
    /// read-execute access to: the program's and the running release's, as
    /// display-safe text.
    #[must_use]
    pub fn read_folders(&self) -> [&str; 2] {
        [&self.program_folder, &self.release_folder]
    }

    /// Its sign-in folder, which its container gets read-write access to, as
    /// display-safe text.
    #[must_use]
    pub fn sign_in_folder(&self) -> &str {
        &self.sign_in_folder
    }

    /// Whether it holds grants now, which are revoked first.
    #[must_use]
    pub const fn holds_grants(&self) -> bool {
        self.holds_grants
    }

    /// This connection's failure in a repair.
    #[must_use]
    pub fn failure(&self, error: ControlError) -> RepairFailure {
        RepairFailure {
            name: crate::turn::display_safe_line(&self.name),
            error,
            chosen: false,
        }
    }
}

/// Why the repair leaves something as it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RepairSkip {
    /// The folder was moved, replaced, or deleted, and its place is recorded
    /// configuration the operator must change.
    FolderChanged,
    /// The grant's folder cannot be found and is not known to be deleted,
    /// such as one on a drive that is not connected.
    GrantUnreachable,
    /// Only an administrator can change the folder's access-control list.
    NeedsAdministrator,
    /// Whether this account can change the list could not be read.
    AccessUnknown,
    /// OMGCode runs from a drive root, the home folder, or an ancestor of it.
    TooBroad,
    /// The folder OMGCode runs from could not be opened, so no grant on it
    /// was planned.
    ReleaseUnavailable,
    /// No `omgcode` program is beside the desktop application.
    ProgramMissing,
    /// The workspace's own folder is not where it was recorded, so nothing can
    /// be granted to its container.
    WorkspaceMoved,
    /// Core's grant rules refuse the folder.
    Refused(&'static str),
}

impl RepairSkip {
    /// The reason, for the operator.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::FolderChanged => {
                "the folder was moved, replaced, or deleted since it was recorded"
            }
            Self::GrantUnreachable => {
                "a recorded grant's folder cannot be found, and may be on a drive that is not connected"
            }
            Self::NeedsAdministrator => "only an administrator can change the folder's access list",
            Self::AccessUnknown => "the folder's access list could not be read",
            Self::TooBroad => {
                "OMGCode runs from a drive root, your home folder, or a folder above it; move it into a folder of its own"
            }
            Self::ReleaseUnavailable => {
                "OMGCode's own folder could not be opened, so its Git tools and Claude Code connections were not checked"
            }
            Self::ProgramMissing => {
                "it is not beside the desktop application, so the access of the Git tools and Claude Code connections was not checked"
            }
            Self::WorkspaceMoved => {
                "its workspace's folder was moved, replaced, or deleted, or is on a drive that is not connected"
            }
            Self::Refused(reason) => reason,
        }
    }
}

/// Something the repair leaves as it is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkippedRepair {
    /// The folder, the connection's name, or the missing program's, as
    /// display-safe text.
    pub display: String,
    /// Why.
    pub reason: RepairSkip,
}

/// A recorded grant the repair revokes and cannot make again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnreplacedGrant {
    /// The folder as display-safe text.
    pub display: String,
    /// Why no other grant can be made.
    pub reason: RepairSkip,
    /// Whether the operator chose the folder and nothing else records it, so
    /// that no later repair knows it.
    pub chosen: bool,
}

/// What a repair would change, planned before the operator confirms.
/// Planning changes and records nothing.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AccessRepairPlan {
    revoke: Vec<PlannedRevocation>,
    grant: Vec<PlannedGrant>,
    unreplaced: Vec<UnreplacedGrant>,
    connections: Vec<PlannedConnection>,
    skipped: Vec<SkippedRepair>,
    more: bool,
}

impl AccessRepairPlan {
    /// The recorded grants to revoke.
    #[must_use]
    pub fn to_revoke(&self) -> &[PlannedRevocation] {
        &self.revoke
    }

    /// The grants to make.
    #[must_use]
    pub fn to_grant(&self) -> &[PlannedGrant] {
        &self.grant
    }

    /// The grants in [`Self::to_revoke`] that cannot be made again. Each was
    /// left `pending` or `revoking`, which refuses every run of its workspace.
    #[must_use]
    pub fn unreplaced(&self) -> &[UnreplacedGrant] {
        &self.unreplaced
    }

    /// The Claude Code connections whose grants are made, after revoking the
    /// ones they hold.
    #[must_use]
    pub fn connections(&self) -> &[PlannedConnection] {
        &self.connections
    }

    /// What is left as it is.
    #[must_use]
    pub fn skipped(&self) -> &[SkippedRepair] {
        &self.skipped
    }

    /// Whether more workspaces need a repair than one plan holds.
    #[must_use]
    pub const fn more(&self) -> bool {
        self.more
    }

    /// Whether there is nothing to change.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.revoke.is_empty() && self.grant.is_empty() && self.connections.is_empty()
    }

    fn skip(&mut self, record: &DirectoryRecord, reason: RepairSkip) {
        self.skip_named(record.display(), reason);
    }

    fn skip_named(&mut self, display: String, reason: RepairSkip) {
        let skipped = SkippedRepair { display, reason };
        if !self.skipped.contains(&skipped) {
            self.skipped.push(skipped);
        }
    }
}

/// What a repair did.
#[derive(Debug, Default)]
pub struct AccessRepairOutcome {
    /// The revocations, and the workspaces whose runs they withdrew.
    pub revocations: Revocations,
    /// How many workspace grants were made.
    pub granted: usize,
    /// What failed. The repair attempts every step, and revokes a grant whose
    /// access-list change failed.
    pub failures: Vec<RepairFailure>,
    /// The connections whose running turns were withdrawn although not every
    /// grant was revoked, for the caller to wait for with
    /// [`super::wait_for_claude_code_turns`]. None of them is granted.
    pub withdrawn_connections: Vec<Uuid>,
    /// The connections that hold no grant now. The caller waits for the turns
    /// of each one, and then grants those whose turns ended with
    /// [`ControlStore::grant_repaired_connections`].
    pub connections: Vec<PlannedConnection>,
}

impl AccessRepairOutcome {
    /// Take the connections left to grant and return those whose turns `wait`
    /// observed ended. The others are recorded as failures and hold no grant,
    /// so the next repair plans them, and waits for them, again.
    pub fn ended_connections(
        &mut self,
        wait: impl Fn(Uuid) -> Result<(), ControlError>,
    ) -> Vec<PlannedConnection> {
        let mut ready = Vec::new();
        for connection in std::mem::take(&mut self.connections) {
            match wait(connection.profile_id) {
                Ok(()) => ready.push(connection),
                Err(error) => self.failures.push(connection.failure(error)),
            }
        }
        ready
    }
}

/// A step of a repair that failed.
#[derive(Debug)]
pub struct RepairFailure {
    /// The folder or the connection's name, as display-safe text.
    pub name: String,
    /// Why.
    pub error: ControlError,
    /// Whether it is a grant the operator made on a folder of their choice,
    /// which no other setting records: a later repair cannot know it.
    pub chosen: bool,
}

/// The live checks a plan makes, replaced in tests.
struct Checks<'a> {
    /// The access the container of a workspace has at a path.
    granted: &'a dyn Fn(WorkspaceId, &Path) -> io::Result<Option<ContainerAccess>>,
    /// The access the container a Claude Code grant names has at a path.
    connection_granted: &'a dyn Fn(&ClaudeCodeGrant, &Path) -> io::Result<Option<ContainerAccess>>,
    /// Whether this account can change the access-control list at a path.
    can_change: &'a dyn Fn(&Path) -> io::Result<bool>,
    /// Whether a revocation can reach a folder that is not at its recorded
    /// path, or knows that it was deleted.
    revocable: &'a dyn Fn(&DirectoryRecord) -> bool,
}

/// A folder a workspace's container needs.
struct Need {
    path: PathBuf,
    record: DirectoryRecord,
    access: ContainerGrantAccess,
    folder: Option<WorkspaceId>,
    /// Needed only because the operator granted it.
    chosen: bool,
}

/// A need whose grant cannot be made.
struct RefusedNeed {
    workspace: WorkspaceId,
    need: Need,
    reason: RepairSkip,
}

impl RefusedNeed {
    fn is(&self, workspace: WorkspaceId, need: &Need) -> bool {
        self.workspace == workspace
            && self.need.folder == need.folder
            && self.need.access == need.access
            && self.need.record.same_directory(&need.record)
    }
}

/// Whether `held` gives at least `wanted`.
const fn covers(held: ContainerGrantAccess, wanted: ContainerGrantAccess) -> bool {
    matches!(held, ContainerGrantAccess::ReadWrite)
        || matches!(wanted, ContainerGrantAccess::ReadExecute)
}

impl ControlStore {
    /// Plan the repair for an OMGCode whose Git worker and relay program is
    /// `program`. Off Windows, where no grant exists, the plan is empty.
    ///
    /// # Errors
    ///
    /// The settings cannot be used after a failed write.
    pub fn plan_access_repair(
        &self,
        program: Option<&Path>,
    ) -> Result<AccessRepairPlan, ControlError> {
        self.ensure_healthy()?;
        if !CONTAINER_GRANTS_SUPPORTED {
            return Ok(AccessRepairPlan::default());
        }
        Ok(self.plan_repair_with(
            program,
            &Checks {
                granted: &|owner, path| {
                    let name = container_name(owner).map_err(io::Error::other)?;
                    platform::granted_access(path, &name)
                },
                connection_granted: &|grant, path| {
                    let name =
                        claude_code_container(grant.profile_id()).map_err(io::Error::other)?;
                    platform::granted_access(path, &name)
                },
                can_change: &platform::can_change_access,
                revocable: &|record| {
                    record.live_path().is_ok_and(|path| {
                        record.live_identity().is_ok_and(|identity| {
                            matches!(
                                platform::locate_by_identity(&path, identity),
                                Ok(RecordedDirectory::Found | RecordedDirectory::Gone)
                            )
                        })
                    })
                },
            },
        ))
    }

    fn plan_repair_with(&self, program: Option<&Path>, checks: &Checks<'_>) -> AccessRepairPlan {
        let mut plan = AccessRepairPlan::default();
        let release = self.release_folder(program, &mut plan);
        let owners = self
            .workspaces()
            .filter(|workspace| self.worktree(workspace.id()).is_none());
        for owner in owners {
            let mut group = self.plan_container(owner, release.as_ref(), checks, &plan);
            let held = plan.revoke.len() + plan.grant.len();
            if held > 0 && held + group.revoke.len() + group.grant.len() > MAX_REPAIR_STEPS {
                plan.more = true;
                continue;
            }
            plan.revoke.append(&mut group.revoke);
            plan.grant.append(&mut group.grant);
            plan.unreplaced.append(&mut group.unreplaced);
            for skipped in group.skipped {
                if !plan.skipped.contains(&skipped) {
                    plan.skipped.push(skipped);
                }
            }
        }
        if let Some(release) = &release {
            self.plan_connections(release, checks, &mut plan);
        }
        plan
    }

    /// The folder that holds `program`, unless there is no program, or its
    /// folder must not be granted or cannot be opened, which the plan then
    /// says.
    fn release_folder(
        &self,
        program: Option<&Path>,
        plan: &mut AccessRepairPlan,
    ) -> Option<DirectoryRecord> {
        let Some(program) = program else {
            plan.skip_named(
                format!("{}{}", RELEASE_PROGRAMS[0], std::env::consts::EXE_SUFFIX),
                RepairSkip::ProgramMissing,
            );
            return None;
        };
        let captured = program.parent().and_then(|folder| {
            let record = DirectoryRecord::capture(folder).ok()?;
            let path = record.live_path().ok()?;
            Some((record, path))
        });
        let Some((record, path)) = captured else {
            plan.skip_named(
                crate::turn::display_safe_line(&program.to_string_lossy()),
                RepairSkip::ReleaseUnavailable,
            );
            return None;
        };
        if broad_folder(&path).is_some() {
            plan.skip(&record, RepairSkip::TooBroad);
            return None;
        }
        Some(record)
    }

    /// Plan one container: the workspace `owner` and its session worktrees.
    /// `earlier` is what the repair changes for other workspaces first.
    ///
    /// A grant that cannot be made changes the rest: an active grant it would
    /// have replaced stays and holds its place under the limit, and a folder
    /// it would have covered needs a grant of its own. So the container is
    /// planned again until nothing more is refused, and every planned grant
    /// has passed the rules with the final revocations. Each round refuses at
    /// least one need more, so this ends.
    fn plan_container(
        &self,
        owner: &WorkspaceRegistration,
        release: Option<&DirectoryRecord>,
        checks: &Checks<'_>,
        earlier: &AccessRepairPlan,
    ) -> AccessRepairPlan {
        let mut refused: Vec<RefusedNeed> = Vec::new();
        loop {
            let mut plan = AccessRepairPlan::default();
            let more =
                self.plan_container_without(&refused, owner, release, checks, earlier, &mut plan);
            if more.is_empty() {
                for RefusedNeed { need, reason, .. } in refused {
                    let revoked = self.container_grants().iter().any(|status| {
                        let grant = status.grant();
                        grant.directory().same_directory(&need.record)
                            && plan.revoke.iter().any(|step| step.grant_id == grant.id())
                    });
                    if revoked {
                        plan.unreplaced.push(UnreplacedGrant {
                            display: need.record.display(),
                            reason,
                            chosen: need.chosen,
                        });
                    } else {
                        plan.skip(&need.record, reason);
                    }
                }
                return plan;
            }
            refused.extend(more);
        }
    }

    /// One round of [`Self::plan_container`], which leaves out the needs in
    /// `refused`. Returns those it finds that cannot be granted either; the
    /// plan is final only if there are none.
    fn plan_container_without(
        &self,
        refused: &[RefusedNeed],
        owner: &WorkspaceRegistration,
        release: Option<&DirectoryRecord>,
        checks: &Checks<'_>,
        earlier: &AccessRepairPlan,
        plan: &mut AccessRepairPlan,
    ) -> Vec<RefusedNeed> {
        let owner_id = owner.id();
        let mut kept: Vec<&ContainerGrantStatus> = Vec::new();
        let mut revoked: Vec<&ContainerGrantStatus> = Vec::new();
        for status in self
            .container_grants()
            .iter()
            .filter(|status| self.settings_owner(status.grant().workspace_id()) == owner_id)
        {
            match self.grant_verdict(owner_id, status, release, checks) {
                Verdict::Keep => kept.push(status),
                Verdict::Unread => {
                    kept.push(status);
                    plan.skip(status.grant().directory(), RepairSkip::AccessUnknown);
                }
                Verdict::Unreachable => {
                    kept.push(status);
                    plan.skip(status.grant().directory(), RepairSkip::GrantUnreachable);
                }
                // It stays recorded, but covers no need.
                Verdict::Revoke if stays_recorded(status, refused, release) => {}
                Verdict::Revoke => {
                    revoked.push(status);
                    plan.revoke.push(PlannedRevocation {
                        grant_id: status.grant().id(),
                        workspace_id: status.grant().workspace_id(),
                        display: status.grant().directory().display(),
                    });
                }
            }
        }
        let mut more = Vec::new();
        for member in self.container_members(owner_id) {
            let Some(workspace) = self.workspace(member) else {
                continue;
            };
            let moved = !workspace.directory.is_current().unwrap_or(false);
            let mut wanted: Vec<Need> = Vec::new();
            for need in self.container_needs(workspace, release, &revoked, plan) {
                let covered = kept.iter().any(|status| {
                    let grant = status.grant();
                    status.state() == ContainerGrantState::Active
                        && if need.folder.is_some()
                            || need.access == ContainerGrantAccess::ReadWrite
                        {
                            // The workspace folder and a granted folder hold
                            // a grant of their own.
                            grant.directory().same_directory(&need.record)
                                && covers(grant.access(), need.access)
                        } else {
                            grant.directory().contains(&need.record).unwrap_or(false)
                        }
                });
                if covered
                    || refused.iter().any(|refused| refused.is(member, &need))
                    || wanted
                        .iter()
                        .any(|earlier| earlier.record.same_directory(&need.record))
                {
                    continue;
                }
                // An entry about to be removed proves nothing, so a folder it
                // reaches is granted even if it is readable now. A moved
                // folder still passes its entry to everything beneath it.
                let stale = revoked.iter().any(|status| {
                    status
                        .grant()
                        .directory()
                        .is_above(&need.record)
                        .unwrap_or(false)
                });
                if need.access == ContainerGrantAccess::ReadExecute
                    && need.folder.is_none()
                    && !stale
                    && matches!((checks.granted)(owner_id, &need.path), Ok(Some(_)))
                {
                    continue;
                }
                wanted.push(need);
            }
            if moved {
                // Nothing can be granted until the folder is back, so each
                // grant that needs a replacement is refused one. The folder
                // itself is already named, as one that is not current.
                more.extend(
                    wanted
                        .into_iter()
                        .filter(|need| {
                            revoked
                                .iter()
                                .any(|status| is_replaced_by(status, &need.record, release))
                        })
                        .map(|need| RefusedNeed {
                            workspace: member,
                            need,
                            reason: RepairSkip::WorkspaceMoved,
                        }),
                );
                continue;
            }
            // A grant reaches everything beneath its folder, so an ordinary
            // read grant inside another planned folder is not needed. It goes
            // before the limit is checked, so it takes no other grant's place.
            let nested: Vec<bool> = wanted
                .iter()
                .map(|need| {
                    need.folder.is_none()
                        && need.access == ContainerGrantAccess::ReadExecute
                        && wanted.iter().any(|outer| {
                            !outer.record.same_directory(&need.record)
                                && outer.record.contains(&need.record).unwrap_or(false)
                        })
                })
                .collect();
            for (need, _) in wanted.into_iter().zip(nested).filter(|(_, nested)| !nested) {
                let reason = if let Err(error) = self.check_need(member, &need, earlier, plan) {
                    RepairSkip::Refused(refusal(&error))
                } else {
                    match (checks.can_change)(&need.path) {
                        Ok(true) => {
                            plan.grant.push(PlannedGrant {
                                workspace_id: member,
                                path: need.path,
                                record: need.record,
                                access: need.access,
                                folder: need.folder,
                                chosen: need.chosen,
                            });
                            continue;
                        }
                        Ok(false) => RepairSkip::NeedsAdministrator,
                        Err(_) => RepairSkip::AccessUnknown,
                    }
                };
                more.push(RefusedNeed {
                    workspace: member,
                    need,
                    reason,
                });
            }
        }
        more
    }

    /// Every rule the grant for `need` must pass, once the revocations and
    /// the other grants planned so far are made.
    fn check_need(
        &self,
        workspace: WorkspaceId,
        need: &Need,
        earlier: &AccessRepairPlan,
        plan: &AccessRepairPlan,
    ) -> Result<(), ControlError> {
        let revoked: Vec<Uuid> = [earlier, plan]
            .iter()
            .flat_map(|plan| &plan.revoke)
            .map(|step| step.grant_id)
            .collect();
        let granted: Vec<(WorkspaceId, DirectoryRecord)> = [earlier, plan]
            .iter()
            .flat_map(|plan| &plan.grant)
            .map(|step| (step.workspace_id, step.record.clone()))
            .collect();
        self.check_grant_rules(
            need.folder
                .map_or(GrantKind::Ordinary, GrantKind::GrantedFolder),
            workspace,
            &need.record,
            need.access,
            &GrantBatch {
                revoked: &revoked,
                granted: &granted,
            },
        )
    }

    /// What the repair does with one recorded grant.
    fn grant_verdict(
        &self,
        owner: WorkspaceId,
        status: &ContainerGrantStatus,
        release: Option<&DirectoryRecord>,
        checks: &Checks<'_>,
    ) -> Verdict {
        let grant = status.grant();
        let directory = grant.directory();
        match directory.is_current() {
            Ok(true) => {}
            Ok(false) if (checks.revocable)(directory) => return Verdict::Revoke,
            _ => return Verdict::Unreachable,
        }
        if status.state() != ContainerGrantState::Active {
            return Verdict::Revoke;
        }
        let live = directory
            .live_path()
            .and_then(|path| (checks.granted)(owner, &path));
        // The entry was changed or removed outside OMGCode.
        if let Ok(live) = &live
            && !live.is_some_and(|live| covers(live.into(), grant.access()))
        {
            return Verdict::Revoke;
        }
        // The workspace folder needs read-write, and holds one grant.
        if grant.access() != ContainerGrantAccess::ReadWrite
            && self
                .workspace(grant.workspace_id())
                .is_some_and(|workspace| workspace.directory.same_directory(directory))
        {
            return Verdict::Revoke;
        }
        // An earlier release's folder, which nothing else needs.
        let earlier_release = release.is_some_and(|release| {
            !directory.contains(release).unwrap_or(true)
                && grant.access() == ContainerGrantAccess::ReadExecute
                && !grant.is_folder_owned()
                && is_release(directory)
                && !self.grant_needed(
                    grant.workspace_id(),
                    grant,
                    None,
                    &[],
                    self.package_cache_root(grant.workspace_id()),
                )
        });
        if earlier_release {
            Verdict::Revoke
        } else if live.is_err() {
            Verdict::Unread
        } else {
            Verdict::Keep
        }
    }

    /// Every folder `workspace`'s container needs: its own folder, then, for
    /// one that is not a session worktree, the release folder, the roots of
    /// its assigned profiles, its package cache root, which a run is refused
    /// without, its granted folders with `execute`, and each folder in
    /// `revoked` that is still in place and was not being revoked.
    fn container_needs(
        &self,
        workspace: &WorkspaceRegistration,
        release: Option<&DirectoryRecord>,
        revoked: &[&ContainerGrantStatus],
        plan: &mut AccessRepairPlan,
    ) -> Vec<Need> {
        let mut wanted = vec![(
            workspace.directory.clone(),
            ContainerGrantAccess::ReadWrite,
            None,
            false,
        )];
        let read = ContainerGrantAccess::ReadExecute;
        if self.worktree(workspace.id()).is_none() {
            wanted.extend(self.granted_folders(workspace.id()).filter_map(|folder| {
                let access = folder.access().container_access()?;
                Some((folder.directory().clone(), access, Some(folder.id()), false))
            }));
            wanted.extend(release.map(|release| (release.clone(), read, None, false)));
            let assigned = self.assigned_profiles(workspace.id());
            wanted.extend(
                self.profiles()
                    .iter()
                    .map(super::ProfileStatus::profile)
                    .filter(|profile| {
                        assigned.contains(&profile.id())
                            && Some(profile.platform()) == ProfilePlatform::current()
                    })
                    .flat_map(|profile| profile.read_only_roots())
                    .map(|root| (root.clone(), read, None, false)),
            );
            wanted.extend(
                self.package_cache_root(workspace.id())
                    .map(|root| (root.clone(), read, None, false)),
            );
            wanted.extend(
                revoked
                    .iter()
                    .filter(|status| {
                        let grant = status.grant();
                        grant.workspace_id() == workspace.id()
                            && grant.access() == read
                            && !grant.is_folder_owned()
                            && status.state() != ContainerGrantState::Revoking
                            && grant.directory().is_current().unwrap_or(false)
                            && !is_release(grant.directory())
                    })
                    .map(|status| (status.grant().directory().clone(), read, None, true)),
            );
        }
        let mut needs = Vec::with_capacity(wanted.len());
        for (record, access, folder, chosen) in wanted {
            match record.live_path() {
                Ok(path) if record.is_current().unwrap_or(false) => needs.push(Need {
                    path,
                    record,
                    access,
                    folder,
                    chosen,
                }),
                _ => plan.skip(&record, RepairSkip::FolderChanged),
            }
        }
        needs
    }

    /// The Claude Code connections without a working grant on each folder they
    /// use now. As for a workspace, it does not matter why one is missing: a
    /// grant that failed after its revocation must be made by the next repair.
    /// One whose grants would then be refused, as while a workspace's grant on
    /// a moved folder stays, keeps what it has and is named with the reason.
    fn plan_connections(
        &self,
        release: &DirectoryRecord,
        checks: &Checks<'_>,
        plan: &mut AccessRepairPlan,
    ) {
        let mut broken = Vec::new();
        for status in self.provider_profiles() {
            let profile = status.profile();
            let Some(setup) = profile.claude_code_setup() else {
                continue;
            };
            let grants: Vec<&ClaudeCodeGrantStatus> = self
                .claude_code_grants()
                .iter()
                .filter(|status| status.grant().profile_id() == profile.id())
                .collect();
            let mut working: Vec<ClaudeCodeGrantRole> = Vec::new();
            let mut unread = false;
            for status in &grants {
                match connection_grant_works(status, release, checks) {
                    Ok(true) => working.push(status.grant().role()),
                    Ok(false) => {}
                    Err(_) => {
                        unread = true;
                        plan.skip(status.grant().directory(), RepairSkip::AccessUnknown);
                    }
                }
            }
            // A repair revokes every grant of the connection first. That is
            // not done while one of them is unknown, even if another is
            // missing: its entry may be in order, and an entry that cannot be
            // read can probably not be removed either.
            if unread
                || ClaudeCodeGrantRole::ALL
                    .iter()
                    .all(|role| working.contains(role))
            {
                continue;
            }
            // Granting again needs both recorded folders, so a connection
            // that lost one keeps what it has.
            let folders = setup.folders();
            if let Some(folder) = folders
                .into_iter()
                .find(|folder| !folder.is_current().unwrap_or(false))
            {
                plan.skip(folder, RepairSkip::FolderChanged);
                continue;
            }
            let [program_folder, sign_in_folder] = folders.map(DirectoryRecord::display);
            broken.push((
                setup,
                PlannedConnection {
                    profile_id: profile.id(),
                    name: profile.name().to_owned(),
                    program_folder,
                    release: release.clone(),
                    release_folder: release.display(),
                    sign_in_folder,
                    holds_grants: !grants.is_empty(),
                },
            ));
        }
        // A connection left out keeps its grants, which can refuse another
        // one, so the rest are checked again after each.
        loop {
            let leaving: Vec<Uuid> = plan
                .revoke
                .iter()
                .map(|step| step.grant_id)
                .chain(
                    self.claude_code_grants()
                        .iter()
                        .map(ClaudeCodeGrantStatus::grant)
                        .filter(|grant| {
                            broken
                                .iter()
                                .any(|(_, planned)| planned.profile_id == grant.profile_id())
                        })
                        .map(ClaudeCodeGrant::id),
                )
                .collect();
            let refused = broken
                .iter()
                .enumerate()
                .find_map(|(index, (setup, step))| {
                    self.check_claude_code_folders(step.profile_id, setup, release, &leaving)
                        .err()
                        .map(|error| (index, refusal(&error)))
                });
            let Some((index, reason)) = refused else {
                break;
            };
            let (_, step) = broken.remove(index);
            plan.skip_named(
                crate::turn::display_safe_line(&step.name),
                RepairSkip::Refused(reason),
            );
        }
        plan.connections
            .extend(broken.into_iter().map(|(_, step)| step));
    }

    /// Apply the plan the operator confirmed, under this store's lock. The
    /// plan is made again first, and a different one is refused. Revocations
    /// come first; every step is attempted. A grant whose access-list change
    /// fails is revoked again, so it does not stay `pending` and refuse the
    /// workspace's runs. A connection is only revoked here: its running turns
    /// can read the withdrawal once this store is released, so the outcome
    /// names the connections to grant after they ended.
    ///
    /// # Errors
    ///
    /// A stale revision or a changed plan, before anything changes. Later
    /// failures are in the [`AccessRepairOutcome`].
    pub fn repair_access(
        &mut self,
        program: Option<&Path>,
        confirmed: &AccessRepairPlan,
        expected_revision: u64,
    ) -> Result<AccessRepairOutcome, ControlError> {
        self.check_revision(expected_revision)?;
        let plan = self.plan_access_repair(program)?;
        if plan != *confirmed {
            return Err(ControlError::GrantRefused(
                "the folders this repair changes are different now; review it again",
            ));
        }
        let revoke: Vec<Uuid> = plan.revoke.iter().map(|step| step.grant_id).collect();
        let mut outcome = AccessRepairOutcome {
            revocations: self.revoke_each(&revoke),
            ..AccessRepairOutcome::default()
        };
        for step in &plan.grant {
            match self.repair_grant(step) {
                Ok(()) => outcome.granted += 1,
                Err(error) => {
                    if let Some(id) = self
                        .container_grant_on(step.workspace_id, &step.record)
                        .filter(|status| status.state() == ContainerGrantState::Pending)
                        .map(|status| status.grant().id())
                    {
                        let undone = self.revoke_each(&[id]);
                        for workspace in undone.workspaces {
                            if !outcome.revocations.workspaces.contains(&workspace) {
                                outcome.revocations.workspaces.push(workspace);
                            }
                        }
                        outcome.revocations.revoked.extend(undone.revoked);
                        outcome.revocations.failures.extend(undone.failures);
                    }
                    outcome.failures.push(RepairFailure {
                        name: step.display(),
                        error,
                        chosen: step.chosen,
                    });
                }
            }
        }
        for connection in plan.connections {
            if connection.holds_grants
                && let Err(failure) = self.revoke_claude_code_grants(&connection.name)
                // Otherwise every grant was revoked, and the grants made next
                // use the container profile that was left.
                && !matches!(failure.error, ControlError::ProfileRemoval(_))
            {
                outcome.withdrawn_connections.extend(failure.withdrawn);
                outcome.failures.push(connection.failure(failure.error));
                continue;
            }
            outcome.connections.push(connection);
        }
        Ok(outcome)
    }

    /// Grant the folders of the connections a repair revoked, or found
    /// without a grant, and return the ones that failed. Call it only for
    /// connections whose turns were observed ended after the revocation: a
    /// `claude` still running would get its access back. `expected_revision`
    /// is the revision [`Self::repair_access`] left, so any change since then,
    /// such as a connection added again under the same name, is refused. Every
    /// connection was revoked before this, because one's grant on a folder
    /// that is gone refuses the sign-in folder of every other.
    ///
    /// # Errors
    ///
    /// A stale revision, before anything changes.
    pub fn grant_repaired_connections(
        &mut self,
        connections: &[PlannedConnection],
        expected_revision: u64,
    ) -> Result<Vec<RepairFailure>, ControlError> {
        self.check_revision(expected_revision)?;
        let mut failures = Vec::new();
        for connection in connections {
            let granted = connection
                .release
                .live_path()
                .map_err(ControlError::Io)
                .and_then(|relay| {
                    self.grant_confirmed_claude_code(
                        &connection.name,
                        &relay,
                        Some(&connection.release),
                        self.revision(),
                    )
                });
            if let Err(error) = granted {
                failures.push(connection.failure(error));
            }
        }
        Ok(failures)
    }

    fn repair_grant(&mut self, step: &PlannedGrant) -> Result<(), ControlError> {
        let revision = self.revision();
        match step.folder {
            Some(id) => {
                let folder = self
                    .granted_folder(id)
                    .cloned()
                    .ok_or(ControlError::UnknownGrant)?;
                self.grant_folder_container_access(&folder, step.access, revision)
            }
            None => self.grant_confirmed_container_access(
                step.workspace_id,
                &step.path,
                Some(&step.record),
                step.access,
                revision,
            ),
        }
        .map(|_| ())
    }
}

/// Whether a Claude Code grant is active, on the folder its role uses now,
/// and its access-list entry still gives the role's access.
///
/// # Errors
///
/// The entry could not be read, so the answer is not known.
fn connection_grant_works(
    status: &ClaudeCodeGrantStatus,
    release: &DirectoryRecord,
    checks: &Checks<'_>,
) -> io::Result<bool> {
    let grant = status.grant();
    let directory = grant.directory();
    let in_place = if grant.role() == ClaudeCodeGrantRole::Relay {
        directory.same_directory(release)
    } else {
        directory.is_current().unwrap_or(false)
    };
    if status.state() != ContainerGrantState::Active || !in_place {
        return Ok(false);
    }
    let live = (checks.connection_granted)(grant, &directory.live_path()?)?;
    Ok(live.is_some_and(|live| covers(live.into(), grant.role().access())))
}

/// What to do with a recorded grant.
enum Verdict {
    Keep,
    /// Keep it, but its access-list entry could not be read.
    Unread,
    Revoke,
    Unreachable,
}

/// Whether a grant that would be revoked stays because of a need in `refused`.
/// The grant that would replace it cannot be made, so an active one stays
/// recorded: nothing else may know the folder. So does one on an earlier
/// release that the running one cannot replace. An unsettled one still goes,
/// because it refuses every run of the workspace.
fn stays_recorded(
    status: &ContainerGrantStatus,
    refused: &[RefusedNeed],
    release: Option<&DirectoryRecord>,
) -> bool {
    status.state() == ContainerGrantState::Active
        && refused
            .iter()
            .any(|refused| is_replaced_by(status, &refused.need.record, release))
}

/// Whether a grant on `record` would take the place of the revoked one: it is
/// on the same folder, or on the running release's when that one is on an
/// earlier release's.
fn is_replaced_by(
    status: &ContainerGrantStatus,
    record: &DirectoryRecord,
    release: Option<&DirectoryRecord>,
) -> bool {
    let directory = status.grant().directory();
    directory.same_directory(record)
        || is_release(directory) && release.is_some_and(|release| release.same_directory(record))
}

/// Whether the folder holds the programs of an OMGCode release.
fn is_release(directory: &DirectoryRecord) -> bool {
    directory.live_path().is_ok_and(|path| {
        RELEASE_PROGRAMS.iter().all(|program| {
            path.join(format!("{program}{}", std::env::consts::EXE_SUFFIX))
                .is_file()
        })
    })
}

/// Core's fixed reason for refusing a folder.
fn refusal(error: &ControlError) -> &'static str {
    match error {
        ControlError::GrantRefused(reason) | ControlError::ProviderRefused(reason) => reason,
        ControlError::StorageOverlap => "the folder overlaps OMGCode's application storage",
        ControlError::DirectoryChanged => {
            "a folder it depends on was moved, replaced, or deleted since it was recorded"
        }
        ControlError::ClaudeCodeSignInReserved(_)
        | ControlError::ClaudeCodeScopeReserved(_)
        | ControlError::ClaudeCodeTurnRecordUnreadable(_) => {
            "a Claude Code turn that was not observed to end may still use a folder; see `workspace claude-code-acknowledge`"
        }
        _ => "the folder could not be checked",
    }
}

#[cfg(test)]
mod tests;

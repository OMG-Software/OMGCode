//! Views of the trusted configuration (ADR-0059).
//!
//! [`DesktopService::settings_overview`] serves the `settings` window. It
//! reads the settings store, creating an empty one when none exists
//! (ADR-0060), and shapes what the trusted CLI's `workspace status` and
//! `skills list` show, with every path and recorded name passed through
//! core's display-safe functions. It returns no stored secret and no host path
//! that could be reopened; the one secret it touches is a review host's token,
//! which core reads and drops to say whether it is readable. Changes are in
//! `settings_changes`.
//!
//! [`DesktopService::session_skills`] serves the `main` window's per-turn skill
//! choice. It returns only the names of skills enabled for the session's
//! workspace; enabling a skill grants no permission (ADR-0057).
//!
//! [`DesktopService::connection_status`] and
//! [`DesktopService::session_context`] serve the `main` window's status bar
//! (ADR-0064): the connection the next turn uses with the local connections
//! that may be chosen, and the Git branch of a session's workspace, read from
//! `HEAD` for display only.

use omgcode_core::control::{
    ContainerGrantAccess, ContainerGrantState, ControlStore, CredentialStore, ProfilePlatform,
    ProviderAuth, ProviderKind,
};
use omgcode_core::git_head::{WorkspaceHead, workspace_head};
use omgcode_core::git_status::{
    ChangedPath, IndexChange, WorkspaceStatus, WorktreeChange, status_scope, workspace_status,
};
use omgcode_core::git_worker::{WorkerState, worker_state};
use omgcode_core::policy::WorkspaceId;
use omgcode_core::session_index::IndexedState;
use omgcode_core::skills::SkillPurpose;
use omgcode_core::turn::display_safe_line;
use omgcode_core::workspace_entries::validate_components;

use super::error::DesktopError;
use super::instructions;
use super::preferences;
use super::session_connections::{
    ChosenConnection, reasoning_efforts, recorded_choice_holds, session_choice,
};
use super::settings_chat::{
    chat_defaults_view, global_for_room, longest_for_room, workspace_instructions_view,
};
use super::setup;
use super::state::folder_of_directory;
use super::wire::{
    BranchState, BranchView, ClaudeCodeGrantView, ClaudeCodeView, ConnectionChoice,
    ConnectionOrigin, ConnectionSourceView, ConnectionStatus, ConnectionStatusRequest,
    ConnectionView, ContainerGrantView, GitHubSignInView, GitIdentityView, GitIndexState,
    GitPathView, GitStatusState, GitStatusView, GitWorkerState, GitWorkerView, GitWorktreeState,
    GrantedFolderView, PackageProfileView, ProviderProfileView, ReviewHostView, SessionContext,
    SessionRequest, SessionSkills, SessionWorktreeView, SettingsOverview, SkillOverrideView,
    SkillSettingView, ToolchainProfileView, WorkspaceSettingsView,
};
use super::{DesktopService, Inner, TokenResolver};
use crate::TokenSource;

impl DesktopService {
    /// A view of the trusted configuration, for the `settings` window only.
    ///
    /// When no settings store exists, an empty one is created first
    /// (ADR-0060): it records no root, workspace, or permission. The store is
    /// opened and released inside this call.
    ///
    /// # Errors
    ///
    /// `busy` when the settings store stays held past a two-second wait,
    /// `control` when it is invalid or cannot be created.
    pub fn settings_overview(&self) -> Result<SettingsOverview, DesktopError> {
        let store = self.inner.open_or_create_control()?;
        Ok(overview_of(&self.inner, store))
    }
}

/// Whether the Git worker can start for `workspace` (ADR-0139). The program is
/// the `omgcode` executable beside the desktop application, the same one a
/// desktop turn offers the Git tools with.
fn git_worker_view(store: &ControlStore, workspace: WorkspaceId, inner: &Inner) -> GitWorkerView {
    let (state, folder_display) =
        match worker_state(store, workspace, inner.claude_code.relay.as_deref()) {
            WorkerState::Ready => (GitWorkerState::Ready, None),
            WorkerState::NoProgram => (GitWorkerState::NoProgram, None),
            WorkerState::Unavailable => (GitWorkerState::Unavailable, None),
            WorkerState::WorkspaceNotGranted => (GitWorkerState::WorkspaceNotGranted, None),
            WorkerState::GrantsUnsettled => (GitWorkerState::GrantsUnsettled, None),
            WorkerState::FolderUnavailable => (GitWorkerState::FolderUnavailable, None),
            WorkerState::FolderNotGranted { folder } => (
                GitWorkerState::FolderNotGranted,
                Some(display_safe_line(&folder.display().to_string())),
            ),
        };
    GitWorkerView {
        state,
        folder_display,
    }
}

/// The names of the source control accounts the workspace uses
/// (ADR-0149), in the order selected.
fn source_control_account_names(
    store: &ControlStore,
    workspace_id: omgcode_core::policy::WorkspaceId,
) -> Vec<String> {
    store
        .selected_accounts(workspace_id)
        .into_iter()
        .map(|status| display_safe_line(status.name()))
        .collect()
}

/// The recorded review hosts for display (ADR-0143). Whether a token is
/// readable is decided by core's checked load, which reads it and drops it at
/// once: nothing of it is kept, shown, or sent to the window. A native store
/// that cannot be opened marks every token unreadable.
fn review_host_views(inner: &Inner, store: &ControlStore) -> Vec<ReviewHostView> {
    if store.review_hosts().is_empty() {
        return Vec::new();
    }
    let credentials = CredentialStore::open(&inner.data_root).ok();
    store
        .review_hosts()
        .iter()
        .map(|status| ReviewHostView {
            name: display_safe_line(status.name()),
            kind: status.kind().as_str(),
            kind_label: status.kind().label(),
            base_url: status.endpoint().base_url().map(display_safe_line),
            organization: status.endpoint().organization().map(display_safe_line),
            rest_origin: display_safe_line(status.rest_origin()),
            token_readable: credentials.as_ref().is_some_and(|credentials| {
                store
                    .check_review_host_token(credentials, status.name())
                    .is_ok()
            }),
            credential_manager: status
                .credential_manager()
                .map(|login| display_safe_line(login.username())),
            username: display_safe_line(status.git_username()),
            sign_in: status.sign_in().map(|sign_in| GitHubSignInView {
                login: display_safe_line(sign_in.login()),
                scopes: sign_in
                    .scopes()
                    .iter()
                    .map(|scope| display_safe_line(scope))
                    .collect(),
                client_id: display_safe_line(sign_in.client_id()),
                revoke_page: display_safe_line(&crate::revoke_page(sign_in.client_id())),
            }),
        })
        .collect()
}

/// Shape the overview from an open store, then release the store. Every path
/// and recorded name passes through core's display-safe functions.
pub(super) fn overview_of(inner: &Inner, store: ControlStore) -> SettingsOverview {
    let connection = connection_view(inner, Some(&store));
    let active = store
        .active_provider_profile()
        .map(|status| status.profile().id());
    let mut chat = chat_defaults_view(&inner.data_root);
    // The rooms follow the saves' rule (ADR-0080): `None` when the text they
    // must fit beside cannot be read now. This read is not under the
    // preferences lock, so the saves check again.
    let workspace_room =
        global_for_room(&inner.data_root).map(|global| instructions::workspace_room(&global));
    chat.instructions_max_bytes = longest_for_room(
        &inner.data_root,
        store
            .workspaces()
            .map(|workspace| *workspace.id().as_uuid()),
    )
    .map(instructions::global_room);
    let workspaces: Vec<WorkspaceSettingsView> = store
        .workspaces()
        .map(|workspace| {
            let permissions = workspace.permissions();
            let worktree = store.worktree(workspace.id());
            WorkspaceSettingsView {
                workspace_id: *workspace.id().as_uuid(),
                parent_workspace_id: worktree.map(|record| *record.parent_id().as_uuid()),
                worktree_branch: worktree.map(|record| display_safe_line(record.branch())),
                folder_display: folder_of_directory(workspace.directory_path()),
                model_tools: permissions.model_tools,
                read: permissions.read,
                write: permissions.write,
                execute: permissions.execute,
                task_network: permissions.task_network,
                host_services: permissions.host_services,
                web_fetch: permissions.web_fetch,
                git: permissions.git,
                git_worker: git_worker_view(&store, workspace.id(), inner),
                web_fetch_hosts: store
                    .web_fetch_hosts(workspace.id())
                    .iter()
                    .map(|pattern| display_safe_line(pattern.as_str()))
                    .collect(),
                granted_folders: store
                    .granted_folders(workspace.id())
                    .map(|grant| GrantedFolderView {
                        id: *grant.id().as_uuid(),
                        name: display_safe_line(grant.name()),
                        folder_display: display_safe_line(&grant.directory_display()),
                        read: grant.access().read,
                        write: grant.access().write,
                        execute: grant.access().execute,
                    })
                    .collect(),
                write_tools: permissions.write_tools,
                profiles: store
                    .assigned_profiles(workspace.id())
                    .iter()
                    .filter_map(|id| {
                        store
                            .profiles()
                            .iter()
                            .find(|status| status.profile().id() == *id)
                            .map(|status| status.profile().name().to_owned())
                    })
                    .collect(),
                source_control_accounts: source_control_account_names(&store, workspace.id()),
                package_cache_root: store.package_cache_root_display(workspace.id()),
                instructions: workspace_instructions_view(
                    &inner.data_root,
                    *workspace.id().as_uuid(),
                ),
                instructions_max_bytes: workspace_room,
            }
        })
        .collect();
    let provider_profiles = store
        .provider_profiles()
        .iter()
        .map(|status| {
            let profile = status.profile();
            ProviderProfileView {
                name: display_safe_line(profile.name()),
                kind: profile.kind().as_str(),
                auth: profile.auth().as_str(),
                endpoint: profile
                    .endpoint()
                    .map(|endpoint| display_safe_line(endpoint.as_str())),
                credential_bound: status.credential().is_some(),
                selectable: store.check_provider_selectable(profile.name()).is_ok(),
                active: active == Some(profile.id()),
                account_label: status
                    .credential()
                    .and(status.subscription())
                    .and_then(|registration| registration.account_label())
                    .map(display_safe_line),
                claude_code: claude_code_view(&store, profile.name()),
            }
        })
        .collect();
    let toolchain_profiles = store
        .profiles()
        .iter()
        .map(|status| {
            let profile = status.profile();
            ToolchainProfileView {
                name: display_safe_line(profile.name()),
                platform: platform_name(profile.platform()),
                read_only_roots: profile.read_only_root_displays(),
                path_entries: profile.path_entry_displays(),
                environment_names: profile
                    .environment()
                    .iter()
                    .map(|variable| display_safe_line(variable.name()))
                    .collect(),
            }
        })
        .collect();
    let package_profiles = store
        .package_profiles()
        .iter()
        .map(|status| PackageProfileView {
            name: display_safe_line(status.profile().name()),
            origins: status
                .profile()
                .origins()
                .iter()
                .map(|origin| display_safe_line(&origin.render()))
                .collect(),
            credentials_bound: u64::try_from(status.credentials().len()).unwrap_or(u64::MAX),
        })
        .collect();
    let container_grants = store
        .container_grants()
        .iter()
        .map(|status| {
            let grant = status.grant();
            ContainerGrantView {
                grant_id: grant.id(),
                workspace_id: *grant.workspace_id().as_uuid(),
                directory: grant.directory_display(),
                access: access_name(grant.access()),
                state: grant_state_name(status.state()),
            }
        })
        .collect();
    let skills = store
        .skill_statuses(None)
        .into_iter()
        .map(|status| SkillSettingView {
            name: status.skill.name().as_str().to_owned(),
            purpose: status.skill.purpose().as_str(),
            application: status.application,
            workspace_overrides: status
                .workspace_overrides
                .iter()
                .map(|entry| SkillOverrideView {
                    workspace_id: *entry.workspace_id.as_uuid(),
                    enabled: entry.enabled,
                })
                .collect(),
        })
        .collect();
    let review_hosts = review_host_views(inner, &store);
    let overview = SettingsOverview {
        revision: store.revision(),
        development_root: store.development_root_display(),
        worktree_root: store.worktree_root_display(),
        worktree_root_default: store.development_root_path().map(|root| {
            folder_of_directory(Some(
                root.join(omgcode_core::control::DEFAULT_WORKTREE_FOLDER),
            ))
        }),
        workspaces,
        connection,
        provider_profiles,
        toolchain_profiles,
        profile_platform: ProfilePlatform::current().map(platform_name),
        package_profiles,
        container_grants,
        container_grants_supported: omgcode_core::control::CONTAINER_GRANTS_SUPPORTED,
        skills,
        review_hosts,
        chat,
        git_identity: store.git_identity().map(|identity| GitIdentityView {
            name: identity.name().to_owned(),
            email: identity.email().to_owned(),
        }),
        scope: inner.settings_scope(),
        setup_finished: setup::finished_or_decide(&inner.data_root, &inner.setup, store.revision()),
        registered_workspace_id: None,
    };
    drop(store);
    overview
}

impl DesktopService {
    /// Scope the `settings` window to the registered workspace a session was
    /// recorded in (ADR-0071). The identifier comes from the session index and
    /// the settings store, never from the caller. The scope is display state:
    /// it grants and removes no access.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown session, `unknown_workspace` when the
    /// session's workspace is not registered here or there is no settings
    /// store, `busy`, `control`, or `internal`. The scope is unchanged on error.
    pub fn settings_scope_workspace(&self, request: SessionRequest) -> Result<(), DesktopError> {
        let Some((store, workspace_id)) = self.session_workspace(request)? else {
            return Err(DesktopError::unknown_workspace());
        };
        drop(store);
        self.inner.set_settings_scope(Some(*workspace_id.as_uuid()))
    }

    /// Clear the `settings` window's scope so it shows every workspace.
    ///
    /// # Errors
    ///
    /// `internal` when the scope state is unavailable (a poisoned lock).
    pub fn settings_scope_clear(&self) -> Result<(), DesktopError> {
        self.inner.set_settings_scope(None)
    }

    /// The skills the operator may select for one turn in this session: the
    /// general skills effectively enabled for the session's recorded
    /// workspace.
    ///
    /// A session whose workspace is not registered here, or with no settings
    /// store, has none. So does a session that bound a review skill at
    /// creation, which accepts no selection (ADR-0142). Whether it is bound is
    /// read from the session index, never from the journal, so the answer
    /// does not depend on a running turn's lock. A row that has not inspected
    /// the journal has no workspace either, so nothing is offered for it. A
    /// busy row of that kind is read again on each call, so the answer
    /// follows the end of the turn that held the journal, whichever process
    /// ran it. A busy row with earlier metadata keeps the binding, which never
    /// changes after creation. Core still refuses a selection in a bound
    /// session with `skill_selection_not_offered`.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown session, `busy`, `control`, or `internal`.
    pub fn session_skills(&self, request: SessionRequest) -> Result<SessionSkills, DesktopError> {
        let Some((store, workspace_id, bound)) = self.session_workspace_and_binding(request)?
        else {
            return Ok(SessionSkills {
                workspace_registered: false,
                skills: Vec::new(),
            });
        };
        if bound {
            drop(store);
            return Ok(SessionSkills {
                workspace_registered: true,
                skills: Vec::new(),
            });
        }
        let skills = store
            .skill_statuses(Some(workspace_id))
            .into_iter()
            .filter(|status| {
                status.skill.purpose() == SkillPurpose::General && status.effective == Some(true)
            })
            .map(|status| status.skill.name().as_str().to_owned())
            .collect();
        drop(store);
        Ok(SessionSkills {
            workspace_registered: true,
            skills,
        })
    }

    /// What the `main` window's status bar shows about a session: whether its
    /// workspace is registered here, the folders of a session worktree and of
    /// the workspace it was made from (ADR-0164), and the Git branch that
    /// workspace has checked out (ADR-0064).
    ///
    /// The branch is read from `HEAD` through the anchored broker, with no Git
    /// program, configuration, or link followed. It is display text only.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown session, `busy`, `control`, or `internal`.
    pub fn session_context(&self, request: SessionRequest) -> Result<SessionContext, DesktopError> {
        let Some((store, workspace_id)) = self.session_workspace(request)? else {
            return Ok(SessionContext {
                workspace_registered: false,
                worktree: None,
                branch: branch_view(None),
            });
        };
        let worktree = worktree_view(&store, workspace_id);
        let head = workspace_head(&store, workspace_id);
        drop(store);
        Ok(SessionContext {
            workspace_registered: true,
            worktree,
            branch: branch_view(Some(head.unwrap_or(WorkspaceHead::Unreadable(
                "the workspace record cannot be used",
            )))),
        })
    }

    /// The Git status of a session's workspace for the `main` window's Git
    /// status tab (ADR-0085): the branch and a bounded list of changed paths.
    ///
    /// The repository is read in process by `gix` with no program run and no
    /// configuration outside the repository itself. The workspace comes from
    /// the session's recorded, registered workspace, never from the webview.
    /// A folder that is not a repository is a normal state.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown session, `unknown_workspace` when the
    /// session's workspace is not registered here, `busy`, `control`, or
    /// `internal`.
    pub fn workspace_git_status(
        &self,
        request: SessionRequest,
    ) -> Result<GitStatusView, DesktopError> {
        let Some((store, workspace_id)) = self.session_workspace(request)? else {
            return Err(DesktopError::unknown_workspace());
        };
        let head = workspace_head(&store, workspace_id);
        let scope = status_scope(&store, workspace_id)
            .map_err(|error| DesktopError::from_control(&error))?;
        // The status run can take seconds, and the open store is the settings
        // lock: release it first so a send or a settings change is not refused
        // as busy meanwhile. The run reopens the workspace by its identities.
        drop(store);
        let status = workspace_status(&scope);
        let branch = branch_view(Some(head.unwrap_or(WorkspaceHead::Unreadable(
            "the workspace record cannot be used",
        ))));
        Ok(git_status_view(branch, status))
    }

    /// The connection a session's next turn uses, where that choice comes from,
    /// the session's model, and the connections that may be chosen, for the
    /// `main` window's composer and status bar (ADR-0064, ADR-0071). With no
    /// session it describes the default: the global selection, or the launch
    /// endpoint. It names profiles, kinds, and endpoints only, never a
    /// credential, and reads no native credential store.
    ///
    /// A session whose recorded choice no longer holds is reported with
    /// `stale` set and still shows what was recorded.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown session, `busy`, `control`, or `internal`.
    pub fn connection_status(
        &self,
        request: ConnectionStatusRequest,
    ) -> Result<ConnectionStatus, DesktopError> {
        let inner = &self.inner;
        if let Some(session_id) = request.session_id {
            inner.resolve_path(session_id)?;
        }
        let store = inner.open_control()?;
        let (records, unreadable) = inner.session_records();
        let record = request
            .session_id
            .and_then(|session_id| records.get(&session_id));
        let saved_model = || {
            preferences::load(&inner.data_root)
                .ok()
                .flatten()
                .map(|saved| saved.model)
                .unwrap_or_default()
        };
        let model = record.map_or_else(saved_model, |record| record.model.clone());
        let fixed = inner.token.is_fixed();
        let (connection, origin, stale) = if fixed {
            (
                connection_view(inner, store.as_ref()),
                ConnectionOrigin::Launch,
                false,
            )
        } else {
            match record.map(|record| &record.connection) {
                None | Some(ChosenConnection::Follow {}) => (
                    connection_view(inner, store.as_ref()),
                    ConnectionOrigin::Default,
                    false,
                ),
                Some(ChosenConnection::Default { endpoint }) => (
                    ConnectionView {
                        endpoint: display_safe_line(endpoint),
                        source: ConnectionSourceView::Active,
                        profile: None,
                        kind: None,
                        subscription: false,
                        selectable: true,
                    },
                    ConnectionOrigin::Session,
                    *endpoint != inner.endpoint,
                ),
                Some(ChosenConnection::Profile {
                    name,
                    endpoint,
                    profile_id,
                }) => {
                    let holds = store.as_ref().is_some_and(|store| {
                        recorded_choice_holds(store, name, endpoint, *profile_id)
                    });
                    let profile = store
                        .as_ref()
                        .and_then(|store| store.provider_profile(name))
                        .map(|status| status.profile());
                    (
                        ConnectionView {
                            endpoint: display_safe_line(endpoint),
                            source: ConnectionSourceView::Active,
                            profile: Some(display_safe_line(name)),
                            kind: profile.map(|profile| profile.kind().as_str()),
                            subscription: profile.is_some_and(|profile| {
                                profile.auth() == ProviderAuth::Subscription
                            }),
                            selectable: true,
                        },
                        ConnectionOrigin::Session,
                        !holds,
                    )
                }
            }
        };
        let choices = match (&store, fixed) {
            (Some(store), false) => store
                .provider_profiles()
                .iter()
                .map(|status| status.profile())
                .filter_map(|profile| {
                    // A Claude Code connection is offered with its label; only
                    // a session can choose it (ADR-0111).
                    let endpoint = if profile.kind() == ProviderKind::ClaudeCode {
                        session_choice(store, profile.name()).ok()?.1
                    } else {
                        store.check_provider_selectable(profile.name()).ok()?;
                        profile.endpoint()?.as_str().to_owned()
                    };
                    Some(ConnectionChoice {
                        name: display_safe_line(profile.name()),
                        kind: profile.kind().as_str(),
                        endpoint: display_safe_line(&endpoint),
                        subscription: profile.auth() == ProviderAuth::Subscription,
                        active: !stale
                            && connection.profile.as_deref()
                                == Some(display_safe_line(profile.name()).as_str()),
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        drop(store);
        // The efforts of the connection shown; a turn re-checks its own
        // resolved endpoint (ADR-0102).
        let reasoning_efforts = reasoning_efforts(&connection.endpoint);
        Ok(ConnectionStatus {
            connection,
            origin,
            model,
            reasoning_effort: record.and_then(|record| record.reasoning_effort),
            reasoning_efforts,
            stale,
            session_choices_unreadable: unreadable,
            choices,
        })
    }

    /// The settings store, with the registered workspace a session was
    /// recorded in, or `None` when there is no store or the workspace is not
    /// registered here.
    pub(super) fn session_workspace(
        &self,
        request: SessionRequest,
    ) -> Result<Option<(ControlStore, WorkspaceId)>, DesktopError> {
        Ok(self
            .session_workspace_and_binding(request)?
            .map(|(store, workspace_id, _)| (store, workspace_id)))
    }

    /// As [`Self::session_workspace`], with whether the session index records
    /// a review skill binding for the session (ADR-0142).
    fn session_workspace_and_binding(
        &self,
        request: SessionRequest,
    ) -> Result<Option<(ControlStore, WorkspaceId, bool)>, DesktopError> {
        let inner = &self.inner;
        let recorded = inner.session_recorded_workspace(request.session_id)?;
        let Some((recorded, bound)) = recorded else {
            return Ok(None);
        };
        let Some(store) = inner.open_control()? else {
            return Ok(None);
        };
        let Some(workspace_id) = store
            .registered_workspace(recorded)
            .map(|workspace| workspace.id())
        else {
            return Ok(None);
        };
        Ok(Some((store, workspace_id, bound)))
    }
}

impl Inner {
    /// The workspace identifier a session's journal recorded at creation, and
    /// whether the index records a review skill binding for it (ADR-0142), or
    /// `None` when the index holds no metadata for the session.
    ///
    /// An unknown session triggers one bounded refresh and a retry, and a row
    /// that was written while a writer held the journal is read again. The
    /// identifier only selects a record; it grants nothing.
    pub(super) fn session_recorded_workspace(
        &self,
        session_id: uuid::Uuid,
    ) -> Result<Option<(uuid::Uuid, bool)>, DesktopError> {
        self.with_index(|state| {
            let lookup = |state: &super::state::IndexState| {
                state
                    .index
                    .session(session_id)
                    .map_err(|error| DesktopError::from_index(&error))
            };
            let session = match lookup(state)? {
                // A writer held the journal when the row was first written,
                // so nothing was read from it. Read that one journal again:
                // the writer may have finished, in this process or another.
                Some(session)
                    if session.state == IndexedState::Busy && session.workspace_id.is_none() =>
                {
                    state
                        .index
                        .refresh_session(session_id)
                        .map_err(|error| DesktopError::from_index(&error))?
                        .ok_or_else(|| DesktopError::not_found("session"))?
                }
                Some(session) => session,
                None => {
                    state.refresh_bounded(true)?;
                    lookup(state)?.ok_or_else(|| DesktopError::not_found("session"))?
                }
            };
            Ok(session
                .workspace_id
                .map(|workspace| (workspace, session.review_skill.is_some())))
        })
    }
}

/// The status bar's folders for a session worktree, or `None` when the
/// workspace is an ordinary one.
fn worktree_view(store: &ControlStore, workspace_id: WorkspaceId) -> Option<SessionWorktreeView> {
    let folder = |id| {
        folder_of_directory(
            store
                .workspace(id)
                .and_then(|workspace| workspace.directory_path()),
        )
    };
    store
        .worktree(workspace_id)
        .map(|record| SessionWorktreeView {
            workspace_folder: folder(record.parent_id()),
            folder: folder(record.id()),
        })
}

/// The status bar's view of a workspace's `HEAD`. `None` means no registered
/// workspace.
fn branch_view(head: Option<WorkspaceHead>) -> BranchView {
    let (state, name, note) = match head {
        None | Some(WorkspaceHead::NotRepository) => (BranchState::None, None, None),
        Some(WorkspaceHead::Branch(name)) => (BranchState::Branch, Some(name), None),
        Some(WorkspaceHead::Detached(commit)) => (BranchState::Detached, Some(commit), None),
        Some(WorkspaceHead::Unreadable(reason)) => {
            (BranchState::Unavailable, None, Some(reason.to_owned()))
        }
    };
    BranchView {
        state,
        name: name.map(|name| display_safe_line(&name)),
        note,
    }
}

/// Shape a workspace status for the wire. Paths are made display-safe here.
fn git_status_view(branch: BranchView, status: WorkspaceStatus) -> GitStatusView {
    let (state, note, paths, truncated) = match status {
        WorkspaceStatus::NotRepository => (GitStatusState::NotRepository, None, Vec::new(), false),
        WorkspaceStatus::Unavailable(reason) => (
            GitStatusState::Unavailable,
            Some(reason.to_owned()),
            Vec::new(),
            false,
        ),
        WorkspaceStatus::Changes { paths, truncated } => (
            GitStatusState::Ready,
            None,
            paths
                .into_iter()
                .map(|changed| GitPathView {
                    openable: git_path_openable(&changed),
                    path: display_safe_line(&changed.path),
                    index: changed.index.map(|state| match state {
                        IndexChange::Added => GitIndexState::Added,
                        IndexChange::Modified => GitIndexState::Modified,
                        IndexChange::Deleted => GitIndexState::Deleted,
                        IndexChange::Renamed => GitIndexState::Renamed,
                        IndexChange::TypeChange => GitIndexState::TypeChange,
                    }),
                    worktree: changed.worktree.map(|state| match state {
                        WorktreeChange::Modified => GitWorktreeState::Modified,
                        WorktreeChange::Deleted => GitWorktreeState::Deleted,
                        WorktreeChange::Untracked => GitWorktreeState::Untracked,
                        WorktreeChange::Conflicted => GitWorktreeState::Conflicted,
                    }),
                })
                .collect(),
            truncated,
        ),
    };
    GitStatusView {
        branch,
        state,
        note,
        paths,
        truncated,
    }
}

/// Whether a changed path names a file the Files menu can view or open
/// (ADR-0155): its name is valid Unicode and shown unchanged, it is not an
/// untracked folder, a deleted file, or an entry that Git or the disk records
/// as other than a regular file (a link, for one), and its `/`-separated
/// components pass
/// the same checks as a request, which Rust repeats when one arrives.
fn git_path_openable(changed: &ChangedPath) -> bool {
    let deleted = changed.worktree == Some(WorktreeChange::Deleted)
        || (changed.worktree.is_none() && changed.index == Some(IndexChange::Deleted));
    if changed.lossy || changed.not_file || deleted || changed.path.ends_with('/') {
        return false;
    }
    if display_safe_line(&changed.path) != changed.path {
        return false;
    }
    let components: Vec<String> = changed.path.split('/').map(str::to_owned).collect();
    validate_components(&components).is_ok_and(|path| !path.is_empty())
}

/// The setup and grants of the Claude Code connection `name`, or `None` for
/// any other profile (ADR-0111).
fn claude_code_view(store: &ControlStore, name: &str) -> Option<ClaudeCodeView> {
    let (profile_id, setup) = store.claude_code_setup(name).ok()?;
    Some(ClaudeCodeView {
        program: setup.program_display(),
        config_folder: display_safe_line(&setup.config_folder_display()),
        grants: store
            .claude_code_grants()
            .iter()
            .filter(|status| status.grant().profile_id() == profile_id)
            .map(|status| ClaudeCodeGrantView {
                role: status.grant().role().as_str(),
                directory: display_safe_line(&status.grant().directory_display()),
                state: grant_state_name(status.state()),
            })
            .collect(),
    })
}

/// The connection the next turn uses. The active connection is read from
/// `store`, the store the caller holds; with no store, none is active.
pub(super) fn connection_view(inner: &Inner, store: Option<&ControlStore>) -> ConnectionView {
    let launch = |source, name: Option<&String>| {
        let profile = name
            .and_then(|name| store?.provider_profile(name))
            .map(|status| status.profile());
        ConnectionView {
            endpoint: display_safe_line(&inner.endpoint),
            source,
            profile: name.map(|name| display_safe_line(name)),
            kind: profile.map(|profile| profile.kind().as_str()),
            subscription: profile
                .is_some_and(|profile| profile.auth() == ProviderAuth::Subscription),
            selectable: false,
        }
    };
    match &inner.token {
        TokenResolver::Source(TokenSource::Environment) => {
            launch(ConnectionSourceView::Environment, None)
        }
        TokenResolver::Source(TokenSource::Profile(name)) => {
            launch(ConnectionSourceView::Profile, Some(name))
        }
        TokenResolver::Injected(_) => launch(ConnectionSourceView::Injected, None),
        TokenResolver::Source(TokenSource::Active) => {
            let active = store
                .and_then(ControlStore::active_provider_profile)
                .map(|status| status.profile());
            ConnectionView {
                endpoint: display_safe_line(
                    active
                        .and_then(|profile| profile.endpoint())
                        .map_or(inner.endpoint.as_str(), |endpoint| endpoint.as_str()),
                ),
                source: ConnectionSourceView::Active,
                profile: active.map(|profile| display_safe_line(profile.name())),
                kind: active.map(|profile| profile.kind().as_str()),
                subscription: active
                    .is_some_and(|profile| profile.auth() == ProviderAuth::Subscription),
                selectable: true,
            }
        }
    }
}

const fn platform_name(platform: ProfilePlatform) -> &'static str {
    match platform {
        ProfilePlatform::Linux => "linux",
        ProfilePlatform::Windows => "windows",
    }
}

const fn access_name(access: ContainerGrantAccess) -> &'static str {
    match access {
        ContainerGrantAccess::ReadExecute => "read_execute",
        ContainerGrantAccess::ReadWrite => "read_write",
    }
}

const fn grant_state_name(state: ContainerGrantState) -> &'static str {
    match state {
        ContainerGrantState::Pending => "pending",
        ContainerGrantState::Active => "active",
        ContainerGrantState::Revoking => "revoking",
    }
}

#[cfg(test)]
mod git_path_tests {
    use super::*;

    fn changed(path: &str) -> ChangedPath {
        ChangedPath {
            path: path.to_owned(),
            lossy: false,
            index: None,
            worktree: Some(WorktreeChange::Modified),
            not_file: false,
        }
    }

    #[test]
    fn only_a_regular_file_with_an_acceptable_name_is_openable() {
        assert!(git_path_openable(&changed("src/lib.rs")));
        // A link, or a path Git records as a type change, is not.
        assert!(!git_path_openable(&ChangedPath {
            not_file: true,
            ..changed("src/config")
        }));
        assert!(!git_path_openable(&ChangedPath {
            lossy: true,
            ..changed("caf\u{fffd}.txt")
        }));
        assert!(!git_path_openable(&ChangedPath {
            worktree: Some(WorktreeChange::Deleted),
            ..changed("old.rs")
        }));
        assert!(!git_path_openable(&ChangedPath {
            index: Some(IndexChange::Deleted),
            worktree: None,
            ..changed("gone.rs")
        }));
        assert!(!git_path_openable(&changed("target/")));
        assert!(!git_path_openable(&changed("a/../b.rs")));
        assert!(!git_path_openable(&changed("bad\u{202e}name.rs")));
    }
}

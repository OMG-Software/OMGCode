//! The window policy: which webview may call which command.
//!
//! This is the second of two layers (ADR-0046 decision 2, ADR-0059 decision 2). Tauri's capability
//! files are the first. Every command handler calls [`authorize`] before doing
//! anything else, so a capability file edited by mistake cannot expose a decision
//! command to the wrong window. The calling label comes from the runtime, which
//! binds the IPC channel to the webview that owns it; page script cannot choose it.

use crate::error::CommandError;

/// The three webview windows. Labels are fixed at creation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowLabel {
    /// Session tree, transcripts, and chat.
    Main,
    /// The only window that may list, review, and decide approvals.
    Approvals,
    /// The only window that may read the full trusted configuration
    /// (ADR-0059). It renders no transcript, tool, or skill text.
    Settings,
}

impl WindowLabel {
    /// Every window, in creation order.
    pub const ALL: [Self; 3] = [Self::Main, Self::Approvals, Self::Settings];

    /// The label string passed to the window builder and matched in capabilities.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Approvals => "approvals",
            Self::Settings => "settings",
        }
    }
}

/// Every application command. The set is closed: adding a command means adding
/// a variant here, a name in `command_names.rs`, and a capability grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    AppInfo,
    SessionTree,
    SessionSearch,
    SessionTranscript,
    SessionArchive,
    SessionRestore,
    SessionInterrupt,
    WorkspaceList,
    SessionCreate,
    SessionSetup,
    ChatDefaults,
    ChatSend,
    ChatStatus,
    ChatCancel,
    ChatSubscribe,
    ApprovalsSummary,
    ApprovalsShowWindow,
    ApprovalsList,
    ApprovalDetail,
    ApprovalDecide,
    SettingsShowWindow,
    SettingsShowWorkspace,
    ChatPreferencesSave,
    SessionSkills,
    SessionContext,
    WorkspaceEntries,
    WorkspaceGitStatus,
    WorkspaceFileView,
    WorkspaceFileHandlers,
    WorkspaceFileOpenWith,
    WorkspaceFileDiff,
    ConnectionStatus,
    ConnectionSelect,
    SessionModelSelect,
    SessionEffortSelect,
    ChatModels,
    SessionContextBreakdown,
    SettingsOverview,
    SettingsChooseRoot,
    SettingsRegisterWorkspace,
    SettingsSetPermissions,
    SettingsChoosePackageCache,
    SettingsClearPackageCache,
    SettingsSelectConnection,
    SettingsAddConnection,
    SettingsRemoveConnection,
    SettingsSignInChatGpt,
    SettingsCancelChatGptSignIn,
    SettingsChatGptSignInAddress,
    SettingsSignOutChatGpt,
    SettingsSetApiKey,
    SettingsClearScope,
    SettingsRepairDataFolder,
    SettingsSaveChatDefaults,
    SettingsSetWorkspaceInstructions,
    SettingsImportSkill,
    SettingsImportReviewSkill,
    SettingsSetSkillState,
    SettingsRemoveSkill,
    SettingsUpdateSkill,
    SettingsUnregisterWorkspace,
    SessionProcesses,
    SettingsAddToolchainProfile,
    SettingsRemoveToolchainProfile,
    SettingsAddPackageProfile,
    SettingsRemovePackageProfile,
    SettingsGrantContainerFolder,
    SettingsRevokeContainerGrant,
    SettingsAddWebFetchHost,
    SettingsRemoveWebFetchHost,
    SettingsAddGrantedFolder,
    SettingsSetGrantedFolderAccess,
    SettingsRemoveGrantedFolder,
    SessionWebAudit,
    SettingsDiscoverToolchains,
    SettingsAddDiscoveredProfiles,
    SettingsAssignToolchainProfile,
    SettingsUnassignToolchainProfile,
    SettingsSelectSourceControlAccount,
    SettingsDeselectSourceControlAccount,
    SettingsAddClaudeCode,
    SettingsGrantClaudeCode,
    SettingsRevokeClaudeCode,
    TerminalOpen,
    TerminalInput,
    TerminalResize,
    TerminalAck,
    TerminalClose,
    SettingsSetGitIdentity,
    SettingsClearGitIdentity,
    SettingsGrantGitWorkerFolder,
    SettingsRepairAccess,
    SettingsAddReviewHost,
    SettingsSetReviewHostToken,
    SettingsRemoveReviewHost,
    SettingsSignInGitHub,
    SettingsCancelGitHubSignIn,
    SettingsGitHubSignInCode,
    SettingsLogInSourceControl,
    SettingsLogInSourceControlAgain,
    SettingsCancelSourceControlLogIn,
    ReviewSkills,
    ReviewStart,
    ReviewProgress,
    ReviewCancel,
    ReviewInfo,
    ReviewRemove,
    SettingsFinishSetup,
    SettingsUpdates,
    SettingsSetUpdateCheck,
    SettingsCheckForUpdates,
    UpdateCheck,
    UpdateDownload,
    UpdateDismiss,
    SettingsChooseWorktreeRoot,
    SettingsResetWorktreeRoot,
    WorktreeOffer,
    WorktreeRemove,
    WorkspaceAccountSelect,
    SettingsMemories,
    SettingsMemoryAdd,
    SettingsMemoryUpdate,
    SettingsMemoryDelete,
    SettingsSetMemorySwitches,
    SettingsMemoryPreview,
}

impl Command {
    /// All commands, in the order of `command_names.rs`.
    pub const ALL: [Self; 125] = [
        Self::AppInfo,
        Self::SessionTree,
        Self::SessionSearch,
        Self::SessionTranscript,
        Self::SessionArchive,
        Self::SessionRestore,
        Self::SessionInterrupt,
        Self::WorkspaceList,
        Self::SessionCreate,
        Self::SessionSetup,
        Self::ChatDefaults,
        Self::ChatSend,
        Self::ChatStatus,
        Self::ChatCancel,
        Self::ChatSubscribe,
        Self::ApprovalsSummary,
        Self::ApprovalsShowWindow,
        Self::ApprovalsList,
        Self::ApprovalDetail,
        Self::ApprovalDecide,
        Self::SettingsShowWindow,
        Self::SettingsShowWorkspace,
        Self::ChatPreferencesSave,
        Self::SessionSkills,
        Self::SessionContext,
        Self::WorkspaceEntries,
        Self::WorkspaceGitStatus,
        Self::WorkspaceFileView,
        Self::WorkspaceFileHandlers,
        Self::WorkspaceFileOpenWith,
        Self::WorkspaceFileDiff,
        Self::ConnectionStatus,
        Self::ConnectionSelect,
        Self::SessionModelSelect,
        Self::SessionEffortSelect,
        Self::ChatModels,
        Self::SessionContextBreakdown,
        Self::SettingsOverview,
        Self::SettingsChooseRoot,
        Self::SettingsRegisterWorkspace,
        Self::SettingsSetPermissions,
        Self::SettingsChoosePackageCache,
        Self::SettingsClearPackageCache,
        Self::SettingsSelectConnection,
        Self::SettingsAddConnection,
        Self::SettingsRemoveConnection,
        Self::SettingsSignInChatGpt,
        Self::SettingsCancelChatGptSignIn,
        Self::SettingsChatGptSignInAddress,
        Self::SettingsSignOutChatGpt,
        Self::SettingsSetApiKey,
        Self::SettingsClearScope,
        Self::SettingsRepairDataFolder,
        Self::SettingsSaveChatDefaults,
        Self::SettingsSetWorkspaceInstructions,
        Self::SettingsImportSkill,
        Self::SettingsImportReviewSkill,
        Self::SettingsSetSkillState,
        Self::SettingsRemoveSkill,
        Self::SettingsUpdateSkill,
        Self::SettingsUnregisterWorkspace,
        Self::SessionProcesses,
        Self::SettingsAddToolchainProfile,
        Self::SettingsRemoveToolchainProfile,
        Self::SettingsAddPackageProfile,
        Self::SettingsRemovePackageProfile,
        Self::SettingsGrantContainerFolder,
        Self::SettingsRevokeContainerGrant,
        Self::SettingsAddWebFetchHost,
        Self::SettingsRemoveWebFetchHost,
        Self::SettingsAddGrantedFolder,
        Self::SettingsSetGrantedFolderAccess,
        Self::SettingsRemoveGrantedFolder,
        Self::SessionWebAudit,
        Self::SettingsDiscoverToolchains,
        Self::SettingsAddDiscoveredProfiles,
        Self::SettingsAssignToolchainProfile,
        Self::SettingsUnassignToolchainProfile,
        Self::SettingsSelectSourceControlAccount,
        Self::SettingsDeselectSourceControlAccount,
        Self::SettingsAddClaudeCode,
        Self::SettingsGrantClaudeCode,
        Self::SettingsRevokeClaudeCode,
        Self::TerminalOpen,
        Self::TerminalInput,
        Self::TerminalResize,
        Self::TerminalAck,
        Self::TerminalClose,
        Self::SettingsSetGitIdentity,
        Self::SettingsClearGitIdentity,
        Self::SettingsGrantGitWorkerFolder,
        Self::SettingsRepairAccess,
        Self::SettingsAddReviewHost,
        Self::SettingsSetReviewHostToken,
        Self::SettingsRemoveReviewHost,
        Self::SettingsSignInGitHub,
        Self::SettingsCancelGitHubSignIn,
        Self::SettingsGitHubSignInCode,
        Self::SettingsLogInSourceControl,
        Self::SettingsLogInSourceControlAgain,
        Self::SettingsCancelSourceControlLogIn,
        Self::ReviewSkills,
        Self::ReviewStart,
        Self::ReviewProgress,
        Self::ReviewCancel,
        Self::ReviewInfo,
        Self::ReviewRemove,
        Self::SettingsFinishSetup,
        Self::SettingsUpdates,
        Self::SettingsSetUpdateCheck,
        Self::SettingsCheckForUpdates,
        Self::UpdateCheck,
        Self::UpdateDownload,
        Self::UpdateDismiss,
        Self::SettingsChooseWorktreeRoot,
        Self::SettingsResetWorktreeRoot,
        Self::WorktreeOffer,
        Self::WorktreeRemove,
        Self::WorkspaceAccountSelect,
        Self::SettingsMemories,
        Self::SettingsMemoryAdd,
        Self::SettingsMemoryUpdate,
        Self::SettingsMemoryDelete,
        Self::SettingsSetMemorySwitches,
        Self::SettingsMemoryPreview,
    ];

    /// The command name exactly as the frontend invokes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::AppInfo => "app_info",
            Self::SessionTree => "session_tree",
            Self::SessionSearch => "session_search",
            Self::SessionTranscript => "session_transcript",
            Self::SessionArchive => "session_archive",
            Self::SessionRestore => "session_restore",
            Self::SessionInterrupt => "session_interrupt",
            Self::WorkspaceList => "workspace_list",
            Self::SessionCreate => "session_create",
            Self::SessionSetup => "session_setup",
            Self::ChatDefaults => "chat_defaults",
            Self::ChatSend => "chat_send",
            Self::ChatStatus => "chat_status",
            Self::ChatCancel => "chat_cancel",
            Self::ChatSubscribe => "chat_subscribe",
            Self::ApprovalsSummary => "approvals_summary",
            Self::ApprovalsShowWindow => "approvals_show_window",
            Self::ApprovalsList => "approvals_list",
            Self::ApprovalDetail => "approval_detail",
            Self::ApprovalDecide => "approval_decide",
            Self::SettingsShowWindow => "settings_show_window",
            Self::SettingsShowWorkspace => "settings_show_workspace",
            Self::ChatPreferencesSave => "chat_preferences_save",
            Self::SessionSkills => "session_skills",
            Self::SessionContext => "session_context",
            Self::WorkspaceEntries => "workspace_entries",
            Self::WorkspaceGitStatus => "workspace_git_status",
            Self::WorkspaceFileView => "workspace_file_view",
            Self::WorkspaceFileHandlers => "workspace_file_handlers",
            Self::WorkspaceFileOpenWith => "workspace_file_open_with",
            Self::WorkspaceFileDiff => "workspace_file_diff",
            Self::ConnectionStatus => "connection_status",
            Self::ConnectionSelect => "connection_select",
            Self::SessionModelSelect => "session_model_select",
            Self::SessionEffortSelect => "session_effort_select",
            Self::ChatModels => "chat_models",
            Self::SessionContextBreakdown => "session_context_breakdown",
            Self::SettingsOverview => "settings_overview",
            Self::SettingsChooseRoot => "settings_choose_root",
            Self::SettingsRegisterWorkspace => "settings_register_workspace",
            Self::SettingsSetPermissions => "settings_set_permissions",
            Self::SettingsChoosePackageCache => "settings_choose_package_cache",
            Self::SettingsClearPackageCache => "settings_clear_package_cache",
            Self::SettingsSelectConnection => "settings_select_connection",
            Self::SettingsAddConnection => "settings_add_connection",
            Self::SettingsRemoveConnection => "settings_remove_connection",
            Self::SettingsSignInChatGpt => "settings_sign_in_chatgpt",
            Self::SettingsCancelChatGptSignIn => "settings_cancel_chatgpt_sign_in",
            Self::SettingsChatGptSignInAddress => "settings_chatgpt_sign_in_address",
            Self::SettingsSignOutChatGpt => "settings_sign_out_chatgpt",
            Self::SettingsSetApiKey => "settings_set_api_key",
            Self::SettingsClearScope => "settings_clear_scope",
            Self::SettingsRepairDataFolder => "settings_repair_data_folder",
            Self::SettingsSaveChatDefaults => "settings_save_chat_defaults",
            Self::SettingsSetWorkspaceInstructions => "settings_set_workspace_instructions",
            Self::SettingsImportSkill => "settings_import_skill",
            Self::SettingsImportReviewSkill => "settings_import_review_skill",
            Self::SettingsSetSkillState => "settings_set_skill_state",
            Self::SettingsRemoveSkill => "settings_remove_skill",
            Self::SettingsUpdateSkill => "settings_update_skill",
            Self::SettingsUnregisterWorkspace => "settings_unregister_workspace",
            Self::SessionProcesses => "session_processes",
            Self::SettingsAddToolchainProfile => "settings_add_toolchain_profile",
            Self::SettingsRemoveToolchainProfile => "settings_remove_toolchain_profile",
            Self::SettingsAddPackageProfile => "settings_add_package_profile",
            Self::SettingsRemovePackageProfile => "settings_remove_package_profile",
            Self::SettingsGrantContainerFolder => "settings_grant_container_folder",
            Self::SettingsRevokeContainerGrant => "settings_revoke_container_grant",
            Self::SettingsAddWebFetchHost => "settings_add_web_fetch_host",
            Self::SettingsRemoveWebFetchHost => "settings_remove_web_fetch_host",
            Self::SettingsAddGrantedFolder => "settings_add_granted_folder",
            Self::SettingsSetGrantedFolderAccess => "settings_set_granted_folder_access",
            Self::SettingsRemoveGrantedFolder => "settings_remove_granted_folder",
            Self::SessionWebAudit => "session_web_audit",
            Self::SettingsDiscoverToolchains => "settings_discover_toolchains",
            Self::SettingsAddDiscoveredProfiles => "settings_add_discovered_profiles",
            Self::SettingsAssignToolchainProfile => "settings_assign_toolchain_profile",
            Self::SettingsUnassignToolchainProfile => "settings_unassign_toolchain_profile",
            Self::SettingsSelectSourceControlAccount => "settings_select_source_control_account",
            Self::SettingsDeselectSourceControlAccount => {
                "settings_deselect_source_control_account"
            }
            Self::SettingsAddClaudeCode => "settings_add_claude_code",
            Self::SettingsGrantClaudeCode => "settings_grant_claude_code",
            Self::SettingsRevokeClaudeCode => "settings_revoke_claude_code",
            Self::TerminalOpen => "terminal_open",
            Self::TerminalInput => "terminal_input",
            Self::TerminalResize => "terminal_resize",
            Self::TerminalAck => "terminal_ack",
            Self::TerminalClose => "terminal_close",
            Self::SettingsSetGitIdentity => "settings_set_git_identity",
            Self::SettingsClearGitIdentity => "settings_clear_git_identity",
            Self::SettingsGrantGitWorkerFolder => "settings_grant_git_worker_folder",
            Self::SettingsRepairAccess => "settings_repair_access",
            Self::SettingsAddReviewHost => "settings_add_review_host",
            Self::SettingsSetReviewHostToken => "settings_set_review_host_token",
            Self::SettingsRemoveReviewHost => "settings_remove_review_host",
            Self::SettingsSignInGitHub => "settings_sign_in_github",
            Self::SettingsCancelGitHubSignIn => "settings_cancel_github_sign_in",
            Self::SettingsGitHubSignInCode => "settings_github_sign_in_code",
            Self::SettingsLogInSourceControl => "settings_log_in_source_control",
            Self::SettingsLogInSourceControlAgain => "settings_log_in_source_control_again",
            Self::SettingsCancelSourceControlLogIn => "settings_cancel_source_control_log_in",
            Self::ReviewSkills => "review_skills",
            Self::ReviewStart => "review_start",
            Self::ReviewProgress => "review_progress",
            Self::ReviewCancel => "review_cancel",
            Self::ReviewInfo => "review_info",
            Self::ReviewRemove => "review_remove",
            Self::SettingsFinishSetup => "settings_finish_setup",
            Self::SettingsUpdates => "settings_updates",
            Self::SettingsSetUpdateCheck => "settings_set_update_check",
            Self::SettingsCheckForUpdates => "settings_check_for_updates",
            Self::UpdateCheck => "update_check",
            Self::UpdateDownload => "update_download",
            Self::UpdateDismiss => "update_dismiss",
            Self::SettingsChooseWorktreeRoot => "settings_choose_worktree_root",
            Self::SettingsResetWorktreeRoot => "settings_reset_worktree_root",
            Self::WorktreeOffer => "worktree_offer",
            Self::WorktreeRemove => "worktree_remove",
            Self::WorkspaceAccountSelect => "workspace_account_select",
            Self::SettingsMemories => "settings_memories",
            Self::SettingsMemoryAdd => "settings_memory_add",
            Self::SettingsMemoryUpdate => "settings_memory_update",
            Self::SettingsMemoryDelete => "settings_memory_delete",
            Self::SettingsSetMemorySwitches => "settings_set_memory_switches",
            Self::SettingsMemoryPreview => "settings_memory_preview",
        }
    }

    /// The one window allowed to call this command.
    #[must_use]
    pub const fn window(self) -> WindowLabel {
        match self {
            Self::ApprovalsList | Self::ApprovalDetail | Self::ApprovalDecide => {
                WindowLabel::Approvals
            }
            Self::SettingsOverview
            | Self::SettingsChooseRoot
            | Self::SettingsChooseWorktreeRoot
            | Self::SettingsResetWorktreeRoot
            | Self::SettingsRegisterWorkspace
            | Self::SettingsSetPermissions
            | Self::SettingsChoosePackageCache
            | Self::SettingsClearPackageCache
            | Self::SettingsSelectConnection
            | Self::SettingsAddConnection
            | Self::SettingsRemoveConnection
            | Self::SettingsSignInChatGpt
            | Self::SettingsCancelChatGptSignIn
            | Self::SettingsChatGptSignInAddress
            | Self::SettingsSignOutChatGpt
            | Self::SettingsSetApiKey
            | Self::SettingsClearScope
            | Self::SettingsRepairDataFolder
            | Self::SettingsSaveChatDefaults
            | Self::SettingsSetWorkspaceInstructions
            | Self::SettingsImportSkill
            | Self::SettingsImportReviewSkill
            | Self::SettingsSetSkillState
            | Self::SettingsRemoveSkill
            | Self::SettingsUpdateSkill
            | Self::SettingsUnregisterWorkspace
            | Self::SettingsAddToolchainProfile
            | Self::SettingsRemoveToolchainProfile
            | Self::SettingsAddPackageProfile
            | Self::SettingsRemovePackageProfile
            | Self::SettingsGrantContainerFolder
            | Self::SettingsRevokeContainerGrant
            | Self::SettingsAddWebFetchHost
            | Self::SettingsRemoveWebFetchHost
            | Self::SettingsAddGrantedFolder
            | Self::SettingsSetGrantedFolderAccess
            | Self::SettingsRemoveGrantedFolder
            | Self::SettingsDiscoverToolchains
            | Self::SettingsAddDiscoveredProfiles
            | Self::SettingsAssignToolchainProfile
            | Self::SettingsUnassignToolchainProfile
            | Self::SettingsSelectSourceControlAccount
            | Self::SettingsDeselectSourceControlAccount
            | Self::SettingsAddClaudeCode
            | Self::SettingsGrantClaudeCode
            | Self::SettingsRevokeClaudeCode
            | Self::SettingsSetGitIdentity
            | Self::SettingsFinishSetup
            | Self::SettingsClearGitIdentity
            | Self::SettingsGrantGitWorkerFolder
            | Self::SettingsRepairAccess
            | Self::SettingsAddReviewHost
            | Self::SettingsSetReviewHostToken
            | Self::SettingsRemoveReviewHost
            | Self::SettingsSignInGitHub
            | Self::SettingsCancelGitHubSignIn
            | Self::SettingsGitHubSignInCode
            | Self::SettingsLogInSourceControl
            | Self::SettingsLogInSourceControlAgain
            | Self::SettingsCancelSourceControlLogIn
            | Self::SettingsUpdates
            | Self::SettingsSetUpdateCheck
            | Self::SettingsCheckForUpdates
            | Self::SettingsMemories
            | Self::SettingsMemoryAdd
            | Self::SettingsMemoryUpdate
            | Self::SettingsMemoryDelete
            | Self::SettingsSetMemorySwitches
            | Self::SettingsMemoryPreview => WindowLabel::Settings,
            Self::AppInfo
            | Self::SessionTree
            | Self::SessionSearch
            | Self::SessionTranscript
            | Self::SessionArchive
            | Self::SessionRestore
            | Self::SessionInterrupt
            | Self::WorkspaceList
            | Self::SessionCreate
            | Self::SessionSetup
            | Self::ChatDefaults
            | Self::ChatSend
            | Self::ChatStatus
            | Self::ChatCancel
            | Self::ChatSubscribe
            | Self::ApprovalsSummary
            | Self::ApprovalsShowWindow
            | Self::SettingsShowWindow
            | Self::SettingsShowWorkspace
            | Self::ChatPreferencesSave
            | Self::SessionSkills
            | Self::SessionContext
            | Self::WorkspaceEntries
            | Self::WorkspaceGitStatus
            | Self::WorkspaceFileView
            | Self::WorkspaceFileHandlers
            | Self::WorkspaceFileOpenWith
            | Self::WorkspaceFileDiff
            | Self::ConnectionStatus
            | Self::ConnectionSelect
            | Self::SessionModelSelect
            | Self::SessionEffortSelect
            | Self::ChatModels
            | Self::SessionContextBreakdown
            | Self::SessionProcesses
            | Self::SessionWebAudit
            | Self::TerminalOpen
            | Self::TerminalInput
            | Self::TerminalResize
            | Self::TerminalAck
            | Self::TerminalClose
            | Self::ReviewSkills
            | Self::ReviewStart
            | Self::ReviewProgress
            | Self::ReviewCancel
            | Self::ReviewInfo
            | Self::ReviewRemove
            | Self::UpdateCheck
            | Self::UpdateDownload
            | Self::UpdateDismiss
            | Self::WorktreeOffer
            | Self::WorktreeRemove
            | Self::WorkspaceAccountSelect => WindowLabel::Main,
        }
    }
}

/// Allows `command` only when `caller_label` is exactly its window's label.
///
/// Call this first in every handler, with the label of the webview that sent
/// the request (never a label taken from the request body). An unknown or empty
/// label is refused.
///
/// # Errors
///
/// Returns `forbidden_window` when the caller is not the command's window.
pub fn authorize(command: Command, caller_label: &str) -> Result<(), CommandError> {
    if caller_label == command.window().as_str() {
        Ok(())
    } else {
        Err(CommandError::forbidden_window())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    include!("command_names.rs");

    fn with_window(window: WindowLabel) -> Vec<Command> {
        Command::ALL
            .into_iter()
            .filter(|command| command.window() == window)
            .collect()
    }

    #[test]
    fn every_command_has_exactly_one_window_and_the_counts_match() {
        assert_eq!(Command::ALL.len(), 125);
        assert_eq!(with_window(WindowLabel::Main).len(), 53);
        assert_eq!(with_window(WindowLabel::Approvals).len(), 3);
        assert_eq!(with_window(WindowLabel::Settings).len(), 69);
    }

    #[test]
    fn approval_commands_are_approvals_only() {
        for command in [
            Command::ApprovalsList,
            Command::ApprovalDetail,
            Command::ApprovalDecide,
        ] {
            assert_eq!(command.window(), WindowLabel::Approvals);
            assert_eq!(authorize(command, "approvals"), Ok(()));
            for label in [
                "main",
                "settings",
                "unknown",
                "",
                "Approvals",
                "approvals ",
                "main\0",
            ] {
                assert_eq!(
                    authorize(command, label),
                    Err(CommandError::forbidden_window()),
                    "{} must be refused for {label:?}",
                    command.name()
                );
            }
        }
    }

    #[test]
    fn main_commands_are_refused_for_every_other_label() {
        for command in with_window(WindowLabel::Main) {
            assert_eq!(authorize(command, "main"), Ok(()));
            for label in ["approvals", "settings", "unknown", ""] {
                assert_eq!(
                    authorize(command, label),
                    Err(CommandError::forbidden_window()),
                    "{} must be refused for {label:?}",
                    command.name()
                );
            }
        }
    }

    #[test]
    fn settings_commands_are_settings_only() {
        for command in with_window(WindowLabel::Settings) {
            assert_eq!(authorize(command, "settings"), Ok(()));
            for label in ["main", "approvals", "Settings", "settings ", "unknown", ""] {
                assert_eq!(
                    authorize(command, label),
                    Err(CommandError::forbidden_window()),
                    "{} must be refused for {label:?}",
                    command.name()
                );
            }
        }
    }

    #[test]
    fn web_fetch_host_commands_are_refused_for_main_and_approvals() {
        for command in [
            Command::SettingsAddWebFetchHost,
            Command::SettingsRemoveWebFetchHost,
        ] {
            assert_eq!(command.window(), WindowLabel::Settings);
            assert_eq!(authorize(command, "settings"), Ok(()));
            for label in ["main", "approvals"] {
                assert_eq!(
                    authorize(command, label),
                    Err(CommandError::forbidden_window()),
                    "{} must be refused for {label:?}",
                    command.name()
                );
            }
        }
    }

    #[test]
    fn granted_folder_commands_are_refused_for_main_and_approvals() {
        for command in [
            Command::SettingsAddGrantedFolder,
            Command::SettingsSetGrantedFolderAccess,
            Command::SettingsRemoveGrantedFolder,
        ] {
            assert_eq!(command.window(), WindowLabel::Settings);
            assert_eq!(authorize(command, "settings"), Ok(()));
            for label in ["main", "approvals"] {
                assert_eq!(
                    authorize(command, label),
                    Err(CommandError::forbidden_window()),
                    "{} must be refused for {label:?}",
                    command.name()
                );
            }
        }
    }

    #[test]
    fn file_view_and_open_with_commands_are_main_only() {
        for command in [
            Command::WorkspaceFileView,
            Command::WorkspaceFileHandlers,
            Command::WorkspaceFileOpenWith,
            Command::WorkspaceFileDiff,
        ] {
            assert_eq!(command.window(), WindowLabel::Main);
            assert_eq!(authorize(command, "main"), Ok(()));
            for label in ["approvals", "settings", "unknown", "", "Main", "main "] {
                assert_eq!(
                    authorize(command, label),
                    Err(CommandError::forbidden_window()),
                    "{} must be refused for {label:?}",
                    command.name()
                );
            }
        }
    }

    #[test]
    fn update_commands_keep_to_their_windows() {
        // ADR-0162: the switch and Check now in settings; the notice in main.
        for (command, window) in [
            (Command::SettingsUpdates, WindowLabel::Settings),
            (Command::SettingsSetUpdateCheck, WindowLabel::Settings),
            (Command::SettingsCheckForUpdates, WindowLabel::Settings),
            (Command::UpdateCheck, WindowLabel::Main),
            (Command::UpdateDownload, WindowLabel::Main),
            (Command::UpdateDismiss, WindowLabel::Main),
        ] {
            assert_eq!(authorize(command, window.as_str()), Ok(()));
            for other in WindowLabel::ALL
                .into_iter()
                .filter(|label| *label != window)
            {
                assert_eq!(
                    authorize(command, other.as_str()),
                    Err(CommandError::forbidden_window()),
                    "{} must be refused for {other:?}",
                    command.name()
                );
            }
        }
    }

    #[test]
    fn memory_commands_are_settings_only() {
        // ADR-0169: only the settings window reads or changes saved memories.
        for command in [
            Command::SettingsMemories,
            Command::SettingsMemoryAdd,
            Command::SettingsMemoryUpdate,
            Command::SettingsMemoryDelete,
            Command::SettingsSetMemorySwitches,
            Command::SettingsMemoryPreview,
        ] {
            assert_eq!(authorize(command, WindowLabel::Settings.as_str()), Ok(()));
            for other in WindowLabel::ALL
                .into_iter()
                .filter(|label| *label != WindowLabel::Settings)
            {
                assert_eq!(
                    authorize(command, other.as_str()),
                    Err(CommandError::forbidden_window()),
                    "{} must be refused for {other:?}",
                    command.name()
                );
            }
        }
    }

    #[test]
    fn worktree_commands_keep_to_their_windows() {
        // ADR-0164: the worktree root in settings; the removal offer in main.
        for (command, window) in [
            (Command::SettingsChooseWorktreeRoot, WindowLabel::Settings),
            (Command::SettingsResetWorktreeRoot, WindowLabel::Settings),
            (Command::WorktreeOffer, WindowLabel::Main),
            (Command::WorktreeRemove, WindowLabel::Main),
            // ADR-0183: the new-session dialog's account choice.
            (Command::WorkspaceAccountSelect, WindowLabel::Main),
        ] {
            assert_eq!(authorize(command, window.as_str()), Ok(()));
            for other in WindowLabel::ALL
                .into_iter()
                .filter(|label| *label != window)
            {
                assert_eq!(
                    authorize(command, other.as_str()),
                    Err(CommandError::forbidden_window()),
                    "{} must be refused for {other:?}",
                    command.name()
                );
            }
        }
    }

    #[test]
    fn terminal_commands_are_main_only() {
        for command in [
            Command::TerminalOpen,
            Command::TerminalInput,
            Command::TerminalResize,
            Command::TerminalAck,
            Command::TerminalClose,
        ] {
            assert_eq!(command.window(), WindowLabel::Main);
            assert_eq!(authorize(command, "main"), Ok(()));
            for label in ["approvals", "settings", "unknown", "", "Main", "main "] {
                assert_eq!(
                    authorize(command, label),
                    Err(CommandError::forbidden_window()),
                    "{} must be refused for {label:?}",
                    command.name()
                );
            }
        }
    }

    #[test]
    fn window_labels_are_distinct() {
        let labels: BTreeSet<&str> = WindowLabel::ALL.iter().map(|w| w.as_str()).collect();
        assert_eq!(labels.len(), WindowLabel::ALL.len());
    }

    #[test]
    fn names_are_unique_snake_case() {
        let names: BTreeSet<&str> = Command::ALL.iter().map(|c| c.name()).collect();
        assert_eq!(names.len(), Command::ALL.len());
        for name in names {
            assert!(!name.is_empty());
            assert!(
                name.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                "{name} is not snake_case"
            );
            assert!(!name.starts_with('_') && !name.ends_with('_') && !name.contains("__"));
        }
    }

    #[test]
    fn shared_name_list_has_unique_names_matching_the_enum() {
        let shared: BTreeSet<&str> = COMMAND_NAMES.iter().copied().collect();
        assert_eq!(COMMAND_NAMES.len(), 125);
        assert_eq!(shared.len(), 125);
        let from_enum: Vec<&str> = Command::ALL.iter().map(|c| c.name()).collect();
        assert_eq!(from_enum, COMMAND_NAMES);
    }
}

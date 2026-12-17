//! The one failure shape the desktop commands return.
//!
//! A [`DesktopError`] serializes as exactly `{ "code": string, "message":
//! string }`. The code is a stable `snake_case` identifier that the interface
//! may branch on. The message is short English text. It never carries an
//! absolute path, recorded file content, or the local server token: every
//! message is fixed text, a static reason from core, or the message of an
//! [`AppError`], which the application layer already keeps free of secrets.

use std::fmt;

use omgcode_core::control::{
    ControlError, CredentialError, CredentialId, ProviderCredentialError, ReviewHostCredentialError,
};
use omgcode_core::provider::github_device::GitHubSignInError;
use omgcode_core::session::SessionError;
use omgcode_core::session_index::IndexError;
use omgcode_core::turn::ReviewError;
use serde::Serialize;

use crate::error::{AppError, ErrorKind};

/// A controlled failure of one desktop command.
///
/// Codes defined by this service: `busy`, `invalid_journal`, `review_expired`,
/// `review_mismatch`, `not_found`, `invalid_request`, `archived`,
/// `turn_running`, `turn_open`, `too_many_turns`, `not_pending`,
/// `writers_stopped_required`, `unknown_workspace`, `shutting_down`,
/// `review_closed`, `review_refused`, `terminal_unavailable`,
/// `update_check_off` and core's `update_*` codes (ADR-0162), core's memory
/// store codes (`memory_*`, ADR-0168), the codes core
/// gives a failed review start (`review_*`, ADR-0144), and `internal`. Failures that come from the application layer keep their
/// [`ErrorKind`] code (`provider`, `session`, `control`, `context`,
/// `permission`, `turn`, and the others).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DesktopError {
    code: &'static str,
    message: String,
}

impl DesktopError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// A skill registry or import failure with core's stable code (ADR-0082).
    pub(crate) fn skill(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(code, message)
    }

    /// A memory store failure with core's stable `memory_*` code (ADR-0168).
    pub(crate) fn memory(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(code, message)
    }

    /// A toolchain, package-network, or container-grant failure with a fixed
    /// message (ADR-0088).
    pub(crate) fn execution(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(code, message)
    }

    /// The stable machine-readable code.
    pub const fn code(&self) -> &'static str {
        self.code
    }

    /// The short human-readable message.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// A journal, the settings store, or the index is held elsewhere. Retry later.
    pub(crate) fn busy() -> Self {
        Self::new(
            "busy",
            "The data is in use by another operation. Try again shortly.",
        )
    }

    /// **Check for updates** is off (ADR-0162).
    pub(crate) fn update_check_off() -> Self {
        Self::new(
            "update_check_off",
            "Check for updates is off. Turn it on in Settings first.",
        )
    }

    /// A failed update download, with core's code and a message without a
    /// path (ADR-0162).
    pub(crate) fn update(error: &omgcode_core::update_check::UpdateError) -> Self {
        Self::new(error.code(), error.display_message())
    }

    /// The session's journal failed validation.
    pub(crate) fn invalid_journal() -> Self {
        Self::new("invalid_journal", "The session journal failed validation.")
    }

    /// The review token is missing, used, or older than its lifetime.
    pub(crate) fn review_expired() -> Self {
        Self::new(
            "review_expired",
            "The review has expired. Open the approval again.",
        )
    }

    /// The review token does not belong to this approval.
    pub(crate) fn review_mismatch() -> Self {
        Self::new(
            "review_mismatch",
            "The review does not match this approval. Open the approval again.",
        )
    }

    /// No such session or approval.
    pub(crate) fn not_found(what: &'static str) -> Self {
        Self::new("not_found", format!("The {what} was not found."))
    }

    /// The request is not acceptable as sent.
    pub(crate) fn invalid_request(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message)
    }

    /// The session is archived.
    pub(crate) fn archived() -> Self {
        Self::new("archived", "Restore the archived session before chatting.")
    }

    /// A turn for the session is running in this application.
    pub(crate) fn turn_running() -> Self {
        Self::new(
            "turn_running",
            "A chat turn is already running for this session.",
        )
    }

    /// The journal records a turn that never finished.
    pub(crate) fn turn_open() -> Self {
        Self::new(
            "turn_open",
            "The session has an unfinished turn. Interrupt it first.",
        )
    }

    /// The running-turn limit is reached.
    pub(crate) fn too_many_turns() -> Self {
        Self::new(
            "too_many_turns",
            "Too many chat turns are running. Wait for one to finish.",
        )
    }

    /// The approval already has a decision, or it expired.
    pub(crate) fn not_pending() -> Self {
        Self::new("not_pending", "The approval is no longer pending.")
    }

    /// The review this decision used offered no host to allow (ADR-0110).
    pub(crate) fn allow_host_unavailable() -> Self {
        Self::new(
            "allow_host_unavailable",
            "This review offered no host to allow. Review the approval again.",
        )
    }

    /// A file write needs the writers-stopped acknowledgement.
    pub(crate) fn writers_stopped_required() -> Self {
        Self::new(
            "writers_stopped_required",
            "Confirm that other writers to the file are stopped to approve a file write.",
        )
    }

    /// The workspace is not registered.
    pub(crate) fn unknown_workspace() -> Self {
        Self::new("unknown_workspace", "The workspace is not registered.")
    }

    /// The saved chat preferences could not be written.
    pub(crate) fn preferences() -> Self {
        Self::new("preferences", "The chat preferences could not be saved.")
    }

    /// The setup guide's marker could not be written (ADR-0152).
    pub(crate) fn setup() -> Self {
        Self::new("setup", "OMGCode could not record that setup is finished.")
    }

    /// A save found the saved chat preferences but could not read them, so it
    /// changed nothing rather than overwrite fields it could not see.
    pub(crate) fn preferences_unreadable() -> Self {
        Self::new(
            "preferences",
            "The saved chat preferences could not be read, so nothing was saved. Close any program using the file, or correct its access, and save again.",
        )
    }

    /// A workspace's saved custom instructions could not be written.
    pub(crate) fn workspace_instructions() -> Self {
        Self::new(
            "preferences",
            "The workspace instructions could not be saved. Close any program using the file, or correct its access, and save again.",
        )
    }

    /// An instruction save could not read the other saved text it must fit
    /// beside, so the room is unknown and nothing was saved (ADR-0080).
    pub(crate) fn instructions_room_unknown() -> Self {
        Self::new(
            "preferences",
            "Other saved instructions could not be read, so nothing was saved: the room left for this text is unknown. Close any program using the settings files and save again.",
        )
    }

    /// A workspace's saved custom instructions could not be read, so a turn
    /// that would use them is refused rather than sent without them.
    pub(crate) fn instructions_unreadable() -> Self {
        Self::new(
            "instructions_unreadable",
            "The workspace instructions could not be read. Save them again in Settings.",
        )
    }

    /// The per-session connection and model choices could not be saved.
    pub(crate) fn session_choices() -> Self {
        Self::new(
            "session_choices",
            "The choice for this session could not be saved.",
        )
    }

    /// The session's recorded connection can no longer be used as recorded
    /// (ADR-0071). Nothing was sent.
    pub(crate) fn session_connection_stale() -> Self {
        Self::new(
            "session_connection_stale",
            "The connection chosen for this session changed or was removed. Choose the provider again, then send.",
        )
    }

    /// The operator closed a folder dialog or declined a confirmation. Nothing
    /// changed.
    /// A settings change refused or stopped for a reason `message` states.
    pub(crate) fn control_message(message: String) -> Self {
        Self::new("control", message)
    }

    /// A Claude Code add whose journal write failed, so the connection may
    /// be recorded and its sign-in folder was kept (ADR-0111).
    pub(crate) fn claude_code_add_uncertain(message: String) -> Self {
        Self::new("connection_uncertain", message)
    }

    pub(crate) fn cancelled() -> Self {
        Self::new("cancelled", "No change was made.")
    }

    /// The caller's settings revision is not the current one.
    pub(crate) fn stale_revision() -> Self {
        Self::new(
            "stale_revision",
            "The settings changed since this window read them. Review the current values and try again.",
        )
    }

    /// Another settings change from this application is waiting for the
    /// operator.
    pub(crate) fn settings_change_running() -> Self {
        Self::new(
            "settings_change_running",
            "Another settings change is waiting for a decision.",
        )
    }

    /// The change was recorded, but runs or model Git reads that lost access
    /// were not observed to stop, so the revocation is not complete.
    pub(crate) fn runs_not_stopped(runs: usize, git_reads: usize) -> Self {
        let mut message = String::from("The settings change was recorded, but");
        if runs > 0 {
            message.push_str(&format!(
                " {runs} run(s) that lost access were not observed to stop. Inspect them with the trusted CLI `runs audit`."
            ));
        }
        if git_reads > 0 {
            if runs > 0 {
                message.push_str(" Also,");
            }
            message.push_str(&format!(
                " {git_reads} model Git read(s) that lost access were not observed to stop. Each holds a lease in the `git-reads` folder below the run journal folder while it runs, and until the OMGCode process that started it exits if its worker could not be confirmed stopped."
            ));
        }
        Self::new("runs_not_stopped", message)
    }

    /// The change was recorded, but the runs or model Git reads that lost
    /// access could not be checked. The cause is not shown because it can name
    /// a path.
    pub(crate) fn runs_unchecked() -> Self {
        Self::new(
            "runs_not_stopped",
            "The settings change was recorded, but the runs and model Git reads that may have lost access could not be checked. Their watchers still stop them. Inspect runs with the trusted CLI `runs audit`; each Git read holds a lease in the `git-reads` folder below the run journal folder while it runs, and until the OMGCode process that started it exits if its worker could not be confirmed stopped.",
        )
    }

    /// The active model connection changed in `settings` since the window read
    /// it (ADR-0064). Nothing was sent.
    pub(crate) fn connection_changed() -> Self {
        Self::new(
            "connection_changed",
            "The model connection changed in settings. Check the model name, then send again.",
        )
    }

    /// The model connection was fixed by a launch argument, so it cannot be
    /// chosen in `settings`.
    pub(crate) fn connection_fixed() -> Self {
        Self::new(
            "connection_fixed",
            "The model connection was set when the application started. Restart without --endpoint or --provider-profile to choose it here.",
        )
    }

    /// The API key is empty, too long, or has a control character. The message
    /// is fixed and never repeats the key or its length.
    pub(crate) fn malformed_key_input() -> Self {
        Self::new(
            "invalid_request",
            "The API key is empty, longer than 16 KiB, or contains a control character.",
        )
    }

    /// A review host's token is empty, too long, or has a control character.
    /// The message is fixed and never repeats the token or its length.
    pub(crate) fn malformed_token_input() -> Self {
        Self::new(
            "invalid_request",
            "The token is empty, longer than 16 KiB, or contains a control character.",
        )
    }

    /// The native credential store refused. Each message is fixed text, so
    /// neither a secret nor an operating-system detail is repeated.
    pub(crate) fn from_credential(error: &CredentialError) -> Self {
        let (code, message) = match error {
            CredentialError::Unavailable(_) => (
                "credential_unavailable",
                "No protected credential store is available on this computer.",
            ),
            CredentialError::StorageNotPrivate(_) => (
                "credential_storage_not_private",
                "OMGCode's application data folder grants access to another account or is not an ordinary folder, so it cannot hold API keys. It must be an ordinary folder, owned by your account, SYSTEM, or Administrators, that allows only those accounts.",
            ),
            CredentialError::Locked => (
                "credential_locked",
                "The credential store is locked. Unlock it outside OMGCode and try again.",
            ),
            CredentialError::TooLarge | CredentialError::Invalid(_) => {
                return Self::malformed_key_input();
            }
            CredentialError::PromptRequired => (
                "credential_prompt_required",
                "The credential store asked for interactive confirmation, which OMGCode never shows.",
            ),
            CredentialError::NotFound
            | CredentialError::AlreadyExists
            | CredentialError::Corrupt(_)
            | CredentialError::Io(_) => (
                "credential_io",
                "The credential store could not store or delete the key.",
            ),
        };
        Self::new(code, message)
    }

    /// The data folder's grants could not be listed before the confirmation
    /// (ADR-0073): opening or reading the folder, or checking what a repair
    /// would leave, failed. Nothing was changed. The native reason is not
    /// passed on, as no OS detail reaches the webview.
    pub(crate) fn data_folder_unreadable() -> Self {
        Self::new(
            "data_folder_unreadable",
            "OMGCode could not check the permissions of its application data folder. Nothing was changed; try again.",
        )
    }

    /// The data folder cannot be repaired here. `reason` is fixed text from
    /// the platform and names no path or account.
    pub(crate) fn data_folder_not_repairable(reason: &'static str) -> Self {
        Self::new(
            "data_folder_not_repairable",
            format!(
                "OMGCode cannot fix the data folder's permissions: {reason}. Fix them outside OMGCode."
            ),
        )
    }

    /// The data folder's grants changed between the confirmation and the
    /// repair, so nothing was changed.
    pub(crate) fn data_folder_changed() -> Self {
        Self::new(
            "data_folder_changed",
            "The data folder's permissions changed after you reviewed them. Nothing was changed; try again.",
        )
    }

    /// A ChatGPT sign-in was recorded, but the settings could not be read
    /// again for the window.
    pub(crate) fn signed_in_unread() -> Self {
        Self::new(
            "signed_in_unread",
            "The connection is signed in with ChatGPT, but OMGCode could not read its settings again. Close and reopen this window.",
        )
    }

    /// A GitHub sign-in was recorded, but the settings could not be read
    /// again for the window (ADR-0148).
    pub(crate) fn github_signed_in_unread() -> Self {
        Self::new(
            "signed_in_unread",
            "The review host is signed in with GitHub, but OMGCode could not read its settings again. Close and reopen this window.",
        )
    }

    /// A GitHub sign-in that GitHub, the operator, or the browser ended
    /// (ADR-0148). A cancel keeps the shared `cancelled` code; every other
    /// failure is a `credential` error naming the sign-in's stable code.
    /// A Git Credential Manager login or read that did not finish
    /// (ADR-0149). `code` is the error's stable code; the message is the
    /// error's own text, which holds no token.
    pub(crate) fn credential_manager(code: &str, message: &str) -> Self {
        Self::new("credential", format!("{code}: {message}"))
    }

    pub(crate) fn from_github_sign_in(error: GitHubSignInError) -> Self {
        match error {
            GitHubSignInError::Cancelled => Self::cancelled(),
            other => Self::new("credential", format!("{}: {other}", other.code())),
        }
    }

    /// A sign-in that ended after GitHub issued its token and before it was
    /// recorded (ADR-0148). A cancel keeps its `cancelled` text but not the
    /// shared code, which the window shows as "No change was made." and
    /// would hide the token GitHub issued.
    pub(crate) fn github_token_unrecorded(error: GitHubSignInError, revoke_page: &str) -> Self {
        let mut mapped = Self::new("credential", format!("{}: {error}", error.code()));
        mapped.message = format!(
            "{} {}; end the app's access at {revoke_page}.",
            mapped.message,
            crate::github_sign_in::unrecorded_token_text(error)
        );
        mapped
    }

    /// The failure `self`, under the code `code` instead of its own, with
    /// `note` after its message: for a session whose worktree could not be
    /// cleaned up after it (ADR-0164).
    pub(crate) fn recoded(self, code: &'static str, note: &str) -> Self {
        Self::new(code, self.message).with_note(note)
    }

    /// The same error with `note` appended to its message.
    pub(crate) fn with_note(mut self, note: &str) -> Self {
        self.message.push(' ');
        self.message.push_str(note);
        self
    }

    /// Add that GitHub issued a token the sign-in did not record, and where
    /// the operator ends it (ADR-0148). The code is kept.
    pub(crate) fn with_unrecorded_github_token(mut self, revoke_page: &str) -> Self {
        self.message = format!(
            "{} GitHub issued a token that was not recorded; end the app's access at {revoke_page}.",
            self.message
        );
        self
    }

    /// Add, for a sign-in whose binding of `credential_id` is uncertain, what
    /// to do if replay shows it was not recorded (ADR-0148). The token may be
    /// the host's usable one, so it is not called unrecorded. A host signed
    /// in before still shows its earlier sign-in either way, so the check
    /// names the new item. The code is kept.
    pub(crate) fn with_uncertain_github_token(
        mut self,
        credential_id: &CredentialId,
        revoke_page: &str,
    ) -> Self {
        self.message = format!(
            "{} If `omgcode review-host list` does not show item {credential_id} for the host, GitHub issued a token that was not recorded; end the app's access at {revoke_page}.",
            self.message
        );
        self
    }

    /// A ChatGPT sign-out was recorded, but the settings could not be read
    /// again for the window. `revoked` says whether OpenAI confirmed it.
    pub(crate) fn signed_out_unread(revoked: bool) -> Self {
        let remote = if revoked {
            "OpenAI confirmed the revocation."
        } else {
            "OpenAI did not confirm the revocation; you can also disconnect OMGCode in your ChatGPT settings."
        };
        Self::new(
            "signed_out_unread",
            format!(
                "The connection is signed out of ChatGPT here, but OMGCode could not read its settings again. Close and reopen this window. {remote}"
            ),
        )
    }

    /// The repair removed the grants, but reading the settings afterwards
    /// failed. The folder is fixed; only the window's view is stale.
    pub(crate) fn data_folder_repaired_unread() -> Self {
        Self::new(
            "data_folder_repaired",
            "OMGCode removed the extra permissions from its data folder but could not read its settings again. Close and reopen this window.",
        )
    }

    /// The repair failed after the confirmation: opening the folder for the
    /// change, writing its DACL, or the check after the write. The folder may
    /// or may not have changed, so the message claims neither.
    pub(crate) fn data_folder_repair_failed() -> Self {
        Self::new(
            "data_folder_repair_failed",
            "OMGCode could not finish changing the data folder's permissions, so they may or may not have changed. Check them outside OMGCode.",
        )
    }

    /// Map a failure of core's store-and-bind call.
    pub(crate) fn from_provider_credential(error: &ProviderCredentialError) -> Self {
        match error {
            ProviderCredentialError::Control(error) => Self::from_control(error),
            ProviderCredentialError::Credential(error) => Self::from_credential(error),
            ProviderCredentialError::Unrecorded { credential_id, .. }
            | ProviderCredentialError::Unstored { credential_id, .. } => {
                Self::credential_item_orphaned(credential_id)
            }
            ProviderCredentialError::BindingUncertain {
                credential_id,
                replaced,
                ..
            } => Self::credential_binding_uncertain(credential_id, replaced.as_ref()),
        }
    }

    /// Map a failure of core's review host store-and-bind call (ADR-0143).
    pub(crate) fn from_review_host_credential(error: &ReviewHostCredentialError) -> Self {
        match error {
            ReviewHostCredentialError::Control(error) => Self::from_control(error),
            ReviewHostCredentialError::Credential(error) => Self::from_credential(error),
            ReviewHostCredentialError::Unrecorded { credential_id, .. }
            | ReviewHostCredentialError::Unstored { credential_id, .. } => Self::new(
                "credential_orphaned",
                format!(
                    "The stored token {credential_id} could not be cleaned up and may remain in the operating system's credential store with no review host naming it. Delete it there."
                ),
            ),
            ReviewHostCredentialError::BindingUncertain {
                credential_id,
                replaced,
                ..
            } => Self::review_host_binding_uncertain(credential_id, replaced.as_ref()),
            ReviewHostCredentialError::RemovalUncertain { credential_id, .. } => Self::new(
                "credential_removal_uncertain",
                format!(
                    "Whether the review host was removed is uncertain, and its token {credential_id} was kept. Run `review-host list` in the trusted CLI: if the host is still listed, remove it again; if it is gone, delete the item {credential_id} in the operating system's credential store."
                ),
            ),
        }
    }

    /// The new token was stored, but whether its binding was recorded is
    /// unknown, so it was kept, never deleted (security coding rules). The
    /// opaque identifiers let the operator check with the trusted CLI. The
    /// token itself is never shown.
    fn review_host_binding_uncertain(
        credential_id: &CredentialId,
        replaced: Option<&CredentialId>,
    ) -> Self {
        let replaced = replaced.map_or_else(String::new, |old| {
            format!(
                " If it is bound, the token it replaced, {old}, is no longer bound and was not deleted; delete it by hand."
            )
        });
        Self::new(
            "credential_binding_uncertain",
            format!(
                "The token was stored as {credential_id}, but whether the review host names it is uncertain, so it was kept. Run `review-host list` in the trusted CLI: if it shows this identifier, keep it or replace it with `review-host set-token`; otherwise delete the item by hand.{replaced}"
            ),
        )
    }

    /// The new token is bound, but items of the one it replaced were not
    /// deleted: its bound item, a GitHub sign-in's second slot (ADR-0148), or
    /// both. The host now names the new token, so only these identifiers find
    /// the old items.
    pub(crate) fn replaced_token_orphaned(old: &[&CredentialId]) -> Self {
        Self::new(
            "credential_orphaned",
            format!(
                "The new token is set, but the replaced token's stored {} could not be deleted and may remain in the operating system's credential store with no review host naming them. Delete them there.",
                orphan_list(old)
            ),
        )
    }

    /// The review host is removed, but items of its stored token were not
    /// deleted. No record names them any more, so nothing sends them, and
    /// their opaque identifiers are reported.
    pub(crate) fn removed_token_orphaned(items: &[&CredentialId]) -> Self {
        Self::new(
            "credential_orphaned",
            format!(
                "The review host was removed, but its {}",
                orphaned_text(items)
            ),
        )
    }

    /// The review host is removed and its reviews are closed, but the folders
    /// of `left` of them were not deleted. The reviews stay in the sidebar,
    /// closed, and removing each one runs the deletion again. The code is
    /// `review_removal_incomplete` whenever a folder stayed; items of the
    /// host's token that were not deleted are named in the same message, so
    /// neither cleanup hides the other.
    pub(crate) fn review_folders_left(left: usize, orphans: &[&CredentialId]) -> Self {
        let mut message = format!(
            "The review host was removed and its reviews were closed, but {}",
            folders_left_text(left)
        );
        if !orphans.is_empty() {
            message.push_str(" Its ");
            message.push_str(&orphaned_text(orphans));
        }
        Self::new(crate::review_close::REMOVAL_INCOMPLETE, message)
    }

    /// A new stored item that no profile names could not be deleted. Its
    /// opaque identifier is reported so the operator can find it; the key and
    /// the native error text are not.
    pub(crate) fn credential_item_orphaned(credential_id: &CredentialId) -> Self {
        Self::new(
            "credential_orphaned",
            format!(
                "The stored API key {credential_id} could not be cleaned up and may remain in the operating system's credential store with no connection naming it. Delete it there."
            ),
        )
    }

    /// The new key is bound, but the item it replaced was not deleted. The
    /// connection now names the new key, so `provider-profile-show` cannot
    /// find the old one; its opaque identifier is the only way to.
    pub(crate) fn replaced_key_orphaned(old: &CredentialId) -> Self {
        Self::new(
            "credential_orphaned",
            format!(
                "The new API key is set, but the key it replaced, {old}, could not be deleted and may remain in the operating system's credential store with no connection naming it. Delete it there."
            ),
        )
    }

    /// The settings window does not unregister a session worktree, which
    /// would leave its Git worktree and branch behind (ADR-0164).
    pub(crate) fn worktree_not_unregistered() -> Self {
        Self::new(
            "worktree_remove_instead",
            "A session worktree is removed, not unregistered, so that its Git worktree goes with \
             it. Archive its sessions and choose Remove worktree in the main window, or run \
             `omgcode workspace remove-worktree` with its identifier.",
        )
    }

    /// The session's worktree is being removed, so it is not restored, given
    /// a new session, or sent a turn (ADR-0164).
    pub(crate) fn worktree_removing() -> Self {
        Self::new(
            "worktree_removing",
            "This session's worktree is being removed. Try again when the removal has finished.",
        )
    }

    /// A chat turn is running in a session of the workspace the operator is
    /// removing, so nothing is removed (ADR-0081).
    pub(crate) fn workspace_turn_running() -> Self {
        Self::new(
            "turn_running",
            "A chat turn is running in a session of this workspace. Wait for it to finish, or cancel it in the main window, and remove the workspace again.",
        )
    }

    /// The workspace is removed, but its instructions file was not deleted
    /// (ADR-0081). The workspace's identifier is never reused, so no turn
    /// sends the text.
    pub(crate) fn removed_instructions_orphaned() -> Self {
        Self::new(
            "instructions_orphaned",
            "The workspace was removed, but its saved instructions file could not be deleted. No turn sends it. Delete the file from the application's workspace-instructions folder.",
        )
    }

    /// A ChatGPT sign-out is recorded, but some token slots could not be
    /// deleted. Each opaque identifier is named so none is lost; the tokens
    /// themselves are never shown. `revoked` says whether OpenAI confirmed
    /// the revocation, so an unconfirmed one still gets its advice.
    pub(crate) fn signed_out_tokens_orphaned(
        credential_ids: &[CredentialId],
        revoked: bool,
    ) -> Self {
        let ids = credential_ids
            .iter()
            .map(CredentialId::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let revocation = if revoked {
            "OpenAI confirmed the revocation."
        } else {
            "OpenAI did not confirm the revocation, so the session may still be live: you can also disconnect OMGCode in your ChatGPT settings."
        };
        Self::new(
            "credential_orphaned",
            format!(
                "The sign-out is recorded, but these stored ChatGPT token items could not be deleted and may remain in the operating system's credential store with no connection naming them: {ids}. Delete them there. {revocation}"
            ),
        )
    }

    /// The connection is removed, but its stored item was not deleted. No
    /// profile names the item any more, so its opaque identifier is reported.
    pub(crate) fn removed_key_orphaned(credential_id: &CredentialId) -> Self {
        Self::new(
            "credential_orphaned",
            format!(
                "The connection was removed, but its stored API key {credential_id} could not be deleted and may remain in the operating system's credential store with no connection naming it. Delete it there."
            ),
        )
    }

    /// The new key was stored, but whether its binding was recorded is
    /// unknown, so the key was kept, never deleted (security coding rules).
    /// The opaque identifier, and the one it may have replaced, let the
    /// operator check with the trusted CLI. The key itself is never shown.
    pub(crate) fn credential_binding_uncertain(
        credential_id: &CredentialId,
        replaced: Option<&CredentialId>,
    ) -> Self {
        let replaced = replaced.map_or_else(String::new, |old| {
            format!(
                " If it is bound, the key it replaced, {old}, is no longer bound and was not deleted; delete it by hand."
            )
        });
        Self::new(
            "credential_binding_uncertain",
            format!(
                "The API key was stored as {credential_id}, but whether the connection names it is uncertain, so it was kept. Run `provider-profile-show` in the trusted CLI: if it shows this identifier, keep it or remove it with `provider-credential-remove`; otherwise delete the item by hand.{replaced}"
            ),
        )
    }

    /// A stored item may remain that no profile names, or the settings change
    /// was recorded but its stored key was not deleted. The operator removes
    /// it with the operating system's credential manager.
    pub(crate) fn credential_orphaned() -> Self {
        Self::new(
            "credential_orphaned",
            "A stored API key could not be cleaned up and may remain in the operating system's credential store. Delete it there, or check the connection in the trusted CLI with `provider-profile-show`.",
        )
    }

    /// Adding a connection with a key failed, and removing the new profile
    /// failed too. When the key's failure left a new item whose deletion
    /// failed, that item is named by its identifier: no profile names it, so
    /// `provider-profile-show` cannot find it. Otherwise the generic message.
    pub(crate) fn connection_rollback_failed(error: &ProviderCredentialError) -> Self {
        match error {
            ProviderCredentialError::Unrecorded { credential_id, .. }
            | ProviderCredentialError::Unstored { credential_id, .. } => Self::new(
                "credential_orphaned",
                format!(
                    "The stored API key {credential_id} could not be cleaned up and may remain in the operating system's credential store with no connection naming it, and the new connection may still be recorded without a key. Delete the item there, and check the connection in the trusted CLI with `provider-profile-show`."
                ),
            ),
            _ => Self::credential_orphaned(),
        }
    }

    /// The application is shutting down.
    pub(crate) fn shutting_down() -> Self {
        Self::new("shutting_down", "The application is shutting down.")
    }

    /// A pull request review failure with core's stable code and a fixed
    /// message (ADR-0144). The message is never text a host or a pull request
    /// supplied.
    pub(crate) fn review(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(code, message)
    }

    /// The review is closed: nothing starts or dispatches for it.
    pub(crate) fn review_closed() -> Self {
        Self::new("review_closed", "The review is closed.")
    }

    /// Two review starts already run.
    pub(crate) fn review_starts_running() -> Self {
        Self::new(
            "busy",
            "Two reviews are already being fetched. Wait for one to finish.",
        )
    }

    /// A review has no operator terminal.
    pub(crate) fn terminal_unavailable() -> Self {
        Self::new(
            "terminal_unavailable",
            "A review session has no terminal: its folder holds untrusted pull request content.",
        )
    }

    /// Service state or a lower layer is unavailable.
    pub(crate) fn internal(message: &'static str) -> Self {
        Self::new("internal", message)
    }

    /// A poisoned service lock. State whose invariants are uncertain is not used.
    pub(crate) fn poisoned() -> Self {
        Self::internal("The desktop service state is unavailable.")
    }

    /// Keep the application layer's code and message.
    pub(crate) fn from_app(error: &AppError) -> Self {
        Self::new(error.code(), error.message())
    }

    /// Remove a known secret from the message.
    pub(crate) fn redacted(mut self, secret: Option<&str>) -> Self {
        self.message = crate::redact_known_secret(&self.message, secret);
        self
    }

    /// Map a title-validation failure from session creation to `invalid_request`.
    pub(crate) fn from_create(error: &AppError) -> Self {
        if error.kind() == ErrorKind::Session
            && error.message().starts_with("invalid session value")
        {
            Self::invalid_request(error.message())
        } else {
            Self::from_app(error)
        }
    }

    /// Map a journal failure.
    pub(crate) fn from_session(error: &SessionError) -> Self {
        match error {
            SessionError::Busy => Self::busy(),
            SessionError::InvalidJournal(_) | SessionError::LimitReached => Self::invalid_journal(),
            SessionError::ActiveTurn => Self::turn_open(),
            SessionError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
                Self::not_found("session")
            }
            SessionError::Io(_) => Self::new("session", "The session journal could not be read."),
            SessionError::InvalidValue(reason) => Self::invalid_request(*reason),
            SessionError::WrongTurn | SessionError::Poisoned => {
                Self::new("session", error.to_string())
            }
        }
    }

    /// Map an index failure. Index text and stored values never reach the caller.
    pub(crate) fn from_index(error: &IndexError) -> Self {
        match error {
            IndexError::Busy => Self::busy(),
            IndexError::InvalidQuery(reason) => Self::invalid_request(*reason),
            IndexError::InvalidIndexEntry(_) => Self::invalid_journal(),
            IndexError::UnsafeLocation(_)
            | IndexError::Session(_)
            | IndexError::Io(_)
            | IndexError::Sqlite(_) => Self::internal("The session index is unavailable."),
        }
    }

    /// Map a settings-store failure.
    pub(crate) fn from_control(error: &ControlError) -> Self {
        match error {
            ControlError::Busy => Self::busy(),
            ControlError::UnknownWorkspace => Self::unknown_workspace(),
            ControlError::UnknownApproval => Self::not_found("approval"),
            ControlError::Conflict { .. } => Self::stale_revision(),
            ControlError::NoRoot => Self::new(
                "no_development_root",
                "Choose a development root before registering a workspace.",
            ),
            ControlError::WebHost(refusal) => Self::new(refusal.as_str(), refusal.to_string()),
            ControlError::ReviewClosed => Self::review_closed(),
            ControlError::ReviewRefused(reason) => Self::new("review_refused", *reason),
            ControlError::Worktree(refusal) => Self::new(refusal.code(), refusal.message()),
            ControlError::Io(_)
            | ControlError::Container(_)
            | ControlError::ProfileRemoval(_)
            | ControlError::WorkspacePath(_) => {
                Self::new("control", "The settings store could not be used.")
            }
            other => Self::new("control", other.to_string()),
        }
    }

    /// Map an approval-review failure.
    pub(crate) fn from_review(error: &ReviewError) -> Self {
        match error {
            ReviewError::Busy => Self::busy(),
            ReviewError::Journal(_) => Self::new("action_journal", error.to_string()),
            other => Self::new("control", other.to_string()),
        }
    }
}

impl fmt::Display for DesktopError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for DesktopError {}

/// "item a" or "items a, b", for an orphaned-token message.
/// Which items of a removed host's token stayed, and what to do with them.
/// It follows "its" in the message.
fn orphaned_text(items: &[&CredentialId]) -> String {
    format!(
        "stored {} could not be deleted and may remain in the operating system's credential store with no review host naming them. Nothing sends them. Delete them there.",
        orphan_list(items)
    )
}

/// How many closed reviews' folders stayed, and how to retry them.
fn folders_left_text(left: usize) -> String {
    format!(
        "{left} review {} could not be deleted. Remove each closed review from the Reviews section to try again.",
        if left == 1 { "folder" } else { "folders" },
    )
}

fn orphan_list(items: &[&CredentialId]) -> String {
    let names: Vec<String> = items.iter().map(ToString::to_string).collect();
    match names.as_slice() {
        [one] => format!("item {one}"),
        _ => format!("items {}", names.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use omgcode_core::control::{
        ControlError, CredentialError, CredentialId, ProviderCredentialError,
    };

    use super::DesktopError;

    const KEPT: &str = "0123456789ab4def8123456789abcdef";
    const REPLACED: &str = "fedcba98765443218765fedcba987654";

    fn id(text: &str) -> CredentialId {
        CredentialId::parse(text).expect("a valid identifier")
    }

    fn io_error() -> ControlError {
        // The native text must never reach the window, so it is made recognisable here.
        ControlError::Io(io::Error::other("NATIVE-DETAIL"))
    }

    /// An uncertain binding keeps the new item, so the window must name it,
    /// and the key it may have replaced, as the CLI does. No native text.
    #[test]
    fn an_uncertain_binding_reports_the_kept_and_replaced_identifiers() {
        let error =
            DesktopError::from_provider_credential(&ProviderCredentialError::BindingUncertain {
                error: io_error(),
                credential_id: id(KEPT),
                replaced: Some(id(REPLACED)),
            });
        assert_eq!(error.code(), "credential_binding_uncertain");
        assert!(error.message().contains(KEPT), "{}", error.message());
        assert!(error.message().contains(REPLACED), "{}", error.message());
        assert!(error.message().contains("was kept"), "{}", error.message());
        assert!(!error.message().contains("NATIVE-DETAIL"));

        let first =
            DesktopError::from_provider_credential(&ProviderCredentialError::BindingUncertain {
                error: io_error(),
                credential_id: id(KEPT),
                replaced: None,
            });
        assert!(first.message().contains(KEPT));
        assert!(!first.message().contains("replaced"), "{}", first.message());
    }

    /// A ChatGPT sign-out that leaves both token slots names each one and
    /// says the sign-out itself is recorded.
    #[test]
    fn a_sign_out_that_leaves_token_slots_names_every_one() {
        let error = DesktopError::signed_out_tokens_orphaned(&[id(KEPT), id(REPLACED)], true);
        assert_eq!(error.code(), "credential_orphaned");
        assert!(error.message().contains(KEPT), "{}", error.message());
        assert!(error.message().contains(REPLACED), "{}", error.message());
        assert!(error.message().contains("sign-out is recorded"));
        assert!(!error.message().contains("API key"), "{}", error.message());
        assert!(error.message().contains("OpenAI confirmed the revocation"));
        // An unconfirmed revocation keeps its advice on this path too.
        let unconfirmed = DesktopError::signed_out_tokens_orphaned(&[id(KEPT)], false);
        assert!(
            unconfirmed
                .message()
                .contains("did not confirm the revocation"),
            "{}",
            unconfirmed.message()
        );
        assert!(unconfirmed.message().contains("ChatGPT settings"));
    }

    /// A key replacement or a removal that leaves the old item names it and
    /// says the change itself took effect, because no profile names the item.
    #[test]
    fn a_leftover_key_after_a_completed_change_is_named_by_its_identifier() {
        let replaced = DesktopError::replaced_key_orphaned(&id(REPLACED));
        assert_eq!(replaced.code(), "credential_orphaned");
        assert!(replaced.message().contains(REPLACED));
        assert!(replaced.message().contains("The new API key is set"));

        let removed = DesktopError::removed_key_orphaned(&id(KEPT));
        assert_eq!(removed.code(), "credential_orphaned");
        assert!(removed.message().contains(KEPT));
        assert!(removed.message().contains("The connection was removed"));
    }

    /// An orphaned item that could not be deleted is named by its identifier.
    #[test]
    fn an_orphaned_item_is_named_by_its_identifier() {
        for error in [
            ProviderCredentialError::Unrecorded {
                error: io_error(),
                credential_id: id(KEPT),
                cleanup: CredentialError::Io(io::Error::other("NATIVE-DETAIL")),
            },
            ProviderCredentialError::Unstored {
                error: CredentialError::Io(io::Error::other("NATIVE-DETAIL")),
                credential_id: id(KEPT),
                cleanup: CredentialError::Io(io::Error::other("NATIVE-DETAIL")),
            },
        ] {
            let shown = DesktopError::from_provider_credential(&error);
            assert_eq!(shown.code(), "credential_orphaned");
            assert!(shown.message().contains(KEPT), "{}", shown.message());
            assert!(!shown.message().contains("NATIVE-DETAIL"));
        }
    }

    /// A removal that left both token items and review folders reports both,
    /// so neither cleanup hides the other.
    #[test]
    fn a_removal_names_orphaned_items_and_review_folders_left() {
        // A folder left is reported as an incomplete removal, the code the
        // review contract requires, and the message names the items too.
        let both = DesktopError::review_folders_left(2, &[&id(KEPT), &id(REPLACED)]);
        assert_eq!(both.code(), crate::review_close::REMOVAL_INCOMPLETE);
        assert!(both.message().contains(KEPT), "{}", both.message());
        assert!(both.message().contains(REPLACED), "{}", both.message());
        assert!(
            both.message()
                .contains("2 review folders could not be deleted"),
            "{}",
            both.message()
        );
        assert!(both.message().contains("Remove each closed review"));
        let items_only = DesktopError::removed_token_orphaned(&[&id(KEPT)]);
        assert_eq!(items_only.code(), "credential_orphaned");
        assert!(items_only.message().contains(KEPT));
        assert!(
            !items_only.message().contains("folder"),
            "{}",
            items_only.message()
        );
        let folders_only = DesktopError::review_folders_left(1, &[]);
        assert_eq!(folders_only.code(), crate::review_close::REMOVAL_INCOMPLETE);
        assert!(
            !folders_only.message().contains("credential store"),
            "{}",
            folders_only.message()
        );
        assert!(
            folders_only
                .message()
                .contains("1 review folder could not be deleted"),
            "{}",
            folders_only.message()
        );
    }

    /// An uncertain GitHub binding names the new item to look for, since a
    /// host signed in before shows its earlier sign-in either way.
    #[test]
    fn an_uncertain_github_binding_names_the_new_item() {
        let shown = DesktopError::new("credential", "uncertain".to_owned())
            .with_uncertain_github_token(&id(KEPT), "https://example.test/revoke");
        assert!(shown.message().contains(KEPT), "{}", shown.message());
        assert!(shown.message().contains("https://example.test/revoke"));
    }

    /// A recorded sign-in or sign-out whose settings could not be read again
    /// says that the change took effect.
    #[test]
    fn a_recorded_chatgpt_change_is_not_reported_as_failed() {
        let signed_in = DesktopError::signed_in_unread();
        assert_eq!(signed_in.code(), "signed_in_unread");
        assert!(signed_in.message().contains("is signed in"));
        for (revoked, advice) in [(true, "confirmed"), (false, "ChatGPT settings")] {
            let signed_out = DesktopError::signed_out_unread(revoked);
            assert_eq!(signed_out.code(), "signed_out_unread");
            assert!(signed_out.message().contains("is signed out"));
            assert!(signed_out.message().contains(advice), "{revoked}");
        }
    }

    /// When the profile's rollback fails as well, an orphaned item is still
    /// named by its identifier; a failure that left no item keeps the generic
    /// message. No native text either way.
    #[test]
    fn a_failed_rollback_still_names_the_orphaned_item() {
        for error in [
            ProviderCredentialError::Unrecorded {
                error: io_error(),
                credential_id: id(KEPT),
                cleanup: CredentialError::Io(io::Error::other("NATIVE-DETAIL")),
            },
            ProviderCredentialError::Unstored {
                error: CredentialError::Io(io::Error::other("NATIVE-DETAIL")),
                credential_id: id(KEPT),
                cleanup: CredentialError::Io(io::Error::other("NATIVE-DETAIL")),
            },
        ] {
            let shown = DesktopError::connection_rollback_failed(&error);
            assert_eq!(shown.code(), "credential_orphaned");
            assert!(shown.message().contains(KEPT), "{}", shown.message());
            assert!(shown.message().contains("provider-profile-show"));
            assert!(!shown.message().contains("NATIVE-DETAIL"));
        }
        let plain =
            DesktopError::connection_rollback_failed(&ProviderCredentialError::Control(io_error()));
        assert_eq!(plain.code(), "credential_orphaned");
        assert_eq!(
            plain.message(),
            DesktopError::credential_orphaned().message()
        );
        assert!(!plain.message().contains("NATIVE-DETAIL"));
    }

    /// A failed session whose worktree cleanup failed carries the cleanup's
    /// code, the failure's own message, and the recovery note (ADR-0164).
    #[test]
    fn a_failure_whose_worktree_cleanup_failed_is_recoded_with_its_note() {
        let recoded = DesktopError::invalid_journal()
            .recoded("worktree_cleanup_incomplete", "Remove it with the CLI.");
        assert_eq!(recoded.code(), "worktree_cleanup_incomplete");
        assert!(
            recoded
                .message()
                .starts_with(DesktopError::invalid_journal().message())
        );
        assert!(recoded.message().ends_with(" Remove it with the CLI."));
    }
}

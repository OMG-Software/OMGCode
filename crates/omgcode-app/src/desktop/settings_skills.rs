//! Skill changes from the `settings` window (ADR-0082).
//!
//! Each method calls the same `ControlStore` operation as `omgcode skills`
//! (`import_skill`, `set_skill_enablement`, `remove_skill_and_package`) with
//! the same expected-revision check and validation. The window adds no second
//! rule and never names a path:
//!
//! - **Import** takes its folder only from [`SettingsPrompt::pick_folder`].
//!   The skill arrives disabled and nothing in it is run, so no confirmation
//!   follows the folder choice. Core's refusals come back as controlled errors
//!   with fixed text; a message never carries a path or a recorded file name.
//! - **Enabling** a skill, for the application or for one workspace and
//!   including an `inherit` that leaves it enabled there, makes its text
//!   loadable into a turn as a labelled untrusted message. A native
//!   confirmation that names the skill comes first; this module composes it.
//!   Disabling needs none.
//! - **Removing** a skill is confirmed natively and says what happens to the
//!   stored copy.
//! - **Updating** a skill (ADR-0168) takes a new copy of its folder only from
//!   [`SettingsPrompt::pick_folder`] and calls `update_skill`, as
//!   `skills update` does. The skill keeps its settings, so when any scope
//!   enables it, a native confirmation that names the skill and the folder
//!   comes first: the new text becomes loadable wherever the old was.
//!
//! As for every settings change, the store is released before a dialog and the
//! change is applied with the revision the operator confirmed, so a change made
//! meanwhile is refused as `stale_revision`.
//!
//! The **Review skills** page (ADR-0142) uses the same calls. Its import
//! records the `review` purpose; a review skill has only the application
//! setting, so a workspace scope for one is refused before any dialog.

use omgcode_core::control::{
    ControlError, ControlStore, SkillOperationError, SkillRecord, SkillRefusal, SkillScope,
    SkillSetting,
};
use omgcode_core::skills::{SkillName, SkillPurpose};
use omgcode_core::turn::display_safe_line;
use serde::Deserialize;
use uuid::Uuid;

use super::DesktopService;
use super::error::DesktopError;
use super::settings::overview_of;
use super::settings_changes::{
    ChangeGuard, Confirmation, FolderPurpose, SettingsPrompt, check_revision, confirm,
};
use super::state::folder_of_directory;
use super::wire::{SettingsOverview, SettingsRevisionRequest};

/// Longest description the confirmation shows, in characters. The description
/// is untrusted package text.
const MAX_SHOWN_DESCRIPTION_CHARS: usize = 200;

/// What a skill's setting is changed to.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SkillChoice {
    /// Enable the skill at the scope.
    Enabled,
    /// Disable the skill at the scope.
    Disabled,
    /// Remove a workspace's override. Only a workspace scope accepts it.
    Inherit,
}

impl From<SkillChoice> for SkillSetting {
    fn from(choice: SkillChoice) -> Self {
        match choice {
            SkillChoice::Enabled => Self::Enabled,
            SkillChoice::Disabled => Self::Disabled,
            SkillChoice::Inherit => Self::Inherit,
        }
    }
}

/// Arguments of `settings_set_skill_state`. A `null` workspace is the
/// application scope.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SkillStateRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A registered skill name.
    pub name: String,
    /// The workspace whose override changes, or `null` for the application
    /// setting.
    pub workspace_id: Option<Uuid>,
    /// The new setting.
    pub state: SkillChoice,
}

/// Arguments of `settings_remove_skill` and `settings_update_skill`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SkillRemoveRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A registered skill name.
    pub name: String,
}

impl DesktopError {
    /// Map a skill registry refusal. Its text is fixed.
    fn from_skill_refusal(refusal: SkillRefusal) -> Self {
        Self::skill(refusal.code(), refusal.to_string())
    }

    /// Map a failed import. A message is fixed text or core's static reason; a
    /// folder name, file name, or path is never shown, because it comes from
    /// the operator's disk and may name an absolute path.
    fn from_skill_operation(error: &SkillOperationError) -> Self {
        let code = error.code();
        match error {
            SkillOperationError::Control(ControlError::Skill(refusal))
            | SkillOperationError::Registration {
                error: ControlError::Skill(refusal),
                orphaned_package: None,
            } => Self::from_skill_refusal(*refusal),
            SkillOperationError::Control(other)
            | SkillOperationError::Registration {
                error: other,
                orphaned_package: None,
            } => Self::from_control(other),
            SkillOperationError::Import(import) => Self::skill(code, import_message(import)),
            SkillOperationError::Registration { .. } => Self::skill(
                code,
                "The skill was copied but not registered, and the copy could not be removed. The copy is inert.",
            ),
            SkillOperationError::RegistrationUncertain { .. } => Self::skill(
                code,
                "The registration may or may not have been recorded. The settings are read again; if the skill is listed it is registered, and otherwise the stored copy is inert.",
            ),
            SkillOperationError::Unavailable(_)
            | SkillOperationError::Withdrawn(_)
            | SkillOperationError::Load(_) => Self::skill(code, "The skill could not be used."),
        }
    }

    /// The skill was removed, but its stored copy was not fully deleted.
    fn skill_package_orphaned() -> Self {
        Self::skill(
            "package_orphaned",
            "The skill was removed, but its stored copy was not fully deleted. The copy is inert, and nothing can load it.",
        )
    }

    /// The skill was updated, but its previous stored copy was not fully
    /// deleted.
    fn skill_previous_package_orphaned() -> Self {
        Self::skill(
            "package_orphaned",
            "The skill was updated, but its previous stored copy was not fully deleted. That copy is inert, and nothing can load it.",
        )
    }
}

/// The text for a refused import. Variants that carry a path or a name from
/// the source folder get fixed text; the rest use core's own message.
fn import_message(error: &omgcode_core::skills::SkillImportError) -> String {
    use omgcode_core::skills::SkillImportError as E;
    match error {
        E::SourceUnreadable { .. } => "The skill folder could not be read.".to_owned(),
        E::EntryRefused(_) => {
            "The skill folder holds a link, special file, or multi-link file.".to_owned()
        }
        E::EntryNameInvalid(_) => {
            "The skill folder holds a file or folder name that is not allowed.".to_owned()
        }
        E::EntryNameCollision(_) => {
            "The skill folder holds two names that differ only in letter case.".to_owned()
        }
        E::TooManyEntries(_) => "A directory in the skill folder has too many entries.".to_owned(),
        E::FileTooLarge(_) => "A file in the skill folder is too large.".to_owned(),
        E::NameDirectoryMismatch { .. } => {
            "The skill's name must equal the name of its folder.".to_owned()
        }
        E::Store(_) => "The private skill store could not be used.".to_owned(),
        E::Orphaned { .. } => {
            "The import failed and left an inert copy in the private skill store.".to_owned()
        }
        other => display_safe_line(&other.to_string()),
    }
}

/// Whether a record is effectively enabled at one scope: for a workspace its
/// override, else the application setting, and an unset skill is disabled.
fn enabled_at(store: &ControlStore, name: &SkillName, scope: SkillScope) -> bool {
    let workspace_id = match scope {
        SkillScope::Workspace { workspace_id } => Some(workspace_id),
        SkillScope::Application => None,
    };
    store
        .skill_statuses(workspace_id)
        .into_iter()
        .find(|status| status.skill.name() == name)
        .is_some_and(|status| match workspace_id {
            Some(_) => status.effective.unwrap_or(false),
            None => status.application.unwrap_or(false),
        })
}

/// What a change leaves enabled at the scope.
fn enabled_after(
    store: &ControlStore,
    name: &SkillName,
    scope: SkillScope,
    setting: SkillSetting,
) -> bool {
    match (scope, setting) {
        (_, SkillSetting::Enabled) => true,
        (_, SkillSetting::Disabled) => false,
        // Without its override a workspace follows the application setting.
        (_, SkillSetting::Inherit) => enabled_at(store, name, SkillScope::Application),
    }
}

/// The native confirmation for enabling a skill. Every word is fixed text or a
/// display-safe value; the description is bounded and untrusted. A review
/// skill's text says where it is offered instead (ADR-0142).
fn enable_confirmation(record: &SkillRecord, where_text: &str) -> Confirmation {
    let description: String = display_safe_line(record.description())
        .chars()
        .take(MAX_SHOWN_DESCRIPTION_CHARS)
        .collect();
    let name = display_safe_line(record.name().as_str());
    match record.purpose() {
        SkillPurpose::General => Confirmation {
            title: "Enable a skill",
            message: format!(
                "Enable the skill {name} {where_text}?\n\n{description}\n\nWhere it is enabled, you can select it for a chat turn, and its text is then sent to the model as an untrusted message. Enabling grants no permission and runs nothing.",
            ),
        },
        SkillPurpose::Review => Confirmation {
            title: "Enable a review skill",
            message: format!(
                "Enable the review skill {name}?\n\n{description}\n\nOnce it is enabled, it can be chosen when a review is created, and its text is then sent to the model in every turn of that review as an untrusted message. Enabling grants no permission and runs nothing.",
            ),
        },
    }
}

/// Where a skill is enabled, as confirmation text, or `None` when no scope
/// enables it. Workspace overrides are counted, not named, to bound the text.
fn enabled_scopes_text(store: &ControlStore, name: &SkillName) -> Option<String> {
    let status = store
        .skill_statuses(None)
        .into_iter()
        .find(|status| status.skill.name() == name)?;
    let application = status.application.unwrap_or(false);
    let workspaces = status
        .workspace_overrides
        .iter()
        .filter(|item| item.enabled)
        .count();
    match (application, workspaces) {
        (false, 0) => None,
        (true, 0) => Some("for every workspace without its own setting".to_owned()),
        (false, 1) => Some("for one workspace".to_owned()),
        (false, count) => Some(format!("for {count} workspaces")),
        (true, count) => Some(format!(
            "for every workspace without its own setting and by {count} workspace setting{}",
            if count == 1 { "" } else { "s" }
        )),
    }
}

/// The native confirmation for updating a skill that some scope enables.
fn update_confirmation(record: &SkillRecord, folder: &str, where_text: &str) -> Confirmation {
    let name = display_safe_line(record.name().as_str());
    let (title, offered) = match record.purpose() {
        SkillPurpose::General => (
            "Update an enabled skill",
            "you can select it for a chat turn, and its new text is then sent to the model as an untrusted message",
        ),
        SkillPurpose::Review => (
            "Update an enabled review skill",
            "it can be chosen when a review is created, and its new text is then sent to the model in every turn of that review as an untrusted message",
        ),
    };
    Confirmation {
        title,
        message: format!(
            "Update the skill {name} from the folder {folder}?\n\nIt is enabled {where_text}, and it stays enabled: {offered}. Its previous stored copy is deleted. The folder is copied, not changed, and nothing in it runs. Updating grants no permission.\n\nA chat turn or review that already loaded the previous text ends when it next checks the skill.",
        ),
    }
}

/// The native confirmation for removing a skill.
fn remove_confirmation(record: &SkillRecord) -> Confirmation {
    let name = display_safe_line(record.name().as_str());
    match record.purpose() {
        SkillPurpose::General => Confirmation {
            title: "Remove a skill",
            message: format!(
                "Remove the skill {name}?\n\nIts registration and its application and workspace settings are deleted, and so is its stored copy in OMGCode's private storage. The folder it was imported from is not touched. To use it again, import the folder again; it then starts disabled.\n\nA chat turn that already loaded it ends when it next checks the skill.",
            ),
        },
        SkillPurpose::Review => Confirmation {
            title: "Remove a review skill",
            message: format!(
                "Remove the review skill {name}?\n\nIts registration and its application setting are deleted, and so is its stored copy in OMGCode's private storage. The folder it was imported from is not touched. To use it again, import the folder again; it then starts disabled.\n\nA review that bound it can no longer run a turn: its next turn is refused, and a turn that already loaded it ends when it next checks the skill.",
            ),
        },
    }
}

fn skill_name(value: &str) -> Result<SkillName, DesktopError> {
    SkillName::new(value).map_err(|_| DesktopError::invalid_request("The skill name is not valid."))
}

impl DesktopService {
    /// `settings` only. Ask the operator for a skill folder and import it
    /// through core, disabled, as `omgcode skills add` does.
    ///
    /// # Errors
    ///
    /// `cancelled` when the operator closes the dialog; `stale_revision`;
    /// `settings_change_running`; `busy`; the skill codes of a refused import
    /// (`skill_name_taken`, `too_many_skills`, `skill_md_missing`,
    /// `skill_name_directory_mismatch`, `entry_refused`, and the other
    /// package codes); `registration_uncertain`; `package_orphaned`.
    pub fn settings_import_skill(
        &self,
        request: SettingsRevisionRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        self.import_skill_folder(request, prompt, SkillPurpose::General)
    }

    /// `settings` only. Ask the operator for a review skill folder and import
    /// it through core with the `review` purpose, disabled, as
    /// `omgcode skills add --purpose review` does (ADR-0142).
    ///
    /// # Errors
    ///
    /// As [`Self::settings_import_skill`].
    pub fn settings_import_review_skill(
        &self,
        request: SettingsRevisionRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        self.import_skill_folder(request, prompt, SkillPurpose::Review)
    }

    /// Pick a folder in Rust's native dialog and import it with `purpose`.
    /// The purpose is fixed by the command, never sent by the window.
    fn import_skill_folder(
        &self,
        request: SettingsRevisionRequest,
        prompt: &dyn SettingsPrompt,
        purpose: SkillPurpose,
    ) -> Result<SettingsOverview, DesktopError> {
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, request.revision)?;
        }
        let folder_purpose = match purpose {
            SkillPurpose::General => FolderPurpose::Skill,
            SkillPurpose::Review => FolderPurpose::ReviewSkill,
        };
        let folder = prompt
            .pick_folder(folder_purpose, None)
            .ok_or_else(DesktopError::cancelled)?;
        // The folder is the operator's choice. Make it absolute without
        // resolving links; core opens the final component without following a
        // link, as it does for the trusted CLI.
        let source = std::path::absolute(&folder)
            .map_err(|_| DesktopError::invalid_request("The skill folder is not usable."))?;
        let mut store = self.inner.open_or_create_control()?;
        store
            .import_skill(&source, purpose, request.revision)
            .map_err(|error| DesktopError::from_skill_operation(&error))?;
        Ok(overview_of(&self.inner, store))
    }

    /// `settings` only. Ask the operator for a new copy of a registered
    /// skill's folder and replace the skill with it through core, as
    /// `omgcode skills update` does (ADR-0168). The skill keeps its purpose
    /// and settings; when any scope enables it, a native confirmation that
    /// names the skill and the folder comes first.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a malformed name; `skill_not_found`;
    /// `skill_name_mismatch` for a folder of another name; `cancelled`;
    /// `stale_revision`; `settings_change_running`; `busy`; the package codes
    /// of a refused copy; `registration_uncertain`; `package_orphaned` when
    /// the new copy could not be removed after a refusal, or the previous
    /// copy could not be deleted after the update.
    pub fn settings_update_skill(
        &self,
        request: SkillRemoveRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let name = skill_name(&request.name)?;
        let (record, where_text) = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, request.revision)?;
            let record = store
                .skill(&name)
                .ok_or_else(|| DesktopError::from_skill_refusal(SkillRefusal::NotFound))?
                .clone();
            let where_text = enabled_scopes_text(&store, &name);
            (record, where_text)
        };
        let folder = prompt
            .pick_folder(FolderPurpose::SkillUpdate, None)
            .ok_or_else(DesktopError::cancelled)?;
        let source = std::path::absolute(&folder)
            .map_err(|_| DesktopError::invalid_request("The skill folder is not usable."))?;
        // Refuse another skill's folder before asking anything; core checks
        // it again before copying.
        if source.file_name().and_then(|folder| folder.to_str()) != Some(name.as_str()) {
            return Err(DesktopError::from_skill_refusal(SkillRefusal::NameMismatch));
        }
        if let Some(where_text) = where_text {
            let folder_text = folder_of_directory(Some(source.clone()));
            confirm(
                prompt,
                &update_confirmation(&record, &folder_text, &where_text),
            )?;
        }
        let mut store = self.inner.open_or_create_control()?;
        let updated = store
            .update_skill(&name, &source, request.revision)
            .map_err(|error| DesktopError::from_skill_operation(&error))?;
        if updated.previous_package_error.is_some() {
            return Err(DesktopError::skill_previous_package_orphaned());
        }
        Ok(overview_of(&self.inner, store))
    }

    /// `settings` only. Set one skill's application setting or one
    /// workspace's override. A change that leaves the skill enabled at the
    /// scope first needs a native confirmation that names it.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a malformed name; `skill_not_found`;
    /// `skill_workspace_unknown`; `skill_inherit_needs_workspace`;
    /// `review_skill_application_only` for a workspace scope on a review
    /// skill; `cancelled`; `stale_revision`; `settings_change_running`;
    /// `busy`.
    pub fn settings_set_skill_state(
        &self,
        request: SkillStateRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let name = skill_name(&request.name)?;
        let setting = SkillSetting::from(request.state);
        let (scope, confirmation) = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, request.revision)?;
            let record = store
                .skill(&name)
                .ok_or_else(|| DesktopError::from_skill_refusal(SkillRefusal::NotFound))?;
            // A review skill has only the application setting; refuse a
            // workspace scope here before any dialog, with core's own error.
            if record.purpose() == SkillPurpose::Review && request.workspace_id.is_some() {
                return Err(DesktopError::from_skill_refusal(
                    SkillRefusal::ReviewSkillApplicationOnly,
                ));
            }
            let (scope, where_text) = match request.workspace_id {
                None => (
                    SkillScope::Application,
                    "for every workspace without its own setting".to_owned(),
                ),
                Some(id) => {
                    let workspace = store
                        .registered_workspace(id)
                        .ok_or_else(DesktopError::unknown_workspace)?;
                    (
                        SkillScope::Workspace {
                            workspace_id: workspace.id(),
                        },
                        format!(
                            "for the workspace {}",
                            folder_of_directory(workspace.directory_path())
                        ),
                    )
                }
            };
            // Core refuses `inherit` at the application scope; refuse it here
            // before any dialog, with core's own error.
            if scope == SkillScope::Application && setting == SkillSetting::Inherit {
                return Err(DesktopError::from_skill_refusal(
                    SkillRefusal::InheritNeedsWorkspace,
                ));
            }
            let enables =
                enabled_after(&store, &name, scope, setting) && !enabled_at(&store, &name, scope);
            (
                scope,
                enables.then(|| enable_confirmation(record, &where_text)),
            )
        };
        if let Some(confirmation) = confirmation {
            confirm(prompt, &confirmation)?;
        }
        let mut store = self.inner.open_or_create_control()?;
        store
            .set_skill_enablement(&name, scope, setting, request.revision)
            .map_err(|error| DesktopError::from_control(&error))?;
        Ok(overview_of(&self.inner, store))
    }

    /// `settings` only. After a native confirmation, remove a skill's
    /// registration and delete its stored copy, as `omgcode skills remove`
    /// does. The operator's source folder is never touched.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a malformed name; `skill_not_found`;
    /// `cancelled`; `stale_revision`; `settings_change_running`; `busy`;
    /// `package_orphaned` when the removal is recorded but the stored copy was
    /// not fully deleted (the copy is inert).
    pub fn settings_remove_skill(
        &self,
        request: SkillRemoveRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let name = skill_name(&request.name)?;
        let confirmation = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, request.revision)?;
            let record = store
                .skill(&name)
                .ok_or_else(|| DesktopError::from_skill_refusal(SkillRefusal::NotFound))?;
            remove_confirmation(record)
        };
        confirm(prompt, &confirmation)?;
        let mut store = self.inner.open_or_create_control()?;
        let removed = store
            .remove_skill_and_package(&name, request.revision)
            .map_err(|error| match error {
                ControlError::Skill(refusal) => DesktopError::from_skill_refusal(refusal),
                other => DesktopError::from_control(&other),
            })?;
        if removed.package_error.is_some() {
            return Err(DesktopError::skill_package_orphaned());
        }
        Ok(overview_of(&self.inner, store))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_choice_names_the_core_setting() {
        assert_eq!(
            SkillSetting::from(SkillChoice::Enabled),
            SkillSetting::Enabled
        );
        assert_eq!(
            SkillSetting::from(SkillChoice::Disabled),
            SkillSetting::Disabled
        );
        assert_eq!(
            SkillSetting::from(SkillChoice::Inherit),
            SkillSetting::Inherit
        );
    }

    #[test]
    fn a_request_refuses_unknown_fields_and_a_path() {
        let ok: Result<SkillStateRequest, _> = serde_json::from_value(serde_json::json!({
            "revision": 1, "name": "a", "workspace_id": null, "state": "enabled"
        }));
        assert!(ok.is_ok());
        let path: Result<SkillRemoveRequest, _> = serde_json::from_value(serde_json::json!({
            "revision": 1, "name": "a", "path": "C:\\x"
        }));
        assert!(path.is_err());
    }
}

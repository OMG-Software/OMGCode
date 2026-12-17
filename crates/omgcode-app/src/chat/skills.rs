//! Skills for one chat turn: the operator's selection (ADR-0057), or the
//! review skill the session bound when it was created (ADR-0142).
//!
//! A skill is untrusted task text. Loading one grants nothing: it cannot
//! enable a tool, approve a call, or change a preference. The control store
//! is opened for the load and released before any model request.

use std::collections::HashSet;

use omgcode_core::context::MESSAGE_OVERHEAD;
use omgcode_core::control::{ControlStore, EnabledSkill, SkillOperationError};
use omgcode_core::prompt::{MAX_SKILL_BODIES_BYTES, SkillPrompt};
use omgcode_core::session::{ReviewSkillBinding, SessionJournal};
use omgcode_core::skills::{MAX_SELECTED_SKILLS, SkillName, SkillPurpose};
use serde::Serialize;

use crate::error::AppError;
use crate::secrets::redact_known_secret;

/// A skill that was loaded for a turn: its name and `SKILL.md` digest.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct LoadedSkillSummary {
    /// The registered skill name.
    pub name: String,
    /// The lowercase SHA-256 of the loaded `SKILL.md`.
    pub skill_md_sha256: String,
}

impl LoadedSkillSummary {
    pub(super) fn from_prompts(skills: &[SkillPrompt]) -> Vec<Self> {
        skills
            .iter()
            .map(|skill| Self {
                name: skill.name.as_str().to_owned(),
                skill_md_sha256: skill.skill_md_sha256.clone(),
            })
            .collect()
    }
}

/// Check the selection shape: at most four names, none repeated.
pub fn validate_selection(names: &[SkillName]) -> Result<(), AppError> {
    if names.len() > MAX_SELECTED_SKILLS {
        return Err(AppError::skill(
            "skill_selection_invalid",
            format!("Select at most {MAX_SELECTED_SKILLS} skills for one turn"),
        ));
    }
    let mut seen = HashSet::new();
    if names.iter().any(|name| !seen.insert(name)) {
        return Err(AppError::skill(
            "skill_selection_invalid",
            "A skill may be selected only once",
        ));
    }
    Ok(())
}

/// Load the skills for one turn of the session.
///
/// The selection's shape is checked first in every session, as the desktop,
/// the CLI, and [`super::run_chat_turn_with_clients`] already did before the
/// session was read. A session that bound a review skill at creation then
/// loads that skill in every turn and accepts no selection: any well-formed,
/// non-empty selection refuses the turn with `skill_selection_not_offered`
/// (ADR-0142). Any other session loads the
/// selected general skills, each registered, effectively enabled for the
/// workspace, and unchanged on disk; a review skill among them is refused
/// with `review_skill_not_selectable`. Any failure refuses the whole turn
/// before a model request. The settings store is released before this
/// returns. Known-token text is removed from each body, as from every other
/// request text.
pub(super) fn load_selected(
    data_root: &std::path::Path,
    journal: &SessionJournal,
    names: &[SkillName],
    token: Option<&str>,
) -> Result<Vec<SkillPrompt>, AppError> {
    validate_selection(names)?;
    if let Some(binding) = &journal.snapshot().review_skill {
        if !names.is_empty() {
            return Err(AppError::skill(
                "skill_selection_not_offered",
                "This session uses the review skill it bound when it was created; no other skill can be selected for its turns",
            ));
        }
        return load_bound(data_root, journal, binding, token).map(|skill| vec![skill]);
    }
    if names.is_empty() {
        return Ok(Vec::new());
    }
    if !journal.supports_skill_manifests() {
        return Err(AppError::skill(
            "skill_session_version",
            "Skills can be selected only in a version 3 session",
        ));
    }
    let control = ControlStore::open_existing_waiting(data_root)
        .map_err(|error| AppError::skill("control", error.to_string()))?
        .ok_or_else(|| unavailable(&names[0]))?;
    // The journal's UUID only selects a registration; the ID used afterwards
    // comes from current settings.
    let workspace_id = control
        .session_scope_id(journal.snapshot().workspace_id)
        .ok_or_else(|| unavailable(&names[0]))?;
    let mut skills = Vec::with_capacity(names.len());
    let mut body_bytes = 0_usize;
    for name in names {
        let enabled = control
            .load_enabled_skill(workspace_id, name)
            .map_err(|error| operation_error(&error))?;
        body_bytes = body_bytes.saturating_add(enabled.loaded.body.len());
        if body_bytes > MAX_SKILL_BODIES_BYTES {
            return Err(AppError::skill(
                "skills_too_large",
                "The selected skill bodies exceed 256 KiB together",
            ));
        }
        skills.push(prompt_of(enabled, SkillPurpose::General, token));
    }
    Ok(skills)
}

/// Load the review skill a session bound, for one of its turns (ADR-0142).
///
/// The registry must still hold it as an enabled review skill with the bound
/// identifier and digest, and the session's workspace must still be
/// registered; otherwise the turn is refused as `skill_withdrawn` before a
/// model request. A changed stored copy is refused with its load code.
fn load_bound(
    data_root: &std::path::Path,
    journal: &SessionJournal,
    binding: &ReviewSkillBinding,
    token: Option<&str>,
) -> Result<SkillPrompt, AppError> {
    let control = ControlStore::open_existing_waiting(data_root)
        .map_err(|error| AppError::skill("control", error.to_string()))?
        .ok_or_else(|| bound_withdrawn(binding))?;
    // The session's workspace is a review that is still open. A closed
    // review withdraws the skill with it.
    if control
        .session_scope_id(journal.snapshot().workspace_id)
        .is_none()
    {
        return Err(bound_withdrawn(binding));
    }
    // A bound body is at most the 128 KiB `SKILL.md` bound, within the
    // 256 KiB that all of a turn's skill messages may hold (ADR-0168).
    let enabled = control
        .load_bound_skill(binding)
        .map_err(|error| operation_error(&error))?;
    Ok(prompt_of(enabled, SkillPurpose::Review, token))
}

/// The request-only message for a verified skill, loaded under `purpose`.
fn prompt_of(enabled: EnabledSkill, purpose: SkillPurpose, token: Option<&str>) -> SkillPrompt {
    SkillPrompt {
        skill_id: enabled.record.skill_id(),
        name: enabled.record.name().clone(),
        purpose,
        skill_md_sha256: enabled.loaded.skill_md_sha256,
        body: redact_known_secret(&enabled.loaded.body, token),
        enablement_changes: enabled.enablement_changes,
    }
}

fn bound_withdrawn(binding: &ReviewSkillBinding) -> AppError {
    operation_error(&SkillOperationError::Withdrawn(binding.name().clone()))
}

/// Bytes the selected skill messages add to a request, counted as the
/// provider counts them: the message text plus a fixed per-message overhead.
pub(super) fn context_bytes(skills: &[SkillPrompt]) -> usize {
    skills
        .iter()
        .map(|skill| skill.message_text().len().saturating_add(MESSAGE_OVERHEAD))
        .fold(0, usize::saturating_add)
}

/// Recheck a loaded selection against current settings before the first
/// model request. Any difference, or any settings failure, withdraws it.
pub(super) fn recheck(
    data_root: &std::path::Path,
    journal: &SessionJournal,
    skills: &[SkillPrompt],
) -> Result<(), AppError> {
    if skills.is_empty() {
        return Ok(());
    }
    let current = ControlStore::open_existing_waiting(data_root)
        .ok()
        .flatten()
        .is_some_and(|control| {
            control
                .session_scope_id(journal.snapshot().workspace_id)
                .is_some_and(|workspace| control.skill_selection_current(workspace, skills))
        });
    if current {
        Ok(())
    } else {
        Err(AppError::skill(
            "skill_withdrawn",
            "A selected skill was removed, disabled, or changed before the request",
        ))
    }
}

fn unavailable(name: &SkillName) -> AppError {
    operation_error(&SkillOperationError::Unavailable(name.clone()))
}

fn operation_error(error: &SkillOperationError) -> AppError {
    AppError::skill(error.code(), error.to_string())
}

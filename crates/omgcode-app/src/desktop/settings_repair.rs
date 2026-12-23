//! The `settings` window's one repair of every sandbox grant (ADR-0181).
//!
//! Core plans the repair from the recorded settings and the folder of the
//! running application. The window sends only a revision and names no
//! folder, so the operator's native confirmation, composed here from fixed
//! text and display-safe values, is what authorizes the change. The store is
//! released while the confirmation is open; core then plans again under the
//! lock and refuses a plan that is not the confirmed one.

use omgcode_core::control::{
    AccessRepairOutcome, AccessRepairPlan, CLAUDE_CODE_TURN_STOP_WAIT, CONTAINER_GRANTS_SUPPORTED,
    ContainerGrantAccess, ControlError, PlannedConnection, SkippedRepair, UnreplacedGrant,
    wait_for_claude_code_turns,
};
use omgcode_core::policy::WorkspaceId;
use omgcode_core::run;
use omgcode_core::turn::display_safe_line;

use super::DesktopService;
use super::error::DesktopError;
use super::settings_changes::{
    ChangeGuard, Confirmation, RevokingChange, SettingsPrompt, check_revision, confirm,
    revocation_outcome,
};
use super::state::folder_of_directory;
use super::wire::{SettingsOverview, SettingsRevisionRequest};

/// The most skipped folders or failures one message lists by name.
const MAX_LISTED: usize = 10;

impl DesktopService {
    /// `settings` only. Windows only. Plan the revocation of every recorded
    /// grant that no longer works or belongs to an earlier copy of OMGCode,
    /// and the grants every workspace, session worktree, and Claude Code
    /// connection needs now; then, after one native confirmation that names
    /// each folder, apply it, stop the runs it withdrew, wait for the
    /// connections' turns to end, and only then grant those connections again
    /// (ADR-0181).
    ///
    /// # Errors
    ///
    /// `unsupported_platform` outside Windows; `nothing_to_repair`, whose
    /// message names what was left as it is; `cancelled`; `stale_revision`;
    /// `settings_change_running`; `busy`; `control` with core's reason, also
    /// when the plan changed while the confirmation was open;
    /// `access_repair_incomplete` when some steps failed, which names them,
    /// also a connection whose turns were not observed ended;
    /// `runs_not_stopped`; `runs_unchecked`.
    pub fn settings_repair_access(
        &self,
        request: SettingsRevisionRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        if !CONTAINER_GRANTS_SUPPORTED {
            return Err(DesktopError::unsupported_platform());
        }
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let program = self.inner.claude_code.relay.as_deref();
        let (plan, confirmation) = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, request.revision)?;
            let plan = store
                .plan_access_repair(program)
                .map_err(|error| DesktopError::from_control(&error))?;
            if plan.is_empty() {
                return Err(DesktopError::nothing_to_repair(plan.skipped()));
            }
            let confirmation = repair_confirmation(&plan, |id| {
                store.registered_workspace(*id.as_uuid()).map_or_else(
                    || "a workspace that is no longer registered".to_owned(),
                    |workspace| folder_of_directory(workspace.directory_path()),
                )
            });
            (plan, confirmation)
        };
        confirm(prompt, &confirmation)?;
        let mut applied: Option<(AccessRepairOutcome, u64)> = None;
        let mut result = self.apply_reporting(|store| {
            // Listed under the lock, before the repair withdraws any run.
            let before = run::pending_runs(store);
            let repaired = store
                .repair_access(program, &plan, request.revision)
                .map_err(|error| DesktopError::from_control(&error))?;
            let (also, _) =
                revocation_outcome(before, &repaired.revocations, RevokingChange::Recorded);
            applied = Some((repaired, store.revision()));
            Ok((also, None))
        });
        let Some((mut repaired, revision)) = applied else {
            return result;
        };
        // The settings are released here, so the running turns' watchers can
        // read the withdrawal and end their processes. A connection is granted
        // only after its turns ended, or a `claude` still running would get
        // its access back.
        let wait = |profile_id| {
            wait_for_claude_code_turns(
                &self.inner.data_root,
                profile_id,
                CLAUDE_CODE_TURN_STOP_WAIT,
            )
        };
        let mut unfinished: Vec<DesktopError> = repaired
            .withdrawn_connections
            .iter()
            .filter_map(|profile_id| wait(*profile_id).err())
            .map(|error| DesktopError::from_control(&error))
            .collect();
        let ready = repaired.ended_connections(wait);
        if !ready.is_empty() {
            let granted = self.apply_checked(|store| {
                let failures = store
                    .grant_repaired_connections(&ready, revision)
                    .map_err(|error| DesktopError::from_control(&error))?;
                repaired.failures.extend(failures);
                Ok(())
            });
            match (&result, granted) {
                (Ok(_), granted) => result = granted,
                (Err(_), Ok(_)) => {}
                (Err(_), Err(error)) => unfinished.push(error),
            }
        }
        let errors = DesktopError::repair_incomplete(&repaired)
            .into_iter()
            .chain(result.as_ref().err().cloned())
            .chain(unfinished);
        match joined(errors) {
            Some(error) => Err(error),
            None => result,
        }
    }
}

/// One error with the first one's code and every message, or `None`.
fn joined(errors: impl Iterator<Item = DesktopError>) -> Option<DesktopError> {
    errors.reduce(|first, next| {
        DesktopError::execution(
            first.code(),
            format!("{} {}", first.message(), next.message()),
        )
    })
}

impl DesktopError {
    /// The plan was empty; `skipped` says what it could not help with. Each
    /// folder is named without its path, as in every error (DASA-1.8.1), and a
    /// connection by its name.
    fn nothing_to_repair(skipped: &[SkippedRepair]) -> Self {
        let message = if skipped.is_empty() {
            "Every sandbox grant OMGCode needs is in place, so there is nothing to repair."
                .to_owned()
        } else {
            format!(
                "There is nothing this repair can change. It leaves these as they are:\n{}",
                skipped_lines(skipped, folder_name)
            )
        };
        Self::execution("nothing_to_repair", message)
    }

    /// The error of a repair whose steps did not all succeed, or `None`. A
    /// grant revoked whose AppContainer profile alone could not be deleted
    /// holds no access and is not a failure here: the grants made next use
    /// that profile. The operating system's own text and a folder's path are
    /// never shown.
    fn repair_incomplete(outcome: &AccessRepairOutcome) -> Option<Self> {
        let unrevoked = outcome
            .revocations
            .failures
            .iter()
            .filter(|(_, error)| !matches!(error, ControlError::ProfileRemoval(_)))
            .count();
        if unrevoked == 0 && outcome.failures.is_empty() {
            return None;
        }
        let mut message = format!(
            "The repair did not finish. {} grant(s) were made.",
            outcome.granted
        );
        if unrevoked > 0 {
            message.push_str(&format!(
                " {unrevoked} grant(s) could not be removed; Sandbox grants lists each one, and a workspace runs nothing while one of its grants is revoking."
            ));
        }
        if !outcome.failures.is_empty() {
            let lines = outcome.failures.iter().map(|failure| {
                let cause = match &failure.error {
                    ControlError::Container(_) => {
                        "the folder's access list could not be changed or read back".to_owned()
                    }
                    other => Self::from_control(other).message().to_owned(),
                };
                let again = if failure.chosen {
                    " You granted this folder yourself, and a later repair does not know it: grant it again on the Sandbox grants page."
                } else {
                    ""
                };
                format!(
                    "  {}: {}.{again}",
                    display_safe_line(folder_name(&failure.name)),
                    cause.trim_end_matches('.')
                )
            });
            message.push_str(&format!(" These failed:\n{}", bounded_lines(lines)));
        }
        message.push_str("\nRun the repair again to retry.");
        Some(Self::execution("access_repair_incomplete", message))
    }
}

/// At most [`MAX_LISTED`] of `lines`, then how many more there are.
fn bounded_lines(lines: impl ExactSizeIterator<Item = String>) -> String {
    let more = lines.len().saturating_sub(MAX_LISTED);
    let mut listed: Vec<String> = lines.take(MAX_LISTED).collect();
    if more > 0 {
        listed.push(format!("  and {more} more"));
    }
    listed.join("\n")
}

/// The last part of a folder's path, for an error, which shows no path. A
/// connection's name has no separator and is returned whole.
fn folder_name(display: &str) -> &str {
    let trimmed = display.trim_end_matches(['\\', '/']);
    trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed)
}

/// Each skipped folder, as `shown` gives it, with the reason.
fn skipped_lines(skipped: &[SkippedRepair], shown: impl Fn(&str) -> &str) -> String {
    bounded_lines(skipped.iter().map(|skipped| {
        format!(
            "  {}: {}",
            display_safe_line(shown(&skipped.display)),
            skipped.reason.message()
        )
    }))
}

/// Each folder that loses its grant for good, with the reason. None is left
/// out, and one that no setting records says so.
fn unreplaced_lines(grants: &[UnreplacedGrant]) -> String {
    grants
        .iter()
        .map(|grant| {
            let again = if grant.chosen {
                ". You granted this folder yourself, and nothing else records it: grant it again on the Sandbox grants page"
            } else {
                ""
            };
            format!(
                "  {}: {}{again}",
                display_safe_line(&grant.display),
                grant.reason.message()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Each folder once, with the workspaces it concerns beneath it, so that a
/// release folder every workspace needs is one entry.
fn folder_groups(steps: impl Iterator<Item = (String, String)>) -> String {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for (folder, workspace) in steps {
        match groups.iter_mut().find(|(known, _)| *known == folder) {
            Some((_, workspaces)) if workspaces.contains(&workspace) => {}
            Some((_, workspaces)) => workspaces.push(workspace),
            None => groups.push((folder, vec![workspace])),
        }
    }
    groups
        .iter()
        .map(|(folder, workspaces)| {
            format!(
                "  {}\n    for {}",
                display_safe_line(folder),
                workspaces
                    .iter()
                    .map(|workspace| display_safe_line(workspace))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A connection with each folder outside application storage that its sandbox
/// gets access to.
fn connection_lines(connection: &PlannedConnection) -> String {
    format!(
        "  {}\n    read and execute: {}\n    read and write: {}",
        display_safe_line(connection.name()),
        connection.read_folders().map(display_safe_line).join(", "),
        display_safe_line(connection.sign_in_folder()),
    )
}

/// The native confirmation for a repair. It names every folder granted or
/// revoked and every connection; only the list of folders left alone is cut.
fn repair_confirmation(
    plan: &AccessRepairPlan,
    workspace: impl Fn(WorkspaceId) -> String,
) -> Confirmation {
    let mut message = "Repair the access of OMGCode's sandboxes?\n\nOMGCode runs each workspace's commands in an AppContainer, a Windows sandbox that reaches only the folders granted to it. A grant belongs to a folder, not its path, so a new copy of OMGCode, or a folder that was replaced, needs a new one. This changes the access-control lists of the folders below, on disk. Commands and Claude Code turns that use a removed grant are stopped.".to_owned();
    for (access, heading) in [
        (
            ContainerGrantAccess::ReadWrite,
            "Let the sandbox read, write, and execute everything beneath:",
        ),
        (
            ContainerGrantAccess::ReadExecute,
            "Let the sandbox read and execute everything beneath:",
        ),
    ] {
        let steps: Vec<_> = plan
            .to_grant()
            .iter()
            .filter(|step| step.access() == access)
            .map(|step| (step.display(), workspace(step.workspace_id())))
            .collect();
        if !steps.is_empty() {
            message.push_str(&format!(
                "\n\n{heading}\n{}",
                folder_groups(steps.into_iter())
            ));
        }
    }
    if !plan.to_revoke().is_empty() {
        message.push_str(&format!(
            "\n\nRemove the recorded grants, which are broken or belong to an earlier copy of OMGCode, on:\n{}",
            folder_groups(
                plan.to_revoke()
                    .iter()
                    .map(|step| (step.display().to_owned(), workspace(step.workspace_id())))
            )
        ));
    }
    if !plan.unreplaced().is_empty() {
        message.push_str(&format!(
            "\n\nOf those, these cannot be made again. Each was left unfinished, and stops every command of its workspace until it is removed:\n{}",
            unreplaced_lines(plan.unreplaced())
        ));
    }
    let chosen: Vec<String> = plan
        .to_grant()
        .iter()
        .filter(|step| step.chosen())
        .map(|step| format!("  {}", display_safe_line(&step.display())))
        .collect();
    if !chosen.is_empty() {
        message.push_str(&format!(
            "\n\nYou granted these folders yourself, and nothing else records them. If the repair does not finish, grant them again on the Sandbox grants page:\n{}",
            chosen.join("\n")
        ));
    }
    for (held, heading) in [
        (
            true,
            "Remove the folder grants of these Claude Code connections and make them again:",
        ),
        (
            false,
            "Make the folder grants of these Claude Code connections, which hold none because they were revoked or never made:",
        ),
    ] {
        let connections: Vec<String> = plan
            .connections()
            .iter()
            .filter(|connection| connection.holds_grants() == held)
            .map(connection_lines)
            .collect();
        if !connections.is_empty() {
            message.push_str(&format!("\n\n{heading}\n{}", connections.join("\n")));
        }
    }
    if !plan.skipped().is_empty() {
        message.push_str(&format!(
            "\n\nLeft as they are:\n{}",
            skipped_lines(plan.skipped(), |folder| folder)
        ));
    }
    if plan.more() {
        message.push_str("\n\nMore workspaces need a repair than one confirmation can name. Run the repair again afterwards.");
    }
    Confirmation {
        title: "Repair sandbox access",
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omgcode_core::control::{RepairFailure, RepairSkip, Revocations};
    use uuid::Uuid;

    fn skipped(count: usize) -> Vec<SkippedRepair> {
        (0..count)
            .map(|index| SkippedRepair {
                display: format!("C:\\secret\\tool-{index}"),
                reason: RepairSkip::NeedsAdministrator,
            })
            .collect()
    }

    #[test]
    fn a_folder_is_named_once_with_every_workspace_it_serves() {
        let step = |folder: &str, workspace: &str| (folder.to_owned(), workspace.to_owned());
        let text = folder_groups(
            [
                step("C:\\omgcode", "O:\\a"),
                step("O:\\a", "O:\\a"),
                step("C:\\omgcode", "O:\\b"),
                step("C:\\omgcode", "O:\\b"),
            ]
            .into_iter(),
        );
        assert_eq!(
            text,
            "  C:\\omgcode\n    for O:\\a, O:\\b\n  O:\\a\n    for O:\\a"
        );
    }

    #[test]
    fn a_grant_that_is_not_made_again_says_who_must_make_it() {
        let grants: Vec<UnreplacedGrant> = (0..=MAX_LISTED)
            .map(|index| UnreplacedGrant {
                display: format!("C:\\tool-{index}"),
                reason: RepairSkip::NeedsAdministrator,
                chosen: index == 0,
            })
            .collect();
        let text = unreplaced_lines(&grants);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), grants.len(), "none is cut");
        assert!(lines[0].starts_with("  C:\\tool-0: only an administrator"));
        assert!(lines[0].contains("grant it again on the Sandbox grants page"));
        assert!(!lines[1].contains("yourself"), "{text}");
    }

    #[test]
    fn an_empty_plan_says_whether_anything_was_left() {
        let error = DesktopError::nothing_to_repair(&[]);
        assert_eq!(error.code(), "nothing_to_repair");
        assert!(error.message().contains("in place"), "{}", error.message());

        let error = DesktopError::nothing_to_repair(&skipped(MAX_LISTED + 2));
        assert!(error.message().contains("  tool-9: "));
        assert!(!error.message().contains("tool-10"));
        assert!(!error.message().contains("secret"), "{}", error.message());
        assert!(error.message().ends_with("and 2 more"));
        assert!(error.message().contains("administrator"));

        // Without the program, the Git tools' access was never checked.
        let error = DesktopError::nothing_to_repair(&[SkippedRepair {
            display: "omgcode.exe".to_owned(),
            reason: RepairSkip::ProgramMissing,
        }]);
        assert!(!error.message().contains("in place"), "{}", error.message());
        assert!(
            error
                .message()
                .contains("  omgcode.exe: it is not beside the desktop application"),
            "{}",
            error.message()
        );
    }

    #[test]
    fn a_failed_step_is_named_without_its_path_or_the_operating_systems_text() {
        assert!(DesktopError::repair_incomplete(&AccessRepairOutcome::default()).is_none());

        let failed = || ControlError::Container(std::io::Error::other("secret account"));
        let outcome = AccessRepairOutcome {
            revocations: Revocations {
                failures: vec![(Uuid::new_v4(), failed())],
                ..Revocations::default()
            },
            granted: 3,
            failures: vec![
                RepairFailure {
                    name: "C:\\secret\\omgcode\\".to_owned(),
                    error: failed(),
                    chosen: true,
                },
                RepairFailure {
                    name: "claude".to_owned(),
                    error: ControlError::GrantRefused("the folder is too broad"),
                    chosen: false,
                },
            ],
            ..AccessRepairOutcome::default()
        };
        let error = DesktopError::repair_incomplete(&outcome).expect("incomplete");
        assert_eq!(error.code(), "access_repair_incomplete");
        for expected in [
            "3 grant(s) were made",
            "1 grant(s) could not be removed",
            "  omgcode: ",
            "  claude: ",
            "too broad",
        ] {
            assert!(error.message().contains(expected), "{}", error.message());
        }
        assert!(!error.message().contains("secret"), "{}", error.message());
        // Only the folder the operator chose needs them to grant it again.
        assert_eq!(
            error.message().matches("You granted this folder").count(),
            1
        );
    }

    #[test]
    fn joined_errors_keep_the_first_code_and_every_message() {
        assert!(joined(std::iter::empty()).is_none());
        let error = joined(
            [
                DesktopError::execution("first", "One."),
                DesktopError::execution("second", "Two."),
            ]
            .into_iter(),
        )
        .expect("an error");
        assert_eq!((error.code(), error.message()), ("first", "One. Two."));
    }
}

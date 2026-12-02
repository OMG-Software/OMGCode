//! Trusted operator commands for the application's Git commit identity
//! (ADR-0134).
//!
//! The identity is the name and email that core gives the confined Git worker
//! as author and committer. It grants nothing, so no command asks for a
//! confirmation. Repository and global Git configuration are never read.
#![forbid(unsafe_code)]

use clap::Subcommand;
use omgcode_core::control::GitIdentity;
use serde_json::{Value, json};
use std::path::Path;

use crate::control_cli::{control_error, open, open_existing};
use crate::{CliError, print_json};

#[derive(Subcommand)]
pub(crate) enum GitIdentityCommand {
    /// Record the commit identity: a name of 1 to 128 characters and an email
    /// of 3 to 254, with no `<`, `>`, control character, or leading or
    /// trailing space. Replaces any earlier identity.
    Set {
        #[arg(long)]
        name: String,
        #[arg(long)]
        email: String,
        /// The settings revision the change expects. Defaults to the current
        /// one, which the command reads while it holds the settings lock.
        #[arg(long)]
        revision: Option<u64>,
    },
    /// Remove the recorded commit identity.
    Clear {
        /// The settings revision the change expects. Defaults to the current
        /// one, which the command reads while it holds the settings lock.
        #[arg(long)]
        revision: Option<u64>,
    },
    /// Show the recorded commit identity, or `null` when none is recorded.
    Show,
}

pub(crate) fn run(command: GitIdentityCommand, data_root: &Path) -> Result<(), CliError> {
    match command {
        GitIdentityCommand::Set {
            name,
            email,
            revision,
        } => {
            let mut store = open(data_root)?;
            let revision = revision.unwrap_or_else(|| store.revision());
            store
                .set_git_identity(&name, &email, revision)
                .map_err(control_error)?;
            print_json(&view(store.git_identity().as_ref(), store.revision()))
        }
        GitIdentityCommand::Clear { revision } => {
            let mut store = open_existing(data_root)?
                .ok_or_else(|| CliError::new("control", "Workspace control is not initialized"))?;
            let revision = revision.unwrap_or_else(|| store.revision());
            store.clear_git_identity(revision).map_err(control_error)?;
            print_json(&view(store.git_identity().as_ref(), store.revision()))
        }
        GitIdentityCommand::Show => {
            let store = open_existing(data_root)?;
            let (identity, revision) = store
                .as_ref()
                .map_or((None, 0), |store| (store.git_identity(), store.revision()));
            print_json(&view(identity.as_ref(), revision))
        }
    }
}

fn view(identity: Option<&GitIdentity>, revision: u64) -> Value {
    json!({
        "git_identity": identity.map(|identity| json!({
            "name": identity.name(),
            "email": identity.email(),
        })),
        "revision": revision,
    })
}

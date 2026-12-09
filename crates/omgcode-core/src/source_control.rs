//! Source control accounts at work (ADR-0149).
//!
//! An account is a review host record ([`crate::control::ReviewHostStatus`]),
//! and a workspace selects the accounts its credentialed runs get
//! ([`crate::control::SourceControlSelection`]). This module holds what those
//! records need at run time:
//!
//! - [`credential_manager`]: the Git Credential Manager client that logs an
//!   account in and reads its token, outside the sandbox, as the operator.
//! - [`binaries`]: the checks that a `git`, `gh`, or GCM program is genuine
//!   and that only administrators can change it, before it gets a token.
//! - [`git_arguments`] and [`git_config`]: the `git` commands that get
//!   credentials, and the repository configuration they refuse.
//! - [`git_environment`]: the command-scope configuration a credentialed
//!   `git` run gets, which disables hooks and helpers and attaches each
//!   account's token to its own host only.

pub mod binaries;
pub mod credential_manager;
pub mod git_arguments;
pub mod git_config;
pub mod git_environment;

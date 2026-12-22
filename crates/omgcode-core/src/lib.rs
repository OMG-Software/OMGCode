//! Core contracts for the OMGCode coding-assistant prototype.
#![forbid(unsafe_code)]

pub mod action_journal;
mod connect;
pub mod context;
pub mod control;
pub mod edit;
mod file_audit;
pub mod files;
pub mod git_head;
mod git_open;
pub mod git_read;
pub mod git_status;
pub mod git_worker;
pub mod git_write;
mod http_client;
pub mod memory;
pub mod packages;
pub mod policy;
pub mod project_instructions;
pub mod prompt;
pub mod provider;
pub mod replacement;
pub mod review;
pub mod review_host;
pub mod run;
pub mod run_journal;
pub mod session;
pub mod session_index;
pub mod session_worktree;
pub mod skills;
pub mod source_control;
mod storage;
#[cfg(test)]
mod test_support;
pub mod toolchain_discovery;
pub mod turn;
pub mod update_check;
pub mod web_fetch;
mod workspace;
pub mod workspace_diff;
pub mod workspace_entries;
pub mod workspace_file;

/// The limit on where Windows looks for a library loaded by name. Each program
/// sets it before anything else runs (ADR-0180).
pub use omgcode_platform::library_search;

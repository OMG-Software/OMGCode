//! The one way core opens a repository for reading (ADR-0085).
//!
//! The options read nothing but the repository itself: `gix`'s isolated
//! permissions remove the system, global, user, and environment
//! configuration, `include`, and `includeIf`, and a section filter rejects
//! every section that comes from the repository's own `.git/config` or
//! worktree configuration. No `filter.<name>.*` or `diff.<name>.*` command is
//! then known to a read, and the `gix` crate is built without its `fsmonitor`
//! feature.

/// Options that read nothing but the repository itself.
pub(crate) fn open_options() -> gix::open::Options {
    gix::open::Options::isolated().filter_config_section(reject_repository_config)
}

/// Accept no section from the repository's `.git/config` or worktree
/// configuration. Isolated permissions already remove every other file.
fn reject_repository_config(meta: &gix::config::file::Metadata) -> bool {
    !matches!(
        meta.source,
        gix::config::Source::Local | gix::config::Source::Worktree
    )
}

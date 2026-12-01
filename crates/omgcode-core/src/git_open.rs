//! The one way core opens a repository for reading (ADR-0085).
//!
//! The options read nothing but the repository itself: `gix`'s isolated
//! permissions remove the system, global, user, and environment
//! configuration, `include`, and `includeIf`, and a section filter rejects
//! every section that comes from the repository's own `.git/config` or
//! worktree configuration. No `filter.<name>.*` or `diff.<name>.*` command is
//! then known to a read, and the `gix` crate is built without its `fsmonitor`
//! feature.
//!
//! The trust level is enforced as reduced, so no ownership or
//! `safe.directory` check runs. Trust decides only which configuration a
//! read honours, and the filter already drops all of the repository's own.
//! For a folder owned by the Administrators group, as one made by an elevated
//! process is, the ownership check queries the token's group membership, and
//! an error there fails the open; a confined read on the Windows CI runner
//! failed with `git_unreadable`, which this is the presumed cause of
//! (ADR-0133).

/// Options that read nothing but the repository itself.
pub(crate) fn open_options() -> gix::open::Options {
    gix::open::Options::isolated()
        .filter_config_section(reject_repository_config)
        .with_enforced_trust(gix::sec::Trust::Reduced)
}

/// Accept no section from the repository's `.git/config` or worktree
/// configuration. Isolated permissions already remove every other file.
fn reject_repository_config(meta: &gix::config::file::Metadata) -> bool {
    !matches!(
        meta.source,
        gix::config::Source::Local | gix::config::Source::Worktree
    )
}

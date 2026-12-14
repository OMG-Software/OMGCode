//! Rust toolchains installed by rustup, and on Linux a Rust installed
//! without it (ADR-0154).
//!
//! Each proposal names one toolchain directory, such as
//! `~/.rustup/toolchains/stable-x86_64-pc-windows-msvc`, and puts its own `bin`
//! on `PATH`. The rustup proxies in `~/.cargo/bin` are not used: running the
//! toolchain's `cargo` and `rustc` directly keeps the operator's cargo home,
//! which can hold `credentials.toml`, out of the profile, and no proxy ever
//! reads a repository's `rust-toolchain.toml`. So no `RUSTUP_*` variable is
//! needed. Cargo's own home is then the run's private `HOME`.
//!
//! On Linux a Rust that a distribution package or the standalone installer
//! put in place, such as Fedora's `rust` package in `/usr`, is proposed too:
//! a `rustc` in `/usr/bin`, `/usr/local/bin`, or an operator `PATH` entry,
//! followed to the real folder of the file it resolves to. That folder's
//! parent is the installation, and it must hold `lib/rustlib`, the standard
//! library that every complete installation keeps beside `bin`. This leaves
//! out rustup's proxies: `~/.cargo/bin` has no `lib/rustlib` beside it, and
//! a `rustc` that links to `rustup`, as Arch's `rustup` package installs, has
//! another name. A folder inside the rustup home, as named or as resolved,
//! is left to the rustup detector. These proposals are listed after every
//! rustup toolchain. Nothing is run and no installer writes a version file, so these
//! proposals have no version; their variant is the installation's folder
//! name, such as `usr`. One confined acceptance run passed, with Fedora 45's
//! package in `/usr`; other distributions and the standalone installer were
//! not run, so these proposals are not qualified.

use std::fs;
use std::path::{Path, PathBuf};

use super::{
    Candidate, DiscoveryHost, ProposalNote, ToolchainFamily, c_cpp, child_directories, file_name,
    install_of, is_file, read_text, real_directory, real_folder,
};

pub(super) fn detect(host: &DiscoveryHost) -> Vec<Candidate> {
    let mut found = rustup_toolchains(host);
    if !host.is_windows() {
        found.extend(installed(host));
    }
    found
}

/// One candidate per toolchain directory in the rustup home.
fn rustup_toolchains(host: &DiscoveryHost) -> Vec<Candidate> {
    let Some(rustup) = host.rustup_home.as_deref() else {
        return Vec::new();
    };
    let default = default_toolchain(rustup);
    let msvc = c_cpp::msvc(host);
    child_directories(&rustup.join("toolchains"))
        .into_iter()
        .filter_map(|toolchain| {
            let name = file_name(&toolchain)?;
            let bin = toolchain.join("bin");
            if !is_file(&bin.join(host.exe("rustc"))) {
                return None;
            }
            let mut candidate = Candidate::new(ToolchainFamily::Rust, "rust", name.clone());
            candidate.preferred = default
                .as_deref()
                .is_some_and(|chosen| name == chosen || name.starts_with(&format!("{chosen}-")));
            candidate.qualified = true;
            candidate.version = Some(name.clone());
            candidate.roots.push(toolchain);
            candidate.path_entries.push(bin);
            candidate.note(ProposalNote::OfflineDependencies);
            if host.is_windows() && name.ends_with("-pc-windows-msvc") {
                match &msvc {
                    Some(parts) => parts.merge_into(&mut candidate),
                    None => candidate.note(ProposalNote::NoMsvc),
                }
            }
            Some(candidate)
        })
        .collect()
}

/// Linux only: each Rust installed outside rustup whose `rustc` is in a
/// standard folder or an operator `PATH` entry, once per real folder.
fn installed(host: &DiscoveryHost) -> Vec<Candidate> {
    let program = host.exe("rustc");
    let found = [host.under_root("usr/bin"), host.under_root("usr/local/bin")]
        .into_iter()
        .filter(|directory| real_directory(directory) && is_file(&directory.join(&program)))
        .chain(host.search_entries(&program));
    let mut folders: Vec<PathBuf> = Vec::new();
    for directory in found {
        let Some(bin) = real_folder(host, &directory, &program) else {
            continue;
        };
        if !folders.contains(&bin) {
            folders.push(bin);
        }
    }
    // `bin` is resolved, so a rustup home that is or passes through a link
    // is compared in its resolved form too. `starts_with` compares whole
    // components, so `~/.rustup-custom` is not inside `~/.rustup`.
    let rustup_homes: Vec<PathBuf> = host
        .rustup_home
        .iter()
        .flat_map(|rustup| [Some(rustup.clone()), fs::canonicalize(rustup).ok()])
        .flatten()
        .collect();
    folders
        .into_iter()
        .filter(|bin| !rustup_homes.iter().any(|rustup| bin.starts_with(rustup)))
        .filter_map(|bin| {
            let install = install_of(&bin)?;
            if !real_directory(&install.join("lib").join("rustlib")) {
                return None;
            }
            let mut candidate = Candidate::new(
                ToolchainFamily::Rust,
                "rust",
                file_name(&install).unwrap_or_default(),
            );
            candidate.fallback = true;
            candidate.roots.push(install);
            candidate.path_entries.push(bin);
            candidate.note(ProposalNote::OfflineDependencies);
            Some(candidate)
        })
        .collect()
}

/// rustup's default toolchain, from the `settings.toml` rustup keeps in the
/// operator's rustup home. A repository's `rust-toolchain.toml` is never read.
fn default_toolchain(rustup: &Path) -> Option<String> {
    read_text(&rustup.join("settings.toml"))?
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "default_toolchain").then(|| value.trim().trim_matches('"').to_owned())
        })
        .filter(|name| !name.is_empty())
}

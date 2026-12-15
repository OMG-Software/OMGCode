//! Open a repository for a write: the shared containment checks, plus five
//! conversion settings read as plain values (ADR-0134, decision 6).

use std::io::Read;
use std::path::Path;

use crate::git_open::open_options;
use crate::git_read::layout::{self, Bounds, Contained};

use super::GitWriteError;

/// The most bytes read from one configuration file.
pub const MAX_CONFIG_BYTES: u64 = layout::CONFIG_LIMIT;

/// The `core.autocrlf` values `gix` knows, as it reads them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AutoCrlf {
    True,
    False,
    Input,
}

/// The only five repository settings a write reads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Settings {
    autocrlf: Option<AutoCrlf>,
    /// `lf`, `crlf`, or `native`.
    eol: Option<&'static str>,
    filemode: Option<bool>,
    symlinks: Option<bool>,
    ignorecase: Option<bool>,
}

impl Settings {
    /// Whether the executable bit of a file is recorded.
    pub(super) fn filemode(&self) -> bool {
        self.filemode.unwrap_or(cfg!(unix))
    }

    /// Whether a symbolic link is recorded as a link.
    pub(super) fn symlinks(&self) -> bool {
        self.symlinks.unwrap_or(cfg!(unix))
    }

    /// Whether names compare without case.
    pub(super) fn ignorecase(&self) -> bool {
        self.ignorecase.unwrap_or(cfg!(windows))
    }

    /// The `key=value` overrides that give `gix` these values. The three
    /// filesystem settings are always given, so `gix` probes nothing.
    pub(super) fn overrides(&self) -> Vec<String> {
        let mut overrides = vec![
            format!("core.filemode={}", self.filemode()),
            format!("core.symlinks={}", self.symlinks()),
            format!("core.ignorecase={}", self.ignorecase()),
        ];
        if let Some(autocrlf) = self.autocrlf {
            overrides.push(format!(
                "core.autocrlf={}",
                match autocrlf {
                    AutoCrlf::True => "true",
                    AutoCrlf::False => "false",
                    AutoCrlf::Input => "input",
                }
            ));
        }
        if let Some(eol) = self.eol {
            overrides.push(format!("core.eol={eol}"));
        }
        overrides
    }
}

/// An opened repository, its proven layout, and its settings.
pub(super) struct Opened {
    pub(super) contained: Contained,
    pub(super) settings: Settings,
}

impl Opened {
    pub(super) fn repository(&self) -> &gix::Repository {
        &self.contained.repository
    }
}

/// Open exactly `worktree`, prove the layout, read the five settings, and
/// open again with them as overrides. The second open repeats every check.
pub(super) fn open(worktree: &Path, bounds: Bounds<'_>) -> Result<Opened, GitWriteError> {
    open_with(worktree, bounds, Vec::new())
}

/// [`open`] with `extra` configuration overrides after the five settings,
/// for the reference-log identity of a worktree add (ADR-0163).
pub(super) fn open_with(
    worktree: &Path,
    bounds: Bounds<'_>,
    extra: Vec<String>,
) -> Result<Opened, GitWriteError> {
    // `gix` reads the configuration whole while it opens, so its size is
    // checked first.
    if layout::config_oversized_in(worktree, bounds)? {
        return Err(GitWriteError::TooLarge);
    }
    let first = layout::open_contained_in(worktree, bounds)?;
    let settings = read_settings(&first)?;
    drop(first);
    let mut overrides = settings.overrides();
    overrides.extend(extra);
    let options = open_options().config_overrides(overrides);
    let contained = layout::open_contained_with_in(worktree, bounds, options)?;
    Ok(Opened {
        contained,
        settings,
    })
}

/// Read the settings from the repository's `config` and, when
/// `extensions.worktreeConfig` is true, its `config.worktree`.
fn read_settings(contained: &Contained) -> Result<Settings, GitWriteError> {
    let main = read_config(&contained.common_dir.join("config"))?;
    let worktree_enabled = main
        .as_ref()
        .and_then(|file| file.boolean("extensions.worktreeConfig").ok().flatten())
        .unwrap_or(false);
    let worktree = if worktree_enabled {
        read_config(&contained.git_dir.join("config.worktree"))?
    } else {
        None
    };
    // The worktree file is the more specific one and wins.
    let files: Vec<&gix::config::File> = worktree.iter().chain(main.iter()).collect();
    let text = |key: &str| {
        files
            .iter()
            .find_map(|file| file.string(key))
            .map(|value| value.to_string())
    };
    let boolean = |key: &str| -> Result<Option<bool>, GitWriteError> {
        for file in &files {
            match file.boolean(key) {
                Ok(Some(value)) => return Ok(Some(value)),
                Ok(None) => {}
                Err(_) => return Err(GitWriteError::Unreadable),
            }
        }
        Ok(None)
    };
    // The first file that sets the key wins, the worktree file first. The
    // value is `input`, or any Git boolean, and a bare key (no `=`) is `true`,
    // which `string` does not see.
    let mut autocrlf = None;
    for file in &files {
        let input = file
            .string("core.autocrlf")
            .is_some_and(|value| value.eq_ignore_ascii_case(b"input"));
        if input {
            autocrlf = Some(AutoCrlf::Input);
            break;
        }
        match file.boolean("core.autocrlf") {
            Ok(Some(on)) => {
                autocrlf = Some(if on { AutoCrlf::True } else { AutoCrlf::False });
                break;
            }
            Ok(None) => {}
            Err(_) => return Err(GitWriteError::Unreadable),
        }
    }
    let eol = match text("core.eol") {
        None => None,
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "lf" => Some("lf"),
            "crlf" => Some("crlf"),
            "native" => Some("native"),
            _ => return Err(GitWriteError::Unreadable),
        },
    };
    Ok(Settings {
        autocrlf,
        eol,
        filemode: boolean("core.filemode")?,
        symlinks: boolean("core.symlinks")?,
        ignorecase: boolean("core.ignorecase")?,
    })
}

/// One configuration file as plain sections: at most [`MAX_CONFIG_BYTES`],
/// opened without following a link, and parsed with no `include` and no
/// `includeIf`. A missing file is no configuration.
fn read_config(path: &Path) -> Result<Option<gix::config::File>, GitWriteError> {
    let file = match layout::open_unfollowed(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(GitWriteError::Refused),
    };
    let kind = file.metadata().map_err(super::unreadable)?.file_type();
    if !kind.is_file() {
        return Err(GitWriteError::Refused);
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(super::unreadable)?;
    if u64::try_from(bytes.len()).map_or(true, |length| length > MAX_CONFIG_BYTES) {
        return Err(GitWriteError::TooLarge);
    }
    gix::config::File::from_bytes_no_includes(
        &bytes,
        gix::config::file::Metadata::from(gix::config::Source::Local),
        gix::config::file::init::Options::default(),
    )
    .map(Some)
    .map_err(super::unreadable)
}

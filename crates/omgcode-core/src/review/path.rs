//! Untrusted repository paths of a reviewed pull request.
//!
//! A code host reports the path of each changed file, and the author of a
//! hostile pull request chooses it. [`ReviewPath`] refuses, and never
//! rewrites, every path that cannot be stored safely under `pr/base/`,
//! `pr/head/`, or `fetched/` of a review folder
//! ([`docs/reviews.md`](../../../../docs/reviews.md)). The rules are the same
//! on every platform, so a review folder is portable and its outcomes do not
//! depend on the system that fetched it. [`PathClaims`] finds two paths of one
//! version tree that a case-insensitive file system would store as one entry.
//!
//! Limits of this module:
//!
//! - It decides on text only. Storing a file still goes through the file
//!   broker's anchored exclusive create, which never replaces an entry and is
//!   the last line of defence against a name this module did not foresee.
//! - [`PathClaims`] folds case with each character's Unicode lowercase
//!   mapping. It does not apply Unicode normalization, and it does not equate
//!   `ß` with `ss`, so a file system that does either can still see a
//!   collision that the tracker did not. The exclusive create refuses that
//!   second file.
//! - The length and depth limits are those of the broker for the longest
//!   stored name (`pr/base/<path>`), so a path that parses can also be read
//!   and listed through the broker.

use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;

use omgcode_platform::broker::{RESERVED_STORE_NAME, RelativePath};

/// The longest path component, in UTF-8 bytes. This is the broker's own limit.
pub const MAX_COMPONENT_BYTES: usize = 255;

/// The broker's limit on a relative path, in native units. A UTF-16 unit is
/// never longer than the UTF-8 bytes it encodes, so a byte bound is enough.
const BROKER_MAX_PATH_UNITS: usize = 4096;
/// The broker's limit on the components of a relative path.
const BROKER_MAX_COMPONENTS: usize = 32;
/// The folders above the longest stored name: `pr/base/` and `pr/head/` have
/// two components and eight bytes, and `fetched/` has one and eight.
const PREFIX_COMPONENTS: usize = 2;
const PREFIX_BYTES: usize = 8;

/// The longest path, in UTF-8 bytes: the broker's 4,096 units less the folder
/// a stored name sits in.
pub const MAX_PATH_BYTES: usize = BROKER_MAX_PATH_UNITS - PREFIX_BYTES;
/// The most components a path has: the broker's 32 less the folders a stored
/// name sits in.
pub const MAX_COMPONENTS: usize = BROKER_MAX_COMPONENTS - PREFIX_COMPONENTS;
/// The most paths one [`PathClaims`] accepts.
pub const MAX_CLAIMS: usize = 2_000;

/// Why a path was refused. Each reason is a fixed text that never repeats the
/// input, because the input is chosen by the author of the pull request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathRefusal {
    /// The path is empty.
    Empty,
    /// The path is longer than [`MAX_PATH_BYTES`].
    TooLong,
    /// The path has more than [`MAX_COMPONENTS`] components.
    TooDeep,
    /// A component is longer than [`MAX_COMPONENT_BYTES`].
    ComponentTooLong,
    /// The path starts with `/`.
    LeadingSlash,
    /// The path ends with `/`.
    TrailingSlash,
    /// Two slashes follow each other.
    EmptyComponent,
    /// A component is `.` or `..`.
    DotComponent,
    /// The path has a backslash.
    Backslash,
    /// The path has a NUL, a C0 or C1 control character, or DEL.
    ControlCharacter,
    /// The path has a Unicode bidirectional mark, override, or isolate.
    BidiControl,
    /// The path has a byte order mark (U+FEFF).
    ByteOrderMark,
    /// The path has a line or paragraph separator.
    LineSeparator,
    /// A component is `.git` or `.OMGCode`, in any ASCII letter case.
    ReservedName,
    /// A component's stem is a Windows device name.
    DeviceName,
    /// A component ends with a space or a dot.
    TrailingSpaceOrDot,
    /// A component has one of `<>:"|?*`.
    ReservedCharacter,
    /// The file broker refuses the path although no rule above does.
    BrokerRefused,
}

impl PathRefusal {
    /// The fixed reason.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Empty => "the path is empty",
            Self::TooLong => "the path is too long",
            Self::TooDeep => "the path has too many components",
            Self::ComponentTooLong => "a path component is too long",
            Self::LeadingSlash => "the path must be relative",
            Self::TrailingSlash => "the path must not end with a slash",
            Self::EmptyComponent => "the path has an empty component",
            Self::DotComponent => "the path has a . or .. component",
            Self::Backslash => "the path has a backslash",
            Self::ControlCharacter => "the path has a control character",
            Self::BidiControl => "the path has a bidirectional mark, override, or isolate",
            Self::ByteOrderMark => "the path has a byte order mark",
            Self::LineSeparator => "the path has a line or paragraph separator",
            Self::ReservedName => "the path has a reserved folder name",
            Self::DeviceName => "the path has a Windows device name",
            Self::TrailingSpaceOrDot => "a path component ends with a space or a dot",
            Self::ReservedCharacter => "a path component has a character Windows reserves",
            Self::BrokerRefused => "the file broker refuses the path",
        }
    }
}

impl fmt::Display for PathRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.reason())
    }
}

impl std::error::Error for PathRefusal {}

/// A repository path that is safe to store under `pr/base/`, `pr/head/`, or
/// `fetched/`.
///
/// The text is `/`-separated, never empty, and exactly what the host reported:
/// parsing refuses a path and never rewrites it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ReviewPath(String);

impl ReviewPath {
    /// Check `text` against every rule of this module.
    ///
    /// # Errors
    ///
    /// The first rule the text breaks. The rules apply on every platform:
    /// an empty path; an absolute path or one that starts or ends with `/`; a
    /// backslash; a NUL, a C0 or C1 control character, or DEL; a Unicode
    /// bidirectional mark, override, or isolate; a byte order mark; a line or
    /// paragraph separator (every character that
    /// [`display_text`](super::model::display_text) shows as an escape, so a path
    /// shown in the review's text is the path that was stored); an
    /// empty, `.`, or `..` component; a component over
    /// [`MAX_COMPONENT_BYTES`], a path over [`MAX_PATH_BYTES`], or one deeper
    /// than [`MAX_COMPONENTS`]; a component equal, ignoring ASCII case, to
    /// `.git` or `.OMGCode`; a component whose stem (the part before the first
    /// dot, without trailing spaces) is, ignoring ASCII case, `CON`, `PRN`,
    /// `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM1` to `COM9`, `LPT1` to `LPT9`,
    /// or `COM`/`LPT` followed by `¹`, `²`, or `³`; a component that ends
    /// with a space or a dot; a component with one of `<>:"|?*`; and a path
    /// that the file broker's own rule refuses under `pr/base/`.
    pub fn parse(text: &str) -> Result<Self, PathRefusal> {
        if text.is_empty() {
            return Err(PathRefusal::Empty);
        }
        if text.len() > MAX_PATH_BYTES {
            return Err(PathRefusal::TooLong);
        }
        for character in text.chars() {
            check_character(character)?;
        }
        if text.starts_with('/') {
            return Err(PathRefusal::LeadingSlash);
        }
        if text.ends_with('/') {
            return Err(PathRefusal::TrailingSlash);
        }
        let mut count = 0_usize;
        for component in text.split('/') {
            count = count.saturating_add(1);
            if count > MAX_COMPONENTS {
                return Err(PathRefusal::TooDeep);
            }
            check_component(component)?;
        }
        let path = Self(text.to_owned());
        path.check_broker()?;
        Ok(path)
    }

    /// The path text, `/`-separated.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The components, in order. None is empty.
    pub fn components(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }

    /// The components joined with the platform's separator.
    pub fn to_native(&self) -> PathBuf {
        self.components().collect()
    }

    /// Ask the broker about the longest name this path is stored under, so its
    /// rule can never disagree with this module's. Every rule above is at
    /// least as strict, so a refusal here means the broker's rule changed.
    fn check_broker(&self) -> Result<(), PathRefusal> {
        let mut probe = PathBuf::from("pr");
        probe.push("base");
        probe.push(self.to_native());
        RelativePath::new(&probe)
            .map(|_| ())
            .map_err(|_| PathRefusal::BrokerRefused)
    }
}

/// Whether `character` is one that review text shows as an escape instead of
/// itself: a control, a bidirectional mark, override, or isolate, a line or
/// paragraph separator, or a byte order mark. Every such character is refused
/// in a [`ReviewPath`], so a path in the context, `pr/files.txt`, or a tool
/// result is the path a draft must name; a test keeps the two in step.
pub(super) fn is_display_escaped(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// Refuse a character that no path may hold.
fn check_character(character: char) -> Result<(), PathRefusal> {
    match character {
        '\\' => Err(PathRefusal::Backslash),
        _ if character.is_control() => Err(PathRefusal::ControlCharacter),
        '\u{061c}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}' => Err(PathRefusal::BidiControl),
        '\u{feff}' => Err(PathRefusal::ByteOrderMark),
        '\u{2028}' | '\u{2029}' => Err(PathRefusal::LineSeparator),
        _ => Ok(()),
    }
}

/// Refuse a component that cannot be stored on every platform.
fn check_component(component: &str) -> Result<(), PathRefusal> {
    if component.is_empty() {
        return Err(PathRefusal::EmptyComponent);
    }
    if component.len() > MAX_COMPONENT_BYTES {
        return Err(PathRefusal::ComponentTooLong);
    }
    if component == "." || component == ".." {
        return Err(PathRefusal::DotComponent);
    }
    // Compare after the same fold the collision check uses: a volume may map
    // a letter such as the dotless `ı` onto the `i` of `.git`.
    let folded = fold_case(component);
    if folded == ".git" || folded == fold_case(RESERVED_STORE_NAME) {
        return Err(PathRefusal::ReservedName);
    }
    if component.contains(['<', '>', ':', '"', '|', '?', '*']) {
        return Err(PathRefusal::ReservedCharacter);
    }
    if component.ends_with([' ', '.']) {
        return Err(PathRefusal::TrailingSpaceOrDot);
    }
    if is_device_name(component) {
        return Err(PathRefusal::DeviceName);
    }
    Ok(())
}

/// Whether Windows would open the component as a device, with or without an
/// extension. The stem ends at the first dot, and trailing spaces before it
/// are dropped because Windows drops them too.
fn is_device_name(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) {
        return true;
    }
    let numbered = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .unwrap_or_default();
    let mut digits = numbered.chars();
    // `COM0` and `LPT0` are reserved too, with the superscript digits.
    matches!(
        (digits.next(), digits.next()),
        (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
    )
}

/// The paths of one version tree (`pr/base/`, `pr/head/`, or `fetched/`) that
/// have been claimed so far, so a collision is found before a file is stored.
///
/// One tracker covers one tree: a path of the base version and a path of the
/// head version never collide. Memory is bounded by [`MAX_CLAIMS`] paths.
#[derive(Clone, Debug, Default)]
pub struct PathClaims {
    /// The case-folded text of each claimed file path.
    files: HashSet<String>,
}

impl PathClaims {
    /// An empty tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `path` and return `true`, or return `false` and change nothing
    /// when it collides, ignoring case, with a claimed path. A collision is:
    ///
    /// - the same case-folded path;
    /// - a path that is also a folder of a claimed file, because the new path
    ///   is a proper prefix, at a `/`, of a claimed one;
    /// - a path below a claimed file, because a claimed path is a proper
    ///   prefix, at a `/`, of the new one.
    ///
    /// It also returns `false` once [`MAX_CLAIMS`] paths are claimed.
    #[must_use]
    pub fn claim(&mut self, path: &ReviewPath) -> bool {
        if self.files.len() >= MAX_CLAIMS {
            return false;
        }
        let folded = fold_case(path.as_str());
        if self.files.contains(&folded) {
            return false;
        }
        let below_a_file = folded
            .match_indices('/')
            .filter_map(|(index, _)| folded.get(..index))
            .any(|folder| self.files.contains(folder));
        if below_a_file {
            return false;
        }
        let is_a_folder = self.files.iter().any(|claimed| {
            claimed
                .strip_prefix(folded.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        });
        if is_a_folder {
            return false;
        }
        self.files.insert(folded)
    }

    /// The number of paths claimed.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether no path is claimed.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// The text with every character mapped to its simple uppercase and then to
/// lowercase. Volumes compare names through an uppercase table, so letters
/// that share an uppercase form (`\u{b5}` and `\u{3bc}`, `\u{3c2}` and
/// `\u{3c3}`, `\u{131}` and `i`) must share a folded form too; lowercasing
/// alone keeps them apart. A character whose uppercase is longer than one
/// character (`\u{df}` to `SS`) stays as it is, as in a volume's one-to-one
/// table. A fold that merges more names than a volume does refuses a rare
/// path; one that merges fewer would store two names on one entry, and the
/// write then reports a collision.
fn fold_case(text: &str) -> String {
    text.chars()
        .flat_map(|character| {
            let mut upper = character.to_uppercase();
            let simple = match (upper.next(), upper.next()) {
                (Some(single), None) => single,
                _ => character,
            };
            simple.to_lowercase()
        })
        .collect()
}

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;

//! Unified diffs of a review's changed files, and the lines a draft comment
//! may anchor to ([`docs/reviews.md`](../../../../docs/reviews.md), "Fetching a
//! review" and `review_draft_comment`).
//!
//! Core computes one unified diff with three lines of context for each
//! changed file, from the stored base and head bytes, and keeps it as
//! `pr/diff/<number>.diff`. Later, [`index_unified_diff`] reads that text back
//! so every inline draft's line is checked against what the diff shows.
//!
//! - [`render_unified_diff`] compares the bytes as stored with the histogram
//!   algorithm and the post-processing that `git_read` uses. No attribute,
//!   filter, or textconv applies, and `\r` is ordinary content: lines end at
//!   `\n` only.
//! - The output follows GNU's conventions: a range of one line is written as
//!   the start alone (`@@ -3 +3 @@`), and a range of no line names the line
//!   before it (`@@ -0,0 +1,2 @@`). A last line without a newline is followed
//!   by the line `\ No newline at end of file`, which is never a line of the
//!   file.
//! - [`index_unified_diff`] is strict. It accepts the text that
//!   [`render_unified_diff`] writes, with or without the no-newline markers,
//!   and refuses everything else, because the stored text sits in a folder the
//!   model can write near and the checks must not rest on a file that is not
//!   what core wrote.
//!
//! Limits: each input is at most [`MAX_INPUT_BYTES`], two different versions
//! at most [`MAX_COMPARED_LINES`] lines each, the text at most
//! [`MAX_DIFF_BYTES`], and a diff has at most [`MAX_DIFF_LINES`] lines in its
//! hunks. [`render_unified_diff`] enforces the same limits that
//! [`index_unified_diff`] does, so every text it returns can be indexed.

use std::collections::BTreeMap;
use std::fmt;

use gix::diff::blob::unified_diff::{ConsumeHunk, ContextSize, DiffLineKind, HunkHeader};
use gix::diff::blob::{Algorithm, Diff, InternedInput, UnifiedDiff};

/// The largest base or head version the renderer takes, in bytes.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;
/// The largest rendered or indexed diff text, in bytes.
pub const MAX_DIFF_BYTES: usize = 4 * 1024 * 1024;
/// The most lines (context, added, and removed) the hunks of one diff hold.
pub const MAX_DIFF_LINES: usize = 100_000;
/// The most hunks one diff holds.
pub const MAX_HUNKS: usize = 100_000;
/// The most lines each version may have when two different versions are
/// compared. The comparison cannot be cancelled and its time grows faster than
/// the input: in a debug build, two random files of 20,000 lines of two to
/// sixteen distinct values took 0.3 to 0.8 s, of 40,000 lines 1.2 to 3.3 s, and
/// of 80,000 lines up to 6.7 s, while one of 1 MiB of such lines took over a
/// minute. A pair over the limit has no stored diff (the `too_large` outcome),
/// and both versions are still stored. A version added or deleted whole is not
/// compared and has no such limit.
pub const MAX_COMPARED_LINES: usize = 50_000;
/// The lines of context around a change.
const CONTEXT_LINES: u32 = 3;
/// The line that follows a last line without a newline.
const NO_NEWLINE_MARKER: &str = "\\ No newline at end of file";
/// The most digits of a number in a hunk header.
const MAX_HEADER_DIGITS: usize = 10;

/// Why a diff was not rendered or indexed. Each reason is a fixed text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiffRefusal {
    /// A version is not valid UTF-8.
    NotUtf8,
    /// An input, the text, or the number of lines is over its limit.
    TooLarge,
    /// A path has a line break, or the text is not a diff that
    /// [`render_unified_diff`] writes.
    Malformed,
}

impl DiffRefusal {
    /// The fixed reason.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::NotUtf8 => "the file is not valid UTF-8",
            Self::TooLarge => "the file or its diff is too large",
            Self::Malformed => "the diff is malformed",
        }
    }
}

impl fmt::Display for DiffRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.reason())
    }
}

impl std::error::Error for DiffRefusal {}

/// A rendered unified diff and its counts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenderedDiff {
    /// The text: two header lines, then the hunks.
    pub text: String,
    /// The lines the diff adds.
    pub added: u32,
    /// The lines the diff removes.
    pub removed: u32,
}

/// Render the unified diff of one changed file.
///
/// `base` and `head` are the stored bytes of each version, and `None` is an
/// absent version (an added or a deleted file); it compares as empty. The
/// header names `a/<old_path>` and `b/<new_path>`, or `/dev/null` for a
/// missing path. A pair with equal bytes gives just the two header lines.
///
/// # Errors
///
/// - [`DiffRefusal::TooLarge`] when an input is over [`MAX_INPUT_BYTES`], when
///   two different, non-empty inputs have a version over
///   [`MAX_COMPARED_LINES`] lines, or when the text is over [`MAX_DIFF_BYTES`],
///   [`MAX_DIFF_LINES`] lines, or [`MAX_HUNKS`] hunks. The sizes are checked
///   before the encoding.
/// - [`DiffRefusal::NotUtf8`] when an input is not valid UTF-8.
/// - [`DiffRefusal::Malformed`] when both paths are missing, or a path is
///   empty or has a `\n` or `\r`.
pub fn render_unified_diff(
    old_path: Option<&str>,
    new_path: Option<&str>,
    base: Option<&[u8]>,
    head: Option<&[u8]>,
) -> Result<RenderedDiff, DiffRefusal> {
    let header = header_text(old_path, new_path)?;
    let base = base.unwrap_or_default();
    let head = head.unwrap_or_default();
    if base.len() > MAX_INPUT_BYTES || head.len() > MAX_INPUT_BYTES {
        return Err(DiffRefusal::TooLarge);
    }
    if base != head
        && !base.is_empty()
        && !head.is_empty()
        && (line_count(base) > MAX_COMPARED_LINES || line_count(head) > MAX_COMPARED_LINES)
    {
        return Err(DiffRefusal::TooLarge);
    }
    if std::str::from_utf8(base).is_err() || std::str::from_utf8(head).is_err() {
        return Err(DiffRefusal::NotUtf8);
    }
    let mut collector = Collector::new(header);
    if base != head {
        let input = InternedInput::new(base, head);
        let mut diff = Diff::compute(Algorithm::Histogram, &input);
        diff.postprocess_lines(&input);
        let writer = HunkWriter {
            collector: &mut collector,
        };
        let outcome = UnifiedDiff::new(
            &diff,
            &input,
            writer,
            ContextSize::symmetrical(CONTEXT_LINES),
        )
        .consume();
        if outcome.is_err() {
            // The only errors the writer returns carry their own refusal.
            return Err(collector.refusal.unwrap_or(DiffRefusal::TooLarge));
        }
    }
    Ok(RenderedDiff {
        text: collector.text,
        added: collector.added,
        removed: collector.removed,
    })
}

/// The lines of `bytes`: its line feeds, and one more for a last line without
/// one.
fn line_count(bytes: &[u8]) -> usize {
    let feeds = bytes.iter().filter(|byte| **byte == b'\n').count();
    feeds + usize::from(bytes.last().is_some_and(|last| *last != b'\n'))
}

/// The two header lines of a diff.
fn header_text(old_path: Option<&str>, new_path: Option<&str>) -> Result<String, DiffRefusal> {
    if old_path.is_none() && new_path.is_none() {
        return Err(DiffRefusal::Malformed);
    }
    let side = |folder: char, path: Option<&str>| match path {
        None => Ok("/dev/null".to_owned()),
        Some(path) if path.is_empty() || path.contains(['\n', '\r']) => Err(DiffRefusal::Malformed),
        Some(path) => Ok(format!("{folder}/{path}")),
    };
    Ok(format!(
        "--- {}\n+++ {}\n",
        side('a', old_path)?,
        side('b', new_path)?
    ))
}

/// A hunk range as GNU prints it: `start,length`, with the length left out
/// when it is 1, and the start one lower when the length is 0 (the line
/// before the range).
fn range(start: u32, length: u32) -> String {
    match length {
        0 => format!("{},0", start.saturating_sub(1)),
        1 => start.to_string(),
        _ => format!("{start},{length}"),
    }
}

/// The text and counts a render builds, bounded as it grows.
struct Collector {
    text: String,
    added: u32,
    removed: u32,
    hunks: usize,
    lines: usize,
    /// Why a hunk was refused, kept because the diff library only reports an
    /// I/O error.
    refusal: Option<DiffRefusal>,
}

impl Collector {
    fn new(header: String) -> Self {
        Self {
            text: header,
            added: 0,
            removed: 0,
            hunks: 0,
            lines: 0,
            refusal: None,
        }
    }

    fn push_hunk(
        &mut self,
        header: HunkHeader,
        lines: &[(DiffLineKind, &[u8])],
    ) -> Result<(), DiffRefusal> {
        self.hunks = self.hunks.checked_add(1).ok_or(DiffRefusal::TooLarge)?;
        if self.hunks > MAX_HUNKS {
            return Err(DiffRefusal::TooLarge);
        }
        self.text.push_str(&format!(
            "@@ -{} +{} @@\n",
            range(header.before_hunk_start, header.before_hunk_len),
            range(header.after_hunk_start, header.after_hunk_len)
        ));
        for (kind, content) in lines {
            self.lines = self.lines.checked_add(1).ok_or(DiffRefusal::TooLarge)?;
            if self.lines > MAX_DIFF_LINES {
                return Err(DiffRefusal::TooLarge);
            }
            // Both versions are valid UTF-8 and a line ends at an ASCII
            // newline, so a line is valid UTF-8 too.
            let content = std::str::from_utf8(content).map_err(|_| DiffRefusal::NotUtf8)?;
            self.text.push(kind.to_prefix());
            self.text.push_str(content);
            if !content.ends_with('\n') {
                self.text.push('\n');
                self.text.push_str(NO_NEWLINE_MARKER);
                self.text.push('\n');
            }
            match kind {
                DiffLineKind::Add => {
                    self.added = self.added.checked_add(1).ok_or(DiffRefusal::TooLarge)?;
                }
                DiffLineKind::Remove => {
                    self.removed = self.removed.checked_add(1).ok_or(DiffRefusal::TooLarge)?;
                }
                DiffLineKind::Context => {}
            }
            if self.text.len() > MAX_DIFF_BYTES {
                return Err(DiffRefusal::TooLarge);
            }
        }
        Ok(())
    }
}

/// Feeds the diff library's hunks into a [`Collector`] and stops at its
/// first refusal.
struct HunkWriter<'a> {
    collector: &'a mut Collector,
}

impl ConsumeHunk for HunkWriter<'_> {
    type Out = ();

    fn consume_hunk(
        &mut self,
        header: HunkHeader,
        lines: &[(DiffLineKind, &[u8])],
    ) -> std::io::Result<()> {
        self.collector.push_hunk(header, lines).map_err(|refusal| {
            self.collector.refusal = Some(refusal);
            std::io::Error::other(refusal)
        })
    }

    fn finish(self) -> Self::Out {}
}

/// What a diff shows of one line of the head version.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeadLine {
    /// The line is added by the diff.
    Added {
        /// The zero-based number of the hunk that adds it.
        hunk: usize,
    },
    /// The line is context: it is unchanged, and shown.
    Context {
        /// The zero-based number of the hunk that shows it.
        hunk: usize,
        /// The line's number in the base version.
        base_line: u64,
    },
}

impl HeadLine {
    /// The zero-based number of the hunk the line is in.
    pub const fn hunk(self) -> usize {
        match self {
            Self::Added { hunk } | Self::Context { hunk, .. } => hunk,
        }
    }
}

/// The lines a stored diff shows, found by number.
///
/// Lines are numbered from 1, and a hunk by its zero-based position in the
/// diff.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiffIndex {
    hunks: usize,
    /// The head-version lines the diff shows.
    head: BTreeMap<u64, HeadLine>,
    /// The removed lines, numbered in the base version, with their hunk.
    base: BTreeMap<u64, usize>,
}

impl DiffIndex {
    /// What the diff shows of line `line` of the head version: an added or a
    /// context line. A line the diff does not show gives `None`.
    pub fn head_line(&self, line: u64) -> Option<HeadLine> {
        self.head.get(&line).copied()
    }

    /// The hunk that removes line `line` of the base version. Only a removed
    /// line has one: a context line is reached through
    /// [`DiffIndex::head_line`].
    pub fn base_line(&self, line: u64) -> Option<usize> {
        self.base.get(&line).copied()
    }

    /// The number of hunks.
    pub const fn hunk_count(&self) -> usize {
        self.hunks
    }
}

/// Read a diff text in the format [`render_unified_diff`] writes.
///
/// # Errors
///
/// - [`DiffRefusal::TooLarge`] when the text is over [`MAX_DIFF_BYTES`].
/// - [`DiffRefusal::Malformed`] for anything else that is not such a text: a
///   header that is not `--- a/<path>` or `--- /dev/null` followed by
///   `+++ b/<path>` or `+++ /dev/null` (not both `/dev/null`); a line that is
///   not a hunk header, a body line, or a `\ No newline at end of file`
///   marker in its place; a hunk whose lines disagree with its header; hunks
///   that overlap, are out of order, or whose new start does not follow from
///   the lines the earlier hunks added and removed; a marker that does not
///   follow a body line, or a line after the end of a side; a text without a
///   final newline; or more than [`MAX_DIFF_LINES`] lines or [`MAX_HUNKS`]
///   hunks. A marker is never counted as a line.
pub fn index_unified_diff(text: &str) -> Result<DiffIndex, DiffRefusal> {
    if text.len() > MAX_DIFF_BYTES {
        return Err(DiffRefusal::TooLarge);
    }
    let body = text.strip_suffix('\n').ok_or(DiffRefusal::Malformed)?;
    let mut lines = body.split('\n');
    let has_old = header_side(lines.next(), "--- ", "a/")?;
    let has_new = header_side(lines.next(), "+++ ", "b/")?;
    if !has_old && !has_new {
        return Err(DiffRefusal::Malformed);
    }
    let mut parser = Parser::default();
    for line in lines {
        parser.line(line)?;
    }
    parser.finish()
}

/// Check a header line and return whether it names a file (not `/dev/null`).
fn header_side(line: Option<&str>, marker: &str, folder: &str) -> Result<bool, DiffRefusal> {
    let rest = line
        .and_then(|line| line.strip_prefix(marker))
        .ok_or(DiffRefusal::Malformed)?;
    if rest == "/dev/null" {
        return Ok(false);
    }
    match rest.strip_prefix(folder) {
        Some(path) if !path.is_empty() && !path.contains('\r') => Ok(true),
        _ => Err(DiffRefusal::Malformed),
    }
}

/// The kind of a body line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Body {
    Context,
    Removed,
    Added,
}

/// The hunk being read.
#[derive(Clone, Copy, Debug)]
struct OpenHunk {
    index: usize,
    /// The number of the next base line and head line the hunk will show.
    old_next: u64,
    new_next: u64,
    /// The lines the header promises and the hunk has not shown yet.
    old_left: u64,
    new_left: u64,
}

/// The reading state of [`index_unified_diff`].
#[derive(Default)]
struct Parser {
    head: BTreeMap<u64, HeadLine>,
    base: BTreeMap<u64, usize>,
    hunks: usize,
    lines: usize,
    open: Option<OpenHunk>,
    /// The number of the first line after each side's last hunk, so the next
    /// hunk cannot overlap it or come before it.
    old_end: u64,
    new_end: u64,
    /// The lines each side's hunks hold, which fix where the next hunk starts
    /// in the other version.
    old_total: u64,
    new_total: u64,
    /// The kind of the line just read, while a marker may still follow it.
    last: Option<Body>,
    /// Whether a marker ended the side: no later line may belong to it.
    old_ended: bool,
    new_ended: bool,
}

impl Parser {
    fn line(&mut self, line: &str) -> Result<(), DiffRefusal> {
        if line.starts_with("@@ ") {
            return self.hunk_header(line);
        }
        if line == NO_NEWLINE_MARKER {
            return self.marker();
        }
        let kind = match line.as_bytes().first() {
            Some(b' ') => Body::Context,
            Some(b'-') => Body::Removed,
            Some(b'+') => Body::Added,
            _ => return Err(DiffRefusal::Malformed),
        };
        self.body(kind)
    }

    fn hunk_header(&mut self, line: &str) -> Result<(), DiffRefusal> {
        self.finish_hunk()?;
        let (old_start, old_len, new_start, new_len) =
            parse_hunk_header(line).ok_or(DiffRefusal::Malformed)?;
        if self.hunks >= MAX_HUNKS || (old_len == 0 && new_len == 0) {
            return Err(DiffRefusal::Malformed);
        }
        // A range with no line names the line before it, and a range with
        // lines starts at line 1 or later.
        if (old_len > 0 && old_start == 0) || (new_len > 0 && new_start == 0) {
            return Err(DiffRefusal::Malformed);
        }
        let old_first = first_line(old_start, old_len)?;
        let new_first = first_line(new_start, new_len)?;
        if old_first < self.old_end || new_first < self.new_end {
            return Err(DiffRefusal::Malformed);
        }
        // The unchanged lines before a hunk are the same in both versions, so
        // the new start follows from the lines the earlier hunks changed.
        let new_side = new_first.checked_add(self.old_total);
        let old_side = old_first.checked_add(self.new_total);
        if new_side.is_none() || new_side != old_side {
            return Err(DiffRefusal::Malformed);
        }
        self.old_end = old_first
            .checked_add(old_len)
            .ok_or(DiffRefusal::Malformed)?;
        self.new_end = new_first
            .checked_add(new_len)
            .ok_or(DiffRefusal::Malformed)?;
        self.old_total = self
            .old_total
            .checked_add(old_len)
            .ok_or(DiffRefusal::Malformed)?;
        self.new_total = self
            .new_total
            .checked_add(new_len)
            .ok_or(DiffRefusal::Malformed)?;
        self.open = Some(OpenHunk {
            index: self.hunks,
            old_next: old_first,
            new_next: new_first,
            old_left: old_len,
            new_left: new_len,
        });
        self.hunks = self.hunks.saturating_add(1);
        self.last = None;
        Ok(())
    }

    /// Require that the hunk just read has all the lines its header promised.
    fn finish_hunk(&mut self) -> Result<(), DiffRefusal> {
        match self.open.take() {
            Some(open) if open.old_left != 0 || open.new_left != 0 => Err(DiffRefusal::Malformed),
            _ => Ok(()),
        }
    }

    fn body(&mut self, kind: Body) -> Result<(), DiffRefusal> {
        let open = self.open.as_mut().ok_or(DiffRefusal::Malformed)?;
        let touches_old = kind != Body::Added;
        let touches_new = kind != Body::Removed;
        let old_fits = !touches_old || (open.old_left > 0 && !self.old_ended);
        let new_fits = !touches_new || (open.new_left > 0 && !self.new_ended);
        if !old_fits || !new_fits {
            return Err(DiffRefusal::Malformed);
        }
        self.lines = self.lines.checked_add(1).ok_or(DiffRefusal::Malformed)?;
        if self.lines > MAX_DIFF_LINES {
            return Err(DiffRefusal::Malformed);
        }
        let (old_line, new_line) = (open.old_next, open.new_next);
        match kind {
            Body::Context => {
                self.head.insert(
                    new_line,
                    HeadLine::Context {
                        hunk: open.index,
                        base_line: old_line,
                    },
                );
            }
            Body::Removed => {
                self.base.insert(old_line, open.index);
            }
            Body::Added => {
                self.head
                    .insert(new_line, HeadLine::Added { hunk: open.index });
            }
        }
        if touches_old {
            open.old_next = old_line.checked_add(1).ok_or(DiffRefusal::Malformed)?;
            open.old_left = open.old_left.saturating_sub(1);
        }
        if touches_new {
            open.new_next = new_line.checked_add(1).ok_or(DiffRefusal::Malformed)?;
            open.new_left = open.new_left.saturating_sub(1);
        }
        self.last = Some(kind);
        Ok(())
    }

    /// A marker ends the side or sides of the line before it.
    fn marker(&mut self) -> Result<(), DiffRefusal> {
        match self.last.take().ok_or(DiffRefusal::Malformed)? {
            Body::Context => {
                self.old_ended = true;
                self.new_ended = true;
            }
            Body::Removed => self.old_ended = true,
            Body::Added => self.new_ended = true,
        }
        Ok(())
    }

    fn finish(mut self) -> Result<DiffIndex, DiffRefusal> {
        self.finish_hunk()?;
        Ok(DiffIndex {
            hunks: self.hunks,
            head: self.head,
            base: self.base,
        })
    }
}

/// The number of the first line a range covers: its start, or the line after
/// the start when the range has no line.
fn first_line(start: u64, length: u64) -> Result<u64, DiffRefusal> {
    if length == 0 {
        start.checked_add(1).ok_or(DiffRefusal::Malformed)
    } else {
        Ok(start)
    }
}

/// `@@ -<start>[,<length>] +<start>[,<length>] @@`, and nothing after it.
fn parse_hunk_header(line: &str) -> Option<(u64, u64, u64, u64)> {
    let inner = line.strip_prefix("@@ -")?.strip_suffix(" @@")?;
    let (old, new) = inner.split_once(" +")?;
    let (old_start, old_len) = parse_range(old)?;
    let (new_start, new_len) = parse_range(new)?;
    Some((old_start, old_len, new_start, new_len))
}

/// `<start>` (a length of 1) or `<start>,<length>`.
fn parse_range(text: &str) -> Option<(u64, u64)> {
    match text.split_once(',') {
        Some((start, length)) => Some((header_number(start)?, header_number(length)?)),
        None => Some((header_number(text)?, 1)),
    }
}

/// A canonical decimal number of at most [`MAX_HEADER_DIGITS`] digits.
fn header_number(text: &str) -> Option<u64> {
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    let canonical = text == "0" || !text.starts_with('0');
    if !digits || text.is_empty() || text.len() > MAX_HEADER_DIGITS || !canonical {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;

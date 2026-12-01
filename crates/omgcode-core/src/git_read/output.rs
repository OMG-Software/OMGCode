//! Bounded, sanitised text output for the Git reader.

use time::OffsetDateTime;

/// A text buffer that stops accepting text at a byte limit, always on a
/// character boundary.
///
/// Two states are kept apart: `full`, set when the byte limit cut the text,
/// after which nothing more is appended; and `truncated`, set by either a
/// full buffer or an entry limit the reader applied, which only marks the
/// result incomplete. An entry limit in one section does not stop the next
/// section.
pub(super) struct Output {
    text: String,
    limit: usize,
    full: bool,
    truncated: bool,
}

impl Output {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            limit,
            full: false,
            truncated: false,
        }
    }

    /// Append `text`. Returns `false`, with the output marked full and
    /// truncated, when the byte limit is reached, so a caller can stop
    /// producing more.
    pub(super) fn push(&mut self, text: &str) -> bool {
        if self.full {
            return false;
        }
        let room = self.limit.saturating_sub(self.text.len());
        if text.len() <= room {
            self.text.push_str(text);
            return true;
        }
        let mut cut = room;
        while cut > 0 && !text.is_char_boundary(cut) {
            cut = cut.saturating_sub(1);
        }
        if let Some(head) = text.get(..cut) {
            self.text.push_str(head);
        }
        self.full = true;
        self.truncated = true;
        false
    }

    /// Mark the output as incomplete without adding text, for a bound the
    /// reader applied itself. Later text is still appended while there is
    /// room.
    pub(super) fn mark_truncated(&mut self) {
        self.truncated = true;
    }

    pub(super) fn finish(self) -> (String, bool) {
        (self.text, self.truncated)
    }
}

/// Repository-derived bytes as text that cannot carry terminal escapes: lossy
/// UTF-8, with every control character except `\n` and `\t`, and every
/// bidirectional override or isolate, replaced by U+FFFD.
pub(super) fn clean(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .map(|character| {
            if is_unsafe(character) && character != '\n' && character != '\t' {
                '\u{FFFD}'
            } else {
                character
            }
        })
        .collect()
}

/// As [`clean`], for a field that must stay on one line: `\n` and `\t` are
/// replaced too.
pub(super) fn clean_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .map(|character| {
            if is_unsafe(character) {
                '\u{FFFD}'
            } else {
                character
            }
        })
        .collect()
}

fn is_unsafe(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

/// `YYYY-MM-DD` of a Unix time in UTC, or `unknown` outside the supported
/// range.
pub(super) fn date(seconds: i64) -> String {
    match OffsetDateTime::from_unix_timestamp(seconds) {
        Ok(moment) => format!(
            "{:04}-{:02}-{:02}",
            moment.year(),
            u8::from(moment.month()),
            moment.day()
        ),
        Err(_) => "unknown".to_owned(),
    }
}

/// RFC 3339 of a Unix time in UTC, or `unknown` outside the supported range.
pub(super) fn timestamp(seconds: i64) -> String {
    match OffsetDateTime::from_unix_timestamp(seconds) {
        Ok(moment) => format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            moment.year(),
            u8::from(moment.month()),
            moment.day(),
            moment.hour(),
            moment.minute(),
            moment.second()
        ),
        Err(_) => "unknown".to_owned(),
    }
}

//! Choose the memories one request carries (ADR-0169).
//!
//! The choice is local and bounded. Eligible memories are the enabled ones
//! that are global or belong to the session's workspace. Memories marked
//! "always" come first; the rest are ranked by how many of the prompt's
//! words they share, each word weighted by how rare it is among the eligible
//! memories. A memory that shares no word is not sent. Workspace memories win
//! ties over global ones, then newer ones over older. At most
//! [`MAX_SELECTED_MEMORIES`] memories and [`MAX_SELECTED_TEXT_BYTES`] of text
//! are chosen; one that does not fit is skipped and the next is tried.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::{MemoryRecord, MemoryScope, MemorySnapshot};

/// Most memories one request carries.
pub const MAX_SELECTED_MEMORIES: usize = 12;
/// Most bytes of memory text one request carries.
pub const MAX_SELECTED_TEXT_BYTES: usize = 8 * 1024;
/// Bytes of the prompt that are searched for words.
const MAX_QUERY_BYTES: usize = 16 * 1024;
/// Distinct prompt words that count.
const MAX_QUERY_WORDS: usize = 64;

/// Common English words that say nothing about a memory's subject.
const STOP_WORDS: [&str; 48] = [
    "the", "and", "for", "are", "but", "not", "you", "all", "any", "can", "had", "her", "was",
    "one", "our", "out", "has", "have", "this", "that", "with", "from", "they", "will", "would",
    "there", "their", "what", "about", "which", "when", "make", "like", "into", "just", "than",
    "then", "them", "some", "could", "should", "please", "does", "how", "why", "use", "its",
    "it's",
];

/// The memories a request in `workspace` with the operator's `query` carries,
/// in the order they are sent: workspace memories first, then global ones.
/// `workspace` is the registered workspace whose memories apply, already
/// resolved from a session worktree to its parent; `None` sends global ones
/// only. Nothing is chosen while the store's use switch is off.
#[must_use]
pub fn select(
    snapshot: &MemorySnapshot,
    workspace: Option<Uuid>,
    query: &str,
) -> Vec<MemoryRecord> {
    if !snapshot.settings.use_memories {
        return Vec::new();
    }
    let eligible: Vec<&MemoryRecord> = snapshot
        .records
        .iter()
        .filter(|record| record.enabled && applies(record.scope, workspace))
        .collect();
    if eligible.is_empty() {
        return Vec::new();
    }
    let words: Vec<HashSet<String>> = eligible.iter().map(|record| words(&record.text)).collect();
    let mut document_frequency: HashMap<&str, usize> = HashMap::new();
    for set in &words {
        for word in set {
            *document_frequency.entry(word.as_str()).or_default() += 1;
        }
    }
    let query_words: Vec<String> = {
        let cut = cut(query, MAX_QUERY_BYTES);
        let mut seen = HashSet::new();
        tokens(cut)
            .filter(|word| seen.insert(word.clone()))
            .take(MAX_QUERY_WORDS)
            .collect()
    };
    let total = eligible.len();
    let mut ranked: Vec<(bool, f64, &MemoryRecord)> = eligible
        .iter()
        .zip(&words)
        .map(|(record, set)| {
            let score = query_words
                .iter()
                .filter(|word| set.contains(*word))
                .map(|word| {
                    let frequency = document_frequency.get(word.as_str()).copied().unwrap_or(1);
                    inverse_frequency(total, frequency)
                })
                .sum::<f64>();
            (record.always, score, *record)
        })
        .filter(|(always, score, _)| *always || *score > 0.0)
        .collect();
    ranked.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| right.1.total_cmp(&left.1))
            .then_with(|| is_workspace(right.2).cmp(&is_workspace(left.2)))
            .then_with(|| right.2.changed_at().cmp(&left.2.changed_at()))
            .then_with(|| left.2.id.cmp(&right.2.id))
    });
    let mut chosen = Vec::new();
    let mut bytes = 0_usize;
    for (_, _, record) in ranked {
        if chosen.len() == MAX_SELECTED_MEMORIES {
            break;
        }
        let Some(next) = bytes.checked_add(record.text.len()) else {
            continue;
        };
        if next > MAX_SELECTED_TEXT_BYTES {
            continue;
        }
        bytes = next;
        chosen.push(record.clone());
    }
    // Workspace memories first, so the message reads in precedence order.
    chosen.sort_by_key(|record| !is_workspace(record));
    chosen
}

fn applies(scope: MemoryScope, workspace: Option<Uuid>) -> bool {
    match scope {
        MemoryScope::Global => true,
        MemoryScope::Workspace { workspace_id } => workspace == Some(workspace_id),
    }
}

fn is_workspace(record: &MemoryRecord) -> bool {
    matches!(record.scope, MemoryScope::Workspace { .. })
}

/// A rarer word counts more: the usual smoothed inverse document frequency.
fn inverse_frequency(total: usize, frequency: usize) -> f64 {
    let total = f64::from(u32::try_from(total).unwrap_or(u32::MAX));
    let frequency = f64::from(u32::try_from(frequency).unwrap_or(u32::MAX));
    (1.0 + (total - frequency + 0.5) / (frequency + 0.5)).ln()
}

fn words(text: &str) -> HashSet<String> {
    tokens(text).collect()
}

/// Lower-case words of at least three characters that are not stop words,
/// with a plural `s` removed from longer words so "tests" finds "test".
fn tokens(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|character: char| !character.is_alphanumeric())
        .filter(|word| word.chars().count() >= 3)
        .map(str::to_lowercase)
        .filter(|word| !STOP_WORDS.contains(&word.as_str()))
        .map(|word| {
            if word.chars().count() > 4
                && !word.ends_with("ss")
                && let Some(stem) = word.strip_suffix('s')
            {
                return stem.to_owned();
            }
            word
        })
}

/// The longest prefix of `text` of at most `limit` bytes that ends on a
/// character boundary.
fn cut(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

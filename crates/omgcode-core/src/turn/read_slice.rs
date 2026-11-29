//! Slices of one file's text for the model read tool (ADR-0114).
//!
//! The functions work on text that the caller has already read and checked as
//! UTF-8. They never read a file, grant access, or allocate more than the
//! caller's own rendering does.

/// Why a requested start offset is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OffsetError {
    /// The offset is beyond the end of the text.
    PastEnd,
    /// The offset falls inside a multi-byte character.
    NotBoundary,
}

/// Check that `offset` is a place a slice can start: no later than the end of
/// `text`, and on a character boundary. An offset equal to the length is valid
/// and starts an empty slice.
///
/// A start is never moved to the nearest boundary. A silent move would skip or
/// repeat bytes, and the result reports the offset it used.
pub(super) fn checked_start(text: &str, offset: usize) -> Result<usize, OffsetError> {
    if offset > text.len() {
        Err(OffsetError::PastEnd)
    } else if !text.is_char_boundary(offset) {
        Err(OffsetError::NotBoundary)
    } else {
        Ok(offset)
    }
}

/// The longest slice of `text` that starts at `start`, holds at most `want`
/// bytes, ends on a character boundary, and for which `fits` is true.
///
/// A slice holds at least one whole character even when that is more than
/// `want` bytes, so a caller that continues from the end of each slice always
/// advances. `fits` must be monotonic: if a slice fits, every shorter slice
/// from the same start fits too. The rendered size of a JSON result is, because
/// escaping and the digits of an offset only grow with the text.
///
/// The result is empty only when `start` is at the end of `text` or when not
/// even the first character fits. `start` must come from [`checked_start`].
pub(super) fn largest_fitting<'a>(
    text: &'a str,
    start: usize,
    want: usize,
    fits: impl Fn(&'a str) -> bool,
) -> &'a str {
    let Some(rest) = text.get(start..) else {
        return "";
    };
    let Some(first) = rest.chars().next() else {
        return "";
    };
    let mut high = text.floor_char_boundary(start.saturating_add(want).min(text.len()));
    if high <= start {
        high = start + first.len_utf8();
    }
    let whole = text.get(start..high).unwrap_or("");
    if fits(whole) {
        return whole;
    }
    // `low` is the longest end known to fit, or `start` for none; `high` is an
    // end known not to fit. Both are character boundaries, and each step moves
    // one of them strictly toward the other.
    let mut low = start;
    while high - low > 1 {
        let mut middle = text.floor_char_boundary(low + (high - low) / 2);
        if middle <= low {
            let step = text
                .get(low..)
                .and_then(|from| from.chars().next())
                .map_or(1, char::len_utf8);
            middle = low + step;
        }
        if middle >= high {
            break;
        }
        match text.get(start..middle) {
            Some(candidate) if fits(candidate) => low = middle,
            _ => high = middle,
        }
    }
    text.get(start..low).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rendering whose size is the slice's byte length.
    fn within(limit: usize) -> impl Fn(&str) -> bool {
        move |slice| slice.len() <= limit
    }

    #[test]
    fn a_start_may_be_the_beginning_a_boundary_or_the_end() {
        assert_eq!(checked_start("héllo", 0), Ok(0));
        assert_eq!(checked_start("héllo", 1), Ok(1));
        assert_eq!(checked_start("héllo", 3), Ok(3));
        assert_eq!(checked_start("héllo", 6), Ok(6));
        assert_eq!(checked_start("", 0), Ok(0));
    }

    #[test]
    fn a_start_past_the_end_or_inside_a_character_is_refused() {
        assert_eq!(checked_start("héllo", 7), Err(OffsetError::PastEnd));
        assert_eq!(checked_start("héllo", 2), Err(OffsetError::NotBoundary));
        assert_eq!(checked_start("", 1), Err(OffsetError::PastEnd));
        assert_eq!(checked_start("😀", 3), Err(OffsetError::NotBoundary));
    }

    #[test]
    fn the_whole_wanted_range_is_taken_when_it_fits() {
        assert_eq!(largest_fitting("abcdefgh", 2, 3, within(100)), "cde");
        assert_eq!(largest_fitting("abcdefgh", 0, 100, within(100)), "abcdefgh");
        assert_eq!(largest_fitting("abcdefgh", 6, 100, within(100)), "gh");
    }

    #[test]
    fn the_longest_slice_that_fits_is_taken_when_the_wanted_range_does_not() {
        let text = "abcdefghij";
        for limit in 1..=10 {
            assert_eq!(largest_fitting(text, 0, 10, within(limit)).len(), limit);
        }
        assert_eq!(largest_fitting(text, 4, 10, within(3)), "efg");
    }

    #[test]
    fn a_slice_never_ends_inside_a_character() {
        let text = "é".repeat(10);
        // One byte more than five characters wanted: the sixth is not split.
        assert_eq!(largest_fitting(&text, 0, 11, within(100)), "é".repeat(5));
        // A limit of seven bytes holds three two-byte characters.
        assert_eq!(largest_fitting(&text, 0, 20, within(7)), "é".repeat(3));
        // A start after some characters keeps to boundaries.
        assert_eq!(largest_fitting(&text, 4, 5, within(100)), "é".repeat(2));
    }

    #[test]
    fn a_slice_holds_one_whole_character_even_when_it_is_wider_than_wanted() {
        assert_eq!(largest_fitting("😀😀", 0, 1, within(100)), "😀");
        assert_eq!(largest_fitting("😀😀", 4, 2, within(100)), "😀");
    }

    #[test]
    fn a_slice_is_empty_at_the_end_or_when_the_first_character_does_not_fit() {
        assert_eq!(largest_fitting("abc", 3, 5, within(100)), "");
        assert_eq!(largest_fitting("", 0, 5, within(100)), "");
        assert_eq!(largest_fitting("abc", 0, 5, within(0)), "");
        assert_eq!(largest_fitting("😀", 0, 5, within(3)), "");
    }

    #[test]
    fn a_rendering_that_grows_faster_than_the_text_still_gets_the_longest_fit() {
        // Each quote costs two bytes once escaped, as in JSON.
        let text = "\"".repeat(1_000);
        let escaped = |slice: &str| slice.len() * 2 + 50 <= 1_024;
        let slice = largest_fitting(&text, 0, 1_000, escaped);
        assert_eq!(slice.len(), (1_024 - 50) / 2);
    }

    #[test]
    fn continuing_from_the_end_of_each_slice_reads_the_whole_text_once() {
        let text: String = (0..3_000)
            .map(|index| ["a", "é", "€", "😀", "\n"][index % 5])
            .collect();
        for want in [1, 2, 3, 5, 64, 1_000] {
            let mut joined = String::new();
            let mut start = 0;
            while start < text.len() {
                let start_now = checked_start(&text, start).expect("a boundary");
                let slice = largest_fitting(&text, start_now, want, within(want.max(4)));
                assert!(!slice.is_empty(), "want {want} at {start}");
                joined.push_str(slice);
                start += slice.len();
            }
            assert_eq!(joined, text, "want {want}");
        }
    }
}

//! Tests of the unified diff renderer and the diff index.

use std::collections::BTreeMap;

use super::*;

/// The diff of two versions of `f.txt`.
fn diff(base: &str, head: &str) -> RenderedDiff {
    render_unified_diff(
        Some("f.txt"),
        Some("f.txt"),
        Some(base.as_bytes()),
        Some(head.as_bytes()),
    )
    .expect("the diff renders")
}

/// `count` lines, `<prefix>1\n` to `<prefix><count>\n`.
fn numbered(prefix: &str, count: usize) -> String {
    (1..=count)
        .map(|number| format!("{prefix}{number}\n"))
        .collect()
}

fn index(text: &str) -> Result<DiffIndex, DiffRefusal> {
    index_unified_diff(text)
}

#[test]
fn a_changed_line_is_shown_with_its_context() {
    let rendered = diff("a\nb\nc\n", "a\nB\nc\n");
    assert_eq!(
        rendered.text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n"
    );
    assert_eq!((rendered.added, rendered.removed), (1, 1));
}

#[test]
fn an_added_file_has_a_dev_null_origin_and_a_zero_length_old_range() {
    let rendered =
        render_unified_diff(None, Some("new.txt"), None, Some(b"x\ny\n")).expect("added");
    assert_eq!(
        rendered.text,
        "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+x\n+y\n"
    );
    assert_eq!((rendered.added, rendered.removed), (2, 0));
}

#[test]
fn a_deleted_file_has_a_dev_null_target_and_a_zero_length_new_range() {
    let rendered =
        render_unified_diff(Some("old.txt"), None, Some(b"x\ny\n"), None).expect("deleted");
    assert_eq!(
        rendered.text,
        "--- a/old.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-x\n-y\n"
    );
    assert_eq!((rendered.added, rendered.removed), (0, 2));
}

#[test]
fn a_range_of_one_line_is_written_as_its_start_alone() {
    assert_eq!(
        diff("a\n", "b\n").text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n-a\n+b\n"
    );
    let rendered = render_unified_diff(None, Some("n"), None, Some(b"only\n")).expect("added");
    assert_eq!(
        rendered.text,
        "--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+only\n"
    );
}

#[test]
fn a_rename_names_both_paths_and_shows_the_content_change() {
    let rendered = render_unified_diff(
        Some("old/name.txt"),
        Some("new/name.txt"),
        Some(b"one\ntwo\n"),
        Some(b"one\n2\n"),
    )
    .expect("renamed");
    assert_eq!(
        rendered.text,
        "--- a/old/name.txt\n+++ b/new/name.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n"
    );
    let unchanged = render_unified_diff(
        Some("old/name.txt"),
        Some("new/name.txt"),
        Some(b"same\n"),
        Some(b"same\n"),
    )
    .expect("moved without a change");
    assert_eq!(unchanged.text, "--- a/old/name.txt\n+++ b/new/name.txt\n");
}

#[test]
fn identical_versions_give_the_two_header_lines_and_no_counts() {
    let rendered = diff("a\nb\n", "a\nb\n");
    assert_eq!(rendered.text, "--- a/f.txt\n+++ b/f.txt\n");
    assert_eq!((rendered.added, rendered.removed), (0, 0));
    let empty = diff("", "");
    assert_eq!(empty.text, "--- a/f.txt\n+++ b/f.txt\n");
    let absent =
        render_unified_diff(None, Some("e"), None, Some(b"")).expect("an added empty file");
    assert_eq!(absent.text, "--- /dev/null\n+++ b/e\n");
    assert_eq!(index(&absent.text).expect("indexed").hunk_count(), 0);
}

#[test]
fn a_pure_insertion_in_the_middle_keeps_context_on_both_sides() {
    assert_eq!(
        diff("a\nb\n", "a\nX\nb\n").text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,3 @@\n a\n+X\n b\n"
    );
}

#[test]
fn an_empty_file_to_a_non_empty_one_and_back_use_zero_length_ranges() {
    assert_eq!(
        diff("", "x\n").text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -0,0 +1 @@\n+x\n"
    );
    assert_eq!(
        diff("x\n", "").text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1 +0,0 @@\n-x\n"
    );
    assert_eq!(
        diff("", "x\ny\n").text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -0,0 +1,2 @@\n+x\n+y\n"
    );
}

#[test]
fn a_last_line_without_a_newline_is_followed_by_the_marker() {
    // The base lacks the newline: the removed line carries the marker.
    assert_eq!(
        diff("a\nb", "a\nb\n").text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+b\n"
    );
    // The head lacks it: the added line carries the marker.
    assert_eq!(
        diff("a\nb\n", "a\nb").text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,2 @@\n a\n-b\n+b\n\\ No newline at end of file\n"
    );
    // Both lack it and the last line is unchanged context: one marker.
    assert_eq!(
        diff("a\nb\nc", "a\nB\nc").text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n\\ No newline at end of file\n"
    );
    // Both lack it and the last line changed: a marker on each side.
    assert_eq!(
        diff("a\nb", "a\nc").text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file\n"
    );
    // An added and a deleted file without a final newline.
    let added = render_unified_diff(None, Some("n"), None, Some(b"x")).expect("added");
    assert_eq!(
        added.text,
        "--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+x\n\\ No newline at end of file\n"
    );
    let deleted = render_unified_diff(Some("n"), None, Some(b"x"), None).expect("deleted");
    assert_eq!(
        deleted.text,
        "--- a/n\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n\\ No newline at end of file\n"
    );
    // The marker is not a line.
    assert_eq!((added.added, added.removed), (1, 0));
}

#[test]
fn changes_up_to_six_unchanged_lines_apart_share_one_hunk() {
    let base = numbered("l", 12);
    let head = base.replace("l2\n", "L2\n").replace("l9\n", "L9\n");
    let rendered = diff(&base, &head);
    assert_eq!(
        rendered.text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,12 +1,12 @@\n l1\n-l2\n+L2\n l3\n l4\n l5\n l6\n l7\n l8\n-l9\n+L9\n l10\n l11\n l12\n"
    );
    assert_eq!((rendered.added, rendered.removed), (2, 2));
}

#[test]
fn changes_seven_unchanged_lines_apart_are_separate_hunks() {
    let base = numbered("l", 14);
    let head = base.replace("l2\n", "L2\n").replace("l10\n", "L10\n");
    let rendered = diff(&base, &head);
    assert_eq!(
        rendered.text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,5 +1,5 @@\n l1\n-l2\n+L2\n l3\n l4\n l5\n@@ -7,7 +7,7 @@\n l7\n l8\n l9\n-l10\n+L10\n l11\n l12\n l13\n"
    );
    let parsed = index(&rendered.text).expect("indexed");
    assert_eq!(parsed.hunk_count(), 2);
    assert_eq!(parsed.head_line(6), None, "l6 is between the hunks");
    assert_eq!(
        parsed.head_line(7),
        Some(HeadLine::Context {
            hunk: 1,
            base_line: 7
        })
    );
}

#[test]
fn later_hunks_start_where_earlier_added_and_removed_lines_move_them() {
    let base = numbered("l", 30);
    let head = base
        .replace("l3\n", "l3\nextra1\nextra2\n")
        .replace("l25\n", "");
    let rendered = diff(&base, &head);
    assert_eq!(
        rendered.text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,6 +1,8 @@\n l1\n l2\n l3\n+extra1\n+extra2\n l4\n l5\n l6\n@@ -22,7 +24,6 @@\n l22\n l23\n l24\n-l25\n l26\n l27\n l28\n"
    );
    let parsed = index(&rendered.text).expect("indexed");
    assert_eq!(parsed.base_line(25), Some(1));
    assert_eq!(
        parsed.head_line(24),
        Some(HeadLine::Context {
            hunk: 1,
            base_line: 22
        })
    );
}

#[test]
fn carriage_returns_are_content_and_only_a_newline_ends_a_line() {
    let rendered = diff("a\r\nb\r\n", "a\r\nc\r\n");
    assert_eq!(
        rendered.text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,2 @@\n a\r\n-b\r\n+c\r\n"
    );
    // A changed line ending is a change.
    assert_eq!(
        diff("a\n", "a\r\n").text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n-a\n+a\r\n"
    );
    // A lone carriage return does not split a line.
    let lone = diff("a\rb\n", "a\rc\n");
    assert_eq!(
        lone.text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n-a\rb\n+a\rc\n"
    );
    let parsed = index(&rendered.text).expect("a carriage return is not a line break");
    assert_eq!(parsed.hunk_count(), 1);
    assert!(parsed.head_line(2).is_some());
    assert!(index(&lone.text).is_ok());
}

#[test]
fn non_ascii_text_is_kept_whole() {
    let rendered = diff("日本語\nçé\n", "日本語\nçà\n");
    assert_eq!(
        rendered.text,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,2 @@\n 日本語\n-çé\n+çà\n"
    );
}

#[test]
fn a_version_that_is_not_utf8_is_refused() {
    let valid = Some(&b"ok\n"[..]);
    let invalid: [&[u8]; 4] = [&[0xff], &[0xc3], b"a\n\xe2\x82\n", b"\xc0\xaf"];
    for bytes in invalid {
        assert_eq!(
            render_unified_diff(Some("f"), Some("f"), Some(bytes), valid),
            Err(DiffRefusal::NotUtf8),
            "{bytes:?} as base"
        );
        assert_eq!(
            render_unified_diff(Some("f"), Some("f"), valid, Some(bytes)),
            Err(DiffRefusal::NotUtf8),
            "{bytes:?} as head"
        );
        assert_eq!(
            render_unified_diff(Some("f"), Some("f"), Some(bytes), Some(bytes)),
            Err(DiffRefusal::NotUtf8),
            "{bytes:?} as both"
        );
    }
}

#[test]
fn an_input_is_accepted_at_one_mebibyte_and_refused_one_byte_over() {
    let limit = vec![b'a'; MAX_INPUT_BYTES];
    let over = vec![b'a'; MAX_INPUT_BYTES + 1];
    let other = vec![b'b'; MAX_INPUT_BYTES];
    let rendered = render_unified_diff(Some("f"), Some("f"), Some(&limit), Some(&other))
        .expect("one mebibyte on each side");
    assert_eq!((rendered.added, rendered.removed), (1, 1));
    assert!(rendered.text.len() > 2 * MAX_INPUT_BYTES);
    assert!(index_unified_diff(&rendered.text).is_ok());
    assert_eq!(
        render_unified_diff(Some("f"), Some("f"), Some(&over), Some(&other)),
        Err(DiffRefusal::TooLarge)
    );
    assert_eq!(
        render_unified_diff(Some("f"), Some("f"), Some(&limit), Some(&over)),
        Err(DiffRefusal::TooLarge)
    );
    assert_eq!(
        render_unified_diff(Some("f"), None, Some(&over), None),
        Err(DiffRefusal::TooLarge)
    );
    assert!(render_unified_diff(Some("f"), None, Some(&limit), None).is_ok());
    // The size is checked before the encoding.
    let mut invalid = vec![0xff_u8; MAX_INPUT_BYTES + 1];
    assert_eq!(
        render_unified_diff(None, Some("f"), None, Some(&invalid)),
        Err(DiffRefusal::TooLarge)
    );
    invalid.truncate(MAX_INPUT_BYTES);
    assert_eq!(
        render_unified_diff(None, Some("f"), None, Some(&invalid)),
        Err(DiffRefusal::NotUtf8)
    );
}

#[test]
fn two_different_versions_are_compared_up_to_the_compared_line_limit_each() {
    let render = |base: &str, head: &str| {
        render_unified_diff(
            Some("f.txt"),
            Some("f.txt"),
            Some(base.as_bytes()),
            Some(head.as_bytes()),
        )
    };
    let at_limit = numbered("l", MAX_COMPARED_LINES);
    let changed = at_limit.replacen("l7\n", "seven\n", 1);
    let rendered = render(&at_limit, &changed).expect("the lines at the limit");
    assert_eq!((rendered.added, rendered.removed), (1, 1));
    // One line over, on either side, is refused without comparing anything.
    let over = numbered("l", MAX_COMPARED_LINES + 1);
    assert_eq!(render(&over, &at_limit), Err(DiffRefusal::TooLarge));
    assert_eq!(render(&at_limit, &over), Err(DiffRefusal::TooLarge));
    // A last line without its line feed is a line.
    let unterminated = format!("{at_limit}x");
    assert_eq!(render(&at_limit, &unterminated), Err(DiffRefusal::TooLarge));
    // The limit is on the comparison: a version added or deleted whole, and two
    // equal versions, are not compared.
    let whole = "x\n".repeat(MAX_DIFF_LINES);
    assert!(render_unified_diff(None, Some("f.txt"), None, Some(whole.as_bytes())).is_ok());
    assert!(render_unified_diff(Some("f.txt"), None, Some(whole.as_bytes()), None).is_ok());
    assert!(render(&whole, &whole).is_ok());
    // A small version against a large one is compared, so it is refused too.
    assert_eq!(render("x\n", &over), Err(DiffRefusal::TooLarge));
}

#[test]
fn the_line_count_counts_line_feeds_and_a_last_unterminated_line() {
    assert_eq!(line_count(b""), 0);
    assert_eq!(line_count(b"\n"), 1);
    assert_eq!(line_count(b"a"), 1);
    assert_eq!(line_count(b"a\n"), 1);
    assert_eq!(line_count(b"a\nb"), 2);
    assert_eq!(line_count(b"\n\n"), 2);
}

#[test]
fn a_diff_is_accepted_at_its_line_limit_and_refused_one_line_over() {
    let limit = "x\n".repeat(MAX_DIFF_LINES);
    let rendered = render_unified_diff(None, Some("f"), None, Some(limit.as_bytes()))
        .expect("the lines at the limit");
    assert_eq!(
        usize::try_from(rendered.added).expect("fits"),
        MAX_DIFF_LINES
    );
    let parsed = index(&rendered.text).expect("the same limit when indexing");
    assert_eq!(parsed.hunk_count(), 1);
    assert!(parsed.head_line(100_000).is_some());
    assert_eq!(parsed.head_line(100_001), None);

    let over = "x\n".repeat(MAX_DIFF_LINES + 1);
    assert_eq!(
        render_unified_diff(None, Some("f"), None, Some(over.as_bytes())),
        Err(DiffRefusal::TooLarge)
    );
    let text = format!(
        "--- /dev/null\n+++ b/f\n@@ -0,0 +1,{} @@\n{}",
        MAX_DIFF_LINES + 1,
        "+x\n".repeat(MAX_DIFF_LINES + 1)
    );
    assert_eq!(index(&text), Err(DiffRefusal::Malformed));
}

#[test]
fn the_text_limit_is_four_mebibytes() {
    assert_eq!(MAX_DIFF_BYTES, 4 * 1024 * 1024);
    let at_limit = format!("--- a/f\n+++ b/f\n{}", "z".repeat(MAX_DIFF_BYTES - 16));
    assert_eq!(at_limit.len(), MAX_DIFF_BYTES);
    assert_eq!(
        index(&at_limit),
        Err(DiffRefusal::Malformed),
        "not a diff, but not too large"
    );
    let over = format!("{at_limit}z");
    assert_eq!(index(&over), Err(DiffRefusal::TooLarge));
}

#[test]
fn a_path_with_a_line_break_or_no_text_or_no_paths_at_all_is_malformed() {
    for (old, new) in [
        (Some("a\nb"), Some("c")),
        (Some("a"), Some("c\nd")),
        (Some("a\rb"), Some("c")),
        (Some("a"), Some("c\r")),
        (Some(""), Some("c")),
        (Some("a"), Some("")),
        (None, Some("a\nb")),
        (None, None),
    ] {
        assert_eq!(
            render_unified_diff(old, new, Some(b"x\n"), Some(b"y\n")),
            Err(DiffRefusal::Malformed),
            "{old:?} {new:?}"
        );
    }
    // A path with other special characters is only text.
    let rendered = render_unified_diff(
        Some("a b/\u{202e}c"),
        Some("a b/\u{202e}c"),
        Some(b"x\n"),
        Some(b"y\n"),
    )
    .expect("text that the caller validated");
    assert!(
        rendered
            .text
            .starts_with("--- a/a b/\u{202e}c\n+++ b/a b/\u{202e}c\n")
    );
    assert!(index(&rendered.text).is_ok());
}

#[test]
fn the_index_classifies_the_lines_of_a_hand_written_diff() {
    let text = "\
--- a/f.txt
+++ b/f.txt
@@ -1,4 +1,5 @@
 one
-two
+TWO
+TWO-B
 three
 four
@@ -10,3 +11,2 @@
 ten
-eleven
 twelve
";
    let parsed = index(text).expect("a valid diff");
    assert_eq!(parsed.hunk_count(), 2);
    let expected_head = [
        (
            1,
            HeadLine::Context {
                hunk: 0,
                base_line: 1,
            },
        ),
        (2, HeadLine::Added { hunk: 0 }),
        (3, HeadLine::Added { hunk: 0 }),
        (
            4,
            HeadLine::Context {
                hunk: 0,
                base_line: 3,
            },
        ),
        (
            5,
            HeadLine::Context {
                hunk: 0,
                base_line: 4,
            },
        ),
        (
            11,
            HeadLine::Context {
                hunk: 1,
                base_line: 10,
            },
        ),
        (
            12,
            HeadLine::Context {
                hunk: 1,
                base_line: 12,
            },
        ),
    ];
    for line in 0..=20_u64 {
        let expected = expected_head
            .iter()
            .find(|(number, _)| *number == line)
            .map(|(_, shown)| *shown);
        assert_eq!(parsed.head_line(line), expected, "head line {line}");
    }
    for line in 0..=20_u64 {
        let expected = match line {
            2 => Some(0),
            11 => Some(1),
            _ => None,
        };
        assert_eq!(parsed.base_line(line), expected, "base line {line}");
    }
    assert_eq!(parsed.head_line(2).map(HeadLine::hunk), Some(0));
    assert_eq!(parsed.head_line(12).map(HeadLine::hunk), Some(1));
    assert_eq!(parsed.head_line(u64::MAX), None);
    assert_eq!(parsed.base_line(u64::MAX), None);
}

#[test]
fn the_index_accepts_the_explicit_length_of_one_and_zero_length_forms() {
    let parsed = index("--- a/f\n+++ b/f\n@@ -1,1 +1,1 @@\n-a\n+b\n").expect("a length of 1");
    assert_eq!(parsed.base_line(1), Some(0));
    assert_eq!(parsed.head_line(1), Some(HeadLine::Added { hunk: 0 }));
    let parsed = index("--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+a\n+b\n").expect("added file");
    assert_eq!(parsed.head_line(2), Some(HeadLine::Added { hunk: 0 }));
    let parsed = index("--- a/f\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n").expect("deleted file");
    assert_eq!(parsed.base_line(2), Some(0));
    assert_eq!(parsed.head_line(1), None);
    let parsed = index("--- a/old\n+++ b/new\n").expect("headers only");
    assert_eq!(parsed.hunk_count(), 0);
    assert_eq!(parsed.head_line(1), None);
}

#[test]
fn the_index_reads_markers_and_never_counts_them() {
    let text = "\
--- a/f
+++ b/f
@@ -1,2 +1,2 @@
 a
-b
\\ No newline at end of file
+b
";
    let parsed = index(text).expect("a marker after a removed line");
    assert_eq!(parsed.base_line(2), Some(0));
    assert_eq!(parsed.head_line(2), Some(HeadLine::Added { hunk: 0 }));
    assert_eq!(parsed.head_line(3), None);

    let both = "\
--- a/f
+++ b/f
@@ -1,3 +1,3 @@
 a
-b
+B
 c
\\ No newline at end of file
";
    let parsed = index(both).expect("a marker after a context line");
    assert_eq!(
        parsed.head_line(3),
        Some(HeadLine::Context {
            hunk: 0,
            base_line: 3
        })
    );
    assert_eq!(parsed.head_line(4), None);
}

#[test]
fn the_index_is_strict_about_the_headers() {
    for text in [
        "",
        "\n",
        "--- a/f\n+++ b/f",
        "--- a/f\n",
        "+++ b/f\n--- a/f\n",
        "--- f\n+++ b/f\n",
        "--- a/f\n+++ f\n",
        "--- a/\n+++ b/f\n",
        "--- a/f\n+++ b/\n",
        "--- b/f\n+++ a/f\n",
        "--- /dev/null\n+++ /dev/null\n",
        "--- a/f\r\n+++ b/f\r\n",
        "--- a/f\n\n+++ b/f\n",
        "-- a/f\n+++ b/f\n",
        "--- a/f\n+++ b/f\n\n",
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
    ] {
        assert_eq!(index(text), Err(DiffRefusal::Malformed), "{text:?}");
    }
}

#[test]
fn the_index_refuses_lines_that_are_not_part_of_a_diff() {
    let head = "--- a/f\n+++ b/f\n";
    for body in [
        "garbage\n",
        " a\n",
        "-a\n",
        "+a\n",
        "\\ No newline at end of file\n",
        "@@ -1 +1 @@\n-a\n+b\ngarbage\n",
        "@@ -1 +1 @@\n-a\n+b\n\n",
        "@@ -1 +1 @@\n-a\n\n+b\n",
        "@@ -1 +1 @@\n-a\n+b\n!extra\n",
        "@@ -1 +1 @@\n-a\n+b\n\\ No newline\n",
        "@@ -1 +1 @@\n-a\n+b\n\\ No newline at end of file \n",
        "@@ -1 +1 @@\n-a\n+b\n diff\n",
        "@@ -1 +1 @@\n-a\n+b\n--- a/g\n+++ b/g\n",
    ] {
        assert_eq!(
            index(&format!("{head}{body}")),
            Err(DiffRefusal::Malformed),
            "{body:?}"
        );
    }
}

#[test]
fn the_index_refuses_a_hunk_whose_lines_disagree_with_its_header() {
    let head = "--- a/f\n+++ b/f\n";
    for body in [
        // Fewer lines than promised, at the end and before another hunk.
        "@@ -1,2 +1,2 @@\n a\n",
        "@@ -1,3 +1,3 @@\n a\n-b\n+B\n",
        "@@ -1,2 +1,2 @@\n a\n@@ -9,1 +9,1 @@\n-x\n+y\n",
        "@@ -1 +1 @@\n",
        // More lines than promised.
        "@@ -1 +1 @@\n-a\n+b\n+c\n",
        "@@ -1 +1 @@\n-a\n-b\n+c\n",
        "@@ -1,2 +1,2 @@\n a\n-b\n+B\n c\n",
        "@@ -1 +1,2 @@\n a\n a\n",
        // A range with no line on each side.
        "@@ -0,0 +0,0 @@\n",
        // A range with lines that starts at line 0.
        "@@ -0,1 +1 @@\n-a\n+b\n",
        "@@ -1 +0,1 @@\n-a\n+b\n",
    ] {
        assert_eq!(
            index(&format!("{head}{body}")),
            Err(DiffRefusal::Malformed),
            "{body:?}"
        );
    }
}

#[test]
fn the_index_refuses_a_hunk_header_that_is_not_exactly_the_format() {
    let head = "--- a/f\n+++ b/f\n";
    for header in [
        "@@ -1 +1",
        "@@ -1 +1 @",
        "@@ -1 +1 @@ trailing",
        "@@ -1 +1 @@ ",
        "@@ -a +1 @@",
        "@@ -1 +b @@",
        "@@ -01 +1 @@",
        "@@ -1 +01 @@",
        "@@ -1,02 +1 @@",
        "@@ -1,2,3 +1 @@",
        "@@ -1, +1 @@",
        "@@ -,1 +1 @@",
        "@@ - +1 @@",
        "@@ -+1 +1 @@",
        "@@ -1  +1 @@",
        "@@  -1 +1 @@",
        "@@ -1 +1  @@",
        "@@ -12345678901 +1 @@",
        "@@ -99999999999999999999 +1 @@",
        "@@ -1,-1 +1 @@",
        "@@@ -1 +1 @@@",
        "@@ -1 +1 @@@@",
        "@@ -1 -1 @@",
        "@@ +1 +1 @@",
    ] {
        let text = format!("{head}{header}\n-a\n+b\n");
        assert_eq!(index(&text), Err(DiffRefusal::Malformed), "{header:?}");
    }
}

#[test]
fn the_index_refuses_overlapping_and_out_of_order_hunks() {
    let head = "--- a/f\n+++ b/f\n";
    // The first hunk covers lines 5 and 6 on each side.
    let first = "@@ -5,2 +5,2 @@\n a\n-b\n+B\n";
    for second in [
        // At its last line.
        "@@ -6 +6 @@\n-x\n+y\n",
        // At its first line.
        "@@ -5 +5 @@\n-x\n+y\n",
        // The same hunk again.
        "@@ -5,2 +5,2 @@\n a\n-b\n+B\n",
        // Before the first hunk.
        "@@ -1 +1 @@\n-x\n+y\n",
        // After it on one side only.
        "@@ -20 +4 @@\n-x\n+y\n",
        "@@ -4 +20 @@\n-x\n+y\n",
    ] {
        let text = format!("{head}{first}{second}");
        assert_eq!(index(&text), Err(DiffRefusal::Malformed), "{second:?}");
    }
    // Hunks that touch are not overlapping: the second starts at line 7.
    let text = format!("{head}{first}@@ -7 +7 @@\n-x\n+y\n");
    assert_eq!(index(&text).expect("adjacent hunks").hunk_count(), 2);
}

#[test]
fn the_index_refuses_a_new_start_that_the_earlier_hunks_do_not_explain() {
    let head = "--- a/f\n+++ b/f\n";
    // The first hunk adds one line, so old line 10 is new line 11.
    let first = "@@ -1,2 +1,3 @@\n a\n-b\n+B\n+C\n";
    let text = format!("{head}{first}@@ -10 +11 @@\n-x\n+y\n");
    assert!(index(&text).is_ok());
    for header in ["@@ -10 +10 @@", "@@ -10 +12 @@", "@@ -10 +9 @@"] {
        let text = format!("{head}{first}{header}\n-x\n+y\n");
        assert_eq!(index(&text), Err(DiffRefusal::Malformed), "{header}");
    }
    // A first hunk must start at the same line on both sides.
    let text = format!("{head}@@ -1 +2 @@\n-a\n+b\n");
    assert_eq!(index(&text), Err(DiffRefusal::Malformed));
}

#[test]
fn the_index_refuses_a_marker_where_no_body_line_precedes_it() {
    let head = "--- a/f\n+++ b/f\n";
    let marker = "\\ No newline at end of file\n";
    for body in [
        marker.to_owned(),
        format!("@@ -1 +1 @@\n{marker}-a\n+b\n"),
        format!("@@ -1 +1 @@\n-a\n{marker}{marker}+b\n"),
        format!("@@ -1 +1 @@\n-a\n+b\n{marker}{marker}"),
    ] {
        assert_eq!(
            index(&format!("{head}{body}")),
            Err(DiffRefusal::Malformed),
            "{body:?}"
        );
    }
    let text = format!("{head}@@ -1 +1 @@\n-a\n{marker}+b\n{marker}");
    assert!(index(&text).is_ok());
}

#[test]
fn the_index_refuses_a_line_after_a_marker_ended_its_side() {
    let head = "--- a/f\n+++ b/f\n";
    let marker = "\\ No newline at end of file\n";
    for body in [
        // A removed line ended the base, so no base line may follow.
        format!("@@ -1,2 +1,2 @@\n-a\n{marker}-b\n+c\n+d\n"),
        // An added line ended the head.
        format!("@@ -1,2 +1,2 @@\n+a\n{marker}+b\n-c\n-d\n"),
        // A context line ended both sides.
        format!("@@ -1,2 +1,2 @@\n a\n{marker}-b\n+c\n"),
        format!("@@ -1,2 +1,2 @@\n a\n{marker} b\n"),
    ] {
        assert_eq!(
            index(&format!("{head}{body}")),
            Err(DiffRefusal::Malformed),
            "{body:?}"
        );
    }
    // The other side may continue.
    let text = format!("{head}@@ -1,2 +1,3 @@\n-a\n{marker}+b\n+c\n+d\n");
    assert!(index(&text).is_err(), "the base has one line, not two");
    let text = format!("{head}@@ -1 +1,3 @@\n-a\n{marker}+b\n+c\n+d\n");
    assert!(index(&text).is_ok());
}

#[test]
fn the_index_refuses_a_diff_with_more_hunks_than_the_limit() {
    // A hunk of one added line each. The hunk limit equals the line limit, so
    // the refusal comes with the first line over either one.
    let mut text = String::from("--- /dev/null\n+++ b/f\n");
    // Hunk `n` inserts one line after base line `n`, which is head line `2n + 1`.
    let hunk = |number: usize| format!("@@ -{number},0 +{},1 @@\n+x\n", 2 * number + 1);
    for number in 0..MAX_HUNKS {
        text.push_str(&hunk(number));
    }
    assert!(index(&text).is_ok());
    text.push_str(&hunk(MAX_HUNKS));
    assert_eq!(index(&text), Err(DiffRefusal::Malformed));
}

/// A small deterministic generator, so the property test is repeatable.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

/// A random version: lines from a small alphabet so lines repeat, with or
/// without a final newline.
fn random_version(rng: &mut Rng, max_lines: u64) -> Vec<String> {
    const ALPHABET: [&str; 7] = ["a", "b", "c", "d", "", "  x", "é\r"];
    let count = rng.below(max_lines + 1);
    (0..count)
        .map(|_| {
            let pick = usize::try_from(rng.below(u64::try_from(ALPHABET.len()).expect("small")))
                .expect("small");
            ALPHABET.get(pick).copied().unwrap_or("a").to_owned()
        })
        .collect()
}

/// The text of a version: lines joined with `\n`, and a final `\n` unless
/// `no_final_newline`.
fn join(lines: &[String], no_final_newline: bool) -> String {
    let mut text = lines.join("\n");
    if !lines.is_empty() && !no_final_newline {
        text.push('\n');
    }
    text
}

/// A random edit of `lines`: drop, replace, and insert lines.
fn mutate(rng: &mut Rng, lines: &[String]) -> Vec<String> {
    let mut edited = Vec::new();
    for line in lines {
        match rng.below(10) {
            0 => {}
            1 => edited.push(format!("{line}!")),
            2 => {
                edited.push("new".to_owned());
                edited.push(line.clone());
            }
            _ => edited.push(line.clone()),
        }
    }
    if rng.below(4) == 0 {
        edited.push("tail".to_owned());
    }
    edited
}

/// What the diff text shows, found by walking it as a patch.
#[derive(Default)]
struct Oracle {
    head: BTreeMap<u64, HeadLine>,
    base: BTreeMap<u64, usize>,
    hunks: usize,
    added: u32,
    removed: u32,
}

/// Apply `diff` to `base_text` as a patch and return what it shows and the
/// version it produces. This reads the text on its own, not through the
/// index, so the two can be compared.
fn apply_patch(diff: &str, base_text: &str) -> (Oracle, String) {
    let base: Vec<&str> = base_text.split_inclusive('\n').collect();
    let mut oracle = Oracle::default();
    let mut output: Vec<String> = Vec::new();
    let mut position = 0_usize;
    // `str::lines` drops a `\r` before `\n` too, so walk by `\n` instead.
    let mut by_newline = diff.split_inclusive('\n').skip(2).peekable();
    while let Some(line) = by_newline.next() {
        let header = line
            .strip_suffix('\n')
            .expect("every line ends with a newline");
        let rest = header.strip_prefix("@@ -").expect("a hunk header");
        let old = rest.split(' ').next().expect("the old range");
        let (start, length) = match old.split_once(',') {
            Some((start, length)) => (
                start.parse::<usize>().expect("n"),
                length.parse::<usize>().expect("n"),
            ),
            None => (old.parse::<usize>().expect("n"), 1),
        };
        let first = if length == 0 { start + 1 } else { start };
        while position < first - 1 {
            output.push(
                base.get(position)
                    .expect("a base line in the gap")
                    .to_string(),
            );
            position += 1;
        }
        let hunk = oracle.hunks;
        oracle.hunks += 1;
        let mut body: Vec<(char, String)> = Vec::new();
        while let Some(next) = by_newline.peek() {
            if next.starts_with("@@ ") {
                break;
            }
            let next = by_newline.next().expect("peeked");
            if next == "\\ No newline at end of file\n" {
                let last = body.last_mut().expect("a line before a marker");
                last.1.pop();
                continue;
            }
            let mut characters = next.chars();
            let kind = characters.next().expect("a prefix");
            body.push((kind, characters.as_str().to_owned()));
        }
        for (kind, content) in body {
            let number = u64::try_from(position + 1).expect("fits");
            let new_number = u64::try_from(output.len() + 1).expect("fits");
            match kind {
                ' ' => {
                    assert_eq!(base.get(position).copied(), Some(content.as_str()));
                    oracle.head.insert(
                        new_number,
                        HeadLine::Context {
                            hunk,
                            base_line: number,
                        },
                    );
                    output.push(content);
                    position += 1;
                }
                '-' => {
                    assert_eq!(base.get(position).copied(), Some(content.as_str()));
                    oracle.base.insert(number, hunk);
                    oracle.removed += 1;
                    position += 1;
                }
                '+' => {
                    oracle.head.insert(new_number, HeadLine::Added { hunk });
                    oracle.added += 1;
                    output.push(content);
                }
                other => panic!("unexpected prefix {other:?}"),
            }
        }
    }
    while let Some(line) = base.get(position) {
        output.push((*line).to_owned());
        position += 1;
    }
    (oracle, output.concat())
}

#[test]
fn rendering_and_indexing_agree_with_a_naive_patch_on_generated_pairs() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut multi_hunk = 0_usize;
    let mut no_newline = 0_usize;
    for case in 0..400 {
        let max_lines = if case % 5 == 0 { 60 } else { 12 };
        let base_lines = random_version(&mut rng, max_lines);
        let head_lines = match rng.below(6) {
            0 => base_lines.clone(),
            1 => random_version(&mut rng, max_lines),
            _ => mutate(&mut rng, &base_lines),
        };
        let base_text = join(&base_lines, rng.below(4) == 0);
        let head_text = join(&head_lines, rng.below(4) == 0);
        let rendered = render_unified_diff(
            Some("f"),
            Some("f"),
            Some(base_text.as_bytes()),
            Some(head_text.as_bytes()),
        )
        .expect("a generated pair renders");
        let context = format!(
            "case {case}: {base_text:?} -> {head_text:?}\n{}",
            rendered.text
        );

        let (oracle, patched) = apply_patch(&rendered.text, &base_text);
        assert_eq!(
            patched, head_text,
            "the diff patches the base to the head, {context}"
        );
        assert_eq!(
            (rendered.added, rendered.removed),
            (oracle.added, oracle.removed),
            "{context}"
        );
        assert_eq!(
            base_text == head_text,
            rendered.text.lines().count() == 2,
            "{context}"
        );

        let parsed =
            index_unified_diff(&rendered.text).unwrap_or_else(|error| panic!("{error}: {context}"));
        assert_eq!(parsed.hunk_count(), oracle.hunks, "{context}");
        multi_hunk += usize::from(oracle.hunks > 1);
        no_newline += usize::from(rendered.text.contains("\\ No newline"));

        let head_total = u64::try_from(head_text.split_inclusive('\n').count()).expect("fits");
        let base_total = u64::try_from(base_text.split_inclusive('\n').count()).expect("fits");
        for line in 0..=head_total + 2 {
            assert_eq!(
                parsed.head_line(line),
                oracle.head.get(&line).copied(),
                "head {line}, {context}"
            );
        }
        for line in 0..=base_total + 2 {
            assert_eq!(
                parsed.base_line(line),
                oracle.base.get(&line).copied(),
                "base {line}, {context}"
            );
        }
        // Every context line is the same text on both sides.
        let head_lines: Vec<&str> = head_text.split_inclusive('\n').collect();
        let base_lines: Vec<&str> = base_text.split_inclusive('\n').collect();
        for (line, shown) in &oracle.head {
            if let HeadLine::Context { base_line, .. } = shown {
                let head_index = usize::try_from(*line).expect("fits") - 1;
                let base_index = usize::try_from(*base_line).expect("fits") - 1;
                assert_eq!(
                    head_lines.get(head_index),
                    base_lines.get(base_index),
                    "{context}"
                );
            }
        }
    }
    // The generator must reach the interesting shapes, or the loop proves little.
    assert!(
        multi_hunk >= 10,
        "only {multi_hunk} pairs had several hunks"
    );
    assert!(no_newline >= 20, "only {no_newline} pairs had a marker");
}

//! Tests of the review path rules and the collision tracker.

use std::path::{Path, PathBuf};

use super::*;

fn parse(text: &str) -> Result<ReviewPath, PathRefusal> {
    ReviewPath::parse(text)
}

fn path(text: &str) -> ReviewPath {
    parse(text).expect("the path is accepted")
}

/// A path of exactly `total` bytes made of `a`, with a slash after every 255
/// of them, so no component is over the component limit.
fn path_of_bytes(total: usize) -> String {
    (0..total)
        .map(|index| if (index + 1) % 256 == 0 { '/' } else { 'a' })
        .collect()
}

/// `count` components of `a`, joined with slashes.
fn path_of_depth(count: usize) -> String {
    vec!["a"; count].join("/")
}

/// Whether the broker accepts `text` under each folder a path is stored in.
fn broker_accepts_everywhere(text: &str) -> bool {
    ["pr/base", "pr/head", "fetched"]
        .iter()
        .all(|folder| RelativePath::new(&Path::new(folder).join(text)).is_ok())
}

#[test]
fn ordinary_paths_are_accepted_unchanged() {
    for text in [
        "src/main.rs",
        "docs/a b.md",
        "日本語/テスト.txt",
        "README",
        ".github/workflows/ci.yml",
        ".gitignore",
        ".gitattributes",
        "foo.git/x",
        "git/x",
        "OMGCode/x",
        ".OMGCode2/x",
        "console.txt",
        "aux_file",
        "com10.txt",
        "con1",
        "lpt",
        "comma",
        "a-b_c.d/e+f=g,h;i@j#k%l&m(n)o[p]q{r}~s!t'u`v^w$",
        "naïve/café.md",
    ] {
        let accepted = path(text);
        assert_eq!(accepted.as_str(), text);
        assert!(broker_accepts_everywhere(text), "{text:?}");
    }
}

#[test]
fn each_rule_refuses_with_its_own_reason() {
    let cases: &[(&str, PathRefusal)] = &[
        ("", PathRefusal::Empty),
        ("/etc/passwd", PathRefusal::LeadingSlash),
        ("//server/share", PathRefusal::LeadingSlash),
        ("/", PathRefusal::LeadingSlash),
        ("a/", PathRefusal::TrailingSlash),
        ("a/b/", PathRefusal::TrailingSlash),
        ("a//b", PathRefusal::EmptyComponent),
        ("a\\b", PathRefusal::Backslash),
        ("\\\\server\\share", PathRefusal::Backslash),
        ("a\0b", PathRefusal::ControlCharacter),
        ("a\nb", PathRefusal::ControlCharacter),
        ("a\rb", PathRefusal::ControlCharacter),
        ("a\tb", PathRefusal::ControlCharacter),
        ("a\u{1b}b", PathRefusal::ControlCharacter),
        ("a\u{1f}b", PathRefusal::ControlCharacter),
        ("a\u{7f}b", PathRefusal::ControlCharacter),
        ("a\u{80}b", PathRefusal::ControlCharacter),
        ("a\u{85}b", PathRefusal::ControlCharacter),
        ("a\u{9f}b", PathRefusal::ControlCharacter),
        ("a\u{202a}b", PathRefusal::BidiControl),
        ("a\u{202b}b", PathRefusal::BidiControl),
        ("a\u{202c}b", PathRefusal::BidiControl),
        ("a\u{202d}b", PathRefusal::BidiControl),
        ("a\u{202e}txt.exe", PathRefusal::BidiControl),
        ("a\u{2066}b", PathRefusal::BidiControl),
        ("a\u{2067}b", PathRefusal::BidiControl),
        ("a\u{2068}b", PathRefusal::BidiControl),
        ("a\u{2069}b", PathRefusal::BidiControl),
        ("a\u{061c}b", PathRefusal::BidiControl),
        ("a\u{200e}b", PathRefusal::BidiControl),
        ("a\u{200f}b", PathRefusal::BidiControl),
        ("\u{feff}a", PathRefusal::ByteOrderMark),
        ("a\u{feff}b", PathRefusal::ByteOrderMark),
        ("a\u{2028}b", PathRefusal::LineSeparator),
        ("a\u{2029}b", PathRefusal::LineSeparator),
        (".", PathRefusal::DotComponent),
        ("..", PathRefusal::DotComponent),
        ("./a", PathRefusal::DotComponent),
        ("a/./b", PathRefusal::DotComponent),
        ("../x", PathRefusal::DotComponent),
        ("a/../../x", PathRefusal::DotComponent),
        ("a/..", PathRefusal::DotComponent),
        (".git", PathRefusal::ReservedName),
        (".GIT", PathRefusal::ReservedName),
        (".Git/config", PathRefusal::ReservedName),
        ("a/.git/config", PathRefusal::ReservedName),
        ("a/b/.git", PathRefusal::ReservedName),
        (".OMGCode", PathRefusal::ReservedName),
        (".omgcode/ledger", PathRefusal::ReservedName),
        ("x/.OmgCode/y", PathRefusal::ReservedName),
        ("a ", PathRefusal::TrailingSpaceOrDot),
        ("a.", PathRefusal::TrailingSpaceOrDot),
        ("a/b ", PathRefusal::TrailingSpaceOrDot),
        ("a/b./c", PathRefusal::TrailingSpaceOrDot),
        (".git.", PathRefusal::TrailingSpaceOrDot),
        ("com1.", PathRefusal::TrailingSpaceOrDot),
        ("nul ", PathRefusal::TrailingSpaceOrDot),
        ("con:", PathRefusal::ReservedCharacter),
        ("C:/x", PathRefusal::ReservedCharacter),
        ("file:stream", PathRefusal::ReservedCharacter),
        ("a<b", PathRefusal::ReservedCharacter),
        ("a>b", PathRefusal::ReservedCharacter),
        ("a\"b", PathRefusal::ReservedCharacter),
        ("a|b", PathRefusal::ReservedCharacter),
        ("a?b", PathRefusal::ReservedCharacter),
        ("a*b", PathRefusal::ReservedCharacter),
        ("src/*.rs", PathRefusal::ReservedCharacter),
    ];
    for (text, expected) in cases {
        assert_eq!(parse(text), Err(*expected), "{text:?}");
    }
}

#[test]
fn a_windows_device_name_is_refused_with_or_without_an_extension() {
    for text in [
        "AUX.txt",
        "aux",
        "Aux",
        "CON",
        "con.log",
        "PRN",
        "prn.x.y",
        "NUL",
        "NUL.tar.gz",
        "nul.",
        "CONIN$",
        "conin$.txt",
        "CONOUT$",
        "conout$.log",
        "COM1",
        "com1.txt",
        "COM5.d",
        "com9",
        "LPT1",
        "lpt1.txt",
        "Lpt9",
        "COM\u{b9}",
        "com\u{b2}.txt",
        "COM\u{b3}",
        "LPT\u{b9}",
        "lpt\u{b2}",
        "LPT\u{b3}.txt",
        "a/b/com1.txt",
        "src/NUL/x",
        "nul .txt",
        "aux  .txt",
    ] {
        let expected = if text.ends_with('.') {
            PathRefusal::TrailingSpaceOrDot
        } else {
            PathRefusal::DeviceName
        };
        assert_eq!(parse(text), Err(expected), "{text:?}");
    }
}

#[test]
fn a_name_that_only_resembles_a_device_or_a_reserved_folder_is_accepted() {
    for text in [
        "COM",
        "LPT",
        "CON1",
        "COM10",
        "COM\u{b9}\u{b9}",
        "NULL",
        "AUXILIARY",
        "PRNT",
        "COMX",
        ".gitx",
        "x.git",
        ".git2",
        "git",
    ] {
        assert!(parse(text).is_ok(), "{text:?}");
    }
}

#[test]
fn a_component_is_accepted_at_255_bytes_and_refused_at_256() {
    let limit = "a".repeat(MAX_COMPONENT_BYTES);
    assert_eq!(path(&limit).as_str(), limit);
    assert_eq!(
        path(&format!("x/{limit}")).components().last(),
        Some(limit.as_str())
    );
    let over = "a".repeat(MAX_COMPONENT_BYTES + 1);
    assert_eq!(parse(&over), Err(PathRefusal::ComponentTooLong));
    assert_eq!(
        parse(&format!("x/{over}/y")),
        Err(PathRefusal::ComponentTooLong)
    );
}

#[test]
fn a_component_is_measured_in_utf8_bytes_not_characters() {
    // 85 characters of 3 bytes each are 255 bytes; 86 are 258.
    let limit = "あ".repeat(85);
    assert_eq!(limit.len(), 255);
    assert!(parse(&limit).is_ok());
    let over = "あ".repeat(86);
    assert_eq!(parse(&over), Err(PathRefusal::ComponentTooLong));
}

#[test]
fn a_path_is_accepted_at_its_byte_limit_and_refused_one_byte_over() {
    let limit = path_of_bytes(MAX_PATH_BYTES);
    assert_eq!(limit.len(), MAX_PATH_BYTES);
    assert!(parse(&limit).is_ok());
    assert!(broker_accepts_everywhere(&limit));
    let over = path_of_bytes(MAX_PATH_BYTES + 1);
    assert_eq!(over.len(), MAX_PATH_BYTES + 1);
    assert_eq!(parse(&over), Err(PathRefusal::TooLong));
    // The broker refuses the same path under `pr/base/`, so the limit is its
    // own and not a stricter guess.
    assert!(RelativePath::new(&Path::new("pr/base").join(&over)).is_err());
}

#[test]
fn a_path_is_accepted_at_its_depth_limit_and_refused_one_over() {
    let limit = path_of_depth(MAX_COMPONENTS);
    assert_eq!(path(&limit).components().count(), MAX_COMPONENTS);
    assert!(broker_accepts_everywhere(&limit));
    let over = path_of_depth(MAX_COMPONENTS + 1);
    assert_eq!(parse(&over), Err(PathRefusal::TooDeep));
    assert!(RelativePath::new(&Path::new("pr/base").join(&over)).is_err());
    assert_eq!(parse(&path_of_depth(200)), Err(PathRefusal::TooDeep));
}

#[test]
fn the_limits_are_the_brokers_less_the_folder_a_path_is_stored_in() {
    assert_eq!(MAX_PATH_BYTES, 4096 - "pr/base/".len());
    assert_eq!(MAX_COMPONENTS, 32 - 2);
    assert_eq!("pr/head/".len(), "pr/base/".len());
    assert_eq!("fetched/".len(), "pr/base/".len());
}

#[test]
fn every_character_the_review_text_escapes_is_refused_in_a_path() {
    // The text a model reads shows these characters as `\u{XXXX}`. A path that
    // held one would be stored under its real name, shown under another, and
    // never match a draft that copies the shown one.
    let mut escaped = 0_u32;
    for code in 0..=0x10_FFFF_u32 {
        let Some(character) = char::from_u32(code) else {
            continue;
        };
        let refused = check_character(character).is_err();
        if is_display_escaped(character) {
            escaped += 1;
            assert!(
                refused,
                "U+{code:04X} is escaped in text and admitted in a path"
            );
        }
    }
    assert!(escaped > 60, "the sweep saw {escaped} escaped characters");
}

#[test]
fn a_path_that_is_admitted_is_shown_exactly_as_it_is_stored() {
    let text = "src/日本語/ünï-çóde/ ok.rs";
    let admitted = path(text);
    assert_eq!(
        crate::review::model::display_text(admitted.as_str(), 1024),
        text
    );
    // A refused one is shown with its escapes, which no draft can name.
    assert!(parse("a\u{200e}b").is_err());
    assert_eq!(
        crate::review::model::display_text("a\u{200e}b", 1024),
        "a\\u{200E}b"
    );
}

#[test]
fn a_refusal_names_a_rule_and_never_repeats_the_input() {
    let hostile = "secret-name-\u{202e}-text";
    let error = parse(hostile).expect_err("a bidirectional override is refused");
    assert_eq!(error, PathRefusal::BidiControl);
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("secret-name"), "{shown}");
    let all = [
        PathRefusal::Empty,
        PathRefusal::TooLong,
        PathRefusal::TooDeep,
        PathRefusal::ComponentTooLong,
        PathRefusal::LeadingSlash,
        PathRefusal::TrailingSlash,
        PathRefusal::EmptyComponent,
        PathRefusal::DotComponent,
        PathRefusal::Backslash,
        PathRefusal::ControlCharacter,
        PathRefusal::BidiControl,
        PathRefusal::ByteOrderMark,
        PathRefusal::LineSeparator,
        PathRefusal::ReservedName,
        PathRefusal::DeviceName,
        PathRefusal::TrailingSpaceOrDot,
        PathRefusal::ReservedCharacter,
        PathRefusal::BrokerRefused,
    ];
    let reasons: std::collections::HashSet<&str> =
        all.iter().map(|refusal| refusal.reason()).collect();
    assert_eq!(reasons.len(), all.len());
    for refusal in all {
        assert_eq!(refusal.to_string(), refusal.reason());
        assert!(!refusal.reason().is_empty());
    }
}

#[test]
fn the_accessors_give_the_text_its_components_and_the_native_path() {
    let value = path("src/日本語/main.rs");
    assert_eq!(value.as_str(), "src/日本語/main.rs");
    assert_eq!(
        value.components().collect::<Vec<_>>(),
        ["src", "日本語", "main.rs"]
    );
    let expected: PathBuf = ["src", "日本語", "main.rs"].iter().collect();
    assert_eq!(value.to_native(), expected);
    assert_eq!(path("one").components().collect::<Vec<_>>(), ["one"]);
    assert_eq!(path("one").to_native(), PathBuf::from("one"));
}

#[test]
fn every_accepted_path_is_one_the_broker_accepts_in_every_folder() {
    // A corpus of accepted and refused text: nothing the rules accept may be
    // something the broker refuses, so the two rules cannot disagree.
    let corpus = [
        "a",
        "a/b",
        "a b/c d",
        "x.y.z/.hidden",
        "~/x",
        "a%20b",
        "日本語",
        "..a",
        "a..b",
        "...",
        ".a",
        "a/.b/c",
        "-rf",
        "--help",
        "a\u{a0}b",
        "a\u{200b}b",
        "\u{feff}a",
    ];
    for text in corpus {
        if let Ok(accepted) = parse(text) {
            assert!(broker_accepts_everywhere(text), "{text:?}");
            assert_eq!(accepted.as_str(), text);
        }
    }
    assert!(parse("...").is_err(), "a name of dots ends with a dot");
    assert!(parse("a\u{a0}b").is_ok());
}

#[test]
fn claiming_a_path_twice_in_another_case_collides() {
    let mut claims = PathClaims::new();
    assert!(claims.claim(&path("A/b")));
    assert!(!claims.claim(&path("a/B")));
    assert!(!claims.claim(&path("A/b")));
    assert!(!claims.claim(&path("A/B")));
    assert_eq!(claims.len(), 1);
}

#[test]
fn distinct_paths_and_prefix_lookalikes_do_not_collide() {
    let mut claims = PathClaims::new();
    assert!(claims.is_empty());
    for text in ["a/b", "a/c", "b/b", "a/bc", "ab", "a/b2/c", "a.b", "a-b/b"] {
        assert!(claims.claim(&path(text)), "{text}");
    }
    assert_eq!(claims.len(), 8);
}

#[test]
fn a_file_cannot_also_be_a_folder_of_a_claimed_file() {
    let mut claims = PathClaims::new();
    assert!(claims.claim(&path("a/b/c")));
    assert!(!claims.claim(&path("a/b")), "a/b would also be a folder");
    assert!(!claims.claim(&path("A")), "a would also be a folder");
    assert!(claims.claim(&path("a/b2")));
    assert!(claims.claim(&path("a/b/d")));
}

#[test]
fn a_file_cannot_be_placed_below_a_claimed_file() {
    let mut claims = PathClaims::new();
    assert!(claims.claim(&path("a")));
    assert!(!claims.claim(&path("a/b")), "a would also be a folder");
    assert!(!claims.claim(&path("A/B/C")));
    assert!(claims.claim(&path("ab/c")));

    let mut deeper = PathClaims::new();
    assert!(deeper.claim(&path("x/y")));
    assert!(!deeper.claim(&path("X/Y/z/w")));
}

#[test]
fn a_refused_claim_leaves_the_tracker_unchanged() {
    let mut claims = PathClaims::new();
    assert!(claims.claim(&path("x/y")));
    // Refused, so `x` must not become a claimed file: `x/z` is still free.
    assert!(!claims.claim(&path("x")));
    assert_eq!(claims.len(), 1);
    assert!(claims.claim(&path("x/z")));
    // Refused, so `x/z/deep` must not become a claimed folder: `x/z` is the
    // claimed file, and `x/w` is still free.
    assert!(!claims.claim(&path("x/z/deep")));
    assert_eq!(claims.len(), 2);
    assert!(claims.claim(&path("x/w")));
    assert_eq!(claims.len(), 3);
}

#[test]
fn case_is_folded_with_each_characters_unicode_lowercase() {
    let mut claims = PathClaims::new();
    assert!(claims.claim(&path("Café/É.txt")));
    assert!(!claims.claim(&path("café/é.TXT")));
    // The Kelvin sign lowercases to the ASCII letter.
    assert!(claims.claim(&path("kelvin")));
    assert!(!claims.claim(&path("\u{212a}elvin")));
    // A capital dotted I lowercases to `i` and a combining dot.
    assert!(claims.claim(&path("\u{130}stanbul")));
    assert!(!claims.claim(&path("i\u{307}stanbul")));
}

#[test]
fn letters_that_share_an_uppercase_form_collide() {
    // A volume compares names through an uppercase table, so these pairs name
    // one entry although their lowercase forms differ.
    for (first, second) in [
        ("\u{b5}", "\u{3bc}"),                  // micro sign, Greek small mu
        ("\u{3c2}", "\u{3c3}"),                 // final sigma, medial sigma
        ("n\u{131}x", "nix"),                   // dotless i, i
        ("dir/\u{3c2}.txt", "DIR/\u{3a3}.TXT"), // mixed case and sigma
        ("\u{1c5}", "\u{1c6}"),                 // titlecase and lowercase DZ with caron
    ] {
        let mut claims = PathClaims::new();
        assert!(claims.claim(&path(first)), "{first:?}");
        assert!(!claims.claim(&path(second)), "{first:?} and {second:?}");
        assert_eq!(claims.len(), 1);
    }
}

#[test]
fn a_reserved_name_is_refused_after_the_same_fold() {
    for text in [
        ".git",
        ".GIT",
        ".Git",
        // The dotless i folds onto the i of `.git`.
        ".g\u{131}t",
        "src/.G\u{131}T/config",
        ".OMGCode",
        ".omgcode",
        ".OmgCode/x",
    ] {
        assert_eq!(parse(text), Err(PathRefusal::ReservedName), "{text:?}");
    }
}

#[test]
fn the_numbered_device_names_include_zero() {
    for text in ["COM0", "com0.txt", "LPT0", "lpt0", "a/Lpt0.log"] {
        assert_eq!(parse(text), Err(PathRefusal::DeviceName), "{text:?}");
    }
}

#[test]
fn the_tracker_does_not_equate_sharp_s_with_double_s() {
    // Documented limit: no full case folding and no normalization.
    let mut claims = PathClaims::new();
    assert!(claims.claim(&path("Straße")));
    assert!(claims.claim(&path("STRASSE")));
    assert!(claims.claim(&path("e\u{301}")), "decomposed é");
    assert!(claims.claim(&path("\u{e9}")), "precomposed é");
}

#[test]
fn trackers_are_independent_per_version_tree() {
    let mut base = PathClaims::new();
    let mut head = PathClaims::new();
    assert!(base.claim(&path("same/file")));
    assert!(head.claim(&path("same/file")));
    assert!(!base.claim(&path("SAME/FILE")));
    assert!(!head.claim(&path("SAME/FILE")));
}

#[test]
fn a_tracker_refuses_beyond_its_claim_limit() {
    let mut claims = PathClaims::new();
    for number in 0..MAX_CLAIMS {
        assert!(
            claims.claim(&path(&format!("dir/file{number}"))),
            "{number}"
        );
    }
    assert_eq!(claims.len(), MAX_CLAIMS);
    assert!(!claims.claim(&path("one/more")));
    assert!(!claims.claim(&path("dir/file0")));
    assert_eq!(claims.len(), MAX_CLAIMS);
}

use super::*;
use crate::review_host::ReviewHostKind;

fn secret(text: &str) -> Secret {
    Secret::new(text.as_bytes().to_vec()).expect("secret")
}

fn value_text(value: &HeaderValue) -> &str {
    value.to_str().expect("ASCII header value")
}

#[test]
fn a_bearer_kind_sends_authorization_bearer() {
    for kind in [
        ReviewHostKind::GitHub,
        ReviewHostKind::GitHubEnterprise,
        ReviewHostKind::BitbucketCloud,
        ReviewHostKind::BitbucketDataCenter,
    ] {
        let (name, value) =
            token_header(kind.token_scheme(), "", &secret("tok_123")).expect("header");
        assert_eq!(name, AUTHORIZATION, "{kind:?}");
        assert_eq!(value_text(&value), "Bearer tok_123", "{kind:?}");
        assert!(value.is_sensitive(), "{kind:?}");
    }
}

#[test]
fn a_gitlab_kind_sends_private_token() {
    for kind in [ReviewHostKind::GitLab, ReviewHostKind::GitLabSelfManaged] {
        let (name, value) =
            token_header(kind.token_scheme(), "", &secret("glpat-abc")).expect("header");
        assert_eq!(name.as_str(), "private-token", "{kind:?}");
        assert_eq!(value_text(&value), "glpat-abc", "{kind:?}");
        assert!(value.is_sensitive(), "{kind:?}");
    }
}

#[test]
fn an_azure_kind_sends_basic_with_an_empty_user_name() {
    // base64(":abc") is "OmFiYw==".
    for kind in [
        ReviewHostKind::AzureDevOps,
        ReviewHostKind::AzureDevOpsServer,
    ] {
        let (name, value) = token_header(kind.token_scheme(), "", &secret("abc")).expect("header");
        assert_eq!(name, AUTHORIZATION, "{kind:?}");
        assert_eq!(value_text(&value), "Basic OmFiYw==", "{kind:?}");
        assert!(value.is_sensitive(), "{kind:?}");
    }
}

#[test]
fn the_basic_encoding_covers_every_padding_length() {
    // ":" plus 1, 2, and 3 bytes gives inputs of 2, 3, and 4 bytes.
    for (token, encoded) in [("a", "OmE="), ("ab", "OmFi"), ("abc", "OmFiYw==")] {
        let (_, value) = token_header(
            ReviewHostKind::AzureDevOps.token_scheme(),
            "",
            &secret(token),
        )
        .expect("header");
        assert_eq!(value_text(&value), format!("Basic {encoded}"));
    }
}

#[test]
fn a_header_value_never_shows_in_debug_output() {
    for kind in ReviewHostKind::ALL {
        let (_, value) =
            token_header(kind.token_scheme(), "", &secret("SECRETTOKEN")).expect("header");
        assert!(value.is_sensitive(), "{kind:?}");
        let shown = format!("{value:?}");
        // An Azure header holds the base64 of the token, not the token, so
        // the check is against the exact text the header carries as well as
        // the token itself.
        let carried = value_text(&value);
        assert!(!shown.contains("SECRETTOKEN"), "{kind:?}: {shown}");
        assert!(!shown.contains(carried), "{kind:?}: {shown}");
        if let Some(encoded) = carried.strip_prefix("Basic ") {
            assert!(!shown.contains(encoded), "{kind:?}: {shown}");
        }
    }
}

#[test]
fn an_accepted_token_is_visible_ascii_without_a_space() {
    for text in [
        "a",
        "ghp_AbC123",
        "github_pat_11AAAA_bbbb",
        "ATATT3xFfGF0-_=",
        "~!@#$%^&*()",
    ] {
        assert_eq!(validate_review_token(&secret(text)), Ok(()), "{text}");
    }
    assert_eq!(
        validate_review_token(&Secret::new(vec![b'a'; MAX_TOKEN_BYTES]).expect("secret")),
        Ok(())
    );
}

#[test]
fn a_refused_token_gets_a_fixed_reason() {
    assert_eq!(
        validate_review_token(&Secret::new(vec![b'a'; MAX_TOKEN_BYTES + 1]).expect("secret")),
        Err(TokenRefusal::TooLong)
    );
    for bytes in [
        &b"has space"[..],
        b" leading",
        b"trailing ",
        b"line\nbreak",
        b"carriage\r",
        b"tab\tbed",
        b"nul\0byte",
        "caf\u{e9}".as_bytes(),
        b"del\x7f",
    ] {
        let token = Secret::new(bytes.to_vec()).expect("secret");
        assert_eq!(
            validate_review_token(&token),
            Err(TokenRefusal::InvalidCharacter),
            "{bytes:?}"
        );
    }
}

#[test]
fn no_refusal_reason_repeats_the_token() {
    for refusal in [
        TokenRefusal::Empty,
        TokenRefusal::TooLong,
        TokenRefusal::InvalidCharacter,
    ] {
        assert!(!refusal.reason().is_empty());
        assert_eq!(refusal.to_string(), refusal.reason());
    }
}

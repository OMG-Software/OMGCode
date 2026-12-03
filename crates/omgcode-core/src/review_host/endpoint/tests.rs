//! The endpoint rule per kind: what is accepted, what each derived address is,
//! and every way a base URL or an organization is refused.

use super::*;

const GHE: ReviewHostKind = ReviewHostKind::GitHubEnterprise;
const GITLAB: ReviewHostKind = ReviewHostKind::GitLabSelfManaged;
const AZURE: ReviewHostKind = ReviewHostKind::AzureDevOps;
const AZURE_SERVER: ReviewHostKind = ReviewHostKind::AzureDevOpsServer;
const DATA_CENTER: ReviewHostKind = ReviewHostKind::BitbucketDataCenter;

fn base(kind: ReviewHostKind, text: &str) -> ReviewHostEndpoint {
    ReviewHostEndpoint::new(kind, Some(text), None).expect("the base URL is accepted")
}

fn refused_base(kind: ReviewHostKind, text: &str) -> EndpointRefusal {
    ReviewHostEndpoint::new(kind, Some(text), None).expect_err("the base URL is refused")
}

// ---------------------------------------------------------------------------
// Derived addresses
// ---------------------------------------------------------------------------

#[test]
fn a_cloud_kind_has_a_fixed_rest_base_origin_and_web_root() {
    let cases = [
        (
            ReviewHostKind::GitHub,
            "https://api.github.com/",
            "https://api.github.com",
            vec!["https://github.com"],
        ),
        (
            ReviewHostKind::GitLab,
            "https://gitlab.com/api/v4",
            "https://gitlab.com",
            vec!["https://gitlab.com"],
        ),
        (
            ReviewHostKind::BitbucketCloud,
            "https://api.bitbucket.org/2.0",
            "https://api.bitbucket.org",
            vec!["https://bitbucket.org"],
        ),
    ];
    for (kind, rest, origin, roots) in cases {
        let endpoint = ReviewHostEndpoint::new(kind, None, None).expect("cloud kind");
        assert_eq!(endpoint.rest_base().as_str(), rest, "{kind:?}");
        assert_eq!(endpoint.rest_origin(), origin, "{kind:?}");
        assert_eq!(endpoint.web_roots(), roots.as_slice(), "{kind:?}");
        assert_eq!(endpoint.base_url(), None);
        assert_eq!(endpoint.organization(), None);
        assert_eq!(endpoint.kind(), kind);
    }
}

#[test]
fn azure_devops_services_derives_its_addresses_from_the_organization() {
    let endpoint = ReviewHostEndpoint::new(AZURE, None, Some("contoso")).expect("azure");
    assert_eq!(
        endpoint.rest_base().as_str(),
        "https://dev.azure.com/contoso"
    );
    assert_eq!(endpoint.rest_origin(), "https://dev.azure.com");
    assert_eq!(
        endpoint.web_roots(),
        [
            "https://dev.azure.com/contoso".to_owned(),
            "https://contoso.visualstudio.com".to_owned()
        ]
    );
    assert_eq!(endpoint.organization(), Some("contoso"));
}

#[test]
fn a_self_hosted_kind_appends_its_api_path_to_the_base_url() {
    let cases = [
        (
            GHE,
            "https://ghe.example.com",
            "https://ghe.example.com/api/v3",
        ),
        (
            GHE,
            "https://ghe.example.com/prefix",
            "https://ghe.example.com/prefix/api/v3",
        ),
        (
            GITLAB,
            "https://git.example.com",
            "https://git.example.com/api/v4",
        ),
        (
            GITLAB,
            "https://example.com/gitlab",
            "https://example.com/gitlab/api/v4",
        ),
        (
            AZURE_SERVER,
            "https://tfs.example.com/tfs/DefaultCollection",
            "https://tfs.example.com/tfs/DefaultCollection",
        ),
        (
            DATA_CENTER,
            "https://bb.example.com",
            "https://bb.example.com/rest/api/1.0",
        ),
        (
            DATA_CENTER,
            "https://example.com/bitbucket",
            "https://example.com/bitbucket/rest/api/1.0",
        ),
    ];
    for (kind, text, rest) in cases {
        let endpoint = base(kind, text);
        assert_eq!(endpoint.rest_base().as_str(), rest, "{kind:?} {text}");
        assert_eq!(endpoint.web_roots(), [text.to_owned()], "{kind:?} {text}");
        assert_eq!(endpoint.base_url(), Some(text));
    }
}

#[test]
fn the_rest_origin_is_scheme_host_and_port_only() {
    assert_eq!(
        base(GHE, "https://ghe.example.com:8443/prefix").rest_origin(),
        "https://ghe.example.com:8443"
    );
    assert_eq!(
        base(GITLAB, "https://git.example.com/a/b").rest_origin(),
        "https://git.example.com"
    );
}

#[test]
fn only_the_azure_kinds_carry_a_fixed_api_version() {
    for kind in ReviewHostKind::ALL {
        let endpoint = match kind {
            AZURE => ReviewHostEndpoint::new(kind, None, Some("org")),
            AZURE_SERVER => ReviewHostEndpoint::new(kind, Some("https://a.example.com/c"), None),
            other if other.is_self_hosted() => {
                ReviewHostEndpoint::new(other, Some("https://a.example.com"), None)
            }
            other => ReviewHostEndpoint::new(other, None, None),
        }
        .expect("endpoint");
        let expected = matches!(kind, AZURE | AZURE_SERVER).then_some(("api-version", "7.1"));
        assert_eq!(endpoint.fixed_query(), expected, "{kind:?}");
    }
}

// ---------------------------------------------------------------------------
// Normal form
// ---------------------------------------------------------------------------

#[test]
fn a_base_url_is_recorded_with_a_lower_case_host_and_no_default_port() {
    let cases = [
        ("HTTPS://GHE.Example.COM", "https://ghe.example.com"),
        ("https://ghe.example.com:443", "https://ghe.example.com"),
        (
            "https://ghe.example.com:8443",
            "https://ghe.example.com:8443",
        ),
        (
            "https://Ghe.Example.com/Prefix/Sub",
            "https://ghe.example.com/Prefix/Sub",
        ),
        ("https://ghe.example.com:443/p", "https://ghe.example.com/p"),
    ];
    for (typed, canonical) in cases {
        assert_eq!(base(GHE, typed).base_url(), Some(canonical), "{typed}");
    }
}

#[test]
fn internal_dns_suffixes_other_than_local_are_allowed_for_a_self_hosted_name() {
    // The address policy, not the name, is what keeps a host off loopback and
    // link-local space, and intranet servers commonly use these suffixes.
    for host in [
        "git.corp.internal",
        "git.office.lan",
        "git.home.arpa",
        "git.intra.example",
        "a.b",
        "xn--mnchen-3ya.example.com",
    ] {
        let text = format!("https://{host}");
        assert_eq!(base(GHE, &text).base_url(), Some(text.as_str()), "{host}");
    }
}

#[test]
fn a_path_prefix_may_have_eight_portable_segments() {
    let eight = "https://ghe.example.com/a/b/c/d/e/f/g/h";
    assert_eq!(base(GHE, eight).base_url(), Some(eight));
    assert_eq!(
        refused_base(GHE, "https://ghe.example.com/a/b/c/d/e/f/g/h/i"),
        EndpointRefusal::InvalidPath
    );
    let longest = format!("https://ghe.example.com/{}", "a".repeat(64));
    assert!(ReviewHostEndpoint::new(GHE, Some(&longest), None).is_ok());
    let too_long = format!("https://ghe.example.com/{}", "a".repeat(65));
    assert_eq!(refused_base(GHE, &too_long), EndpointRefusal::InvalidPath);
    assert!(ReviewHostEndpoint::new(GHE, Some("https://ghe.example.com/v1.2_x-y"), None).is_ok());
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

#[test]
fn a_base_url_that_breaks_a_rule_is_refused_with_that_reason() {
    let long = format!("https://ghe.example.com/{}", "a/".repeat(130));
    let cases: &[(&str, EndpointRefusal)] = &[
        ("", EndpointRefusal::Empty),
        (&long, EndpointRefusal::TooLong),
        // Scheme.
        ("http://ghe.example.com", EndpointRefusal::NotHttps),
        ("ftp://ghe.example.com", EndpointRefusal::NotHttps),
        ("ghe.example.com", EndpointRefusal::NotHttps),
        ("//ghe.example.com", EndpointRefusal::NotHttps),
        ("httpss://ghe.example.com", EndpointRefusal::NotHttps),
        // User information.
        (
            "https://user@ghe.example.com",
            EndpointRefusal::UserInformation,
        ),
        (
            "https://user:pw@ghe.example.com",
            EndpointRefusal::UserInformation,
        ),
        ("https://@ghe.example.com", EndpointRefusal::UserInformation),
        // Query and fragment.
        (
            "https://ghe.example.com?a=1",
            EndpointRefusal::QueryOrFragment,
        ),
        (
            "https://ghe.example.com/?a=1",
            EndpointRefusal::QueryOrFragment,
        ),
        (
            "https://ghe.example.com/a?",
            EndpointRefusal::QueryOrFragment,
        ),
        (
            "https://ghe.example.com#top",
            EndpointRefusal::QueryOrFragment,
        ),
        (
            "https://ghe.example.com/a#",
            EndpointRefusal::QueryOrFragment,
        ),
        // Trailing slash.
        ("https://ghe.example.com/", EndpointRefusal::TrailingSlash),
        ("https://ghe.example.com/a/", EndpointRefusal::TrailingSlash),
        // Path.
        ("https://ghe.example.com//a", EndpointRefusal::InvalidPath),
        ("https://ghe.example.com/a//b", EndpointRefusal::InvalidPath),
        ("https://ghe.example.com/.", EndpointRefusal::InvalidPath),
        ("https://ghe.example.com/./a", EndpointRefusal::InvalidPath),
        ("https://ghe.example.com/..", EndpointRefusal::InvalidPath),
        (
            "https://ghe.example.com/a/../b",
            EndpointRefusal::InvalidPath,
        ),
        (
            "https://ghe.example.com/a/b/..",
            EndpointRefusal::InvalidPath,
        ),
        ("https://ghe.example.com/a:b", EndpointRefusal::InvalidPath),
        ("https://ghe.example.com/a;b", EndpointRefusal::InvalidPath),
        ("https://ghe.example.com/a,b", EndpointRefusal::InvalidPath),
        ("https://ghe.example.com/a=b", EndpointRefusal::InvalidPath),
        ("https://ghe.example.com/a@b", EndpointRefusal::InvalidPath),
        ("https://ghe.example.com/~a", EndpointRefusal::InvalidPath),
        // Characters.
        (
            "https://ghe.example.com/a b",
            EndpointRefusal::InvalidCharacter,
        ),
        (
            " https://ghe.example.com",
            EndpointRefusal::InvalidCharacter,
        ),
        (
            "https://ghe.example.com ",
            EndpointRefusal::InvalidCharacter,
        ),
        (
            "https://ghe.example.com\n",
            EndpointRefusal::InvalidCharacter,
        ),
        (
            "https://ghe.example.com/a\tb",
            EndpointRefusal::InvalidCharacter,
        ),
        (
            "https://ghe.example.com/%2e%2e",
            EndpointRefusal::InvalidCharacter,
        ),
        (
            "https://ghe.example.com/a%2Fb",
            EndpointRefusal::InvalidCharacter,
        ),
        (
            "https://ghe.example.com\\a",
            EndpointRefusal::InvalidCharacter,
        ),
        (
            "https://ghe.example.com/\u{e9}",
            EndpointRefusal::InvalidCharacter,
        ),
        (
            "https://m\u{fc}nchen.example.com",
            EndpointRefusal::InvalidCharacter,
        ),
        // IP literals, in every notation the URL parser rewrites.
        ("https://10.0.0.1", EndpointRefusal::IpLiteral),
        ("https://203.0.113.9", EndpointRefusal::IpLiteral),
        ("https://[::1]", EndpointRefusal::IpLiteral),
        ("https://[2001:db8::1]:8443", EndpointRefusal::IpLiteral),
        ("https://127.1", EndpointRefusal::IpLiteral),
        ("https://2130706433", EndpointRefusal::IpLiteral),
        ("https://1.2.3.4.5", EndpointRefusal::IpLiteral),
        ("https://0x7f.1", EndpointRefusal::IpLiteral),
        // A hexadecimal last label makes the parser read an IPv4 address even
        // though every label passes the DNS character check.
        ("https://192.168.0.0x1", EndpointRefusal::IpLiteral),
        // The parser refuses a name that ends in a number but is no address.
        ("https://ghe.0x7f.0x1", EndpointRefusal::InvalidHost),
        // Local names.
        ("https://localhost", EndpointRefusal::LocalName),
        ("https://LOCALHOST:8443", EndpointRefusal::LocalName),
        ("https://git", EndpointRefusal::LocalName),
        ("https://a.localhost", EndpointRefusal::LocalName),
        ("https://printer.local", EndpointRefusal::LocalName),
        ("https://git.example.LOCAL", EndpointRefusal::LocalName),
        // Host syntax.
        ("https://", EndpointRefusal::InvalidHost),
        ("https://:8443", EndpointRefusal::InvalidHost),
        ("https://-a.example.com", EndpointRefusal::InvalidHost),
    ];
    for &(text, refusal) in cases {
        assert_eq!(refused_base(GHE, text), refusal, "{text:?}");
    }
}

#[test]
fn more_host_syntax_errors_are_refused() {
    // A host over 253 bytes cannot be typed within the 256-byte base URL
    // limit, so the label length is the reachable DNS bound.
    let long_label = format!("https://{}.example.com", "a".repeat(64));
    let cases = [
        "https://a-.example.com",
        "https://a..example.com",
        "https://.example.com",
        "https://a.example.com.",
        "https://a_b.example.com",
        "https://a!b.example.com",
        "https://a*.example.com",
        long_label.as_str(),
    ];
    for text in cases {
        assert_eq!(
            refused_base(GHE, text),
            EndpointRefusal::InvalidHost,
            "{text:?}"
        );
    }
    let longest_label = format!("https://{}.example.com", "a".repeat(63));
    assert!(ReviewHostEndpoint::new(GHE, Some(&longest_label), None).is_ok());
}

#[test]
fn a_port_outside_one_to_65535_is_refused() {
    for port in [
        "0", "65536", "99999", "123456", "abc", "", "-1", "+1", "8 0",
    ] {
        let text = format!("https://ghe.example.com:{port}");
        let refusal = refused_base(GHE, &text);
        let expected = if port == "8 0" {
            EndpointRefusal::InvalidCharacter
        } else {
            EndpointRefusal::InvalidPort
        };
        assert_eq!(refusal, expected, "{port:?}");
    }
    assert!(ReviewHostEndpoint::new(GHE, Some("https://ghe.example.com:1"), None).is_ok());
    assert!(ReviewHostEndpoint::new(GHE, Some("https://ghe.example.com:65535"), None).is_ok());
}

#[test]
fn an_azure_devops_server_base_url_must_end_with_the_collection() {
    assert_eq!(
        refused_base(AZURE_SERVER, "https://tfs.example.com"),
        EndpointRefusal::CollectionRequired
    );
    assert!(
        ReviewHostEndpoint::new(
            AZURE_SERVER,
            Some("https://tfs.example.com/Collection"),
            None
        )
        .is_ok()
    );
    // The other self-hosted kinds do not need a path.
    for kind in [GHE, GITLAB, DATA_CENTER] {
        assert!(ReviewHostEndpoint::new(kind, Some("https://a.example.com"), None).is_ok());
    }
}

#[test]
fn an_organization_is_lower_cased_and_checked() {
    let endpoint = ReviewHostEndpoint::new(AZURE, None, Some("Contoso-Dev1")).expect("org");
    assert_eq!(endpoint.organization(), Some("contoso-dev1"));
    assert_eq!(
        endpoint.rest_base().as_str(),
        "https://dev.azure.com/contoso-dev1"
    );
    let longest = "a".repeat(MAX_ORGANIZATION_BYTES);
    assert!(ReviewHostEndpoint::new(AZURE, None, Some(&longest)).is_ok());
    for ok in ["a", "7", "a-b", "0-0", "my-org-1"] {
        assert!(
            ReviewHostEndpoint::new(AZURE, None, Some(ok)).is_ok(),
            "{ok}"
        );
    }
    let too_long = "a".repeat(MAX_ORGANIZATION_BYTES + 1);
    for bad in [
        "-org",
        "org-",
        "-",
        "my_org",
        "my org",
        "my.org",
        "my/org",
        "org\n",
        "caf\u{e9}",
        "a%2fb",
        too_long.as_str(),
    ] {
        assert_eq!(
            ReviewHostEndpoint::new(AZURE, None, Some(bad)).expect_err(bad),
            EndpointRefusal::InvalidOrganization,
            "{bad:?}"
        );
    }
    assert_eq!(
        ReviewHostEndpoint::new(AZURE, None, Some("")).expect_err("empty"),
        EndpointRefusal::Empty
    );
}

#[test]
fn each_kind_refuses_the_arguments_that_are_not_its_own() {
    for kind in ReviewHostKind::ALL {
        let endpoint = ReviewHostEndpoint::new(kind, Some("https://a.example.com/c"), Some("org"));
        let expected = if kind.takes_organization() {
            EndpointRefusal::BaseUrlNotAllowed
        } else if kind.is_self_hosted() {
            EndpointRefusal::OrganizationNotAllowed
        } else {
            EndpointRefusal::BaseUrlNotAllowed
        };
        assert_eq!(endpoint.expect_err("both"), expected, "{kind:?}");
    }
    for kind in [
        ReviewHostKind::GitHub,
        ReviewHostKind::GitLab,
        ReviewHostKind::BitbucketCloud,
    ] {
        assert_eq!(
            ReviewHostEndpoint::new(kind, Some("https://a.example.com"), None).expect_err("base"),
            EndpointRefusal::BaseUrlNotAllowed,
            "{kind:?}"
        );
        assert_eq!(
            ReviewHostEndpoint::new(kind, None, Some("org")).expect_err("organization"),
            EndpointRefusal::OrganizationNotAllowed,
            "{kind:?}"
        );
    }
    assert_eq!(
        ReviewHostEndpoint::new(AZURE, None, None).expect_err("no organization"),
        EndpointRefusal::OrganizationRequired
    );
    for kind in [GHE, GITLAB, AZURE_SERVER, DATA_CENTER] {
        assert_eq!(
            ReviewHostEndpoint::new(kind, None, None).expect_err("no base"),
            EndpointRefusal::BaseUrlRequired,
            "{kind:?}"
        );
    }
}

#[test]
fn a_refusal_names_a_rule_and_never_repeats_the_input() {
    let secretive = "https://user:hunter2@ghe.example.com";
    let refusal = refused_base(GHE, secretive);
    assert!(!refusal.to_string().contains("hunter2"));
    assert_eq!(refusal.to_string(), refusal.reason());
    assert!(!format!("{refusal:?}").contains("hunter2"));
}

// ---------------------------------------------------------------------------
// Replay and identity
// ---------------------------------------------------------------------------

#[test]
fn a_journal_record_must_already_be_in_normal_form() {
    assert!(ReviewHostEndpoint::from_record(GHE, Some("https://ghe.example.com/p"), None).is_ok());
    assert!(ReviewHostEndpoint::from_record(AZURE, None, Some("contoso")).is_ok());
    assert!(ReviewHostEndpoint::from_record(ReviewHostKind::GitHub, None, None).is_ok());
    for (kind, base_url, organization) in [
        (GHE, Some("HTTPS://ghe.example.com"), None),
        (GHE, Some("https://GHE.example.com"), None),
        (GHE, Some("https://ghe.example.com:443"), None),
        (AZURE, None, Some("Contoso")),
    ] {
        assert_eq!(
            ReviewHostEndpoint::from_record(kind, base_url, organization)
                .expect_err("not canonical"),
            EndpointRefusal::InvalidCharacter,
            "{base_url:?} {organization:?}"
        );
        assert!(ReviewHostEndpoint::new(kind, base_url, organization).is_ok());
    }
}

#[test]
fn a_journal_record_that_the_command_would_refuse_is_refused() {
    for (kind, base_url, organization) in [
        (GHE, Some("http://ghe.example.com"), None),
        (GHE, Some("https://10.0.0.1"), None),
        (GHE, Some("https://localhost"), None),
        (GHE, None, None),
        (GHE, Some("https://ghe.example.com"), Some("org")),
        (
            ReviewHostKind::GitHub,
            Some("https://ghe.example.com"),
            None,
        ),
        (AZURE, None, None),
        (AZURE_SERVER, Some("https://tfs.example.com"), None),
    ] {
        assert!(
            ReviewHostEndpoint::from_record(kind, base_url, organization).is_err(),
            "{kind:?} {base_url:?} {organization:?}"
        );
    }
}

#[test]
fn two_endpoints_are_equal_when_kind_base_and_organization_match() {
    assert_eq!(
        base(GHE, "https://GHE.example.com"),
        base(GHE, "https://ghe.example.com")
    );
    assert_ne!(
        base(GHE, "https://ghe.example.com"),
        base(GHE, "https://ghe.example.com/p")
    );
    assert_ne!(
        base(GHE, "https://a.example.com"),
        base(DATA_CENTER, "https://a.example.com")
    );
    let org = |name| ReviewHostEndpoint::new(AZURE, None, Some(name)).expect("org");
    assert_eq!(org("Contoso"), org("contoso"));
    assert_ne!(org("contoso"), org("fabrikam"));
    let github = || ReviewHostEndpoint::new(ReviewHostKind::GitHub, None, None).expect("github");
    assert_eq!(github(), github());
}

#[test]
fn a_description_names_the_kind_and_what_tells_the_host_apart() {
    assert_eq!(
        ReviewHostEndpoint::new(ReviewHostKind::GitHub, None, None)
            .expect("github")
            .describe(),
        "GitHub"
    );
    assert_eq!(
        base(GHE, "https://ghe.example.com/p").describe(),
        "GitHub Enterprise Server at https://ghe.example.com/p"
    );
    assert_eq!(
        ReviewHostEndpoint::new(AZURE, None, Some("contoso"))
            .expect("azure")
            .describe(),
        "Azure DevOps Services organization contoso"
    );
}

// ---------------------------------------------------------------------------
// Host names
// ---------------------------------------------------------------------------

#[test]
fn a_host_name_is_one_to_thirty_two_lower_case_characters() {
    let longest = "a".repeat(32);
    for ok in ["a", "0", "work", "my-host", "9-lives", longest.as_str()] {
        assert!(valid_review_host_name(ok), "{ok}");
    }
    let too_long = "a".repeat(33);
    for bad in [
        "",
        "-a",
        "A",
        "My-Host",
        "a_b",
        "a b",
        "a.b",
        "caf\u{e9}",
        "a\n",
        too_long.as_str(),
    ] {
        assert!(!valid_review_host_name(bad), "{bad:?}");
    }
}

//! Tests of pull request URL matching and parsing.

use super::*;

fn endpoint(
    kind: ReviewHostKind,
    base_url: Option<&str>,
    organization: Option<&str>,
) -> ReviewHostEndpoint {
    ReviewHostEndpoint::new(kind, base_url, organization).expect("the endpoint is valid")
}

fn host<'a>(number: u128, endpoint: &'a ReviewHostEndpoint) -> UrlHost<'a> {
    UrlHost {
        id: Uuid::from_u128(number),
        name: "host",
        kind: endpoint.kind(),
        endpoint,
    }
}

fn id(number: u128) -> Uuid {
    Uuid::from_u128(number)
}

/// Parse `text` against one host.
fn parse_one(
    endpoint: &ReviewHostEndpoint,
    text: &str,
) -> Result<ParsedPullRequestUrl, UrlRefusal> {
    parse_pull_request_url(text, &[host(1, endpoint)])
}

fn github_ref(owner: &str, repo: &str, number: u64) -> PullRequestRef {
    PullRequestRef::GitHub {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        number,
    }
}

fn github() -> ReviewHostEndpoint {
    endpoint(ReviewHostKind::GitHub, None, None)
}

fn gitlab() -> ReviewHostEndpoint {
    endpoint(ReviewHostKind::GitLab, None, None)
}

#[test]
fn a_github_address_gives_owner_repository_and_number() {
    let github = github();
    let parsed = parse_one(&github, "https://github.com/octo/repo/pull/42").expect("parsed");
    assert_eq!(parsed.host_id, id(1));
    assert_eq!(parsed.pull_request, github_ref("octo", "repo", 42));
}

#[test]
fn github_enterprise_takes_the_same_form_under_its_base_url() {
    let enterprise = endpoint(
        ReviewHostKind::GitHubEnterprise,
        Some("https://git.example.com"),
        None,
    );
    let parsed =
        parse_one(&enterprise, "https://git.example.com/octo/repo/pull/7").expect("parsed");
    assert_eq!(parsed.pull_request, github_ref("octo", "repo", 7));
}

#[test]
fn one_trailing_view_segment_slash_or_fragment_is_ignored() {
    let github = github();
    for suffix in [
        "",
        "/",
        "/files",
        "/commits",
        "/diffs",
        "/overview",
        "/diff",
        "/files/",
        "#discussion_r123",
        "/files#diff-abc",
        "#",
        "#a?b=c",
        "#a/b/../c",
        // Nothing after the fragment's first `#` is looked at: not a
        // backslash, a space, a non-ASCII character, or a second `#`.
        "#a\\b",
        "#a b",
        "#caf\u{e9}",
        "#a#b",
    ] {
        let text = format!("https://github.com/octo/repo/pull/42{suffix}");
        let parsed = parse_one(&github, &text).unwrap_or_else(|error| panic!("{text}: {error}"));
        assert_eq!(
            parsed.pull_request,
            github_ref("octo", "repo", 42),
            "{text}"
        );
    }
}

#[test]
fn any_other_trailing_segment_is_refused() {
    let github = github();
    for suffix in [
        "/checks",
        "/files/extra",
        "/files/files",
        "/commits/abc123",
        "/FILES",
        "//",
        "//files",
        "/files//",
    ] {
        let text = format!("https://github.com/octo/repo/pull/42{suffix}");
        assert_eq!(
            parse_one(&github, &text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }
}

#[test]
fn a_query_is_refused() {
    let github = github();
    for text in [
        "https://github.com/octo/repo/pull/42?diff=split",
        "https://github.com/octo/repo/pull/42/files?w=1",
        "https://github.com/octo/repo/pull/42?",
        "https://github.com/octo/repo/pull/42?#fragment",
        "https://github.com?/octo/repo/pull/42",
    ] {
        assert_eq!(
            parse_one(&github, text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }
}

#[test]
fn only_https_without_user_information_is_accepted() {
    let github = github();
    for text in [
        "http://github.com/octo/repo/pull/42",
        "ftp://github.com/octo/repo/pull/42",
        "github.com/octo/repo/pull/42",
        "//github.com/octo/repo/pull/42",
        "https:/github.com/octo/repo/pull/42",
        "https://user@github.com/octo/repo/pull/42",
        "https://user:secret@github.com/octo/repo/pull/42",
        "https://github.com@evil.example/octo/repo/pull/42",
        "https://evil.example@github.com/octo/repo/pull/42",
        "https://[::1]/octo/repo/pull/42",
        "https://",
        "https:///octo/repo/pull/42",
        "",
    ] {
        assert_eq!(
            parse_one(&github, text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }
}

#[test]
fn the_scheme_and_host_are_compared_ignoring_case() {
    let github = github();
    for text in [
        "HTTPS://github.com/octo/repo/pull/42",
        "https://GitHub.COM/octo/repo/pull/42",
        "Https://GITHUB.com/octo/repo/pull/42",
    ] {
        let parsed = parse_one(&github, text).expect(text);
        assert_eq!(parsed.pull_request, github_ref("octo", "repo", 42));
    }
    // The path is not folded: a literal segment and a name keep their case.
    assert_eq!(
        parse_one(&github, "https://github.com/octo/repo/Pull/42"),
        Err(UrlRefusal::Unrecognised)
    );
    let parsed = parse_one(&github, "https://github.com/Octo/Repo/pull/42").expect("parsed");
    assert_eq!(parsed.pull_request, github_ref("Octo", "Repo", 42));
}

#[test]
fn an_explicit_default_port_equals_none_and_another_port_is_a_different_origin() {
    let github = github();
    let parsed = parse_one(&github, "https://github.com:443/octo/repo/pull/42").expect("parsed");
    assert_eq!(parsed.pull_request, github_ref("octo", "repo", 42));
    for text in [
        "https://github.com:8443/octo/repo/pull/42",
        "https://github.com:/octo/repo/pull/42",
        "https://github.com:0/octo/repo/pull/42",
        "https://github.com:99999/octo/repo/pull/42",
        "https://github.com:44a/octo/repo/pull/42",
    ] {
        assert_eq!(
            parse_one(&github, text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }

    let ported = endpoint(
        ReviewHostKind::GitHubEnterprise,
        Some("https://git.example.com:8443"),
        None,
    );
    assert!(parse_one(&ported, "https://git.example.com:8443/o/r/pull/1").is_ok());
    assert!(parse_one(&ported, "https://GIT.example.com:8443/o/r/pull/1").is_ok());
    assert_eq!(
        parse_one(&ported, "https://git.example.com/o/r/pull/1"),
        Err(UrlRefusal::Unrecognised)
    );
    assert_eq!(
        parse_one(&ported, "https://git.example.com:443/o/r/pull/1"),
        Err(UrlRefusal::Unrecognised)
    );
}

#[test]
fn a_host_that_is_not_registered_or_no_host_at_all_is_unrecognised() {
    let github = github();
    assert_eq!(
        parse_one(&github, "https://gitlab.com/octo/repo/pull/42"),
        Err(UrlRefusal::Unrecognised)
    );
    assert_eq!(
        parse_one(&github, "https://github.com.evil.example/octo/repo/pull/42"),
        Err(UrlRefusal::Unrecognised)
    );
    assert_eq!(
        parse_one(&github, "https://api.github.com/octo/repo/pull/42"),
        Err(UrlRefusal::Unrecognised)
    );
    assert_eq!(
        parse_pull_request_url("https://github.com/octo/repo/pull/42", &[]),
        Err(UrlRefusal::Unrecognised)
    );
}

#[test]
fn a_number_is_one_to_ten_digits_without_sign_exponent_or_leading_zero() {
    let github = github();
    for number in ["1", "9", "10", "42", "1000000", "9999999999"] {
        let text = format!("https://github.com/o/r/pull/{number}");
        let parsed = parse_one(&github, &text).expect(&text);
        assert_eq!(
            parsed.pull_request,
            github_ref("o", "r", number.parse().expect("digits")),
            "{text}"
        );
    }
    for number in [
        "0",
        "00",
        "01",
        "007",
        "+1",
        "-1",
        "1e3",
        "1.0",
        "0x1",
        "1 ",
        "1a",
        "a1",
        "12345678901",
        "99999999999999999999999",
        "%2B1",
        "%30",
        "",
    ] {
        let text = format!("https://github.com/o/r/pull/{number}");
        assert_eq!(
            parse_one(&github, &text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }
    // A percent-encoded digit is decoded once and is then a plain digit.
    assert_eq!(
        parse_one(&github, "https://github.com/o/r/pull/%31%32")
            .expect("decoded")
            .pull_request,
        github_ref("o", "r", 12)
    );
}

#[test]
fn names_are_percent_decoded_exactly_once() {
    let github = github();
    let parsed = parse_one(&github, "https://github.com/oc%74o/re%70o/pull/3").expect("parsed");
    assert_eq!(parsed.pull_request, github_ref("octo", "repo", 3));
    let parsed = parse_one(
        &github,
        "https://github.com/%E6%97%A5%E6%9C%AC/r%C3%A9po/pull/3",
    )
    .expect("utf8");
    assert_eq!(parsed.pull_request, github_ref("日本", "répo", 3));
    // `%2541` is `%25` then `41`: decoded once it is the text `%41`.
    let parsed = parse_one(&github, "https://github.com/a%2541/r/pull/3").expect("once");
    assert_eq!(parsed.pull_request, github_ref("a%41", "r", 3));
    let parsed = parse_one(&github, "https://github.com/a%20b/r/pull/3").expect("space");
    assert_eq!(parsed.pull_request, github_ref("a b", "r", 3));
    let parsed = parse_one(&github, "https://github.com/a%2eb/r/pull/3").expect("dot");
    assert_eq!(parsed.pull_request, github_ref("a.b", "r", 3));
}

#[test]
fn a_decoded_segment_with_a_separator_control_or_dot_form_is_refused() {
    let github = github();
    for owner in [
        "a%2Fb",
        "a%2fb",
        "a%5Cb",
        "a%5cb",
        "a%00b",
        "a%0Ab",
        "a%0D",
        "a%09b",
        "a%7Fb",
        "a%C2%85b",
        "a%E2%80%AEb",
        "a%E2%81%A6b",
        "a%E2%80%A8b",
        "%2e%2e",
        "%2E%2E",
        "%2e",
        "..",
        ".",
        "a%zzb",
        "a%4",
        "a%",
        "a%%41",
        "%ff",
        "a%C3",
        "a%C0%AFb",
    ] {
        let text = format!("https://github.com/{owner}/r/pull/3");
        assert_eq!(
            parse_one(&github, &text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }
    for text in [
        "https://github.com/o/../r/pull/3",
        "https://github.com/./o/r/pull/3",
        "https://github.com//o/r/pull/3",
        "https://github.com/o//r/pull/3",
        "https://github.com/o\\r/pull/3",
        "https://github.com/o r/pull/3",
        "https://github.com/o\tr/pull/3",
        "https://github.com/o\n/r/pull/3",
        "https://github.com/ö/r/pull/3",
        " https://github.com/o/r/pull/3",
        "https://github.com/o/r/pull/3 ",
        "https://github.com/o/r/pull/3\n",
    ] {
        assert_eq!(
            parse_one(&github, text),
            Err(UrlRefusal::Unrecognised),
            "{text:?}"
        );
    }
}

#[test]
fn a_segment_is_bounded_at_255_bytes_and_the_address_at_2048() {
    let github = github();
    let limit = "a".repeat(MAX_SEGMENT_BYTES);
    let parsed =
        parse_one(&github, &format!("https://github.com/{limit}/r/pull/3")).expect("limit");
    assert_eq!(parsed.pull_request, github_ref(&limit, "r", 3));
    let over = "a".repeat(MAX_SEGMENT_BYTES + 1);
    assert_eq!(
        parse_one(&github, &format!("https://github.com/{over}/r/pull/3")),
        Err(UrlRefusal::Unrecognised)
    );
    // The bound is on the decoded bytes: 128 escaped two-byte characters.
    let decoded_over = "%C3%A9".repeat(128);
    assert_eq!(
        parse_one(
            &github,
            &format!("https://github.com/{decoded_over}/r/pull/3")
        ),
        Err(UrlRefusal::Unrecognised)
    );
    let decoded_limit = "%C3%A9".repeat(127);
    assert!(
        parse_one(
            &github,
            &format!("https://github.com/{decoded_limit}/r/pull/3")
        )
        .is_ok()
    );

    // The fragment counts toward the address length but is not parsed.
    let base = "https://github.com/octo/repo/pull/42#";
    let at_limit = format!("{base}{}", "f".repeat(MAX_URL_BYTES - base.len()));
    assert_eq!(at_limit.len(), MAX_URL_BYTES);
    assert!(parse_one(&github, &at_limit).is_ok());
    let over = format!("{at_limit}f");
    assert_eq!(parse_one(&github, &over), Err(UrlRefusal::Unrecognised));
}

#[test]
fn a_gitlab_address_gives_the_project_path_and_iid() {
    let gitlab = gitlab();
    let parsed = parse_one(
        &gitlab,
        "https://gitlab.com/group/project/-/merge_requests/7",
    )
    .expect("parsed");
    assert_eq!(
        parsed.pull_request,
        PullRequestRef::GitLab {
            project_path: "group/project".to_owned(),
            iid: 7
        }
    );
    for suffix in ["/diffs", "/commits", "/overview", "/", "/diffs#note_1"] {
        let text = format!("https://gitlab.com/group/project/-/merge_requests/7{suffix}");
        assert!(parse_one(&gitlab, &text).is_ok(), "{text}");
    }
    assert_eq!(
        parse_one(
            &gitlab,
            "https://gitlab.com/group/project/-/merge_requests/7/pipelines"
        ),
        Err(UrlRefusal::Unrecognised)
    );
}

#[test]
fn nested_gitlab_subgroups_form_one_project_path() {
    let gitlab = gitlab();
    let parsed = parse_one(
        &gitlab,
        "https://gitlab.com/group/sub1/sub2/project/-/merge_requests/12/diffs",
    )
    .expect("parsed");
    assert_eq!(
        parsed.pull_request,
        PullRequestRef::GitLab {
            project_path: "group/sub1/sub2/project".to_owned(),
            iid: 12
        }
    );
    let parsed = parse_one(
        &gitlab,
        "https://gitlab.com/gr%C3%BCppe/pro%20ject/-/merge_requests/1",
    )
    .expect("encoded");
    assert_eq!(
        parsed.pull_request,
        PullRequestRef::GitLab {
            project_path: "grüppe/pro ject".to_owned(),
            iid: 1
        }
    );
}

#[test]
fn a_gitlab_project_path_needs_two_to_twenty_segments_within_1024_bytes() {
    let gitlab = gitlab();
    for text in [
        "https://gitlab.com/project/-/merge_requests/7",
        "https://gitlab.com/-/merge_requests/7",
        "https://gitlab.com/g/p/-/issues/7",
        "https://gitlab.com/g/p/-/merge_requests",
        "https://gitlab.com/g/p/merge_requests/7",
        "https://gitlab.com/g/p/-/-/merge_requests/7",
        "https://gitlab.com/g/p/-/merge_requests/7/diffs/extra",
        "https://gitlab.com/g/p/-/Merge_Requests/7",
    ] {
        assert_eq!(
            parse_one(&gitlab, text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }

    let twenty = vec!["s"; MAX_PROJECT_SEGMENTS].join("/");
    let text = format!("https://gitlab.com/{twenty}/-/merge_requests/7");
    let parsed = parse_one(&gitlab, &text).expect("twenty segments");
    assert_eq!(
        parsed.pull_request,
        PullRequestRef::GitLab {
            project_path: twenty,
            iid: 7
        }
    );
    let twenty_one = vec!["s"; MAX_PROJECT_SEGMENTS + 1].join("/");
    let text = format!("https://gitlab.com/{twenty_one}/-/merge_requests/7");
    assert_eq!(parse_one(&gitlab, &text), Err(UrlRefusal::Unrecognised));

    // Segments of 255, 255, 255, 127 and 128 bytes join to 1,024 bytes.
    let long = |length: usize| "a".repeat(length);
    let segments = [long(255), long(255), long(255), long(127), long(128)];
    let joined = segments.join("/");
    assert_eq!(joined.len(), MAX_PROJECT_PATH_BYTES);
    let text = format!("https://gitlab.com/{joined}/-/merge_requests/7");
    assert!(parse_one(&gitlab, &text).is_ok());
    let segments = [long(255), long(255), long(255), long(127), long(129)];
    let text = format!(
        "https://gitlab.com/{}/-/merge_requests/7",
        segments.join("/")
    );
    assert_eq!(parse_one(&gitlab, &text), Err(UrlRefusal::Unrecognised));
}

#[test]
fn a_self_managed_host_with_a_path_prefix_matches_only_under_the_prefix() {
    let gitlab = endpoint(
        ReviewHostKind::GitLabSelfManaged,
        Some("https://git.example.com/gitlab"),
        None,
    );
    let parsed = parse_one(
        &gitlab,
        "https://git.example.com/gitlab/g/p/-/merge_requests/3",
    )
    .expect("ok");
    assert_eq!(
        parsed.pull_request,
        PullRequestRef::GitLab {
            project_path: "g/p".to_owned(),
            iid: 3
        }
    );
    for text in [
        "https://git.example.com/g/p/-/merge_requests/3",
        "https://git.example.com/gitlabs/g/p/-/merge_requests/3",
        "https://git.example.com/GitLab/g/p/-/merge_requests/3",
        "https://git.example.com/gitlab",
        "https://git.example.com/gitlab/-/merge_requests/3",
        "https://git.example.com:8443/gitlab/g/p/-/merge_requests/3",
    ] {
        assert_eq!(
            parse_one(&gitlab, text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }
    // The prefix may be percent-encoded: it is compared after decoding.
    assert!(
        parse_one(
            &gitlab,
            "https://git.example.com/gitla%62/g/p/-/merge_requests/3"
        )
        .is_ok()
    );

    let enterprise = endpoint(
        ReviewHostKind::GitHubEnterprise,
        Some("https://git.example.com/gitlab"),
        None,
    );
    let parsed = parse_one(
        &enterprise,
        "https://git.example.com/gitlab/octo/repo/pull/9",
    )
    .expect("enterprise");
    assert_eq!(parsed.pull_request, github_ref("octo", "repo", 9));
}

#[test]
fn the_host_with_the_longest_origin_path_prefix_wins() {
    let enterprise = endpoint(
        ReviewHostKind::GitHubEnterprise,
        Some("https://git.example.com"),
        None,
    );
    let gitlab = endpoint(
        ReviewHostKind::GitLabSelfManaged,
        Some("https://git.example.com/gitlab"),
        None,
    );
    let hosts = [host(1, &enterprise), host(2, &gitlab)];
    let parsed = parse_pull_request_url(
        "https://git.example.com/gitlab/g/p/-/merge_requests/3",
        &hosts,
    )
    .expect("gitlab");
    assert_eq!(parsed.host_id, id(2));
    assert!(matches!(parsed.pull_request, PullRequestRef::GitLab { .. }));
    let parsed =
        parse_pull_request_url("https://git.example.com/octo/repo/pull/5", &hosts).expect("github");
    assert_eq!(parsed.host_id, id(1));
    // The order of the list does not matter.
    let reversed = [host(2, &gitlab), host(1, &enterprise)];
    let parsed = parse_pull_request_url(
        "https://git.example.com/gitlab/g/p/-/merge_requests/3",
        &reversed,
    )
    .expect("gitlab");
    assert_eq!(parsed.host_id, id(2));
    // The longer origin wins even when the address is not its form.
    assert_eq!(
        parse_pull_request_url("https://git.example.com/gitlab/octo/pull/5", &hosts),
        Err(UrlRefusal::Unrecognised)
    );
}

#[test]
fn two_different_hosts_with_the_same_longest_origin_are_ambiguous() {
    let enterprise = endpoint(
        ReviewHostKind::GitHubEnterprise,
        Some("https://git.example.com"),
        None,
    );
    let bitbucket = endpoint(
        ReviewHostKind::BitbucketDataCenter,
        Some("https://git.example.com"),
        None,
    );
    let hosts = [host(1, &enterprise), host(2, &bitbucket)];
    assert_eq!(
        parse_pull_request_url("https://git.example.com/octo/repo/pull/5", &hosts),
        Err(UrlRefusal::Ambiguous)
    );
    // An address outside that origin is not ambiguous.
    assert_eq!(
        parse_pull_request_url("https://other.example.com/octo/repo/pull/5", &hosts),
        Err(UrlRefusal::Unrecognised)
    );
    // Two records of the same endpoint with different identifiers tie too.
    let duplicates = [host(1, &enterprise), host(3, &enterprise)];
    assert_eq!(
        parse_pull_request_url("https://git.example.com/octo/repo/pull/5", &duplicates),
        Err(UrlRefusal::Ambiguous)
    );
    // A host listed twice under one identifier is one host.
    let same = [host(1, &enterprise), host(1, &enterprise)];
    let parsed = parse_pull_request_url("https://git.example.com/octo/repo/pull/5", &same)
        .expect("one host");
    assert_eq!(parsed.host_id, id(1));
}

#[test]
fn a_host_whose_kind_differs_from_its_endpoints_matches_nothing() {
    let gitlab = gitlab();
    let mismatched = UrlHost {
        id: id(1),
        name: "odd",
        kind: ReviewHostKind::GitHub,
        endpoint: &gitlab,
    };
    assert_eq!(
        parse_pull_request_url(
            "https://gitlab.com/group/project/-/merge_requests/7",
            &[mismatched]
        ),
        Err(UrlRefusal::Unrecognised)
    );
}

#[test]
fn an_azure_devops_services_host_matches_both_of_its_web_origins() {
    let azure = endpoint(ReviewHostKind::AzureDevOps, None, Some("contoso"));
    let expected = PullRequestRef::AzureDevOps {
        project: "proj".to_owned(),
        repository: "repo".to_owned(),
        id: 12,
    };
    for text in [
        "https://dev.azure.com/contoso/proj/_git/repo/pullrequest/12",
        "https://dev.azure.com/Contoso/proj/_git/repo/pullrequest/12",
        "https://contoso.visualstudio.com/proj/_git/repo/pullrequest/12",
        "https://CONTOSO.visualstudio.com/proj/_git/repo/pullrequest/12/",
        "https://dev.azure.com/contoso/proj/_git/repo/pullrequest/12/overview",
    ] {
        let parsed = parse_one(&azure, text);
        // The organization segment is part of the path prefix and is compared
        // as typed, so a capital letter in it is not the recorded origin.
        if text.contains("dev.azure.com/Contoso") {
            assert_eq!(parsed, Err(UrlRefusal::Unrecognised), "{text}");
        } else {
            assert_eq!(parsed.expect(text).pull_request, expected, "{text}");
        }
    }
    for text in [
        "https://dev.azure.com/other/proj/_git/repo/pullrequest/12",
        "https://other.visualstudio.com/proj/_git/repo/pullrequest/12",
        "https://dev.azure.com/contoso/proj/_git/repo/pullrequest/0",
        "https://dev.azure.com/contoso/proj/_git/repo/pullrequests/12",
        "https://dev.azure.com/contoso/_git/repo/pullrequest/12",
        "https://dev.azure.com/contoso/proj/repo/pullrequest/12",
        "https://dev.azure.com/contoso/proj/_git/repo/pullrequest/12?_a=files",
        "https://dev.azure.com/contosox/proj/_git/repo/pullrequest/12",
        "https://dev.azure.com/contoso",
        "https://dev.azure.com",
        // `DefaultCollection` is not special: it is an extra leading segment.
        "https://contoso.visualstudio.com/DefaultCollection/proj/_git/repo/pullrequest/12",
    ] {
        assert_eq!(
            parse_one(&azure, text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }
    let parsed = parse_one(
        &azure,
        "https://dev.azure.com/contoso/My%20Project/_git/My%20Repo/pullrequest/5",
    )
    .expect("spaces");
    assert_eq!(
        parsed.pull_request,
        PullRequestRef::AzureDevOps {
            project: "My Project".to_owned(),
            repository: "My Repo".to_owned(),
            id: 5
        }
    );
}

#[test]
fn an_azure_devops_server_host_matches_below_its_collection() {
    let server = endpoint(
        ReviewHostKind::AzureDevOpsServer,
        Some("https://tfs.example.com/tfs/DefaultCollection"),
        None,
    );
    let parsed = parse_one(
        &server,
        "https://tfs.example.com/tfs/DefaultCollection/proj/_git/repo/pullrequest/9/files",
    )
    .expect("parsed");
    assert_eq!(
        parsed.pull_request,
        PullRequestRef::AzureDevOps {
            project: "proj".to_owned(),
            repository: "repo".to_owned(),
            id: 9
        }
    );
    for text in [
        "https://tfs.example.com/tfs/proj/_git/repo/pullrequest/9",
        "https://tfs.example.com/proj/_git/repo/pullrequest/9",
        "https://tfs.example.com/tfs/OtherCollection/proj/_git/repo/pullrequest/9",
    ] {
        assert_eq!(
            parse_one(&server, text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }
}

#[test]
fn a_bitbucket_cloud_address_gives_workspace_repository_and_id() {
    let cloud = endpoint(ReviewHostKind::BitbucketCloud, None, None);
    let expected = PullRequestRef::BitbucketCloud {
        workspace: "ws".to_owned(),
        repository: "repo".to_owned(),
        id: 5,
    };
    for suffix in ["", "/", "/diff", "/commits", "/overview", "#comment-1"] {
        let text = format!("https://bitbucket.org/ws/repo/pull-requests/5{suffix}");
        assert_eq!(
            parse_one(&cloud, &text).expect(&text).pull_request,
            expected,
            "{text}"
        );
    }
    for text in [
        "https://bitbucket.org/ws/repo/pull-requests/5/some-title-slug",
        "https://bitbucket.org/ws/repo/pull-requests/5/some-title/diff",
        "https://bitbucket.org/ws/repo/pull-request/5",
        "https://bitbucket.org/ws/pull-requests/5",
        "https://bitbucket.org/ws/repo/pull/5",
        "https://bitbucket.org/ws/repo/pull-requests/05",
    ] {
        assert_eq!(
            parse_one(&cloud, text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }
}

#[test]
fn a_bitbucket_data_center_address_has_a_project_or_a_personal_form() {
    let center = endpoint(
        ReviewHostKind::BitbucketDataCenter,
        Some("https://bitbucket.example.com/bb"),
        None,
    );
    let parsed = parse_one(
        &center,
        "https://bitbucket.example.com/bb/projects/KEY/repos/slug/pull-requests/8/overview",
    )
    .expect("project form");
    assert_eq!(
        parsed.pull_request,
        PullRequestRef::BitbucketDataCenter {
            project: "KEY".to_owned(),
            repository: "slug".to_owned(),
            personal: false,
            id: 8
        }
    );
    let parsed = parse_one(
        &center,
        "https://bitbucket.example.com/bb/users/jdoe/repos/slug/pull-requests/8",
    )
    .expect("personal form");
    assert_eq!(
        parsed.pull_request,
        PullRequestRef::BitbucketDataCenter {
            project: "jdoe".to_owned(),
            repository: "slug".to_owned(),
            personal: true,
            id: 8
        }
    );
    for text in [
        "https://bitbucket.example.com/bb/projects/KEY/repos/slug/pull/8",
        "https://bitbucket.example.com/bb/projects/KEY/pull-requests/8",
        "https://bitbucket.example.com/bb/project/KEY/repos/slug/pull-requests/8",
        "https://bitbucket.example.com/bb/KEY/repos/slug/pull-requests/8",
        "https://bitbucket.example.com/bb/projects/KEY/repos/slug/pull-requests/8/activity",
        "https://bitbucket.example.com/projects/KEY/repos/slug/pull-requests/8",
        "https://bitbucket.example.com/bb/ws/repo/pull-requests/8",
    ] {
        assert_eq!(
            parse_one(&center, text),
            Err(UrlRefusal::Unrecognised),
            "{text}"
        );
    }
}

#[test]
fn a_host_kind_never_accepts_another_kinds_form() {
    let endpoints = [
        github(),
        endpoint(
            ReviewHostKind::GitHubEnterprise,
            Some("https://h.example.com"),
            None,
        ),
        gitlab(),
        endpoint(
            ReviewHostKind::GitLabSelfManaged,
            Some("https://h.example.com"),
            None,
        ),
        endpoint(ReviewHostKind::AzureDevOps, None, Some("contoso")),
        endpoint(
            ReviewHostKind::AzureDevOpsServer,
            Some("https://h.example.com/tfs/Coll"),
            None,
        ),
        endpoint(ReviewHostKind::BitbucketCloud, None, None),
        endpoint(
            ReviewHostKind::BitbucketDataCenter,
            Some("https://h.example.com"),
            None,
        ),
    ];
    // The path after each host's own origin, by the kind it belongs to.
    let forms = [
        (ReviewHostKind::GitHub, "o/r/pull/1"),
        (ReviewHostKind::GitHubEnterprise, "o/r/pull/1"),
        (ReviewHostKind::GitLab, "g/p/-/merge_requests/1"),
        (ReviewHostKind::GitLabSelfManaged, "g/p/-/merge_requests/1"),
        (ReviewHostKind::AzureDevOps, "p/_git/r/pullrequest/1"),
        (ReviewHostKind::AzureDevOpsServer, "p/_git/r/pullrequest/1"),
        (ReviewHostKind::BitbucketCloud, "w/r/pull-requests/1"),
        (
            ReviewHostKind::BitbucketDataCenter,
            "projects/K/repos/r/pull-requests/1",
        ),
    ];
    // Each family's form is shared by its two kinds and no other.
    let family = |kind: ReviewHostKind| match kind {
        ReviewHostKind::GitHub | ReviewHostKind::GitHubEnterprise => 0,
        ReviewHostKind::GitLab | ReviewHostKind::GitLabSelfManaged => 1,
        ReviewHostKind::AzureDevOps | ReviewHostKind::AzureDevOpsServer => 2,
        ReviewHostKind::BitbucketCloud => 3,
        ReviewHostKind::BitbucketDataCenter => 4,
    };
    for endpoint in &endpoints {
        let root = endpoint.web_roots().first().expect("a web root").clone();
        for (form_kind, path) in forms {
            let text = format!("{root}/{path}");
            let result = parse_one(endpoint, &text);
            if family(form_kind) == family(endpoint.kind()) {
                assert!(
                    result.is_ok(),
                    "{:?} should take {text}: {result:?}",
                    endpoint.kind()
                );
            } else {
                assert_eq!(
                    result,
                    Err(UrlRefusal::Unrecognised),
                    "{:?} {text}",
                    endpoint.kind()
                );
            }
        }
    }
}

#[test]
fn a_refusal_has_a_fixed_text_that_never_repeats_the_address() {
    let github = github();
    let text = "https://github.com/secret-owner/repo/pull/0";
    let error = parse_one(&github, text).expect_err("zero is refused");
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("secret-owner"), "{shown}");
    assert_eq!(
        UrlRefusal::Unrecognised.to_string(),
        "the address is not a pull request address of a recorded review host"
    );
    assert_eq!(
        UrlRefusal::Ambiguous.to_string(),
        "more than one source control account matches the address, and a review cannot choose between them yet; nothing was sent. Remove the extra account of this host to review it"
    );
}

//! The kinds table of `docs/reviews.md`, checked row by row.

use std::collections::HashSet;

use super::*;

#[test]
fn every_kind_has_one_unique_stored_spelling_that_parses_back() {
    let spellings: HashSet<&str> = ReviewHostKind::ALL
        .iter()
        .map(|kind| kind.as_str())
        .collect();
    assert_eq!(spellings.len(), 8);
    for kind in ReviewHostKind::ALL {
        assert_eq!(ReviewHostKind::parse(kind.as_str()), Some(kind));
        let json = serde_json::to_string(&kind).expect("serialize");
        assert_eq!(json, format!("\"{}\"", kind.as_str()), "{kind:?}");
        let back: ReviewHostKind = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, kind);
        assert!(!kind.label().is_empty());
    }
}

#[test]
fn the_stored_spellings_are_the_contract_names() {
    let names: Vec<&str> = ReviewHostKind::ALL
        .iter()
        .map(|kind| kind.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "github",
            "github_enterprise",
            "gitlab",
            "gitlab_self_managed",
            "azure_devops",
            "azure_devops_server",
            "bitbucket_cloud",
            "bitbucket_data_center",
        ]
    );
}

#[test]
fn an_unknown_or_differently_spelled_kind_is_refused() {
    for text in [
        "",
        "GitHub",
        "GITHUB",
        "git_hub",
        "github ",
        " github",
        "gitea",
        "bitbucket",
        "azure",
        "github-enterprise",
    ] {
        assert_eq!(ReviewHostKind::parse(text), None, "{text:?}");
        let json = format!("\"{text}\"");
        assert!(
            serde_json::from_str::<ReviewHostKind>(&json).is_err(),
            "{text:?}"
        );
    }
}

#[test]
fn exactly_the_four_operator_typed_kinds_are_self_hosted() {
    let hosted: Vec<ReviewHostKind> = ReviewHostKind::ALL
        .into_iter()
        .filter(|kind| kind.is_self_hosted())
        .collect();
    assert_eq!(
        hosted,
        [
            ReviewHostKind::GitHubEnterprise,
            ReviewHostKind::GitLabSelfManaged,
            ReviewHostKind::AzureDevOpsServer,
            ReviewHostKind::BitbucketDataCenter,
        ]
    );
}

#[test]
fn only_azure_devops_services_takes_an_organization() {
    for kind in ReviewHostKind::ALL {
        assert_eq!(
            kind.takes_organization(),
            kind == ReviewHostKind::AzureDevOps,
            "{kind:?}"
        );
    }
}

#[test]
fn each_kind_sends_its_token_as_the_contract_table_says() {
    let expected = [
        (ReviewHostKind::GitHub, TokenScheme::Bearer),
        (ReviewHostKind::GitHubEnterprise, TokenScheme::Bearer),
        (ReviewHostKind::GitLab, TokenScheme::PrivateToken),
        (ReviewHostKind::GitLabSelfManaged, TokenScheme::PrivateToken),
        (ReviewHostKind::AzureDevOps, TokenScheme::BasicEmptyUser),
        (
            ReviewHostKind::AzureDevOpsServer,
            TokenScheme::BasicEmptyUser,
        ),
        (ReviewHostKind::BitbucketCloud, TokenScheme::Bearer),
        (ReviewHostKind::BitbucketDataCenter, TokenScheme::Bearer),
    ];
    for (kind, scheme) in expected {
        assert_eq!(kind.token_scheme(), scheme, "{kind:?}");
    }
}

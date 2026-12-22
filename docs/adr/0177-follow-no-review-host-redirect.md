# 0177: Follow no review host redirect, and ask Bitbucket Cloud's repository diffstat directly

- Status: Accepted
- Date: 2026-12-21
- Amends: [ADR-0143](0143-record-review-hosts-with-a-token-each-and-an-https-client-for-their-rest-origin.md)
  (a redirect within the origin was followed at most twice, with the token)
  and [ADR-0145](0145-fetch-reviews-from-gitlab-azure-devops-and-bitbucket.md)
  (Bitbucket Cloud's changed files came from the pull request's diffstat,
  which redirects)

## Context

The review host client followed a redirect within the host's recorded REST
origin at most twice, with the token, because Bitbucket Cloud documents the
pull request diffstat only as a `302` to a repository diffstat. A redirect
to another origin, or to a target with a user name or a password, was
refused.

That meets CASA 5.1.2 (redirects limited to an allowlist), but not the
stricter project rule in the
[security rules](../security-coding-rules.md#pull-request-reviews): never
request a URL that a host's response names, "or a redirect". The
[CASA requirements](../security/baseline.md) recorded the conflict as gap
G-6 (ADR-0171). The owner decided to stop following these redirects rather
than loosen the rule.

Each adapter was checked for a request that relied on a redirect within the
origin:

- **Bitbucket Cloud.** `pullrequests/{id}/diffstat` is documented, in
  Atlassian's OpenAPI specification read on 2026-12-21, only as a `302` to
  a repository diffstat "with the revspec that corresponds to the pull
  request". The repository diffstat, `diffstat/{spec}`, takes two commits
  separated by `..`: the commit with the changes first, then the commit it
  is compared to, the opposite of `git diff`. `topic=false` gives a plain
  two-commit diff.
- **GitHub.** Files come from `git/blobs/{sha}`, not the contents API,
  because that API can redirect for large files (ADR-0144). The contents API
  is asked only for one entry's metadata. Nothing relied on a redirect.
- **GitLab, Azure DevOps, Bitbucket Data Center.** No request is documented
  as a redirect within the origin. A redirect for Git LFS content or object
  storage goes to another origin and was already refused.

## Decision

- The review host client follows no redirect. Every `3xx` answer fails the
  request with `review_host_redirect` before a second request is sent and
  before its body is read, also one with no `Location`. `RedirectRefusal`
  still names why: `CrossOrigin`, `Credentials`, `SameOrigin` (new),
  `Invalid`, or `NoTarget` (new). `TooMany` and `MAX_REDIRECTS` are removed,
  as is the code that carried Azure DevOps's fixed `api-version` across a
  hop.
- The Bitbucket Cloud adapter asks
  `repositories/{source repo}/diffstat/{head}..{base}?pagelen=500&topic=false`,
  built from its own segments on the recorded origin, where `head` and
  `base` are the commits the review's versions are read at. The base is the
  merge base of the head and the destination tip, so it is an ancestor of
  the head, and the source repository, including a fork, holds both. The
  diff of the head against that base is the pull request's own diff. Both
  commits and the repository are checked before any request.
- The adapter keeps its page checks: the page the host answers must be the
  page asked for, and a page that names itself as next ends the step.

## Consequences

- A host token is sent once per request and only to the URL the adapter
  built. Gap G-6 is closed, and the 5.1.2 row names
  `a_redirect_within_the_origin_is_refused_and_sends_nothing_more`.
- Bitbucket Cloud's changed-file list is now read at the same commits as the
  versions, not live, which removes that host from the "list not pinned"
  limit in [pull request reviews](../reviews.md).
- A review of a renamed or moved repository, which a host may answer with a
  redirect to the new name, now fails with `review_host_redirect`. The
  operator gives the new address.
- Bitbucket Cloud's own list can differ. Requests without a token to one
  public repository on 2026-12-21, made by hand and not by the adapter,
  showed that the pull request's diffstat redirects to the target
  repository, even for a fork, and that for a merged pull request the
  redirect can name another commit than the source head. Of six merged pull
  requests, the direct request gave the same files and line counts for
  five. The sixth differed; the likely cause, that other commit, was not
  confirmed. The review keeps the head and base its versions are read at.
- That the direct request matches for an open pull request, and that a fork
  serves its head and base, is unverified. No adapter has run against a real
  host.

## Alternatives considered

- **Amend the security rule to allow redirects within the REST origin.**
  Rejected by the owner: it loosens a project rule that goes beyond CASA,
  and the token would still go to a path the host chose.
- **Keep following redirects for Bitbucket Cloud only.** Rejected: a
  per-kind exception keeps the code path the rule forbids, and the final
  path can be built directly.
- **Ask the repository diffstat for `{head}..{destination}` with
  `topic=true`.** Equivalent in Atlassian's description, but it reads the
  destination tip live and needs the target repository to know a fork's
  head. Asking for the two commits the versions are read at, in the
  source repository, needs neither.

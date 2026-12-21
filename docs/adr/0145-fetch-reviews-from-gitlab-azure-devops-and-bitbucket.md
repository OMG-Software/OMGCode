# 0145: Fetch reviews from GitLab, Azure DevOps, and Bitbucket

- Status: Accepted; Bitbucket Cloud's changed-file request is amended by
  [ADR-0177](0177-follow-no-review-host-redirect.md): the repository diffstat is asked directly
- Date: 2026-12-04

## Context

ADR-0144 added review folders and review sessions with one fetch adapter, for
GitHub and GitHub Enterprise Server, and left the other host kinds recorded but
refused with `review_host_kind_unsupported`. The [review contract](../reviews.md)
lists the other six kinds: GitLab and self-managed GitLab, Azure DevOps Services
and Server, and Bitbucket Cloud and Data Center. This record adds their
adapters. It changes none of the folder, session, closing, tool, or desktop
rules of ADR-0144.

The same threat applies. A host's JSON, paths, file bytes, and next-page links
are chosen by a pull request's author or by the host, and a model reads what
they become. Each adapter reads only the fields it names, validates each one
before it leaves the adapter, and sends only requests that the client builds
from its own path segments and query pairs.

**No adapter has run against a real host.** Every request and response shape
below was read from the host's own documentation on 2026-12-04 and runs against
loopback fixtures only. The contract's list of unverified facts carries what the
documentation does not settle.

## Decision

1. **One adapter per address form.** `adapters.rs` chooses the adapter from the
   host kind and the form of the parsed address. A kind asked to read another
   kind's form is refused with `review_host_kind_unsupported` before a request
   is sent. The address parser already picks the form from the recorded host,
   so a start cannot reach that refusal; it is a second check.
2. **Every request is a `GET` built from segments and query pairs.** An adapter
   never requests a URL a response names. Where a host paginates with a link
   (`Link` headers, Bitbucket Cloud's `next`), the adapter reads one page token
   or page number from it, within a short set of characters, and builds its own
   request on the recorded origin. A hostile link to another host leads to no
   request to that host, and a repeated or non-advancing token or position ends
   the list.
3. **The repository text is checked by one rule for every kind.** The GitHub
   adapter's `owner/name` grammar rejected GitLab groups (`g/sub/proj`), Azure
   DevOps names with a space, and a Bitbucket Data Center personal repository
   (`~user/slug`), so `check_info` now applies a rule every host shares
   (`plausible_repository`), and each adapter keeps its own stricter form for
   the address and the manifest.
4. **The host's own path fields are kept.** An adapter that sees a path pair the
   host reported records it in `ReportedPaths` (GitLab's `old_path` and
   `new_path`, as sent), which the posting increment sends back to the host.
5. **GitLab.** The merge request, `diffs` (20 files a page, at most 60 pages),
   the head tree (keyset pagination, 100 entries a page, at most 250 pages, so
   25,000 entries and then incomplete), and `repository/files/.../raw`. The base
   and head commits are `diff_refs.base_sha` and `head_sha`, and all three of
   `diff_refs` are recorded. A merge request whose `diff_refs` GitLab has not
   computed yet is `review_host_response_invalid`. `changes_count` of `"1000+"`
   means the total is unknown. A fork's head is read from the source project,
   and from the target when the fork is gone. The state `opened` is written
   `open`.
6. **Azure DevOps.** The pull request, its latest iteration, the iteration's
   changes (`$top=500`, at most 10 pages), the head tree in one `recursionLevel=Full`
   request, and `items?download=true`. The base is the iteration's
   `commonRefCommit` and the head its `sourceRefCommit`, so base, head, and
   change list describe one state; `lastMergeSourceCommit` is not used. An
   answer over 8 MiB for the tree gives an empty, incomplete listing. Azure
   reports no total, so `total_files` is unknown. A `203` is read as an expired
   token (`review_host_unauthorized`), so a sign-in page is never stored as a
   file. A `changeType` the adapter does not know, or contradictory flags, is
   `review_host_response_invalid`.
7. **Bitbucket Cloud.** The pull request, `merge-base/{head}..{destination}` in
   the target repository with no fallback, `diffstat` (`pagelen=500`, at most
   40 pages), the head tree (`max_depth=10`, 100 entries a page, at most 100
   requests), `?format=meta` and the raw file for each version. The `meta`
   attributes tell a link and a submodule from a file, at the price of a second
   request per version. A Git LFS file is refused before the raw request with
   `review_host_lfs_unsupported`, because Bitbucket redirects that request to
   another origin, which the client refuses; the fetch records it as
   `fetch_failed` with that code.

   **Amended by [ADR-0177](0177-follow-no-review-host-redirect.md):** the changed files come from
   `repositories/{source repo}/diffstat/{head}..{base}?pagelen=500&topic=false`,
   the head commit first and the merge base second, asked directly. The pull
   request's own `diffstat`, documented only as a redirect to a repository
   diffstat, which need not be this exact request, is no longer requested, because the client follows no redirect. The text
   above is kept as the original decision.
8. **Bitbucket Data Center.** The pull request, its `merge-base` resource, one
   `changes` request, the head tree (`files`, 1,000 names a page, at most 100
   requests), and `raw/<path>?at=<commit>`. `merge-base` exists from release
   8.16.0 according to Atlassian's issue tracker; on an older release (a `404`)
   or when there is no common ancestor (a `204`), the review is refused with
   `review_host_merge_base_unavailable` and there is no fallback to the target
   branch's tip, which would make the stored diffs disagree with the host's.
9. **Links and submodules.** An adapter tells them from a file only where the
   host says so: GitLab from a mode in `diffs` or `commit` in the tree, Azure
   DevOps from `isSymLink` and `commit` entries of the head tree it just read,
   Bitbucket Cloud from `format=meta`, and Bitbucket Data Center from a change's
   `nodeType` (submodules only, never a link). A link's target is at most 4,096
   bytes. An on-demand `review_fetch_file` builds a new adapter that has seen no
   listing, so for GitLab, Azure DevOps, and Data Center it cannot tell; it
   stores the answer as an ordinary file, which is plain text inside the review
   folder and gives nothing outside it.
10. **No pacing governor, and `lfs` only on Bitbucket Cloud.** The contract asked for GitLab
    raw-file requests under 250 a minute per project. GitLab's own limit is
    documented per project and per file path for the web raw endpoints, and an
    adapter reads each path once per side, and a pacing sleep that honours the
    cancel token needs a hook in the client that this change does not add. The
    client retries a `429` and a `403` that names a retry, and a `502` to `504`,
    within one to 16 seconds; an hourly window (Bitbucket Cloud documents
    hourly limits) ends the fetch with `review_host_rate_limited`. GitLab and
    Azure DevOps return a Git LFS pointer as text and store it as ordinary text.
    Bitbucket Cloud refuses an LFS file with `review_host_lfs_unsupported`, and
    the fetch records the outcome `lfs`; as a failure it counted toward the ten
    in a row that end a fetch, and twelve LFS assets next to each other ended
    the review of a pull request that the host had answered correctly.

## Alternatives considered

- **Fall back to the target branch's tip when a merge base is unavailable.** The
  stored diffs would then compare against a different base than the host's own
  diff, and a reviewer would comment on lines the host does not show. A refusal
  is honest and the operator can review on a newer host.
- **Follow the `next` URL a host sends.** That lets a host steer a request, even
  if the client refuses another origin. Reading one page token and rebuilding
  the request keeps the request ours.
- **Request 100 `diffs` a page from GitLab.** Each page carries every file's
  patch, and the client reads JSON up to 8 MiB; 20 files keeps a page inside it
  for the default patch limit.
- **List an Azure DevOps tree larger than 8 MiB folder by folder.** It costs one
  request per folder against a 6,000-request budget. The listing is empty and
  marked incomplete, and the model reads the rest through its read tool and
  `review_fetch_file`.
- **Store each tree entry's kind in `pr/tree.txt`** so an on-demand fetch can
  tell a link. That changes the manifest and the tool's input; it is left for a
  later change.
- **Use Azure DevOps' `lastMergeSourceCommit` as the head.** It is the head at
  the last merge attempt, not the commit the iteration's changes describe.
- **Change the shared client to pace by host.** It would help every adapter, and
  it is a change to ADR-0143's client; it is not needed to deliver the adapters.

## Consequences

- All eight host kinds can be reviewed in principle. None is known to work: the
  contract's unverified facts list what each adapter assumes, among them that
  Bitbucket Cloud's merge-base resource knows a fork's head commit, that
  Bitbucket Cloud serves the root listing without its documented trailing
  slash (the request builder refuses an empty segment), that Azure DevOps takes
  a repository's name where one page says its ID, and that GitLab serves a
  deleted fork's head commit from the target.
- A review started seconds after a GitLab merge request was created can fail
  once with `review_host_response_invalid` and work later.
- A Bitbucket Cloud review costs two requests for each file version, so a large
  pull request uses its request budget sooner.
- A link or submodule fetched on demand is stored as an ordinary file for three
  of the six kinds.
- The posting increment has the GitLab `diff_refs` and the reported path pairs it
  needs, and each adapter's request shapes in one place.

## References

- [Pull request reviews](../reviews.md), ADR-0141, ADR-0143, ADR-0144
- GitLab: <https://docs.gitlab.com/api/merge_requests/>,
  <https://docs.gitlab.com/api/repositories/>,
  <https://docs.gitlab.com/api/repository_files/>
- Azure DevOps: the Git REST reference 7.1 (pull requests, pull request
  iterations and changes, items)
- Bitbucket: the Cloud OpenAPI specification, `https://api.bitbucket.org/swagger.json`,
  and the Data Center v1005 REST documentation

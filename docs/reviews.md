# Pull request reviews

This document defines review sessions. A review session reviews one pull
request on a registered review host. It reads the change's whole files in an
isolated review folder, follows one review skill, and drafts comments that the
operator posts.
[ADR-0141](adr/0141-review-pull-requests-from-registered-hosts-in-an-isolated-review-folder.md)
records the decision and the rejected alternatives.

**Nothing in this document is implemented.** It is the contract for the
increments listed under [Delivery](#delivery). Each increment updates this
document, the owning guides, and the changelog, and records an ADR for the
choices this contract leaves open. The term *pull request* (PR) also covers a
GitLab merge request.

## Summary

- **New Review**, beside **New session** in the `main` window, opens a dialog
  for the provider, model, effort, PR URL, and one review skill.
- OMGCode, not the model, reads the PR through the host's REST API with a
  token the operator stored for that host. It stores the whole base and head
  versions of up to 1,000 changed files, their diffs, and a names-only listing
  of the head tree in a review folder in application storage.
- The model can read and list that folder, write only in its `scratch/`
  folder, fetch another file of the head tree, and draft comments. It cannot
  build, run, use Git, fetch any other address, approve, request changes, or
  post.
- The operator edits the drafts and posts them after a native confirmation.
- Review sessions are listed in a collapsible **Reviews** section of the
  session sidebar. Review hosts and review skills have their own pages in the
  `settings` window.

## Review hosts

A review host is an operator-recorded connection to one code host: a name, a
kind, its endpoint, and one token in protected OS storage.

### Kinds

| Kind | Web origin | REST base | Token sent as |
| --- | --- | --- | --- |
| `github` | `https://github.com` | `https://api.github.com` | `Authorization: Bearer` |
| `github_enterprise` | Operator base URL | `<base>/api/v3` | `Authorization: Bearer` |
| `gitlab` | `https://gitlab.com` | `https://gitlab.com/api/v4` | `PRIVATE-TOKEN` |
| `gitlab_self_managed` | Operator base URL, with any relative URL root | `<base>/api/v4` | `PRIVATE-TOKEN` |
| `azure_devops` | `https://dev.azure.com/<organization>`, and the legacy `https://<organization>.visualstudio.com` | `https://dev.azure.com/<organization>`, `api-version=7.1` | `Authorization: Basic` with an empty user name |
| `azure_devops_server` | Operator base URL up to and including the collection | `<base>`, `api-version=7.1` | `Authorization: Basic` with an empty user name |
| `bitbucket_cloud` | `https://bitbucket.org` | `https://api.bitbucket.org/2.0` | `Authorization: Bearer` |
| `bitbucket_data_center` | Operator base URL, with any context path | `<base>/rest/api/1.0` | `Authorization: Bearer` |

An `azure_devops` host records its organization, because organization-scoped
personal access tokens replace the retired global ones. An
`azure_devops_server` host needs Azure DevOps Server 2022.1 or later, the
first release that serves `api-version=7.1`; on that server IIS Basic
authentication must stay disabled, or a personal access token is refused.

### Tokens

The credentials below are those each host's documentation recommended when it
was read on 2026-12-03. The `settings` window shows them as guidance. OMGCode
cannot check a token's scopes before it uses them.

| Kind | Credential | To read | To post |
| --- | --- | --- | --- |
| `github`, `github_enterprise` | Fine-grained personal access token; a classic `repo` token where a server does not support fine-grained tokens | Pull requests: read; Contents: read | Pull requests: write |
| `gitlab`, `gitlab_self_managed` | Personal, project, or group access token | `read_api` | `api` |
| `azure_devops`, `azure_devops_server` | Organization-scoped personal access token | Code (read), `vso.code` | PR threads, `vso.threads_full` |
| `bitbucket_cloud` | API token with scopes; Atlassian announced that app passwords would be permanently disabled on 2026-06-09 | `read:pullrequest:bitbucket`, `read:repository:bitbucket` | `write:pullrequest:bitbucket` (unconfirmed) |
| `bitbucket_data_center` | HTTP access token | Repository read | Repository read |

A token that can read but not post still reviews; **Post** then fails with
`review_host_forbidden`.

- One token per host. The `settings` window takes it once in a write-only
  field; the trusted CLI reads it from standard input. It is kept in protected
  OS storage (DPAPI on Windows, the Secret Service on Linux) and bound to the
  host record.
- The token never enters webview state, model context, a journal, process
  arguments, logs, or error text. An adapter loads it only through core's
  checked load, as the [security rules](security-coding-rules.md#git-and-credentials)
  require for every stored credential.
- The token is sent only to the host's REST origin. A request to any other
  origin never carries it.
- A token that cannot be read stops the operation. There is no fallback to
  another token or to no token, and a host without a token cannot be used.

### Registration

- **Trusted CLI.** `omgcode review-host add <name> --kind <kind>
  [--base-url <url>] [--organization <organization>] --revision <n>` reads the
  token from standard input. `review-host list` prints the hosts without
  tokens. `review-host remove <name> --revision <n>` removes the record and
  its token.
- **`settings` window.** **Reviews → Review hosts** has **Add host…**. Rust
  shows a native confirmation that names the kind, the REST origin, and that
  the token will be sent there and PR files downloaded from there. **Remove…**
  is confirmed natively too.
- A name is 1 to 32 characters of `[a-z0-9-]`, starting with a letter or
  digit. At most 16 hosts exist. Two hosts cannot share a kind and endpoint
  (and organization).
- A recorded endpoint is never edited. Replacing it means removing the host,
  which removes its token, and adding it again.
- A self-hosted base URL passes one core rule, both when it is recorded and
  when it is used: the `https` scheme; a DNS name with at least two labels,
  not an IP literal, `localhost`, or a `.local` name; an optional port; an
  optional path prefix of portable segments; no user information, query, or
  fragment; no trailing slash.

### Network policy

- **HTTPS only.** Certificate validation is never disabled. The existing
  `reqwest` client is built with `native-tls`, which uses the platform's trust
  store, so a server whose certificate chains to an organization's own CA
  installed there is accepted.
- **Addresses.** For the cloud kinds every resolved address must be global
  unicast, as for web fetch
  ([ADR-0098](adr/0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md)).
  A self-hosted host was recorded by the operator, so its addresses may also be
  private (RFC 1918, IPv6 unique local, and `100.64.0.0/10`). Loopback,
  link-local (including `169.254.169.254`), unspecified, multicast, broadcast,
  documentation, and benchmarking addresses are always refused. The connection
  is pinned to the checked addresses.
- **Redirects.** A redirect to another origin is never followed and fails the
  request with `review_host_redirect`. A redirect within the REST origin is
  followed at most twice, because Bitbucket Cloud's PR diffstat answers with
  one. The token therefore reaches no other origin.
- **Methods.** Fetching uses `GET` only. Posting uses only the requests listed
  under [Posting](#posting). No request deletes, approves, votes, merges, or
  changes a PR's state.
- **Bounds.** A JSON response is at most 8 MiB. A file download stops after
  1 MiB and one byte. Connecting times out after 10 seconds and a request after
  60 seconds.
- **Pacing.** A review keeps at most 4 requests in flight. Adapters honour
  `Retry-After` and the hosts' rate-limit headers, keep GitLab raw-file
  requests below 250 a minute per project (GitLab.com documents 300, and a
  self-managed instance sets its own), and
  retry one request at most 5 times before failing it with
  `review_host_rate_limited`.

## PR URL

The operator types the URL in the **New Review** dialog. A URL found in PR
text, a skill, or model output is never opened. Core matches the URL against
the registered hosts' web origins (scheme, host, port, and path prefix), then
parses the rest by the kind's form. Parsing sends no request.

| Kind | Accepted form after the web origin |
| --- | --- |
| `github`, `github_enterprise` | `/<owner>/<repo>/pull/<number>` |
| `gitlab`, `gitlab_self_managed` | `/<group>[/<subgroup>…]/<project>/-/merge_requests/<iid>` |
| `azure_devops` | `/<project>/_git/<repo>/pullrequest/<id>` on either web origin |
| `azure_devops_server` | `/<project>/_git/<repo>/pullrequest/<id>` |
| `bitbucket_cloud` | `/<workspace>/<repo>/pull-requests/<id>` |
| `bitbucket_data_center` | `/projects/<KEY>/repos/<slug>/pull-requests/<id>` or `/users/<user>/repos/<slug>/pull-requests/<id>` |

One trailing view segment (`files`, `commits`, `diffs`, `overview`, or `diff`)
and a fragment are ignored. Any other URL is refused with
`review_url_unrecognised`. No host documents its web URL grammar: these forms
come from observed URLs, and each must be checked against a real PR before its
adapter merges.

## Fetching a review

Core fetches a review when the operator starts it, before the first turn. The
dialog shows progress and can cancel. A fetch that fails or is cancelled
removes its folder and creates no session.

1. **PR metadata.** Title, description, author, state, the target repository,
   the source repository (a fork when it differs), and the head commit.
2. **Base commit.** The commit the host's own PR diff compares the head with,
   normally the merge base: GitLab's `diff_refs.base_sha`, Azure DevOps
   iteration changes compared with the merge base (`$compareTo=0`), and the
   Bitbucket Data Center merge-base resource. The GitHub and Bitbucket Cloud
   adapters choose theirs in their own ADR.
3. **Changed files.** Status and old path, in the host's order, until 1,000
   files or the end of the list.
4. **Head tree.** Names and kinds only, up to 100,000 entries.
5. **Whole files.** The base version of each changed file that has one, from
   the target repository, and the head version, from the source repository,
   each at its recorded commit:

   | Kind | Request |
   | --- | --- |
   | GitHub | `git/blobs/<blob sha>` with `application/vnd.github.raw+json`, the blob found in the commit's tree; not the contents API, which may redirect |
   | GitLab | `repository/files/<path>/raw?ref=<commit>` |
   | Azure DevOps | `items?path=<path>&versionDescriptor.version=<commit>&versionDescriptor.versionType=commit&download=true` |
   | Bitbucket Cloud | `src/<commit>/<path>` |
   | Bitbucket Data Center | `raw/<path>?at=<commit>` |

6. **Diffs.** Core computes a unified diff with 3 lines of context for each
   changed file, in process, from the stored versions.
7. **Manifest.** `review.json` is written last. A review without it cannot
   start.

Each file version has one outcome:

| Outcome | Meaning |
| --- | --- |
| `stored` | Written under `pr/base/` or `pr/head/` |
| `too_large` | Over 1 MiB |
| `binary` | A NUL byte in the first 8 KiB, or the host marks it binary |
| `unportable_path` | The path cannot be stored safely (see [Review folder](#review-folder)) |
| `link` | A symbolic link; its target is recorded, nothing is stored |
| `submodule` | A submodule entry; its commit is recorded |
| `lfs` | A Git LFS object that the host would serve from another origin |
| `budget_exhausted` | The review's byte or request budget ran out |
| `fetch_failed` | The host refused or failed; the code is recorded |

**More than 1,000 changed files.** The review keeps the first 1,000 in the
host's order and is marked partial. The manifest records the total when the
host reports one. The session header, the **Drafts** tab, and the **Post**
confirmation say "Partial: N of M changed files". A host's own cap can make a
review partial sooner (GitLab's default is 1,000 diff files).

A review is fixed to the head commit it fetched. When the PR moves, the
operator starts a new review.

## Review folder

Each review has a folder under the private data root, which must pass the same
privacy checks as checkpoint storage:

```text
<data_root>/reviews-v1/<review_id>/
  review.json              manifest written by OMGCode
  pr/
    description.md         title and description, untrusted
    tree.txt               the head tree, one path per line
    base/<path>            whole file at the base commit
    head/<path>            whole file at the head commit
    diff/<path>.diff       unified diff, 3 lines of context
  fetched/<path>           files fetched on demand, at the head commit
  scratch/                 the model's only writable folder
  .OMGCode/                checkpoints of scratch edits
```

- The folder is outside every workspace and is never granted to a sandbox.
  Nothing runs in it.
- Repository paths are untrusted. A path is stored only when every component
  passes the file broker's portable-name rule, none is `.git`, `.OMGCode`, or
  a Windows device name, and it does not collide, ignoring case, with a path
  already stored for the same version. Otherwise its outcome is
  `unportable_path`. Files are written through the broker's anchored exclusive
  create, never by joining text onto a host path.
- Only core writes `review.json`, `pr/`, and `fetched/`. The model's write
  tools reach only `scratch/`; core enforces that as a path limit, not only as
  a preference.
- **Remove review…** deletes the folder after a native confirmation. The
  session journal and its drafts stay readable, and the session can no longer
  run a turn.

| Budget | Limit |
| --- | --- |
| Changed files | 1,000 |
| One file version | 1 MiB |
| `pr/` in total | 128 MiB |
| Head tree | 100,000 entries |
| Requests for one fetch | 6,000 |
| On-demand fetches | 500 calls and 64 MiB |

## Review sessions

### The review workspace

Every session records a workspace in `session.started`
([session storage](session-storage.md)). Each review therefore registers its
folder as an application-owned workspace of kind `review`, and the existing
session, broker, action-journal, and checkpoint rules apply unchanged.

- **Fixed preferences.** `model_tools` on; `read` at `allow`; `write` at
  `allow`, with every file-write tool limited to `scratch/`; `execute`, `git`,
  `web_fetch`, `host_services`, and task networking at `deny`. No granted
  folders, toolchain profiles, container grants, web hosts, or workspace
  instructions. Registering it records no container grant.
- **Not configurable.** Every settings command that names a review workspace
  is refused with `review_workspace_fixed`. It is not listed on the workspace
  pages or in the **New session** dialog.
- **Instructions.** Global custom instructions apply as in any session.
  Project instructions are never loaded: the folder root has no `AGENTS.md`,
  and the PR's own `AGENTS.md` under `pr/head/` is untrusted PR content.

### Tools

A review session offers 10 tools, within the limit of 12 tool definitions:

| Tool | Reaches | Approval |
| --- | --- | --- |
| Read, list | The whole review folder | None |
| Create, edit, multi-edit, rename, delete, directory | `scratch/` only | None |
| `review_fetch_file` | One path listed in `pr/tree.txt` | None |
| `review_draft_comment` | The review's drafts | None |

The command, web fetch, and Git read and write tools are not offered.

**`review_fetch_file`** takes `{"path": "<path>"}`. The path must equal a file
line of `pr/tree.txt`; otherwise the recoverable result is `path_not_in_tree`.
Core downloads the whole file at the head commit from the source repository
into `fetched/<path>`, with the same outcomes as a fetch, and answers as the
read tool would. A review allows 500 calls and 64 MiB; after that the result is
`review_fetch_limit`. A removed host or unreadable token gives
`review_host_unavailable`. Because the path must already be listed, the model
cannot put text of its choosing into a request URL. The host still sees which
listed files are fetched.

**`review_draft_comment`** takes an `operation` of `add`, `replace`, or
`delete`, a `draft_id` for the last two, and for `add` and `replace`:

- `kind`: `summary` or `inline`. A review has at most one summary and 100
  drafts.
- For `inline`: `path` (a changed file), `side` (`head` or `base`), `line`, and
  an optional `start_line` in the same hunk. Every line must be one that the
  file's stored diff shows: added or context lines on `head`, removed lines on
  `base`. Otherwise the recoverable result is `line_not_in_diff`. Requiring a
  diff line on every host is deliberately narrower than some hosts need.
- `body`: 1 to 16,000 characters, without NUL.

The result names the draft and its revision. The tool posts nothing.

### PR context

At the first turn core adds one labelled untrusted message, built from
`review.json`: the host kind, repository, PR number, base and head commits,
title, author, state, the first 16 KiB of the description, the changed files
with status and outcome, any partial note, and the folder layout. It is at most
128 KiB. It is recorded in the history like a tool result, so replay and
compaction keep it as untrusted evidence
([context management](context-management.md)).

### Review skill

- The skill chosen in the dialog is bound when the review is created:
  `review.started` records its identifier, name, and `SKILL.md` digest.
- Each turn loads it as a labelled untrusted message that is never journaled
  and rechecks it, as [skills](skills.md#implemented-subset-phase-f1)
  describes for `chat --skill`. A withdrawn skill ends the turn with
  `skill_withdrawn`. The first version cannot bind another skill to the same
  review.
- The composer's per-turn skill selection is not offered in a review session.

### Journal

These session events are added. Session schema version 3 is unchanged; older
versions refuse a journal that has them.

| Event | Records |
| --- | --- |
| `review.started` | Review identifier, host name and kind, repository, PR number, base and head commits, the skill binding, the counts and partial flag, and the manifest's SHA-256 |
| `review.draft_set` | Draft identifier and revision, author (`model` or `operator`), kind, path, side, lines, and body |
| `review.draft_deleted` | Draft identifier, revision, and author |
| `review.post_started` | The drafts revision posted and the head commit checked |
| `review.post_result` | Per draft: `posted` with the host's comment identifier, `failed` with a code, or `uncertain` |

The model action journal records each review-session call with the review
identifier, and `actions list --review <review_id>` lists them. Every such call
follows untrusted PR content.

## Drafts and posting

### Drafts tab

A review session's right-hand panel adds a **Drafts** tab. It lists the
summary, then inline drafts by path and line, with the author. Bodies render
through the inert Markdown subset of
[ADR-0067](adr/0067-render-recorded-replies-as-inert-markdown.md). The operator
can edit or delete any draft; an edit is saved as a new revision with the
author `operator`.

### Posting

**Post review…** sends the review identifier and the drafts revision on
screen, never bodies, URLs, or tokens. Then:

1. Core reads the PR's head commit again. If it moved, nothing is posted and
   the result is `pr_head_moved`.
2. Rust shows a native confirmation that names the host, repository, PR
   number, head commit (12 hexadecimal characters), the numbers of inline and
   summary comments, and any partial note. It says the comments are posted as
   the account that owns the token and that OMGCode cannot remove them.
3. Core posts the drafts recorded at that revision. A draft changed since then
   fails the post with `drafts_changed` before any request.

| Kind | Requests | Atomic |
| --- | --- | --- |
| GitHub | One `POST pulls/<n>/reviews` with `event: COMMENT`, `commit_id` set to the reviewed head, the summary as `body`, and inline drafts as `comments[]` (`path`, `line`, `side` `LEFT` or `RIGHT`, `start_line`, `start_side`) | Yes |
| GitLab | One `POST merge_requests/<iid>/draft_notes` per draft, with a `position` from `diff_refs`, then `POST draft_notes/bulk_publish` with the summary as `note` and no `reviewer_state` | At publish |
| Azure DevOps | One `POST pullRequests/<id>/threads` per draft; inline threads carry `threadContext` and `pullRequestThreadContext` (iteration and `changeTrackingId`) | No |
| Bitbucket Cloud | One `POST pullrequests/<id>/comments` per draft; inline comments carry `inline` (`path`, `to` or `from`) | No |
| Bitbucket Data Center | One `POST pull-requests/<id>/comments` per draft; inline comments carry an `anchor` (`diffType: EFFECTIVE`, `path`, `line`, `lineType`, `fileType`) | No |

- Where posting is not atomic, each draft's outcome is recorded before the next
  request.
- A request whose outcome is unknown (a timeout or a lost connection after the
  body was sent) is recorded `uncertain` and is never retried automatically,
  because a retry could post it twice. The operator marks it posted or failed
  after looking at the PR. **Post review…** again sends only drafts never sent
  or `failed`.
- Posting never approves, requests changes, votes, sets a reviewer state,
  resolves a thread, edits or deletes a host comment, changes labels, or
  merges.

## Desktop

### New Review

- **New Review** sits beside **New session**. Its dialog has **Provider**,
  **Model**, and **Effort** as in **New session**, where an explicit provider
  choice needs a native confirmation
  ([ADR-0120](adr/0120-choose-the-model-connection-when-creating-a-desktop-session.md)),
  then **Pull request URL** and **Review skill**.
- **Review skill** lists the effectively enabled review skills. When there is
  none, the dialog says so and names **Settings → Reviews → Review skills**.
- The session title is `<repository>#<number>`. The PR's own title is shown as
  inert text in the session header, never used as the title.
- **Start review** parses the URL (a refusal is shown in the dialog), creates
  the review, and fetches it with progress and **Cancel**.

### Reviews section

The session sidebar gains a collapsible **Reviews** section that lists each
review session as a one-line row with the time since its last update, like a
session under a workspace. Its collapsed state is kept with the other groups. A
review session is recognised by its review workspace and never appears under a
workspace group. Archive and restore work as for other sessions.

### Right-hand panel

A review session offers **Files** (the review folder), **Drafts**, and
**Context**. **Processes**, **Web**, and **Git** have nothing to show and are
not offered. **Terminal** is not offered: the folder holds untrusted code, and
the operator's shell runs outside the sandbox
([ADR-0124](adr/0124-add-an-operator-terminal-to-the-desktop-terminal-tab.md)).

### Settings window

A fourth sidebar group, **Reviews**, follows the six pages of
[ADR-0136](adr/0136-group-the-settings-window-into-six-pages-of-cards.md) with
two pages:

- **Review hosts**: **Add host…** in the page header and one card per host with
  its name, kind, REST origin, organization, whether its token is readable, the
  recommended scopes behind the information button, and **Remove…**.
- **Review skills**: **Import review skill…** in the page header, which opens a
  native folder dialog and imports with the `review` purpose, disabled. Each
  skill has the application enablement select, confirmed natively before it
  enables, and **Remove**. Workspace overrides are not shown: review
  workspaces have none.

The **Skills** page lists only general skills.

## Review skills

- Review skills use the [skills](skills.md) registry, import bounds, digests,
  enablement, and withdrawal rules unchanged.
- A skill records a `purpose` at import: `general` (the default) or `review`.
  The operator chooses it with `skills add --purpose review` or the **Review
  skills** page. It is never read from the package. Changing it means removing
  and importing the skill again. `skills list` shows it.
- A review skill is offered only in **New Review**, and a general skill only in
  the per-turn selection.
- Only the application setting enables a review skill. The 64-skill limit is
  shared by both purposes.
- The bundled [`pull-request-review`](../skills/pull-request-review/SKILL.md)
  package can be imported with `--purpose review`. Nothing imports it
  automatically.

## Security properties

1. PR content (title, description, paths, file content, diffs, and the host's
   responses) is untrusted. It is labelled, it grants nothing, and it is never
   loaded as project or custom instructions.
2. The model cannot build, run, use Git, fetch an address of its choosing,
   post, approve, request changes, or vote. Its only network effect is a fetch
   of a listed path of the reviewed head, through the review's own host.
3. A host token goes only to that host's REST origin, follows no redirect to
   another origin, and never reaches the webview, the model, a journal, or a
   log.
4. The review folder is outside every workspace, is never granted to a
   sandbox, and the model writes only in `scratch/`.
5. Only a self-hosted host that the operator recorded may resolve to a private
   address, and never to a loopback or link-local one.
6. Posting needs the operator's click, a native confirmation, and an unchanged
   head commit. It is recorded per draft, and an uncertain post is never
   retried automatically.

Not provided:

- Protection from a host or a host operator that is itself hostile.
- Hiding which listed files the model fetched from the host.
- Withdrawing a posted comment. OMGCode never deletes host comments.
- Protection from a misleading draft. The operator's reading of each draft
  before **Post** is the control.

## Delivery

1. **This contract.** Documentation only.
2. **Review skills.** The `purpose` field, the **Review skills** page, and the
   per-session skill binding.
3. **Review hosts.** Host records, tokens, the network policy, the **Review
   hosts** page, and the `review-host` commands.
4. **Review folders and sessions.** The five fetch adapters (GitHub and GitHub
   Enterprise Server, GitLab, Azure DevOps, Bitbucket Cloud, Bitbucket Data
   Center), the review workspace, the tools, **New Review**, and the
   **Reviews** section.
5. **Drafts and posting.** The **Drafts** tab, the posting adapters, and the
   post journal.

Each increment records its own ADR and its tests. No increment may claim a
host works until an adapter has run against that host with a real token.

## Unverified facts and open questions

These were read from host documentation on 2026-12-03 and could not be
confirmed, or are left to the implementing increment:

- **All hosts.** No host documents its PR web URL grammar.
- **GitHub.** The source of the merge-base commit; which GitHub Enterprise
  Server releases accept fine-grained tokens; whether an inline comment's line
  must lie in a diff hunk (assumed, since the API answers 422); whether the
  base repository serves a fork's head commit (the source repository is used).
- **GitLab.** Whether the target project serves a fork's head commit (the
  source project is used); a size limit for raw files; the exact scopes for
  posting (`api` is assumed).
- **Azure DevOps.** The REST base for a legacy `visualstudio.com` URL; which
  inline-thread fields are required besides `changeTrackingId`; whether a line
  must lie in the diff; Azure DevOps Server rate limiting. Microsoft's PAT page
  gives both 2026-12-01 and 2027-01-27 as the end of global PATs.
- **Bitbucket Cloud.** The scope needed to post comments (the API
  specification lists only `read:pullrequest:bitbucket`); what `pending` means
  on a comment; the diffstat page size; the base commit.
- **Bitbucket Data Center.** Whether completing a review publishes pending
  comments (so comments are posted one at a time); the internal maximum of the
  `/changes` resource; the newest long-term support release.
- **Instances.** The project has no Azure DevOps Server or Bitbucket Data
  Center instance to test against.

## References

- GitHub: [REST authentication](https://docs.github.com/en/rest/authentication/authenticating-to-the-rest-api),
  [fine-grained token permissions](https://docs.github.com/en/rest/authentication/permissions-required-for-fine-grained-personal-access-tokens),
  [pulls](https://docs.github.com/en/rest/pulls/pulls),
  [reviews](https://docs.github.com/en/rest/pulls/reviews),
  [review comments](https://docs.github.com/en/rest/pulls/comments),
  [blobs](https://docs.github.com/en/rest/git/blobs),
  [trees](https://docs.github.com/en/rest/git/trees),
  [contents](https://docs.github.com/en/rest/repos/contents),
  [rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api)
- GitLab: [REST API](https://docs.gitlab.com/api/rest/),
  [authentication](https://docs.gitlab.com/api/rest/authentication/),
  [merge requests](https://docs.gitlab.com/api/merge_requests/),
  [repository files](https://docs.gitlab.com/api/repository_files/),
  [repositories](https://docs.gitlab.com/api/repositories/),
  [discussions](https://docs.gitlab.com/api/discussions/),
  [draft notes](https://docs.gitlab.com/api/draft_notes/),
  [diff limits](https://docs.gitlab.com/administration/diff_limits/),
  [GitLab.com rate limits](https://docs.gitlab.com/user/gitlab_com/rate_limits/)
- Azure DevOps: [personal access tokens](https://learn.microsoft.com/en-us/azure/devops/organizations/accounts/use-personal-access-tokens-to-authenticate?view=azure-devops),
  [scopes](https://learn.microsoft.com/en-us/azure/devops/integrate/get-started/authentication/oauth?view=azure-devops),
  [get pull request](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/get-pull-request?view=azure-devops-rest-7.1),
  [iteration changes](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-request-iteration-changes/get?view=azure-devops-rest-7.1),
  [items](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/items/get?view=azure-devops-rest-7.1),
  [threads](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-request-threads/create?view=azure-devops-rest-7.1),
  [rate limits](https://learn.microsoft.com/en-us/azure/devops/integrate/concepts/rate-limits?view=azure-devops)
- Bitbucket: [Cloud API specification](https://api.bitbucket.org/swagger.json),
  [API tokens](https://support.atlassian.com/bitbucket-cloud/docs/using-api-tokens/),
  [app password deprecation](https://www.atlassian.com/blog/bitbucket/bitbucket-cloud-enters-phase-2-of-app-password-deprecation),
  [Cloud request limits](https://support.atlassian.com/bitbucket-cloud/docs/api-request-limits/),
  [Data Center pull requests API](https://developer.atlassian.com/server/bitbucket/rest/v1005/api-group-pull-requests/),
  [HTTP access tokens](https://confluence.atlassian.com/bitbucketserver/http-access-tokens-939515499.html)

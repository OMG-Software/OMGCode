# Pull request reviews

This document defines review sessions. A review session reviews one pull
request on a registered review host. It reads the change's whole files in an
isolated review folder, follows one review skill, and drafts comments that the
operator posts.
[ADR-0141](adr/0141-review-pull-requests-from-registered-hosts-in-an-isolated-review-folder.md)
records the decision and the rejected alternatives.

**Increments 2, 3, 4a, and 4b are implemented.** Review skills
([ADR-0142](adr/0142-record-a-skills-purpose-and-bind-one-review-skill-to-a-session.md))
are the skill `purpose`, the **Review skills** settings page, and the
per-session skill binding in core. Review hosts
([ADR-0143](adr/0143-record-review-hosts-with-a-token-each-and-an-https-client-for-their-rest-origin.md))
are the host records, their tokens, the network policy and its HTTPS client,
the `review-host` commands, and the settings page. Since 0.97.0 a review
host is also a source control account, and the **Source control** page under
**System** replaces the **Review hosts** page
([ADR-0149](adr/0149-sign-source-control-accounts-in-through-git-credential-manager-and-give-validated-git-and-gh-runs-a-workspaces-accounts.md)). Increment
4a
([ADR-0144](adr/0144-fetch-reviews-from-github-into-isolated-review-folders-and-run-review-sessions.md))
is the review folder, the review workspace, the two review tools, closing, the
GitHub and GitHub Enterprise Server fetch adapter, **New Review**, and the
**Reviews** section; [Increment 4a as implemented](#increment-4a-as-implemented)
lists where it differs from this contract. Increment 4b
([ADR-0145](adr/0145-fetch-reviews-from-gitlab-azure-devops-and-bitbucket.md))
adds the GitLab, Azure DevOps, and Bitbucket fetch adapters, so every host kind
has one; [Increment 4b as implemented](#increment-4b-as-implemented) lists its
choices and what it could not settle. The **Drafts** tab and posting do not
exist yet, a host is contacted only to read, and no host has been shown to
work: no adapter has run against a real host, and each has run against
loopback fixtures only. The rest of this document is the contract for the remaining increments listed
under [Delivery](#delivery). Each increment updates this document, the owning
guides, and the changelog, and records an ADR for the choices this contract
leaves open. The term *pull request* (PR) also covers a GitLab merge request.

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
  session sidebar. Source control accounts and review skills have their own
  pages in the `settings` window.

## Review hosts

A review host is an operator-recorded connection to one code host: a name, a
kind, its endpoint, and either one token in protected OS storage or a Git
Credential Manager (GCM) login. Since 0.97.0 it is also a source control
account that a workspace's `git` and `gh` can use (ADR-0149), and several
accounts may share a kind and endpoint.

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
`review_host_forbidden`. An account that a workspace's `git` also uses needs
Git's scopes as well: Contents read and write on GitHub, `read_repository`
and `write_repository` on GitLab, Code read and write on Azure DevOps,
`read:repository:bitbucket` and `write:repository:bitbucket` on Bitbucket
Cloud, and Repository write on Bitbucket Data Center. The **Source control**
page shows these.

- One token or GCM login per account. The `settings` window takes a token once in a write-only
  field; the trusted CLI reads it from standard input. It is kept in protected
  OS storage (DPAPI on Windows, the Secret Service on Linux) and bound to the
  host record.
- The token crosses the `settings` webview once, as a hosted connection's API
  key does ([desktop interface](desktop-interface.md)): it is in that
  webview's memory while it is typed and in one IPC message, the field is
  emptied when the button is pressed, and the window keeps it in no state
  object, storage, log, or message. It never enters model context, a journal,
  process arguments, logs, or error text. An adapter loads it only through core's
  checked load, as the [security rules](security-coding-rules.md#git-and-credentials)
  require for every stored credential.
- A review sends the token only to the host's REST origin. A request to any
  other origin never carries it. The other route is a workspace that selects
  the account (ADR-0149): a model's `git push`, `fetch`, `pull`, `clone`, or
  `ls-remote` sends it to the account's web roots, and `gh` gets a `github`
  account's token as `GH_TOKEN` and sends it to `github.com` and GitHub's API
  hosts only, after the runner checks the programs, their arguments, and the
  repository's configuration. The run's output has the token's bytes
  replaced, and the run journal names the account, never the token. See
  [Source control accounts in runs](execution.md#source-control-accounts-in-runs).
- A GCM login keeps its token in GCM, which refreshes it; OMGCode stores no
  copy. Core reads it from GCM, non-interactively and with no lock held, just
  before a review start, a `review_fetch_file` call, and a credentialed run,
  then checks that the settings did not change meanwhile. A GCM account's
  REST requests send `Authorization: Bearer`, or Basic with the GCM username
  for the Azure DevOps kinds.
- A token that cannot be read stops the operation. There is no fallback to
  another token or to no token, and a host without a token cannot be used.

### GitHub sign-in

A `github` host's token can come from **Sign in with GitHub** instead of a
pasted token
([ADR-0148](adr/0148-sign-a-github-review-host-in-through-the-oauth-device-flow.md)).
Since 0.97.0 the **Source control** page offers no new GitHub sign-in, because
it needs an OAuth app that the operator registers; **Log in with your
browser** through GCM replaces it, and an account that signed in keeps
**Sign in with GitHub again**. The trusted CLI command stays.

- The operator registers an OAuth app on GitHub once, with **Enable Device
  Flow** ticked, and gives OMGCode its client ID, which is public. No client
  secret is asked for or stored. The steps are on the `settings` card.
- The sign-in uses GitHub's device flow and asks for the `repo` scope: read
  access to every repository the account can reach, private ones included,
  and write access wherever the account itself may write, in repositories of
  organizations that allow the app as well. A native confirmation, or the
  CLI's own command, says so first.
- Requests go only to `https://github.com/login/device/code`,
  `https://github.com/login/oauth/access_token`, and
  `https://api.github.com/user`. A device code that names any other
  verification address is refused, and only
  `https://github.com/login/device` is opened in the browser. The poll
  interval is 5 to 60 seconds and a code lives at most 30 minutes.
- No settings lock is held while the operator is on GitHub. The tokens are
  recorded with the revision the operator started from, so a settings change
  made meanwhile is refused as stale and nothing is recorded; GitHub has
  issued the token by then, so the error names the revoke page below.
- A name no host has adds a `github` host. A `github` host's pasted token or
  earlier sign-in is replaced, and its items deleted. Pasting a token with
  **Set token…** or `review-host set-token` ends the sign-in. Another kind
  is refused.
- The record names the client ID, the account identifier and login, and the
  granted scopes. Expiring tokens are kept in two rotating slots under a
  per-binding lock, as the ChatGPT sign-in keeps its own. A review start
  tries to refresh the addressed host's token, and a chat turn with tools the
  tokens of hosts its workspace can load, when less than an hour is left,
  with the settings store released; no other host is contacted. A refresh that
  GitHub refuses with `incorrect_client_credentials` or
  `device_flow_disabled`, which refuse the client before any token is
  looked at, leaves the old token usable and stops nothing. A
  `bad_refresh_token` or `invalid_grant` answer, or a refresh token past
  its recorded expiry, ends the sign-in. Any other outcome, such as no
  answer while GitHub is unreachable, a failed status with no OAuth answer,
  which a proxy may send after GitHub handled the request, `access_denied`,
  `expired_token`, an OAuth error code OMGCode does not name, or a success
  answer that cannot be used, may have ended the old token there, so the
  token is
  refused as `github_refresh_unfinished` until a later refresh stores a new
  pair; the next review or tool turn sends one. Until then a refusal of that
  retry, of any kind, keeps the old token refused. A cancel before the
  request is sent leaves no marker. A token without an expiry has no refresh
  token, so such a marker on it is reported as `signin_required`. A token
  with less than a minute left is
  refused as `github_token_expired`, and an ended sign-in, or one whose
  refresh token is past its recorded expiry (even while a refresh marker
  remains), as `signin_required`; both say to sign in again. A refresh also ends the old
  access token on GitHub, so an operation that loaded it earlier may be
  refused there and has to be run again. A refresh answer that names scopes
  without `repo` is not stored, and the sign-in ends.
- A token granted without the `repo` scope is not recorded
  (`github_scope_missing`). A cancel or failure after GitHub issued the token
  and before recording starts leaves it unrecorded, and the error names the
  revoke page below; once recording has started, a cancel is too late. A
  token poll whose answer was lost, cut short, a failed status, or not the
  documented shape may have carried a token, so it fails as
  `github_token_uncertain` and names the revoke page too; only an OAuth
  error answer, or an expiry or cancel between polls, shows none was issued.
  A binding write that may not be recorded names the new item, which
  `review-host list` shows if it was.
- OMGCode cannot revoke a token on GitHub, because that needs the app's
  client secret. Removing or replacing a host deletes its tokens here only;
  the operator ends the app's access at
  `https://github.com/settings/connections/applications/<client ID>`, which
  the confirmation, the CLI output, and the host card name.
- No real GitHub sign-in, refresh, or account read has been run.

### Registration

- **Trusted CLI.** `omgcode review-host add <name> --kind <kind>
  [--base-url <url>] [--organization <organization>] [--username <name>]
  --revision <n>` reads the token from standard input. `review-host log-in
  <name> [--kind <kind>] [--base-url <url>] [--organization <organization>]
  [--username <name>] --revision <n>` logs an account in through GCM, adding
  one when `--kind` is given, and logs a recorded one in again otherwise. `review-host list` prints the hosts without
  tokens. `review-host remove <name> --revision <n>` removes the record and
  its token and closes the host's reviews. It deletes no review folder: the
  CLI cannot see a turn or a `review_fetch_file` call that the desktop
  application runs in one of those reviews, so it reports every closed review
  as `review_removal_incomplete`, and removing the review in the desktop
  application, which first stops its own turns, deletes the folder and the
  ledger. `review-host set-token <name> --revision <n>` replaces a host's
  token, read from standard input. The contract first omitted it, but without
  it an expiring token could only be replaced by removing the host and closing
  its reviews. It stores the new item, records the binding, and then deletes
  the old item, as for a provider's key. It closes no review: a review reads
  the new token at its next call. The desktop's **Set token…** also asks the
  review starts in flight to stop; the CLI cannot see them.
  `review-host sign-in-github <name> --client-id <id> --revision <n>` signs a
  `github` host in ([GitHub sign-in](#github-sign-in)): it prints the code and
  `https://github.com/login/device` to standard error, opens the browser, and
  cancels on Ctrl-C.
- **`settings` window.** **System → Source control** has **Add account…**,
  with a provider list and a choice of **Log in with your browser** (GCM, the
  default) or **Paste a token** (ADR-0149). Rust shows a native confirmation
  that names the kind, the REST origin, and that the token will be sent there
  and PR files downloaded from there; a GCM login's confirmation names GCM. **Remove…**
  is confirmed natively too, and its confirmation names how many reviews it
  closes. **Set token…** on a host's card replaces its token with no
  confirmation, because the token goes only to the origin the host already
  records. The window checks a token's shape before any dialog (not empty, not
  over 16 KiB, no control character), and core then accepts only 1 to 4,096
  bytes of visible ASCII without a space. A GCM account's card names its
  login and has **Log in again**; a token account's card has **Log in with
  your browser**, which changes it to a GCM login. A host signed in with
  GitHub shows its login, scopes, client ID, the revoke page as text, and
  **Sign in with GitHub again**. Every card names the workspaces that use the
  account.
- **Identity.** Each host record gets an immutable identifier when it is
  added. A review binds that identifier, not the name (see
  [the review's binding](#binding-a-review-to-its-host)). A name is 1 to 32
  characters of `[a-z0-9-]`, starting with a letter or digit, and can be
  reused after a removal; the new record gets a new identifier. At most 16
  hosts exist. Since 0.97.0 several hosts may share a kind and endpoint (and
  organization); two GCM logins of one endpoint cannot share a username. An
  address that two such accounts match is refused with
  `review_address_ambiguous`, because **New Review** has no account choice
  yet.
- **Adding** follows the provider credentials' order
  ([provider authentication](provider-authentication.md)): the token is stored
  in the native store first, then one control-journal record adds the host and
  its binding. A write whose outcome is uncertain keeps the stored item and
  reports `credential_binding_uncertain`, so a binding never names an item
  OMGCode deleted.
- **Removing** follows `provider-profile-remove`. One control-journal record
  removes the host and ends its binding; it also closes every review bound to
  the host ([closing a review](#closing-a-review)). Only then is the native
  item deleted. An item that cannot be deleted is reported with
  `credential_orphaned` and its identifier, and stays inert: no record names
  it, so nothing sends it. A removal record whose write failed after it began
  may be on disk, and replay then removes the host, so `review-host list`
  no longer shows the item: that is `credential_removal_uncertain`, which names
  the kept item and deletes nothing.
- A recorded endpoint is never edited. Replacing it means removing the host,
  which removes its token and closes its reviews, and adding it again.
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
- **Redirects.** No redirect is followed, not even one within the REST
  origin (ADR-0177). Every `3xx` answer fails the request with
  `review_host_redirect` before a second request is sent, whether its target
  is another origin, another scheme of the same host, a URL with a user name
  or a password, a path on the same origin, or missing. An adapter asks for
  a resource's final path itself, built from its own segments. The token
  therefore goes only to the URL the adapter built.
- **Methods.** Fetching uses `GET` only. Posting uses only the requests listed
  under [Posting](#posting). No request deletes, approves, votes, merges, or
  changes a PR's state.
- **Bounds.** A JSON response is at most 8 MiB. A file download stops after
  1 MiB and one byte. Connecting times out after 10 seconds and a request after
  60 seconds.
- **Pacing.** A review keeps at most 4 requests in flight. Adapters honour
  `Retry-After` and the hosts' rate-limit headers, keep GitLab raw-file
  requests below 250 a minute per project (GitLab.com documents 300, and a
  self-managed instance sets its own; ADR-0145 did not build this, see
  [Increment 4b as implemented](#increment-4b-as-implemented)), and
  retry one request at most 5 times before failing it with
  `review_host_rate_limited`. The client (increment 3) keeps the four-request
  limit, refuses every redirect, enforces the bounds above, and gives an adapter only
  the `Content-Type`, `Link`, `Retry-After`, and rate-limit headers it needs.
  Pacing, retries, and `review_host_rate_limited` belong to the adapters. Every
  adapter fetches one request at a time, so none has more than one in flight.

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
before the review is recorded removes its folder and creates no session.

1. **PR metadata.** Title, description, author, state, the target repository,
   the source repository (a fork when it differs), and the head commit.
2. **Base commit.** The commit the host's own PR diff compares the head with,
   normally the merge base: GitLab's `diff_refs.base_sha`, Azure DevOps
   iteration changes compared with the merge base (`$compareTo=0`), and the
   Bitbucket Data Center merge-base resource. GitHub's compare endpoint
   (ADR-0144) and Bitbucket Cloud's merge-base resource (ADR-0145) are the
   others.
3. **Changed files.** For each file, in the host's order, until 1,000 files or
   the end of the list: its status, its `old_path` (absent for an added file),
   and its `new_path` (absent for a deleted file). A rename has both, and they
   differ. Core also keeps, apart from these, the path fields exactly as the
   host reported them, because the posting adapters send those: a GitLab
   `text` position requires both `old_path` and `new_path`, even for an added
   or deleted file. Core writes one line per file to `pr/files.txt`, numbered
   from 1 in that order.
4. **Head tree.** Names and kinds only, up to 100,000 entries.
5. **Whole files.** The base version of each changed file that has one, read
   at `old_path` from the target repository, and the head version, read at
   `new_path` from the source repository, each at its recorded commit:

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

A file's **review path** is its `new_path`, or its `old_path` when the file was
deleted. The base version is stored under `pr/base/<old_path>` and the head
version under `pr/head/<new_path>`; each set comes from one commit's tree,
where no path is both a file and a folder. The diff is stored by the file's
number in `pr/files.txt`, as `pr/diff/<number>.diff` with four digits (`0001`
to `1000`), never by its path: changed files `a` and `a.diff/x` would
otherwise need `pr/diff/a.diff` to be both a file and a folder. Drafts name a
file by its review path, and the posting adapters send the host's own path
fields wherever the host takes them (GitLab's `old_path` and `new_path`,
Bitbucket Data Center's `srcPath`).

### Binding a review to its host

`review.json` and the `review.started` event record the host record's
identifier, its REST origin, the repository identity (target and source), and
the PR number. Every on-demand fetch and every post first requires that a
host record with that identifier still exists and that its REST origin is
unchanged. Otherwise nothing is sent and the result is `review_host_changed`.
A name is never resolved again, so a host removed and added again under the
same name cannot receive another review's drafts or requests.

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
host's order and is marked partial. The list also ends, marked partial, when
the records of the files fetched so far could no longer fit `review.json` or
`pr/files.txt` within their 1 MiB limits, which a thousand changed files with
256-byte paths and notes can reach: the fetch counts the largest record a file
can have before it downloads the file, drops the notes of a link or submodule
record that no longer fits, and stops before a file whose record would not fit
even without them. The manifest records the total when the host reports one. The session header, the **Drafts** tab, and the **Post**
confirmation say "Partial: N of M changed files". A host's own cap can make a
review partial sooner (GitLab's default is 1,000 diff files).

**Content left out.** A changed file whose status calls for a base or head
version that was not `stored`, for any outcome in the table above, has no
stored diff either. The review is then marked incomplete, and the manifest
counts those files by outcome. The session header, the **Drafts** tab, and
the **Post** confirmation say "Incomplete: K changed files without stored
content" with the counts by outcome. `pr/files.txt` gives each file's
outcomes. A review can be both partial and incomplete, and each surface shows
both notes.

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
    files.txt              changed files: number, status, paths, outcomes
    tree.txt               the head tree, one path per line
    base/<path>            whole file at the base commit
    head/<path>            whole file at the head commit
    diff/<number>.diff     unified diff, 3 lines of context
  fetched/<path>           files fetched on demand, at the head commit
  scratch/                 the model's only writable folder
  .OMGCode/                checkpoints of scratch edits, never visible to the model
```

- The folder lies outside every workspace the operator registers and every
  folder the operator grants: core refuses to register a workspace or grant a
  folder that contains a review folder or lies inside one. It is itself the
  root of one application-owned review workspace, whose fixed rules
  ([The review workspace](#the-review-workspace)) decide what reaches it. It
  is never granted to a sandbox, and nothing runs in it.
- Repository paths are untrusted. A path is stored only when every component
  passes the file broker's portable-name rule, none is `.git`, `.OMGCode`, or
  a Windows device name (`COM0` to `COM9` and `LPT0` to `LPT9` included), and
  it does not collide, ignoring case, with a path already stored for the same
  version. Otherwise its outcome is `unportable_path`. Case is folded through
  each character's simple uppercase and then lowercase, so `µ` and `μ`, or `ς`
  and `σ`, count as one letter, and `.gıt` as `.git`; `ß` and `ss` stay apart,
  as on a volume. A volume can still hold an entry that the fold missed: a
  write that finds one fails exclusively, leaves that entry as it is, and the
  version's outcome is `unportable_path`, not an end to the fetch. Files are
  written through the broker's anchored exclusive create, never by joining
  text onto a host path.
- Only core writes `review.json`, `pr/`, and `fetched/`. The model's write
  tools reach only `scratch/`; core enforces that as a path limit, not only as
  a preference.
- `.OMGCode` keeps the checkpoints of scratch edits. The file broker refuses
  it as a path at any depth and a listing shows it as blocked
  ([file access](file-access.md)), so the model can neither read nor list it.

### Closing a review

A review closes when the operator chooses **Remove review…** (after a native
confirmation), when its host is removed, or when its bound host record no
longer matches. Closing follows the security rule for narrowed access: block
new work, stop work that holds the access, and observe cleanup before
reporting success.

1. Core records the closing in the control journal, in the same record that
   removes the host when that is the cause. That record also ends the review
   workspace record (see [The review workspace](#the-review-workspace)).
   Starting a turn or a post, and dispatching any tool call of a review
   session (read, list, the file-write tools, `review_fetch_file`, and
   `review_draft_comment`), first checks that the review workspace record is
   active, under the same lock that writes the closing record. Once that
   record is written, nothing starts or dispatches. That includes the next
   call of a turn that began before the closing. Such a call is refused with
   `review_closed`, recorded as refused, and ends its turn. The **Files** and
   **Context** tabs show nothing from the folder, and **Post review…** is
   withdrawn. The session journal gains `review.closed` once its turn has
   ended.
2. A running turn is cancelled, which also ends a fetch it started, and core
   waits for it to end. A tool call dispatched before the closing record
   finishes first, because read, list, and file-write calls cannot be
   interrupted. Closing never reports success before the turn has ended. A
   running post is not cancelled, because a cancelled
   request could leave its outcome unknown; **Remove review…** refuses with
   `post_running`, and removing the host waits for the post to finish.
3. After cleanup is observed, core deletes the folder, then the review's fetch
   ledger and the two files beside it (`<id>.ledger.tmp` and
   `<id>.ledger.lock`). When cleanup is not observed within 60 seconds, or the
   folder or a ledger file cannot be deleted, the review stays closed and the
   result is `review_removal_incomplete`, which the operator can retry. Each
   review is judged on its own: a host's removal that closes several reviews
   finishes those whose turns ended and leaves only the others. A
   folder counts as deleted when nothing is left at its place, not when the
   deletion fails with a name that is not found. A start also deletes the
   ledger files of a closed review whose folder is gone, and the folder of a
   closed review that is still the recorded one, once they are a day old: a
   start that failed before it had a session, and could not delete its folder,
   leaves a closed review that no session can retry.

The session journal stays, like any session's history, and can be archived. It
is a record: a closed review runs no turn, and its drafts cannot be posted.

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
([session storage](session-storage.md)). A review folder cannot be an ordinary
registration. A registered workspace must lie beneath the development root,
which must not overlap application storage
([workspace settings](workspace-permissions.md)). On Windows, registering one
also grants its container read-write on the folder, and no grant may overlap
application storage ([execution](execution.md)). Each review therefore gets a
**review workspace record** of its own kind in the control journal, created by
core when the review starts and ended by the record that closes it.

It keeps these rules of a registration:

- a random UUIDv4, which `session.started` records;
- the folder's canonical path and identity (volume, file ID, and creation
  time), checked again at every binding;
- the file broker's anchored access, scoped to the folder;
- the model action journal;
- checkpoints in the folder's own `.OMGCode`.

It differs in these ways:

- **Creation.** Only core creates it. `workspace register` and the `settings`
  window cannot.
- **Root.** A binding checks membership in `<data_root>/reviews-v1/`, not in
  the development root.
- **Containers.** It has no container. No grant is recorded for it, because
  nothing runs in it and no sandbox reaches it.
- **Preferences.** Its preferences are the fixed values below, not saved
  settings.
- **Operator workspaces.** It shares no grant, profile, folder, or setting
  with an operator workspace.

Its fixed rules:

- **Fixed preferences.** `model_tools` on; `read` at `allow`; `write` at
  `allow`, with every file-write tool limited to `scratch/`; `execute`, `git`,
  `web_fetch`, `host_services`, and task networking at `deny`. No granted
  folders, toolchain profiles, container grants, web hosts, or workspace
  instructions.
- **Not configurable.** Every settings command that names a review workspace
  is refused with `review_workspace_fixed`. It is not listed on the workspace
  pages or in the **New session** dialog.
- **Instructions.** Global custom instructions apply as in any session.
  Project instructions are never loaded: the folder root has no `AGENTS.md`,
  and the PR's own `AGENTS.md` under `pr/head/` is untrusted PR content.

### Tools

A review session offers 10 tools, within the limit of 13 tool definitions,
and never `memory_propose` (ADR-0169):

| Tool | Reaches | Approval |
| --- | --- | --- |
| Read, list | The review folder, except `.OMGCode` | None |
| Create, edit, multi-edit, rename, delete, directory | `scratch/` only | None |
| `review_fetch_file` | One path listed in `pr/tree.txt` | None |
| `review_draft_comment` | The review's drafts | None |

The command, web fetch, and Git read and write tools are not offered.

**`review_fetch_file`** takes `{"path": "<path>"}`. The path must equal a file
line of `pr/tree.txt`; otherwise the recoverable result is `path_not_in_tree`.
Core downloads the whole file at the head commit from the source repository
into `fetched/<path>`, with the same outcomes as a fetch, and answers as the
read tool would. A review allows 500 calls and 64 MiB; after that the result is
`review_fetch_limit`. One call at a time changes a review's ledger, so a call
made while another of the review runs is refused with `review_busy` before any
request is sent, and the budgets cannot be overrun. A host record that no longer matches the review's
binding gives `review_host_changed`, and an unreadable token
`review_host_unavailable`. Because the path must already be listed, the model
cannot put text of its choosing into a request URL. The host still sees which
listed files are fetched.

**`review_draft_comment`** takes an `operation` of `add`, `replace`, or
`delete`, a `draft_id` for the last two, and for `add` and `replace`:

- `kind`: `summary` or `inline`. A review has at most one summary and 100
  drafts.
- For `inline`: `path` (a changed file's review path), `side` (`head` or
  `base`), `line`, and an optional `start_line` in the same hunk. A `head` line
  is numbered in the head version, at `new_path`, and a `base` line in the
  base version, at `old_path`. Every line must be one that the file's stored
  diff shows: added or context lines on `head`, removed lines on `base`.
  Otherwise the recoverable result is `line_not_in_diff`. Requiring a diff
  line on every host is deliberately narrower than some hosts need.
- `body`: 1 byte to 8 KiB of UTF-8, with no control character other than tab
  and line feed, and no bidirectional embedding, override, or isolate (U+202A
  to U+202E, U+2066 to U+2069), which could show the operator a comment that
  differs from the stored one. Each carriage return and line feed pair is
  accepted as one line feed before the body is checked and recorded; a lone
  carriage return is refused.

The tool's argument JSON may be up to 32 KiB, the limit the create, edit,
multi-edit, and Git write tools already have
([session storage](session-storage.md)); every other tool keeps 4 KiB. The
limit applies to the JSON as received, not to the decoded body. In the
shortest form, where each character JSON requires to be escaped takes its
two-byte escape and only non-ASCII characters may also be written as `\u`
escapes, an 8 KiB body takes at most 24 KiB of JSON: three bytes for each
byte of a 2-byte character, or of a 4-byte one written as two `\u` escapes.
JSON also allows any ASCII character as a six-byte `\u` escape, so a call
that escapes plain text can exceed 32 KiB with a body under 8 KiB. That call
is answered with the recoverable `arguments_too_large` result, which names
the limit
([ADR-0099](adr/0099-recover-from-rejected-tool-calls-and-raise-write-tool-argument-limits.md)),
and the turn continues. The result of a valid call names the draft and its
revision. The tool posts nothing.

### PR context

When the review starts, core records, as the session's first message, one
labelled untrusted message, built from `review.json`, of at most 16 KiB, the bound the journal already sets for a
recorded tool message ([session storage](session-storage.md)). It is built in
a fixed order, so the same review always gives the same text:

1. The host kind, repository, PR number, base and head commits, author, state,
   any partial or incomplete note, and the folder layout.
2. The title, and the description's first 4 KiB. The description's lines
   each start with `| `, a line says where the description ends (`End of
   description.`), and the changed files follow that line, so a description
   cannot add a field, end itself early, or add a file to the list: only a
   line that does not start with `| ` is the review's own.
3. One line per changed file, in the host's order, with its number and review
   path, while the message stays within 16 KiB, then one line saying how many
   more files `pr/files.txt` lists.

It is recorded once as a `review.context` event, with a `complete` flag that
says whether every changed file fit. Replay places it before the first user
message as the same labelled untrusted text, and compaction keeps it as
untrusted evidence ([context management](context-management.md)). The model
reads the rest through the read tool.

### Review skill

- The skill chosen in the dialog is bound when the review is created: the
  session's `session.started` event records its identifier, name, and
  `SKILL.md` digest as `review_skill`, atomically with the session's creation
  (ADR-0142). `review.started` refers to that binding and does not repeat it.
  Core implements the binding (`create_with_review_skill`); starting a review
  is its only caller outside tests (increment 4a).
- Each turn loads it as a labelled untrusted message that is never journaled
  and rechecks it, as [skills](skills.md#implemented-subset-phase-f1)
  describes for `chat --skill`. A withdrawn skill ends the turn with
  `skill_withdrawn`. The first version cannot bind another skill to the same
  review.
- The composer's per-turn skill selection is not offered in a review session:
  `session_skills` lists none for a bound session, read from the session
  index, which records the bound skill's name (ADR-0142, implemented). Core
  refuses a well-formed selection in a bound session with
  `skill_selection_not_offered`, after the shape checks every session gets.

### Journal

These session events are added. Session schema version 3 is unchanged; older
versions refuse a journal that has them. `session.started` also gains the
optional `review_skill` binding (ADR-0142, implemented), which older versions
refuse in the same way.

| Event | Records |
| --- | --- |
| `review.started` | Review identifier; the host record's identifier, name, kind, and REST origin; the target and source repositories; the PR number; base and head commits; the counts, the partial flag, and the incomplete counts by outcome; and the manifest's SHA-256 |
| `review.context` | The PR context text (at most 16 KiB), its SHA-256, and the `complete` flag |
| `review.draft_set` | Draft identifier and revision, author (`model` or `operator`), kind, path, side, lines, and body |
| `review.draft_deleted` | Draft identifier, revision, and author |
| `review.post_started` | The drafts revision posted and the head commit checked |
| `review.post_result` | Per draft: `posted` with the host's comment identifier, `failed` with a code, or `uncertain` |
| `review.closed` | Why the review closed (`removed`, `host_removed`, or `host_changed`) and whether its folder was deleted |

The model action journal records each review-session call with the review
identifier, and `actions list --review <review_id>` lists them. Every such call
follows untrusted PR content.

Increment 4a writes `review.started`, `review.context`, `review.draft_set`,
`review.draft_deleted`, and `review.closed`. The two `review.post_*` events
belong to increment 5. The desktop writes `review.closed`, after the review's
turns end; a review closed from the trusted CLI (removing its host) does not
open session journals, so its journal lacks the event until the desktop
closes the review again. The control record is the authority for whether a
review is open.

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

1. Core checks the review's host binding, then reads the PR's head commit
   again. If it moved, nothing is posted and the result is `pr_head_moved`.
2. Rust shows a native confirmation that names the host, repository, PR
   number, head commit (12 hexadecimal characters), the numbers of inline and
   summary comments, and any partial or incomplete note. It says the comments
   are posted as
   the account that owns the token and that OMGCode cannot remove them.
3. After the confirmation, immediately before the first posting request, core
   checks the binding, the drafts revision, and the head commit again. A
   changed draft fails the post with `drafts_changed`, and a moved head with
   `pr_head_moved`; either way nothing is sent.
4. Core posts the drafts recorded at that revision.

A commit pushed after the last check is not detected. GitHub's `commit_id`
keeps that review on the reviewed commit; on the other hosts a comment can
then land on a newer diff, and the host may mark it outdated.

| Kind | Requests | Atomic |
| --- | --- | --- |
| GitHub | One `POST pulls/<n>/reviews` with `event: COMMENT`, `commit_id` set to the reviewed head, the summary as `body`, and inline drafts as `comments[]` (`path`, `line`, `side` `LEFT` or `RIGHT`, `start_line`, `start_side`) | Yes |
| GitLab | One `POST merge_requests/<iid>/discussions` per inline draft, with a `position` built from `diff_refs` (`position_type: text`, `base_sha`, `start_sha`, `head_sha`), the `old_path` and `new_path` GitLab reported, and `new_line` for an added line, `old_line` for a removed one, or both, from the stored diff, for a context line; then the summary, if there is one, as `POST merge_requests/<iid>/notes` | No |
| Azure DevOps | One `POST pullRequests/<id>/threads` per draft; inline threads carry `threadContext` and `pullRequestThreadContext` (iteration and `changeTrackingId`) | No |
| Bitbucket Cloud | One `POST pullrequests/<id>/comments` per draft; inline comments carry `inline` (`path`, `to` or `from`) | No |
| Bitbucket Data Center | One `POST pull-requests/<id>/comments` per draft; inline comments carry an `anchor` (`diffType: EFFECTIVE`, `path`, `line`, `lineType`, `fileType`) | No |

**GitLab draft notes are not used.** `draft_notes/bulk_publish` publishes
every pending draft note of the token's user on the merge request, not only
the ones a post created. A draft note that the same user starts in GitLab or
another client after any check OMGCode makes would be published with the
review: text the operator never confirmed here. Publishing draft notes one at
a time would avoid that, but it is no more atomic than discussions and leaves
pending notes on the host when a post stops part way. Each inline draft is
therefore its own discussion, so a post publishes only the text it sends. Each
discussion is visible, and may notify the merge request's participants, as
soon as it is created.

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
[ADR-0136](adr/0136-group-the-settings-window-into-six-pages-of-cards.md).
Increment 2 added the group with **Review skills**, and increment 3
(ADR-0143) added **Review hosts** before it. Since 0.97.0 that page is
**Source control**, the last page of **System** (ADR-0149).

- **Source control**: **Add account…** in the page header and one card per account with
  its name, kind, REST origin, organization, whether its token is readable, the
  recommended scopes behind the information button, and **Remove…**. The
  add form shows numbered steps for creating a token on the chosen kind's
  host under the **Kind** select and changes them with the kind, and each
  host's **Set token…** shows its kind's steps (ADR-0146). The steps are
  plain text with no link and follow each host's documentation as read on
  2026-12-05. The menu path is from that documentation. The GitLab address
  pattern is documented; the GitHub and Bitbucket Cloud addresses were not on
  the pages read and are unverified, and Azure DevOps and Bitbucket Data
  Center get the menu path only.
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
3. A host token goes only to that host's REST origin, follows no redirect,
   and never reaches the model, a journal, or a log. It
   crosses the `settings` webview only once, as it is typed, and is kept in
   no webview state.
4. The review folder is outside every operator workspace and granted folder
   (a registration or a grant is refused for a directory that holds the review
   folder root or lies inside it, also before the first review has created the
   root: then for a directory that holds the folder the root will be created
   in),
   is the root of its own fixed review workspace record, not an ordinary
   registration, has no container and is never granted to a sandbox, and the
   model writes only in `scratch/` and never sees `.OMGCode`.
5. A review is bound to its host record's identifier, never its name. Removing
   that host, or finding its record changed, closes the review (replacing its
   token closes none): no tool call dispatches after the
   closing record, and its turns are stopped and joined. Only then is its
   folder deleted. When that cannot be completed, the review stays closed with
   its folder left on disk, and the result is `review_removal_incomplete` until
   a retry deletes it.
6. Only a self-hosted host that the operator recorded may resolve to a private
   address, and never to a loopback or link-local one.
7. Posting needs the operator's click, a native confirmation, and an unchanged
   head commit, checked again after the confirmation. It is recorded per
   draft, it never uses a host call that can publish anything but the text it
   sends, and an uncertain post is never retried automatically.

Not provided:

- Protection from a host or a host operator that is itself hostile.
- Hiding which listed files the model fetched from the host.
- Withdrawing a posted comment. OMGCode never deletes host comments.
- Protection from a misleading draft. The operator's reading of each draft
  before **Post** is the control.

## Increment 4a as implemented

Where this contract leaves a choice open or the implementation differs, this
list is authoritative for increment 4a. ADR-0144 records the reasons.

- **Identifiers.** The review identifier is also the review workspace's
  identifier, the folder's name under `reviews-v1/`, and the `workspace_id` of
  the review's session. A session is a review session when that workspace is a
  review workspace, open or closed.
- **Start.** The start parses the address, refuses a host kind without an
  adapter, checks the review skill binding, loads the token, releases the
  settings lock, creates the folder, fetches, and only then records the review
  workspace and the session. The session's title is `<repository>#<number>`;
  the PR's own title is shown as inert text and never used. A failure or a
  cancel deletes the folder and ledger and closes any record already written.
  A cancel is looked at for the last time just before the review is recorded;
  after that the start sends nothing and finishes, so a cancel that arrives
  then ends no start, and the review is open for the operator to remove.
  A folder with no record, left by a crash, is deleted by the next start once
  it is a day old.
- **Fetch limits.** Fetching is sequential: a large PR takes minutes, and the
  dialog shows progress and **Cancel**. A manifest path over 256 bytes is
  `unportable_path`. Content that is not UTF-8 or holds a NUL is `binary`.
  `pr/tree.txt` lists only portable paths and stops at 1 MiB, so it can list
  fewer than 100,000 entries; the manifest records how many the host reported
  and whether the listing is complete. Two different, non-empty versions of a
  file are compared only when each has at most 50,000 lines: the comparison
  cannot be cancelled and takes more than a minute on 1 MiB of lines drawn
  from a few values, in a debug build. A pair over the limit has the diff
  outcome `too_large` and no stored diff, and both versions are stored.
- **GitHub.** The merge base comes from the compare endpoint, with no
  fallback if that fails. A head tree answer over 8 MiB gives an empty,
  incomplete listing. A file's bytes come from `git/blobs/{sha}`. The start
  looks paths up in the commit's tree and asks the contents API only for an
  entry a truncated tree does not list. An on-demand fetch matches the path
  against the stored `pr/tree.txt`, then asks the contents API for that one
  entry, so a call never reads a whole repository's tree.
- **Retries.** A 429, a 403 with `Retry-After` or an exhausted rate limit, and
  a 502 to 504 are retried at most five times. A wait over 60 seconds ends the
  fetch with `review_host_rate_limited`. Each attempt counts against the 6,000
  requests. A 401, a rate limit, or ten failed versions in a row end the fetch
  with `review_host_failing`, whose text names which of the three it was
  ([ADR-0146](adr/0146-say-why-a-review-could-not-reach-its-pull-request-and-show-how-to-create-a-token.md)).
- **Failure text.** The start dialog shows core's text and code. The text
  says what an access status usually means, because GitHub, GitLab, and
  Bitbucket answer a private repository the token cannot see with 404, not
  401: a 401 says the token was refused and should be replaced, a 403 that the
  token lacks a scope or the organization has not approved or authorized it,
  and a 404 that the pull request does not exist or the token cannot see its
  repository. An address that no recorded host owns says that nothing was
  sent and names **Settings > System > Source control** (ADR-0149), with its own text when
  no host is recorded at all. `review_fetch_file` gives the model the same
  meaning for 401, 403, and 404. The codes are unchanged, and no text holds
  the host's words, the address, or the token (ADR-0146).
- **On-demand fetch budget.** `review_fetch_file` is limited to 500 calls and
  64 MiB for a review, counted in `reviews-v1/<id>.ledger`. A damaged ledger
  refuses the call instead of resetting the count. A path over 256 bytes is
  refused as `unportable_path` before the ledger or the host is touched, as at
  the start, so the ledger stays bounded. A call holds an exclusive lock on
  `reviews-v1/<id>.ledger.lock` for its whole run (`review_busy` for a second
  one). The call counts before its request and the file's bytes after the file
  is stored. When the ledger could not be saved after a file was stored, a
  retry finds the file at its name: if its bytes are the bytes the host sends,
  the retry counts it, and any other bytes are `review_unavailable`, never
  replaced.
- **Limits.** At most 32 reviews are open. A closed review keeps its record, so
  at most 1,024 are recorded in all; a start that finds either limit reached
  is refused before it creates a folder or sends a request, with
  `review_refused` for the open limit and `review_limit_reached` for the
  record limit. Nothing yet removes a closed review's record, so the record
  limit ends reviews for good.
- **Known limits.** None of these was found to leak a token or widen access.
  - The fold does not normalize Unicode, so a composed and a decomposed letter
    are two names here and on NTFS, and would be one on a volume that
    normalizes; the write then fails exclusively and records `unportable_path`.
  - `pr/files.txt` is the authoritative list of changed files. The PR context
    message lists them too, after the line that ends the description.
  - A failed start closes the record it wrote on a best-effort basis. If the
    settings store cannot be opened a second time, the record stays open with
    no folder and no session, and holds one of the 32 open slots until its
    host is removed.
  - A file whose path is refused is listed with its path as visible text
    (`pr/files.txt` and the PR context show a control, bidirectional, separator,
    or byte order mark character as a numbered escape), so no draft can name it.
    No character that the list escapes is in a path that is stored, so the path
    a draft names is the path the list shows.
  - A start has no overall deadline beyond its request budget and its
    cancel; the sweep of unrecorded folders ages a folder by its creation
    time, so a fetch that runs for more than a day could lose its folder to a
    start in another process.
  - A deletion checks that the folder is the recorded one, then deletes it by
    name. A process of the same user that can write into the review store
    could swap the folder between the check and the deletion; the check guards
    against a stale record, not against such a process, which can already
    read the folder. A start that fails deletes the folder it created by name
    without the check, because no record exists yet to compare with, and a link
    in its place is removed, not entered.
  - A start that fails after its review was recorded closes the record. When
    the settings store cannot be opened for that, the record stays open without
    its folder, and one of the 32 open reviews is used until its host is
    removed.
  - A host's removal or token replacement asks the starts in flight to stop
    once it is recorded, and never for a change that is refused. It does not wait
    for them: a start sends at most the request it is in before it sees the
    cancel, with the token it loaded, to the host's own REST address. A start
    that passed its last check, which core makes under the settings lock just
    before it records the review, records it: after a removal, core's check of
    the host refuses it; after a replacement, the review reads the new token
    from then on. Replacing a token here does not revoke the old one at the
    host, which stays valid there until the operator revokes it.
  - A start that has recorded its review writes nothing into the review
    folder: it writes the fetched files before the record, and after it only
    creates the session. A host's removal that closes the review and deletes
    its folder in between therefore meets no writer, and the removal does not
    join the start. The start then fails with `review_session_failed` because
    its folder is gone, or it creates a session for a closed review, and
    removing that review records what is missing. On Windows the start's own
    handle keeps the folder from being deleted until the start ends, so the
    removal reports `review_removal_incomplete` for that review and a retry
    deletes it.
- **Drafts.** A draft the operator edited is `draft_operator_owned` for the
  model, which can neither replace nor delete it. A path the review's diffs do
  not name, a file with no stored diff, or a line outside the stored diff is
  `line_not_in_diff`. No interface shows drafts yet, and nothing posts them.
- **Closing.** Creating or closing a review does not change the settings
  revision. Each review uses at least two of the control journal's 4,096
  events. A `host_changed` closing is written by the tool dispatcher when it
  loads the host and finds the record changed.
- **Project instructions.** A review never loads the workspace's `AGENTS.md`.
- **PR context.** The context message is recorded when the review starts, as
  the session's first message, not at the first turn. A review's `review_info`
  shows it with the manifest's counts, and the header reads the title,
  author, and state from `review.json` for an open review only, through the
  review's recorded folders and only while the file's digest is the one
  `review.started` recorded; a closed review shows none of them (a read that
  began just before the review closed may still return them once, to the
  operator's window only). They are the host's words, escaped to one line and shown as inert text, and they are in no
  journal.
- **Right-hand panel.** **Files** (titled "Review folder"), **Context** (the
  token estimate), and **PR context** (the recorded context message and the
  counts, as plain text). The **Drafts** tab arrives with increment 5.
- **Tests.** The pipeline, the tools, closing, and the start are tested
  against loopback fixtures built with test-only client constructors. Nothing
  was run against GitHub or a GitHub Enterprise Server instance.

## Increment 4b as implemented

Where this contract leaves a choice open or the implementation differs, this
list is authoritative for the other adapters, with
[Increment 4a as implemented](#increment-4a-as-implemented) for what they
share. ADR-0145 records the reasons. **No adapter has run against a real host**:
every request and response shape was read from the host's documentation on
2026-12-04 and is tested against loopback fixtures built with test-only client
constructors.

- **Every request.** A `GET` built from path segments and query pairs. An
  adapter never requests a URL, host, or scheme that a response names. Where a
  host paginates with a link (GitLab's `Link` header, Bitbucket Cloud's
  `next`), the adapter reads one page token or number from it and builds its
  own request on the recorded origin; a link to another host is never
  requested, and a repeated or non-advancing token or position ends the list.
- **Repository text.** One rule every host shares (a name with a `/`, no
  control character, at most 1,024 bytes) is checked after the pull request is
  read, and each adapter checks the stricter form of its own host, so GitLab
  groups, Azure DevOps names with a space, and a Bitbucket Data Center
  personal repository (`~user/slug`) are admitted.
- **GitLab.** `merge_requests/<iid>`, then `diffs?per_page=20` (at most 60
  pages), the head tree by keyset pagination (100 entries a page, at most 250
  pages, so 25,000 entries and then incomplete) and
  `repository/files/<path>/raw?ref=<commit>`. The base and head are
  `diff_refs.base_sha` and `head_sha`, and all three `diff_refs` are recorded.
  A merge request whose `diff_refs` GitLab has not computed yet is
  `review_host_response_invalid`; the review can be started again later. The
  total is `changes_count`, and `"1000+"` means unknown. A fork's head is read
  from the source project. The target path is checked against
  `references.full`, and `opened` is written `open`. The path pair is kept as
  the host sent it (`reported`).
- **Azure DevOps.** The pull request, its latest iteration, that iteration's
  changes (`$top=500`, at most 10 pages), the head tree in one
  `recursionLevel=Full` request, and `items?download=true`. The base is the
  iteration's `commonRefCommit` and the head its `sourceRefCommit`, not the
  pull request's `lastMergeSourceCommit`. The total is unknown, a tree answer
  over 8 MiB gives an empty, incomplete listing, a `203` is an expired token
  (`review_host_unauthorized`), and `active`, `abandoned`, and `completed` are
  written `open`, `closed`, and `merged`. A change type the adapter does not
  know, or contradictory flags, is `review_host_response_invalid`.
- **Bitbucket Cloud.** The pull request, `merge-base/<head>..<destination>` in
  the target repository with no fallback, the repository diffstat
  `diffstat/<head>..<base>?pagelen=500&topic=false` in the source repository
  (at most 40 pages; the pull request's own `diffstat` is only a redirect to
  a repository diffstat, not always this one, which the client does not
  follow, ADR-0177), the head tree (`max_depth=10`, 100 entries a page, at most 100
  requests), and `src/<commit>/<path>?format=meta` before the raw file, which
  is two requests for every version. A link and a submodule are told apart by
  the `meta` attributes. A Git LFS file is refused with
  `review_host_lfs_unsupported`, because the raw request would redirect to
  another origin; the fetch records it as the `lfs` outcome, which does not
  count toward the ten failures in a row that end a fetch, and an on-demand
  fetch answers with the code.
- **Bitbucket Data Center.** The pull request, `merge-base`, one `changes`
  request with the review's limit, the head tree (`files`, 1,000 names a page,
  at most 100 requests), and `raw/<path>?at=<commit>`. The merge-base resource
  exists from release 8.16.0 (according to Atlassian's issue tracker); on an
  older release or when there is no common ancestor the review is refused with
  `review_host_merge_base_unavailable`, and there is no fallback to the target
  branch's tip. A submodule is told apart for a path the change list names; a
  link is not.
- **Links and submodules on demand.** `review_fetch_file` builds an adapter that
  has seen no change list or tree, so for GitLab, Azure DevOps, and Data Center
  it cannot tell a link or a submodule from a file. A link's target text is
  stored as an ordinary file, and a submodule's path probably ends in
  `fetch_failed`. Nothing leaves the review folder either way.
- **Pacing.** No adapter paces itself between requests, and the contract's
  GitLab limit of 250 raw-file requests a minute for each project was not
  built: GitLab documents its raw-endpoint limit per project and file path,
  and an adapter reads each path once per side. The client retries a `429`, a
  `403` that names a retry, and a `502` to `504` at most five times, with a wait
  of 1 to 16 seconds that honours `Retry-After`. A host whose limit is an
  hourly window (Bitbucket Cloud documents hourly limits) therefore ends a long
  fetch with `review_host_rate_limited`. Azure DevOps sends `Retry-After` with a
  `200` before it delays a request; no adapter reads it.
- **Git LFS.** GitLab and Azure DevOps return the pointer text, which is stored
  as an ordinary file; only Bitbucket Cloud produces the `lfs` outcome.
- **Known limits an audit of the adapters found, not fixed.**
  - The changed-file list is not pinned to the commits that the versions are
    read at. GitLab and Bitbucket Data Center read it live, so a push during
    the fetch can make the list newer than the versions; the manifest names
    the commits the versions were read at. Azure DevOps pins one iteration and
    refuses a mismatch, and Bitbucket Cloud asks the diffstat of the base and
    head commits themselves (ADR-0177).
  - A host's path text is kept until `ReviewPath` has seen it, with no bound on
    one entry's length, so a hostile host's pages can hold memory up to the
    page caps times the 8 MiB response limit. Bitbucket Cloud's index of
    directory prefixes costs about the square of a path's slash count and does
    not look at the cancel token. The contract does not promise protection from
    a host that is itself hostile.
  - A path that `ReviewPath` refused is recorded in `review.json` as the host
    sent it when it is at most 256 bytes, and the model can read that file;
    nothing joins it onto a file path. `ReviewPath` admits the zero-width
    characters U+200B to U+200D and U+2060, and the Unicode tag characters.
  - GitLab, Bitbucket Cloud, and Data Center accept any 2xx answer as a
    file's bytes. A renamed or moved repository that the host answers with a
    redirect fails with `review_host_redirect`; the operator gives the new
    address (ADR-0177).
- **Request cost.** A review of N changed files costs up to 2N requests, one
  for each version, plus the pull request, the listing, and the tree (at most
  about 310 for GitLab, 143 for Bitbucket Cloud, 103 for Bitbucket Data
  Center, and 13 for Azure DevOps). Bitbucket Cloud adds one `meta` request for each version, up to 4N, so a
  1,000-file review costs about 4,000 requests there, inside the 6,000-request
  limit until retries are counted.
- **Codes.** `review_host_merge_base_unavailable` and
  `review_host_lfs_unsupported` are the two refusals this increment adds. Both
  show in the start dialog as their fixed text.
- **Tests.** Each adapter has loopback tests of its requests (including that no
  address a response names is requested), its field mapping, paging limits,
  hostile and malformed answers, and one end-to-end fetch through
  `fetch_review`. The shared repository check is tested for each kind's
  nested or personal form.

## Delivery

1. **This contract.** Documentation only.
2. **Review skills.** The `purpose` field, the **Review skills** page, and the
   per-session skill binding. Implemented (ADR-0142).
3. **Review hosts.** Host records, tokens, the network policy, the **Review
   hosts** page, and the `review-host` commands. Implemented (ADR-0143). The
   removal path calls one empty hook for the host's reviews, which increment 4
   fills; its journal event already names the closed reviews.
4. **Review folders and sessions**, delivered in two stacked changes so each
   can be reviewed alone.
   - **4a. GitHub and GitHub Enterprise Server.** The address parser, the
     fetch pipeline and its GitHub adapter, the review folder, the review
     workspace, closing, the two review tools, the PR context message, the
     review journal events, **New Review**, the **Reviews** section, and the
     right-hand panel rules. Implemented (ADR-0144). The **Files** and
     **Context** tabs exist; the **Drafts** tab does not.
   - **4b. The other adapters.** Four adapters for six host kinds: GitLab and
     self-managed GitLab, Azure DevOps Services and Server, Bitbucket Cloud,
     and Bitbucket Data Center. Implemented (ADR-0145). Every kind has an adapter; a kind asked to read another
     kind's address form is refused with `review_host_kind_unsupported`.
5. **Drafts and posting.** The **Drafts** tab, the posting adapters, and the
   post journal.

Each increment records its own ADR and its tests. No increment may claim a
host works until an adapter has run against that host with a real token.

## Unverified facts and open questions

These were read from host documentation on 2026-12-03 and could not be
confirmed, or are left to the implementing increment:

- **All hosts.** No host documents its PR web URL grammar.
- **GitHub.** Whether the compare endpoint's merge-base answer, which increment
  4a reads, is right for every PR (it has run against a loopback fixture
  only); which GitHub Enterprise
  Server releases accept fine-grained tokens; whether an inline comment's line
  must lie in a diff hunk (assumed, since the API answers 422); whether the
  base repository serves a fork's head commit (the source repository is used).
- **GitLab.** Whether the target project serves a fork's head commit (the
  source project is used, and the target when the fork is gone); a size limit
  for raw files; the exact scopes for posting (`api` is assumed); what
  `old_path` the diff list reports for an added file and what `new_path` for a
  deleted one (the adapter sends the pair as reported); whether a discussion's
  line must lie in a diff hunk. Also from increment 4b: that `ref` of the tree
  resource accepts a commit name (the page says branch or tag); that a
  submodule is a tree entry of type `commit`; what `a_mode` and `b_mode` hold
  for an added or a deleted file, and that a mode-only change is a file whose
  modes differ and whose patch is empty; that the raw endpoint answers a
  link's target as its body; that keyset pagination (GitLab 17.1) is absent
  from an older host, which is then paged by offset up to 25,000 entries; the
  release that added `diffs`; whether the 200 KB patch limit is per file or
  per merge request, and so whether a page of 20 files can pass the 8 MiB JSON
  limit; how a moved project is answered (the review is refused).
- **Azure DevOps.** The REST base for a legacy `visualstudio.com` URL; which
  inline-thread fields are required besides `changeTrackingId`; whether a line
  must lie in the diff; Azure DevOps Server rate limiting. Microsoft's PAT page
  gives both 2026-12-01 and 2027-01-27 as the end of global PATs. Also from
  increment 4b: that the pull request resource accepts a repository's name
  (its page says ID); the `changeType` values a Git iteration lists, that a
  rename is listed once at its new path with `originalPath`, and that
  `commonRefCommit` is always set and is the merge base the web interface
  compares; that the iterations list is `{count, value}`; that `download=true`
  with `Accept: application/octet-stream` returns bytes; that the items list
  returns a whole recursive tree in one answer, and what it does for a very
  large repository; whether `isSymLink` is set for a link and a submodule is a
  `commit` entry; whether a deleted fork leaves `forkSource.repository` null;
  that an invalid token is a `203` with a sign-in page; that Server 2022.1 and
  later serve `api-version=7.1` (Microsoft's versioning page lists only 7.0).
- **Bitbucket Cloud.** The scope needed to post comments (the API
  specification lists only `read:pullrequest:bitbucket`); what `pending` means
  on a comment; the diffstat page size; the base commit. Also from increment
  4b: that `merge-base/<head>..<destination>` returns the commit the pull
  request's own diff uses and knows a fork's head commit when asked in the
  target repository (one open fork's short head hash got a `404` there); that
  the repository diffstat of `<head>..<base>` with `topic=false`, asked in the
  source repository (ADR-0177), lists what the pull request's own diffstat
  would for an open pull request or a fork (it did for five of six merged
  ones in one public repository), and honours `pagelen` and `page`; that the root listing is served without its documented trailing
  slash (the request builder refuses an empty segment; a `404` or `555` is read
  as an empty, incomplete tree); that `max_depth` above 1 is honoured and
  paged; that `format=meta` returns `attributes` as documented and that a
  `link` or `subrepository` file's raw body is its target or commit; that a
  pull request's short head hash is completed by a commit lookup; that
  `summary.raw` holds a missing description; the hourly limits (recalled from
  Atlassian's page, not re-read).
- **Bitbucket Data Center.** Whether completing a review publishes pending
  comments (so comments are posted one at a time); the internal maximum of the
  `/changes` resource; the newest long-term support release. Also from
  increment 4b: that `merge-base` exists from 8.16.0 and answers `204` when
  there is no common ancestor; that `/changes` ignores `start` and truncates at
  its limit; that a deleted file is named by `path`; that a submodule change
  carries its commit in `contentId` and `fromContentId`; that `files` without a
  path lists the repository root recursively and `at` takes a full commit hash;
  that personal project keys are `~` plus the user name in upper case.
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
  [notes](https://docs.gitlab.com/api/notes/),
  [draft notes](https://docs.gitlab.com/api/draft_notes/) (not used),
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

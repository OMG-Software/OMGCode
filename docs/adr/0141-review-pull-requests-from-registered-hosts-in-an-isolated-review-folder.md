# 0141: Review pull requests from registered hosts in an isolated review folder

- Status: Accepted
- Date: 2026-12-03
- Builds on: [ADR-0057](0057-import-skills-into-a-private-registry-and-load-them-on-explicit-selection.md)
  (skills), [ADR-0098](0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md)
  (web fetch), [ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md)
  (confined Git worker), [ADR-0136](0136-group-the-settings-window-into-six-pages-of-cards.md)
  (settings pages)

## Context

The operator asked for a **New Review** button beside **New session**. It
should ask for the model connection, the URL of a pull request, and a review
skill, gather the change with OMGCode's own tooling, and run the review in a
session of its own. The `settings` window should have a section for review
skills. Asked to settle the details, the operator chose:

1. GitHub, GitHub Enterprise Server, GitLab (hosted and self-managed), Azure
   DevOps (Services and Server), and Bitbucket (Cloud and Data Center).
2. Read and list only for the model: no build or run.
3. Whole files rather than diffs, in a dedicated, isolated review folder where
   temporary files can be written.
4. Comments posted back to the pull request, drafted by the model and posted
   by the operator.
5. At most 1,000 changed files.
6. A collapsible **Reviews** section in the session sidebar.

Facts that constrain the design:

- The Git tooling that exists reads and writes a local repository in a
  confined worker with no network
  ([ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md),
  [ADR-0134](0134-write-git-changes-for-the-model-behind-a-git-preference.md)).
  `gix` is built without a transport or credential feature, and Git
  credential helpers are programs. No existing tool can read a remote pull
  request or post a comment.
- A skill is loaded into one turn and never journaled (ADR-0057). A review
  needs its skill on every turn.
- Every session records a workspace in its first event, and every file,
  checkpoint, and action rule is scoped to a workspace.
- A turn offers at most 12 tool definitions.
- Web fetch refuses private addresses, because the model chooses its URLs
  (ADR-0098). Self-hosted code hosts are usually on private networks.
- A pull request's text and code are written by whoever opened it. A review is
  the most direct prompt-injection route the product has.
- Each host's REST API was read from its own documentation on 2026-12-03. Its
  web URL grammar is documented by none of them, and several posting details
  are unconfirmed.

## Decision

[Pull request reviews](../reviews.md) is the contract. In summary:

1. **Review hosts.** The operator records each code host: a kind (`github`,
   `github_enterprise`, `gitlab`, `gitlab_self_managed`, `azure_devops`,
   `azure_devops_server`, `bitbucket_cloud`, `bitbucket_data_center`), an
   endpoint, and one token in protected OS storage. This is done through the
   trusted CLI or a new **Reviews** group in the `settings` window, after a
   native confirmation. The token goes only to the host's REST origin. No
   cross-origin redirect is followed. An operator-recorded self-hosted host may
   resolve to a private address, never to a loopback or link-local one. Each
   host record has an immutable identifier, and a review binds that identifier,
   not the name. Removing a host records the unbinding before deleting its
   token, as provider credentials do. It closes the host's reviews: their
   turns are stopped and joined, then their folders are deleted. A folder that
   cannot be fully deleted is left, closed, and reported until a retry
   deletes it.
2. **Core fetches; the model does not.** When the operator starts a review,
   core reads the pull request through the host's REST API. It stores the
   whole base and head versions of up to 1,000 changed files, their diffs, and
   a names-only head tree in `<data_root>/reviews-v1/<review_id>/`. More files
   make the review partial and labelled, not refused. A changed file whose
   content could not be stored, for any reason, makes it incomplete, labelled
   the same way.
3. **An application-owned review workspace.** The folder lies outside every
   operator workspace and granted folder. It gets a review workspace record of
   its own kind, not an ordinary registration. Core creates it, a binding
   checks membership in the reviews folder rather than the development root,
   it has no container or grant, and its preferences are fixed. It keeps a
   registration's identifier, identity checks, broker scope, action journal,
   and checkpoints. Read and list reach the
   whole folder. The six file-write tools reach only `scratch/`. Execute, Git,
   web fetch, host services, and task networking are denied. Settings commands
   cannot change it, and it is never granted to a sandbox. Project instructions
   are never loaded from the pull request.
4. **Two review tools.** `review_fetch_file` downloads one path listed in the
   head tree. `review_draft_comment` adds, replaces, or deletes a draft
   anchored to a line of the stored diff, with a body of at most 8 KiB. It
   joins the tools allowed 32 KiB of argument JSON. With read, list, and the
   six write tools, a review offers 10 tools. The PR context message fits the
   journal's 16 KiB message bound, and the model reads the rest from the
   folder.
5. **The operator posts.** The model has no posting tool. The operator edits
   drafts in a **Drafts** tab and selects **Post review…**. Core checks that
   the head commit has not moved, Rust shows a native confirmation, and core
   checks the head again just before the first request. Core then posts per
   host: one GitHub review with `COMMENT`; on GitLab, one discussion per
   inline draft, then the summary as a note; and one thread or comment per
   draft on Azure DevOps and Bitbucket. No host call that can publish other
   text, such as GitLab's bulk publication of draft notes, is used. An
   uncertain post is never retried automatically. Nothing approves, votes, or
   requests changes.
6. **Review skills.** The skills registry gains a `purpose` (`general` or
   `review`) that the operator sets at import. A review binds one review skill
   at creation and loads it every turn under the existing recheck rules.
7. **Desktop.** **New Review** beside **New session**, a collapsible
   **Reviews** section, and **Review hosts** and **Review skills** pages.
8. **Delivery.** The contract first, then four increments: review skills,
   review hosts, review folders and sessions, and drafts and posting. Each has
   its own ADR and tests.

## Alternatives considered

- **Read the pull request from a local clone with the Git worker.** This was
  the operator's first suggestion. The worker has no network and `gix` no
  transport. Fetching a pull request's refs would need remote credentials or
  helper programs. A clone gives no description and no way to post. It would
  also tie each review to a registered workspace for that repository.
- **Add a network fetch to the Git worker.** ADR-0133 and ADR-0134 leave
  network Git operations for later. Posting and metadata would still need the
  host's REST API, giving two credential paths for one review.
- **Use the web fetch tool for the host APIs.** The model would choose the
  URLs. A token would ride on a tool built for public, unauthenticated pages.
  Self-hosted hosts on private networks would need the web fetch address rule
  weakened for every workspace.
- **Diffs only.** The operator rejected this: a review needs the whole file.
- **Download the whole repository as an archive.** It is large. Unpacking an
  archive brings links, path escapes, and decompression bombs that the skills
  guide already sets rules for. Fetching listed paths on demand gives the same
  context.
- **Let the model post, with an approval per comment.** A prompt-injected pull
  request could drive the posting, and the operator would approve model-chosen
  text one call at a time. Drafts with one confirmation keep posting the
  operator's own act.
- **GitLab draft notes, published in bulk.** This would publish the inline
  comments together. But `bulk_publish` publishes every pending draft note of
  the token's user on the merge request, so a draft note started in GitLab
  after OMGCode's last check would be posted with the review. A discussion per
  draft publishes only the text sent.
- **Let the model write anywhere in the review folder.** It could change its
  copies of the pull request and mislead later turns and compaction about what
  the change contains.
- **Review inside the operator's workspace for the repository.** Untrusted
  pull request files would sit beside the operator's working tree. That
  workspace's preferences may allow execution. The operator asked for an
  isolated folder.
- **A session without a workspace.** It would change `session.started` and
  every rule scoped to a workspace. An application-owned workspace reuses
  them.
- **Register the review folder as an ordinary workspace.** A registered
  workspace must lie beneath the development root, which must not overlap
  application storage. On Windows registration also grants the workspace's
  container read-write on its folder, and no grant may overlap application
  storage. A record of its own kind keeps the workspace rules a review needs
  without either.
- **A separate registry for review skills.** It would duplicate the import
  validation, digests, enablement, and journal reserves. One registry with a
  purpose keeps them.
- **Refuse pull requests over 1,000 files.** Large changes could not be
  reviewed at all. A partial review that says so on every surface keeps them
  reviewable.
- **Offer the operator terminal in a review session.** The folder holds
  untrusted code, and that shell runs outside the sandbox.

## Consequences

- Nothing is implemented by this record. The application version does not
  change.
- Five REST adapters are needed (GitHub and GitHub Enterprise Server share
  one, as do the two GitLab kinds). Each host's facts were read from its
  documentation, not observed. No adapter may claim a host works until it has
  run against that host with a real token. The project has no Azure DevOps
  Server or Bitbucket Data Center instance.
- Self-hosted review hosts make a narrow exception to the rule that OMGCode
  connects only to global addresses. The exception holds because the operator,
  not the model or a pull request, chose the host.
- Posting is not atomic on GitLab, Azure DevOps, or Bitbucket. A failure part
  way leaves some comments posted, which the journal records per draft.
- Session journals gain review events, including the PR context as
  `review.context`, without a schema version change. Older versions refuse a
  journal that has them. A `review_draft_comment` call can record up to 32 KiB
  of arguments, as create and edit calls already can.
- A review whose host is removed loses its downloaded files, and with them the
  model's scratch notes, once its folder is deleted. Until a failed deletion
  is retried, they stay on disk in the closed review's folder. Its journal
  stays as a record.
- The skills registry gains a field, and the control journal gains review
  workspace records. Older versions refuse a control journal that records
  either.

## References

- [Pull request reviews](../reviews.md)
- [Skills](../skills.md), [session storage](../session-storage.md),
  [security rules](../security-coding-rules.md#pull-request-reviews)
- Host documentation is listed in the contract's
  [References](../reviews.md#references).

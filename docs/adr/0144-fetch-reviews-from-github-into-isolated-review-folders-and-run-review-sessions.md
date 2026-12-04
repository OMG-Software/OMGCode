# 0144: Fetch reviews from GitHub into isolated review folders and run review sessions

- Status: Accepted
- Date: 2026-12-04

## Context

The review contract ([reviews](../reviews.md), ADR-0141) has core fetch a pull
request through a host's REST API into an isolated review folder, runs a
session over that folder, and lets the model draft comments that the operator
posts. Increments 2 and 3 added review skills (ADR-0142) and review hosts
(ADR-0143). Increment 4 adds the folders and the sessions. It is delivered as
two stacked changes so each can be reviewed alone: this record covers the
common machinery and the GitHub and GitHub Enterprise Server adapter, and
ADR-0145 covers the other adapters.

A pull request is the most direct route for a prompt injection that this
product has: its title, description, file names, and file contents are chosen
by its author, and the model reads them with tools. The decisions below keep
that text inert and keep its reach small.

No adapter has run against a real host. Every response shape here comes from
the host's documentation and is tested against a loopback fixture.

## Decision

1. **A review is a workspace of its own kind.** The control journal records a
   review workspace with fixed preferences: model tools on, `read` and `write`
   `allow`, and `execute`, `git`, `web_fetch`, host services, and task
   networking denied. The review's identifier is also its workspace
   identifier and the name of its folder, `<data root>/reviews-v1/<id>/`.
   - The file layer admits a write only under `scratch/`, by path, with every
     component a plain name. A registration or a granted folder that is, holds,
     or lies inside a review folder is refused.
   - Creating a review and closing it do not change the settings revision, so
     they never invalidate another window's pending change.
   - Each review permanently uses at least two of the control journal's 4,096
     events (its creation and its closing), and a start is refused when the
     journal could not hold both.
2. **A start is undoable at every step.** `start_review` parses the address
   against the recorded hosts, refuses a kind without an adapter, reads the
   review skill binding, loads the host's token, releases the settings lock,
   creates the folder, fetches, and only then records the review workspace and
   creates the session. A failure, a cancel, or a refused provider choice
   deletes the folder and ledger and closes any record already written. A
   crash between the folder and its record leaves an unrecorded folder, which
   the next start deletes once it is a day old.
   - The session title is `<repository>#<number>`. The pull request's own
     title is shown as inert text and never used as a title.
3. **The fetch is sequential and bounded.** It reads the pull request, the
   changed files (at most 1,000), the head tree, and each changed file's base
   and head version, and writes `pr/description.md`, `pr/files.txt`,
   `pr/tree.txt`, `pr/base/`, `pr/head/`, `pr/diff/<number>.diff`, and
   `review.json` last. The limits are the contract's: 1 MiB per version, 128
   MiB under `pr/`, 6,000 requests.
   - Each version has one outcome: `stored`, `too_large`, `binary`,
     `unportable_path`, `link`, `submodule`, `lfs`, `budget_exhausted`, or
     `fetch_failed` with a code. A path is stored only after it parses as a
     portable relative path and does not collide, ignoring case (each
     character's simple uppercase, then lowercase), with an earlier path of the
     same version. A write that still finds an entry of that name, or a file
     where a folder is needed, leaves the entry alone and records
     `unportable_path`. A path longer than 256 bytes counts as unportable. Content that is not UTF-8 or holds a NUL is `binary`.
   - A host's text reaches the model only through files in the folder and the
     PR context message. Titles, authors, and paths are escaped (controls and
     bidirectional marks as `\u{XXXX}`) wherever core prints them.
   - `pr/tree.txt` lists only portable paths and is cut at the broker's 1 MiB
     file limit, so its entry count can be below the contract's 100,000. The
     manifest records how many entries the host reported, how many were
     listed, and whether the listing is complete.
   - Retries follow the host's own signals: a 429, a 403 with `Retry-After` or
     an exhausted rate limit, and a 502 to 504 are retried at most five times,
     and a wait over 60 seconds ends the fetch with `review_host_rate_limited`.
     Every attempt counts against the 6,000 requests. A 401, a rate limit, or
     ten failed versions in a row end the fetch with `review_host_failing`.
4. **GitHub.** The adapter reads `pulls/{n}`, `pulls/{n}/files`, the compare
   endpoint for the merge base (`base...head?per_page=1`, with no fallback if
   it fails), and the recursive trees of the merge base and the head. A head
   tree answer over 8 MiB gives an empty, incomplete listing. A file's bytes
   come from `git/blobs/{sha}` with the raw media type. The head tree is read
   from the source repository, which is a fork when the head lives in one.
   The start looks each path up in the commit's tree and asks the contents API
   only for an entry a truncated tree does not list. An on-demand fetch first
   matches the path against the stored `pr/tree.txt`, then asks the contents
   API for that one entry, so a call never reads a whole repository's tree.
   The contents API supplies an object name, type, and size, never a file's
   bytes, because it can redirect for large files.
5. **Two tools, both only in a review session.**
   - `review_fetch_file` fetches one path that a line of `pr/tree.txt` names
     into `fetched/`, with core building the request. A review allows 500
     calls and 64 MiB, counted in a ledger file beside the folder
     (`<id>.ledger`); a damaged ledger refuses instead of resetting.
   - `review_draft_comment` adds, replaces, or deletes a draft in the session
     journal. An inline draft must name a changed file's review path, a side,
     and a line that the file's stored diff shows; a path or file the diff does
     not cover is `line_not_in_diff`. A draft that the operator edited is
     `draft_operator_owned` for the model. The tool posts nothing, and no tool
     can.
   - Both take the standing rules of the review workspace and are recorded in
     the model action journal with the review identifier
     (`actions list --review <id>`). The create, edit, multi-edit, and draft
     tools accept 32 KiB of arguments; the fetch tool 4 KiB.
   - A review session offers ten tools: read, list, the six file-write tools,
     and these two. It never offers the command, web fetch, or Git tools.
6. **A closed review runs nothing.** A review closes when the operator removes
   it, when its host is removed, or when its host record no longer matches.
   The closing record is written under the settings lock. Starting a turn and
   dispatching every tool call check the review record under that lock, so a
   call after the record is refused with `review_closed` and ends its turn.
   - Closing then cancels and joins the review's turns, and deletes the folder
     only while it is still the directory the record names, at its place.
     When the turns do not end within 60 seconds, or the folder cannot be
     fully deleted, the review stays closed, the folder is left, and the
     result is `review_removal_incomplete`. **Remove review…** retries it.
   - The host removal path closes its reviews through the same steps before it
     deletes the token. A folder it cannot delete never blocks the removal.
   - The session journal's `review.closed` is written by the desktop service
     after the turns end. The trusted CLI's host removal writes the control
     record and deletes the folder but does not open session journals, so a
     closed review's journal there lacks `review.closed` until the desktop
     closes it; the control record is the authority.
7. **The session.** A review session binds one review skill, receives the PR
   context message as its first message (at most 16 KiB, built in a fixed
   order from the manifest and escaped) recorded when the review starts rather
   than at its first turn, never loads the workspace's `AGENTS.md` (that text
   is the pull request's), and has no workspace instructions. Its right-hand
   panel offers **Files** (titled "Review folder"), **Context** (the token
   estimate), and **PR context** (the host, commits, counts, and recorded
   context message as plain text), and no **Terminal**, **Processes**,
   **Web**, or **Git** tab. The **Drafts** tab and posting belong to increment
   5, so drafts exist in the journal and nowhere in the interface yet.
8. **The interface.** **New Review** sits beside **New session**; its dialog
   has the provider, model, and effort choices, the pull request address, and
   the review skill, then shows progress and **Cancel**. A **Reviews** section
   of the session sidebar lists review sessions, and they never appear under a
   workspace group. Rust authorizes every command, and the webview renders all
   host text as text.

## Alternatives considered

- **Register the review folder as an ordinary workspace.** That would give a
  review the workspace preferences, grants, profiles, and terminal. A review
  needs fixed rules that no setting can widen, and a registration would let a
  folder be granted to another workspace.
- **Let the model fetch a pull request itself.** That would put host
  credentials and request construction in the model's hands, and a hostile
  description could steer the requests. Core builds every request.
- **Run the fetch in a worker process.** The requests are plain HTTPS reads
  through the existing client, whose address and redirect rules already apply;
  a worker would add a process boundary without a stronger rule. The folder is
  written through the broker.
- **Fetch concurrently.** A host's rate limit is shared, and a sequential
  fetch honours it with one waiting sender at the cost of minutes on a large
  pull request. The dialog shows progress and cancels.
- **Delete a closed review's folder before its turns end.** A turn could then
  write into a folder that is being removed. The closing record stops new
  calls, and the deletion waits for the turns.

## Amendments after the first review of this increment

A review of the first version found defects, and each is fixed with a test.
These are the decisions that a later reader would otherwise have to rediscover.

- **The context fences the description.** Every description line starts with
  `| ` and a line says where it ends; the file list follows that line. Escaping
  the characters of a field was not enough, because a description is several
  lines and could imitate the next field.
- **The records are counted while they are built.** `review.json` and
  `pr/files.txt` each pass the broker's 1 MiB limit, and a thousand records with
  256-byte paths and notes can pass it. The fetch asks, before it downloads a
  file, whether the file's largest record still fits, and ends the list as
  partial when it does not. Dropping a record's notes is the one loss that is
  accepted, because the outcome still names the link or the submodule.
  Compacting the manifest was chosen over pretty printing so that a record's
  counted size is its written size.
- **One call changes a ledger at a time.** An exclusive file lock beside the
  ledger refuses a second call with `review_busy` instead of waiting, so a
  call never holds the model's turn for another's host requests. A stored file
  whose ledger save failed is counted by the retry only if its bytes are the
  bytes the host sends; the exclusive create still never replaces a file.
  Removing a review removes the ledger and its two companions, and a ledger
  file that stays keeps the removal incomplete.
- **The trusted CLI deletes no review folder.** It cannot see a turn that the
  desktop application runs, so it cannot say that none runs. It closes the
  reviews and reports `review_removal_incomplete`; the desktop's **Remove
  review…** stops its own turns and finishes. Refusing while a desktop is
  running was rejected: no lock names a running desktop, and a stale one would
  make the command unusable.
- **A path that the text escapes is not a stored path.** `ReviewPath` refuses
  every character that `display_text` shows as an escape, and a test sweeps
  all code points to keep the two sets equal, so the path in the context is the
  path a draft names.
- **A comparison has a size limit.** Two different versions of more than
  50,000 lines each are not compared (the diff outcome is `too_large` and both
  versions are stored): the diff library cannot be cancelled, and its time was
  measured at over a minute for 1 MiB of lines drawn from a few values in a
  debug build.
- **The sweep deletes an old closed review's folder.** A start that failed
  before it had a session and could not delete its folder left a closed record
  that no session could retry, and the sweep skipped it because a record named
  it. The sweep now deletes the folder of a closed review a day after its last
  change, and only while it is still the folder the record names.
- **`pr/` keeps room for the file list.** The versions and diffs stop 1 MiB
  short of the 128 MiB limit, because `pr/files.txt` is written after them.
- **A cancel is looked at again before the review is recorded.** The settings
  store may have been waited for, and a start the operator cancelled in that
  wait is not recorded. From the record on, the start sends nothing and
  finishes, so a cancel then ends no start and the review is open for the
  operator to remove.
- **The starts end once the change is recorded.** A host's removal or a token's
  replacement cancels the review starts in flight, which hold the token, after
  the record is written (or may be) and not before: a change that core then
  refused, such as a revision another writer moved, had already cancelled
  starts that it did not need to. The shared removal calls `host_unbound` on the
  caller's `ReviewTurns`. The cancel stays cooperative and does not wait.
- **A closing judges the turns of each review on its own.** `ReviewTurns::stop`
  returns the reviews whose turns ended, not one flag for the batch, so a host
  removal that closes several reviews leaves only the folder of a review whose
  turn did not end within 60 seconds. The contract already said that one review
  that cannot be finished does not stop the others.
- **The starts are asked to stop and are not joined by a removal.** Rejected:
  waiting for the starts before the folders are deleted. A start writes the
  fetched files before it records the review and, after it, only creates the
  session, so a removal that deletes the folder meets no writer (on Windows
  the start's own handle keeps the folder from being deleted until it ends, and
  the removal reports that review as incomplete), and a wait would hold the
  removal for a host's request timeout without taking back a token the start
  already loaded. A replaced token stays valid at the host
  until the operator revokes it there, which the contract says.
- **A review root that is not there yet refuses a directory that will hold it.**
  The check compared only an existing root. It now compares the folder that
  holds the root, which must exist.
- **The settings-change flag is not held across a dialog that needs it only
  later.** **Remove review…** takes it after the confirmation, for the closing
  record, so a start that has downloaded a review and needs the flag is not
  refused for as long as the dialog stays open.

## Consequences

- A review costs two control-journal events and one record that stays after
  the review closes. At most 32 reviews are open and at most 1,024 are ever
  recorded; a start is refused with `review_limit_reached` before it fetches
  anything once the record cap is reached. The folder of a closed review stays
  until its deletion succeeds.
- A large pull request takes minutes to fetch, and `pr/tree.txt` may list
  fewer entries than the host reported.
- Only the GitHub and GitHub Enterprise Server adapter exists after this
  change; the other kinds are refused with `review_host_kind_unsupported`
  before anything is created (ADR-0145).
- Nothing here claims that a host works. Each adapter response shape stays on
  the contract's unverified list until it has run with a real token.
- The CLI-side `review.closed` gap in decision 6 is a known limit.

## References

- [Pull request reviews](../reviews.md), [workspace file access](../file-access.md),
  [session storage](../session-storage.md), [desktop interface](../desktop-interface.md)
- ADR-0141, ADR-0142, ADR-0143, ADR-0118, ADR-0124, ADR-0125

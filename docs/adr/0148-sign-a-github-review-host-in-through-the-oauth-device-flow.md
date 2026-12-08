# 0148: Sign a GitHub review host in through the OAuth device flow

- Status: Accepted
- Date: 2026-12-07

## Context

The operator reported that GitHub access was still too hard to set up. A
`github` review host (ADR-0143) needed a token the operator created by hand
on GitHub, chose scopes for, pasted into a write-only field, and replaced
when it expired. A bound `gh` (ADR-0147) and reviews (ADR-0144) both read
that one token. The operator asked for one button in the `settings` window
that signs OMGCode in with GitHub and gives it access to every repository
their account can reach.

GitHub offers three ways for a native application to get a user token:

- the web application flow, which needs a client secret and a redirect to a
  listener the application owns;
- the device flow, which needs only a client ID: the application asks for a
  device code, the user types a short user code at
  `https://github.com/login/device`, and the application polls until GitHub
  answers with a token;
- a GitHub App's user-to-server token, which grants only what the App's
  installation allows.

A client secret cannot be kept secret in a desktop program anyone can
inspect. OMGCode has no OAuth app of its own, and registering one for every
copy of the program would make every user depend on one publisher. GitHub's
documentation, read in December 2026, says the device flow must be enabled per
OAuth app; that a refresh of a device-flow token needs no client secret and
returns a new refresh token; that a pending poll is answered with HTTP 200
and an `error` field; and that `slow_down` adds five seconds to the interval.
It also says that OAuth apps created from 2027-01-05 receive only expiring
tokens (eight hours, with a six-month refresh token).

## Decision

1. **The operator's own OAuth app, through the device flow.** A sign-in takes
   a review host name and the client ID of an OAuth app the operator
   registered with **Enable Device Flow** ticked. The client ID is public; no
   client secret is asked for or stored. OMGCode asks for the `repo` scope:
   read and write access to every repository the account can reach, private
   ones included, and to repositories of organizations that allow the app.
   The sign-in adds a `github` host when no host has the name, and replaces a
   `github` host's pasted token or earlier sign-in. Any other kind is refused.
2. **Fixed GitHub addresses.** The device code and token requests go only to
   `https://github.com/login/device/code` and
   `https://github.com/login/oauth/access_token`, and the account read only
   to `https://api.github.com/user` through the review host client
   (ADR-0143). A device code answer that names any verification address
   other than `https://github.com/login/device` is refused, and that one
   fixed address is the only one OMGCode opens in the system browser. The
   clients use no proxy, follow no redirect, retry nothing, and time out
   after 30 seconds. The poll interval is clamped to 5 to 60 seconds, and a
   code lives at most 30 minutes, whatever GitHub answers, counted from when
   its answer arrived; no wait or poll runs past it. A failed status whose
   body is not an OAuth answer is reported by its status. Answers are read
   into zeroing buffers. In the `settings` window a browser that does not
   open does not end the sign-in: the window shows the code and the page, and
   the operator opens it by hand.
3. **The settings lock is never held on the network.** The settings are read
   to check the revision, the name, and the client ID, then released. The
   protected credential store is opened once before GitHub is asked, so an
   unusable store refuses the sign-in first. The device flow, the wait, and
   the account read run with no lock. The first token record is then stored
   and bound with the revision the operator started from, so a settings
   change made meanwhile is refused as stale and the tokens are not
   recorded. A token GitHub granted without the `repo` scope is not
   recorded and fails as `github_scope_missing`. Recording is the commit
   point: a cancel or failure after GitHub issued the token and before
   recording starts leaves it unrecorded, and the error names the page that
   ends it; the cancel is checked again after the settings store is opened,
   which may wait for another writer. A cancel that arrives once recording
   has started is too late, and the sign-in is recorded. A token poll can
   carry the token in an answer that never arrives, so any failure once a
   poll was sent, other than an OAuth error answer, is
   `github_token_uncertain` and names the page as well.
4. **Two rotating slots and a session lock.** A sign-in keeps one record in
   the host's bound credential item and a second slot whose identifier is
   derived from the binding by SHA-256. Each record names its client ID,
   account, and generation; a load reads the higher readable generation and
   refuses a record for another client or account. A refresh holds a file
   lock per binding across its request, checks a signed-out marker first,
   and writes the next generation to the other slot, as the ChatGPT sign-in
   does (ADR-0093). Replacing or removing the host's token writes the marker
   under that lock and deletes both slots, so a refresh that was running
   cannot write a token back. When the lock cannot be taken or the marker
   cannot be written, both slots are kept and reported as orphaned items
   instead: no record names them, so nothing loads them, and deleting them
   could let a waiting refresh write a token afterwards. Before a refresh
   request is sent, a refresh marker is written durably beside the lock,
   because GitHub ends the old pair when it answers. Readers refuse the
   token as `github_refresh_unfinished` while the marker is there. It is
   removed, and the old token is usable again, once the new pair is
   stored, once `incorrect_client_credentials` or `device_flow_disabled`,
   which refuse the client before any token is looked at, answers a
   refresh that started without a marker, or when a cancel stops that
   refresh before its request. A marker this refresh created and could not
   sync is removed again. A request with no answer, a failed status with no
   OAuth answer, which a proxy may send after GitHub handled the request,
   `access_denied`, `expired_token`, an OAuth error code OMGCode does not
   name, whose meaning it cannot know, or an unusable success answer
   leaves it. A retry's
   refusal leaves it too, because it does not show what became of the
   earlier request, which may have spent the pair. While it is there the
   next refresh is sent whether the token is due or not; a token without an
   expiry has no refresh token, so the refresh reports `signin_required`
   instead of skipping it as not due. A refresh
   token GitHub refuses or whose recorded expiry has passed, a new pair
   that cannot be stored, or a new pair
   whose answer names scopes without `repo` also writes the sign-out marker
   and fails; the refresh marker stays even if that write fails, and a load
   then reports `github_refresh_unfinished` until a later refresh ends the
   sign-in. A load checks the recorded refresh-token expiry before the
   refresh marker: a token whose refresh token is past it is refused as
   `signin_required` whether or not the sign-out marker was written and
   even while a refresh marker remains, because no refresh can renew it.
   The old token is never handed out again. An answer that names no scopes keeps the
   recorded ones.
5. **Refresh before use, never under the settings lock.** A review start
   first refreshes the sign-in of the host its address names, and a chat
   turn with tools the sign-ins its workspace can load: the hosts bound to
   its `gh` profiles (ADR-0147) while its `execute`, `read`, `write`, and
   `task_network` preferences let it run `gh`, and a review workspace's own
   host. Each is
   refreshed when its token has less than an hour left, one after another;
   no other host is contacted, and a turn without tools contacts none. The
   settings store is opened only to list the sign-ins and is released before
   any request. A failure, such as a refresh token GitHub
   refused or one past its own expiry, stops nothing; the load that follows
   refuses a token with less than a minute left as `github_token_expired`,
   and a sign-in that was ended, or whose refresh token is past its
   recorded expiry, as `signin_required`. Either says to sign in again. A token that does not expire is never refreshed.
6. **One journal shape.** `review_host_added` and `review_host_token_bound`
   gain an optional `sign_in` (client ID, account identifier, login, and
   granted scopes). Replay refuses it on a host of another kind or with an
   invalid shape. No event, journal, log, overview, or error carries a token
   or the device code. Older journals replay unchanged.
7. **The same flow in both places.** The application layer has the one
   sign-in function. The trusted CLI's `review-host sign-in-github <name>
   --client-id <id> --revision <n>` prints the user code and the address to
   standard error, opens the browser, and cancels on Ctrl-C. The `settings`
   window's **Sign in with GitHub** card on the Review hosts page takes the
   name and client ID and shows how to register the OAuth app. Rust asks a
   native confirmation that names GitHub, the `repo` scope, what then acts
   with the token, and the page that ends the app's access, before anything
   reaches GitHub. Three `settings` commands exist:
   `settings_sign_in_github`, `settings_cancel_github_sign_in`, and
   `settings_github_sign_in_code`, which returns the user code and the fixed
   page while the sign-in waits. The webview never sees the device code or a
   token. A host card shows the login, the scopes, the client ID, and the
   revoke page as text, and a **Sign in again** button.
8. **No revocation.** GitHub's token revocation endpoint needs the OAuth
   app's client secret, which OMGCode does not have. Replacing or removing a
   host deletes its tokens here only. The CLI output, the confirmation, and
   the host card name
   `https://github.com/settings/connections/applications/<client ID>`, where
   the operator ends the app's access. A token that GitHub issued but that
   could not be recorded stays valid there until the operator ends it.

## Alternatives considered

- **Ship one OMGCode OAuth app.** Simplest for the operator, but every copy
  would depend on one publisher's app, its rate limits, and its approval in
  each organization, and the project has no such app. Rejected for now; the
  client ID field can take one later.
- **The web application flow with a loopback listener.** It needs the client
  secret, which a desktop program cannot keep. Rejected.
- **A GitHub App.** Its tokens reach only the repositories an installation
  selects, which is narrower than the operator asked for, and installing it
  per organization is another manual step. Rejected for this change.
- **Ask for fewer scopes.** `public_repo` or no scope cannot read a private
  repository, and the operator asked for every repository. `repo` is the
  narrowest OAuth scope that reads private pull requests. Its breadth is
  stated in the confirmation.
- **Refresh in the background.** A timer would need its own lifecycle and
  would contact GitHub when nothing uses the token. Refreshing before a
  review start or a chat turn is enough for an eight-hour token.
- **Refresh every sign-in before each operation.** It would make every turn
  wait on GitHub for hosts it cannot use. Rejected for the scoped refresh.
- **Require the `repo` scope in every refresh answer.** It would end every
  sign-in if GitHub left the scopes out of a refresh answer. Rejected: an
  answer that names scopes must include `repo`, and one that names none
  keeps the recorded scopes.
- **Hand out the old token after a refresh without an answer.** It may be
  one GitHub has ended. Rejected for the refresh marker, which can make a
  read wait for the next refresh after a network failure.

## Consequences

- A GitHub host no longer needs a hand-made token. Reviews and a bound `gh`
  use the signed-in token without change.
- `repo` is broad: a bound `gh` under `allow` can write to every repository
  the account can reach, within ADR-0147's command rules. The confirmation
  says so.
- GitHub ends the old access token when it refreshes a pair. An operation
  that loaded the old token before another operation's refresh can be
  refused by GitHub and has to be run again; the next load reads the new
  token. Refresh is not serialised with every reader of the token.
- A refresh that listed a sign-in before its removal was recorded, and takes
  the lock before the removal writes the marker, can still send one refresh
  request. The removal then deletes both slots under the lock.
- A refresh holds the binding's lock for at most one request. A settings
  overview or review start that loads the token meanwhile waits for it while
  holding the settings lock, for at most the lock's 40-second wait.
- An expiring token unused for six months needs a new sign-in.
- No real GitHub sign-in, refresh, or account read was run. The device flow
  was tested against a loopback server that answers as GitHub's
  documentation describes, the application layer and the desktop commands
  with a fake flow, and the window with a fake backend. Model Git fetch and
  push with this token are not part of this change.

## References

- [ADR-0093](0093-sign-in-with-chatgpt-and-use-the-plan-through-the-responses-api.md)
- [ADR-0143](0143-record-review-hosts-with-a-token-each-and-an-https-client-for-their-rest-origin.md)
- [ADR-0144](0144-fetch-reviews-from-github-into-isolated-review-folders-and-run-review-sessions.md)
- [ADR-0147](0147-give-a-bound-gh-profile-a-github-review-hosts-token.md)
- [Reviews](../reviews.md)
- GitHub Docs, "Authorizing OAuth apps", device flow section, read on
  December 2026.

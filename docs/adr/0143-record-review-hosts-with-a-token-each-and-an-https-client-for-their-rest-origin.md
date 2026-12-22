# 0143: Record review hosts with a token each and an HTTPS client for their REST origin

- Status: Accepted; the redirect rule is amended by
  [ADR-0177](0177-follow-no-review-host-redirect.md): no redirect is followed, not even one within the origin
- Date: 2026-12-03

## Context

The review contract ([reviews](../reviews.md), ADR-0141) has the operator
record each code host a review reads from, with one token in protected OS
storage, before any review can exist. Increment 3 provides that side. It adds
no fetch or posting adapter, review folder, review session, or **New Review**
button.

Existing decisions already fix much of the shape:

- Provider credentials store the native item first, record the binding in the
  control journal, and delete the replaced item last (ADR-0042). Removal
  records the unbinding before deleting the item.
- A hosted connection's API key crosses the `settings` webview once, in a
  write-only field (ADR-0092).
- Web fetch resolves a name once, requires every address to be global unicast,
  and pins the connection to the checked answer (ADR-0098).
- Every settings command is authorized in Rust and, when it widens access,
  confirmed natively (ADR-0060, ADR-0115).

The contract leaves these choices open:

- how an endpoint is validated for each of the eight kinds;
- how a private address is admitted for a self-hosted host and nowhere else;
- how a removal can close the reviews of a host that no review yet exists for;
- how the client keeps a token from every origin but one.

## Decision

1. **Records.** A host record has an immutable UUID, a name, a kind, and the
   endpoint fields its kind needs: a base URL for the four self-hosted kinds
   and an organization for `azure_devops`.
   - A name is 1 to 32 characters of `[a-z0-9-]` starting with a letter or
     digit. At most 16 hosts exist. Two hosts cannot share a kind and
     endpoint.
   - A name can be reused after a removal, and the new record gets a new
     identifier.
   - The endpoint rule lives in core (`ReviewHostEndpoint`) and runs when a
     host is added, when the journal is replayed, and when a host is loaded to
     send a request. A self-hosted base URL is refused, never rewritten, if
     it is not `https`, has a trailing slash, an IP literal, `localhost`, a
     `.local` name, a single label, user information, a query, or a fragment,
     or has more than eight path segments. An `azure_devops_server` base URL
     must end with its collection.
   - The REST origin is derived from the endpoint. It is never stored.
2. **Journal.** Three events, all in the control journal and none holding a
   token: `review_host_added` records the host and its binding together,
   `review_host_token_bound` replaces the binding, and `review_host_removed`
   ends the host and its binding and lists the reviews it closes.
   - Replay runs the same checks as the commands, so an edited journal cannot
     add a host that the commands would refuse.
   - Each recorded host keeps 512 bytes reserved in the journal, so a full
     journal can always record its removal.
   - A credential identifier bound to a review host cannot also be bound to a
     provider profile, a package origin, or a ChatGPT sign-in, and the reverse.
     Each of those bindings checks the review host bindings.
3. **Token.** One token per host, in the platform store (DPAPI on Windows, the
   Secret Service on Linux), bound by an opaque identifier.
   - Core accepts 1 to 4,096 bytes of visible ASCII with no space. This is
     stricter than the webview's field, which refuses only an empty value, one
     over 16 KiB, and a control character, so the service refuses before it
     stores and a refused token never reaches the store.
   - Only `ControlStore::load_review_host` reads a token. It checks the
     recorded identifier and REST origin and hands the token back inside a
     value whose one use is to build the client that sends it.
   - Setting a new token stores a new item, records the binding, and only then
     deletes the old item, with the recovery rules of ADR-0042. An uncertain
     write keeps the item and reports `credential_binding_uncertain`.
4. **Network policy.** One client for all fetch adapters (increment 4).
   - A caller gives path segments and query pairs, never a URL. The request
     URL is the REST base plus those segments and is checked to stay on the
     REST origin. A query key the kind fixes (Azure DevOps's `api-version`)
     cannot be overridden. A request sends only `Accept`, `User-Agent`,
     `Accept-Encoding: identity`, and the token's header, so a host's version
     header such as GitHub's `X-GitHub-Api-Version` is not sent.
   - The cloud kinds use web fetch's scope: every resolved address must be
     global unicast. A self-hosted kind adds `10.0.0.0/8`, `172.16.0.0/12`,
     `192.168.0.0/16`, `100.64.0.0/10`, and `fc00::/7`. Loopback, link-local,
     unspecified, multicast, broadcast, documentation, benchmarking, and every
     other range in web fetch's deny lists are refused for every kind, and an
     IPv4-mapped IPv6 address is never private. The connection is pinned to
     the checked answer, as for web fetch. The scope is a parameter of the
     shared resolver, not a second resolver.
   - A redirect to another scheme, host, or port is never followed and fails
     with `review_host_redirect`. The scheme is compared as well as the
     origin, because the origin of a `blob:` URL is the origin it wraps. A
     target with a user name or a password is refused the same way: the origin
     ignores both, and the transport would add them as a second
     `Authorization` header beside the token. A redirect within the origin is
     followed at most twice, with the token. A joined target obeys the 16 KiB
     URL limit of a first request, and a query value the kind fixes (Azure DevOps's
     `api-version`) stays on every hop: a target without it gains it, and one
     that repeats the key or names another value is refused.

     **Superseded by [ADR-0177](0177-follow-no-review-host-redirect.md):** no redirect is followed, not even one
     within the origin. Every `3xx` answer fails with `review_host_redirect`
     before a second request is sent, so the hops, the token on a hop, the
     joined-target limit, and the `api-version` rule above no longer apply.
     The text above is kept as the original decision.
   - Only `GET`. A JSON body stops at 8 MiB and a file at 1 MiB and one byte,
     and a file read ends at that byte without waiting for the rest.
     Connecting times out after 10 seconds and a request after 60, across
     redirect hops and the wait for a free slot. At most four requests run at
     once per client, and a waiting request ends at its deadline or when it is
     cancelled. A deadline that has passed is a timeout even when a slot is
     free, so no request starts after the time it was given. Responses are requested with `Accept-Encoding: identity`, and
     any other encoding is refused with `review_host_unsupported_encoding`.
   - The system resolver runs on a blocking thread that cannot be stopped, so
     the process allows four name lookups at once, shared by every client and
     counted until the system call returns, not until the request gives up and
     not until its client is dropped. A fifth fails as a lookup failure and
     starts nothing. A limit that each client owned would end with the client,
     and a replacement built for the next operation could start four more
     lookups while the stuck ones still held their threads.
   - An error has a fixed `review_host_*` code and no server text, URL, or
     token. The client gives an adapter only eight response headers for
     media type, paging, and pacing, each at most 1,024 bytes. `Link` may
     arrive as several lines, which are joined in order with a comma; the
     joined value is kept only if it fits.
   - Retrying, rate-limit pacing, and `review_host_rate_limited` are left to
     the adapters in increment 4. The client only gives them the headers.
5. **Removal.** One shared function in `omgcode-app` removes a host for the
   CLI and the desktop alike.
   - It records `review_host_removed` and releases the control lock. It then
     calls one hook, `close_reviews`, and last deletes the native item. The
     hook is empty now (`closed_reviews` is always empty) and asserts that in
     debug builds. Increment 4 fills it, so it is the only code to change.
   - An item that cannot be deleted is reported with `credential_orphaned`
     and its identifier, and stays inert: no record names it.
   - A removal record whose write or sync failed after it began may be on
     disk, and replay then removes the host, so `review-host list` no longer
     shows the item. That is reported with `credential_removal_uncertain`,
     which names the kept item's identifier, and nothing is deleted. The
     operator lists the hosts: a host still listed is removed again, and a
     host that is gone leaves an item to delete by hand.
6. **Trusted CLI.** `review-host add`, `list`, `set-token`, and `remove`.
   - A token is read from standard input only. Output names the host, its
     endpoint, the opaque credential identifier, and the backend, never a
     token.
   - `set-token` is an intentional addition to the contract, so that an
     expiring token can be replaced without removing the host (see
     Consequences).
7. **Settings window.** **Review hosts** is the first page of the **Reviews**
   group, before **Review skills**. It has three commands, which makes 47 in
   the `settings` window and 87 in the policy.
   - `settings_add_review_host` sends the revision, name, kind, base URL,
     organization, and token. Rust checks the shape and length of every field
     and the token's form before any dialog, and a refusal opens none. A
     native confirmation then names the kind, the REST origin, that the token
     is stored in the credential store and sent there, and that PR content is
     downloaded from there. A self-hosted host's confirmation also says that
     private addresses are allowed and loopback is not.
   - `settings_set_review_host_token` replaces the token and shows no dialog,
     because the token goes only to the origin the host already records.
     `settings_set_api_key` makes the same choice.
   - `settings_remove_review_host` is confirmed natively. The confirmation
     says the token is deleted and names how many reviews it closes when that
     is more than none.
   - The overview lists each host with its kind, REST origin, organization,
     and whether its token is readable. It never holds a token.
   - The page keeps what the operator typed in a draft until core records the
     host, and empties the token field when the button is pressed.

Not yet provided:

- No fetch or posting adapter, review folder, session, or button exists, so
  nothing sends a request to a recorded host. No host has been shown to work,
  with a real token or otherwise.
- The page says no review uses a host yet. Increment 4 changes that text and
  the removal confirmation.

## Alternatives considered

- **Edit a host's endpoint in place.** A review binds the REST origin it was
  fetched from. An edit would change where an existing review's token goes.
  Removing and adding again changes the identifier, so a review cannot follow.
  The contract already forbids it.
- **One shared address scope with a per-host allow list.** A list of private
  ranges per host would let the operator widen a host past its kind. Two
  fixed scopes keep the cloud kinds as strict as web fetch.
- **A second resolver for review hosts.** It would repeat the pinning logic
  that web fetch already tests. The shared resolver takes a scope instead.
- **Let adapters pass URLs.** Adapters follow the host's paging links, which
  are URLs the host chose. Segments and pairs keep every request on the REST
  origin, and an adapter turns a paging link into the next pairs itself.
- **Close reviews in the same lock as the unbinding.** The hook would run
  while the control lock is held. The close waits for a turn to end and for a
  post to finish, which can take minutes, and every other settings change
  would wait with it. The unbinding record already stops new work, so the
  close runs after the lock is released.
- **Confirm natively before a token is replaced.** The new token goes only to
  the recorded origin, so the change does not widen access. A confirmation
  would not tell the operator anything the typed token does not.
- **Omit `set-token`.** Rotating a token would then mean removing the host,
  which closes its reviews. An expiring token is the usual case.

## Consequences

- A data folder with a review host cannot be read by an older OMGCode: the
  journal events are unknown to it and replay refuses them.
- `omgcode capabilities` reports `review_hosts` (true where the platform has
  a credential store) and `review_fetch: false`.
- `set-token` and `settings_set_review_host_token` are additions to the
  contract's command list. The contract and desktop guide now name them.
- The removal confirmation and the **Review hosts** help text say that no
  review uses a host yet. Both change in increment 4.
- Self-hosted hosts may resolve to a private address, so a misrecorded host
  could reach an internal service with the token. The operator records the
  host and confirms its REST origin natively, and loopback and link-local
  addresses stay refused. No stronger control exists.
- The local checks ran on Windows only, with the real DPAPI store and with
  test stores. The Linux checks, including the Secret Service path, ran in CI
  only. No native dialog of the new commands was observed, and no hosted
  endpoint was contacted: the client is tested against local fixtures.

## References

- [Pull request reviews](../reviews.md), increment 3.
- [Security coding rules](../security-coding-rules.md#pull-request-reviews).
- [Desktop interface](../desktop-interface.md).
- [Provider authentication](../provider-authentication.md).
- ADR-0042, ADR-0060, ADR-0092, ADR-0098, ADR-0115, ADR-0141, ADR-0142.

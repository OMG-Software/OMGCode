# 0127: Show the ChatGPT sign-in address so it can be pasted into a browser

- Status: Accepted
- Date: 2026-11-30

## Context

The desktop `settings` window signs a connection in with ChatGPT by asking
Rust to open OpenAI's authorization address in the system browser and wait for
the loopback callback (ADR-0093, ADR-0094). The CLI prints the address before
it opens it. The window did not: ADR-0093 kept the address out of the webview,
and the code says so, "the desktop shell only opens it".

An operator on another computer clicked the sign-in button and nothing
happened. The earlier analysis in the session journal found the likely gap: a
browser hand-off that is still running after five seconds counts as made, so a
default browser that never opens leaves the window waiting five minutes with
one bar, no error, and no way to finish by hand. That analysis also noted that
showing the address is a security decision, since the address holds the
sign-in's `state`. The operator has made that decision: show the address, so
that the operator can paste it into a browser by hand.

The operator also asked for the same for Claude's sign-in.

## Decision

1. **Rust keeps the address while the browser step runs.** When the sign-in
   hands its authorization address to the opener, Rust also keeps it in one
   slot, and drops it when the sign-in ends however it ends. Only an address
   that begins `https://auth.openai.com/api/accounts/authorize?` is kept, by the
   same test the opener applies, so the slot cannot be made to hold any other
   text.
2. **A `settings`-only command returns it.** `settings_chatgpt_sign_in_address`
   takes nothing, grants nothing, and returns `{ "address": null }` before the
   browser step, after it, and when no sign-in runs. It is a command of the
   `settings` window alone, with its permission, so no other window can ask.
3. **The window shows it.** While a sign-in waits, the window asks every half
   second until Rust has the address, then shows it in the wait bar: a line
   saying to copy it into a browser if the browser did not open, a read-only
   field that selects its text when focused, and **Copy address**. Nothing is
   read from the clipboard. A sign-out does not ask. The field is emptied and
   hidden with the bar.
4. **What the address holds.** The sign-in's `state` and `nonce`, the PKCE
   challenge and its method, the redirect URI on `127.0.0.1` with the listener's
   port, and OpenAI's client identifier. It never holds the PKCE verifier, which
   is used only in the token exchange, or a token. Pasting the address into a
   browser starts the same flow; only a callback that reaches the listener Rust
   owns, with the right `state`, can finish it.
5. **Claude's sign-in is not covered.** Add starts `claude auth login` in a
   console window of its own, outside the sandbox, and OMGCode reads nothing
   from it (ADR-0111). Showing its address would mean capturing that program's
   output, which changes the boundary that ADR keeps. It is not built.

## Alternatives considered

- **A Rust-side clipboard write with no address in the webview.** It keeps
  ADR-0093's rule whole and was the earlier suggestion. Rejected by the
  operator's request: they want the address shown, so that they can see what
  they paste and copy it by hand when the clipboard fails.
- **Push the address to the window as an event.** Not built. A poll of one
  small command needs no new event channel, and the window asks only while a
  sign-in waits.
- **Show it only when the hand-off is still pending after five seconds.** Not
  built. The window cannot tell a slow browser from one that never opens, and
  the operator should not have to wait to be able to copy the address.
- **Capture `claude auth login`'s output.** Rejected for now, as in decision 5.
- **Fix the stalled hand-off itself.** A separate change. This one gives the
  operator a way out without finding the cause.

## Consequences

- A webview that runs hostile script could read the address while a sign-in
  waits. It would learn `state` and `nonce`, which a callback must repeat, and
  the challenge, which is public by design. It could not finish the sign-in
  without a callback to the loopback listener, and not read a token. The
  `settings` window is isolated and renders text only, and no injection test
  was run against this path.
- The address helps when the browser hand-off is slow, never completes, or opens
  the wrong program, the cases the earlier analysis found most likely: the
  sign-in keeps waiting for its callback and the window keeps the address. A hard
  launch failure, where the opener returns an error at once, still ends the
  sign-in with `browser_unavailable`, as before: the callback listener is dropped
  with it, so an address pasted afterwards could not complete. Whether such a
  failure should keep the listener and wait out the five minutes, and how it
  would then be reported, is a decision this record does not make.
- The 500 ms poll sends one command per interval while a sign-in waits, which is
  at most five minutes.
- Verified with Rust tests (the slot, the text it may hold, a poisoned slot, and
  the address being readable during a stalled browser step and gone after) and
  window tests with a fake transport. No real OpenAI sign-in was run, and the
  copy button was not run with the real clipboard.
- Claude's sign-in still shows its address only in Claude's own console, if at
  all. This was not observed.

## References

- [Desktop interface](../desktop-interface.md)
- [Provider authentication](../provider-authentication.md)
- [ADR-0093](0093-sign-in-with-chatgpt-and-use-the-plan-through-the-responses-api.md)
- [ADR-0094](0094-open-the-sign-in-page-through-the-shell-url-association.md)
- [ADR-0111](0111-choose-and-chat-through-a-claude-code-connection-in-the-desktop.md)

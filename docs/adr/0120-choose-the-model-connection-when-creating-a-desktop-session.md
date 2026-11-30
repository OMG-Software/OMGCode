# 0120: Choose the model connection when creating a desktop session

- Status: Accepted
- Date: 2026-11-29
- Extends [ADR-0089](0089-choose-the-provider-and-model-in-the-side-panel-footer.md) and [ADR-0102](0102-choose-a-reasoning-effort-per-session.md)

## Decision

Put the provider, model, and effort controls in the new-session dialog. The
operator can follow the Settings default or choose a specific provider. Group
provider menus under **Local**, **Subscription**, and **Cloud API**. Sort each
group by its display name. A launch-fixed connection continues to take
precedence.

For an explicit provider choice, Rust resolves the recorded connection and
asks for the existing native confirmation before requesting a model list. It
keeps one prepared choice in memory for up to ten minutes. The main window can
refresh the model list with its identifier. A listing failure is shown in the
dialog, which can still create a session for use later.

Creation checks the workspace and provider again. It consumes the prepared
choice and saves the initial session choices before the journal becomes
visible. The model box uses the same saved record after creation.

## Alternatives considered

- Create a session as soon as the dialog opens. Cancelled dialogs and models
  that take time to list could leave empty sessions in the tree.
- Create the session first and send separate provider, model, and effort
  commands. A failed or interrupted command could leave a session with only
  some of the requested choices.

## Consequences

- The webview passes a recorded profile name and receives display data for
  the choice. Rust still resolves the endpoint and credential.
- If publishing the initial journal fails after the settings write, the
  prepared choices can remain for an identifier with no usable session.
- Creating a session needs no network access when the selected provider's
  model list is unavailable.

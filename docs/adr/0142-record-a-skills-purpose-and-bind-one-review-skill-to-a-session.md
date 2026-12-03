# 0142: Record a skill's purpose and bind one review skill to a session

- Status: Accepted
- Date: 2026-12-03

## Context

The review contract ([reviews](../reviews.md), ADR-0141) has a review session
follow one review skill. The skill is chosen when the review is created and
loaded in every turn. It is never chosen per turn. Increment 2 of that contract
adds the skill side, before review hosts and review sessions exist.

ADR-0057 and ADR-0082 already define one skill registry with these rules:

- Packages are imported into private storage, disabled.
- A skill is enabled per application or per workspace.
- `chat --skill` or the main window selects a skill for one turn.
- The loaded body is a labelled, untrusted, never-journaled message.
- The selection is rechecked before each request and before each tool
  dispatch.

The contract leaves three choices open:

- how a skill's purpose is recorded and kept out of the wrong selection;
- where the binding lives;
- how a withdrawn binding is reported.

## Decision

1. **Purpose in the registry.** Each skill records a `purpose`: `general`
   (the default) or `review`.
   - The operator chooses it at import, with `skills add --purpose review` or
     the settings window's **Import review skill…**. It is never read from
     the package. Changing it means removing the skill and importing it again.
   - The control journal's `skill_added` record has `purpose` only for a
     review skill. A general record is unchanged, so older journals replay as
     before. A version without this field refuses a journal that has it,
     because `SkillRecord` denies unknown fields. Replay revalidates the value.
   - The 64-skill limit and the name space are shared by both purposes.
2. **Application setting only.** A review skill has no workspace override.
   - Core refuses an enabled, disabled, or inherit setting for a workspace
     scope with `review_skill_application_only`. Replay refuses it too, so an
     edited journal cannot add one.
   - The settings window refuses it before any dialog.
3. **Selection by purpose.** Core keeps two lookups.
   - The effective-skill lookup returns only general skills. The per-turn
     selection, `chat --skill`, and the main window's list therefore never
     offer or load a review skill: naming one is refused with
     `review_skill_not_selectable`.
   - A separate lookup returns a review skill only when it is enabled for the
     application.
   - Each loaded `SkillPrompt` carries its purpose. The recheck uses the lookup
     for that purpose and requires the same purpose, identifier, `SKILL.md`
     digest, and enablement-change count.
4. **Binding in `session.started`.** `SessionJournal::create_with_review_skill`
   writes the binding (skill identifier, name, and `SKILL.md` digest) as
   `review_skill` in the first event.
   - The binding is checked when it is made: the skill must exist, be a
     review skill, be enabled, and have an intact stored copy.
   - Replay refuses a malformed binding, an unknown field, and a binding in a
     session of a schema below 3.
   - Session schema version 3 is unchanged. A version without the field refuses
     such a journal, because `SessionStarted` denies unknown fields.
5. **Loading and withdrawal.** In a session with a binding, every turn loads
   the bound skill.
   - It is loaded as the same labelled untrusted message, never journaled. The
     request manifest names it, as for any skill.
   - The skill must still be the enabled review skill with the bound
     identifier and digest. Otherwise the turn fails with `skill_withdrawn`
     before anything is recorded.
   - The per-turn recheck ends a running turn the same way when the skill is
     disabled, removed, or replaced.
   - A per-turn selection in such a session is refused with
     `skill_selection_not_offered`. The selection's shape is checked first
     in every session: the desktop, the CLI, and the chat turn check it
     before they read the session, so a malformed selection gets the usual
     shape error everywhere.
   - Disabling the skill ends a running turn and refuses the turns after it.
     Enabling it again lets the next turn run: each turn loads the skill
     afresh with the current enablement-change count, and only that turn's
     rechecks compare it. The identifier and digest are unchanged, so the
     binding still holds. Removing and importing it again does not, because
     the identifier is new.
6. **Settings window.** A fourth sidebar group, **Reviews**, follows the six
   ADR-0136 pages. Its one page, **Review skills**, has:
   - **Import review skill…**, a new command `settings_import_review_skill`
     that sends only the revision. Rust opens the native folder dialog and
     records the purpose.
   - Each review skill's application select, natively confirmed before it
     enables.
   - **Remove**.

   The **Skills** page lists only general skills. **Review hosts** joins the
   group in increment 3.
7. **Index and composer.** The derived session index records the bound
   skill's name (index migration 2). The desktop's `session_skills` reads it
   there and lists no skill for a bound session, so the composer offers none.
   Reading the journal instead would fail while a turn holds its lock, and
   the composer treats a failed read as "offer none" until the session is
   opened again, which would also hide skills in ordinary sessions.
   - A busy row keeps the name, because the binding never changes after
     creation. A row without inspected metadata has no workspace either, so
     nothing is offered for it, and `session_skills` reads a busy one again
     on each call until its journal is free.
   - Migration 2 keeps every row. A row that an older build inspected names
     no binding, because that build refused any. Each `invalid` row is
     marked to be inspected again, so a bound journal that such a build
     refused is read again within the usual refresh budget.
   - A version 2 file whose tables lack an expected column is rebuilt.

Not yet provided:

- No review session can be created, so the binding is exercised only through
  core and app tests. Increment 4 creates them.

## Alternatives considered

- **Record the binding in `review.started`, as the contract first said.** That
  event belongs to increment 4. It also follows the review folder's fetch, so
  a session would exist for a time without its skill. `session.started` is
  written once, atomically with the session's creation, and every reader
  already decodes it. `review.started` can refer to the binding instead of
  repeating it.
- **A separate review-skill registry.** This would duplicate the import
  bounds, digests, stored copies, enablement, and withdrawal rules. It would
  also let one name mean two packages. One registry with a purpose keeps one
  set of rules and one name space.
- **Read the purpose from `SKILL.md` front matter.** A package would then
  decide where it is loaded. The operator chooses instead, as the contract
  requires.
- **Allow workspace overrides on review skills.** A review session's
  workspace is its own review folder, not a registered workspace, so an
  override could never apply. Refusing it keeps the stored state meaningful.
- **Let a review session also take per-turn general skills.** The contract
  fixes one skill per review. A second selection path would need its own
  rechecks and UI. It can be reconsidered after reviews exist.
- **Drop the cached rows in migration 2.** Every journal would be inspected
  again, but a refresh inspects at most 1,000 journals per call, so sessions
  would leave the listing and search until refreshes caught up. Keeping the
  rows and re-inspecting only `invalid` ones reaches the same state.

## Consequences

- A data folder that has imported a review skill cannot be read by an older
  OMGCode. A session with a binding cannot be opened by one either. Both are
  refused, not misread.
- The purpose filter lives in core, so every caller (CLI, app, and desktop)
  gets the same refusal codes: `review_skill_not_selectable`,
  `review_skill_application_only`, `skill_not_review`, and `skill_withdrawn`.
- The binding is checked by tests through core and the app only. No real model
  has run a turn with a bound review skill, and no native dialog for the new
  command was observed.
- The settings window now has 44 commands, and the policy 84.
- The first refreshes after the upgrade re-inspect only the journals that an
  older build marked `invalid`. An older build that opens the version 2 index
  rebuilds it from scratch, as for any index version it does not know.

## References

- [Pull request reviews](../reviews.md), increment 2.
- [Skills](../skills.md).
- [Session storage](../session-storage.md).
- [Desktop interface](../desktop-interface.md).
- ADR-0057, ADR-0082, ADR-0136, ADR-0141.

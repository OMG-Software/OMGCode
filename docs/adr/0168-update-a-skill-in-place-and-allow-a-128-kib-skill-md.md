# 0168: Update a skill in place and allow a 128 KiB SKILL.md

- Status: Accepted
- Date: 2026-12-17
- Amends: [ADR-0057](0057-import-skills-into-a-private-registry-and-load-them-on-explicit-selection.md)
  (one skill per name, updated by removing and adding again; 64 KiB
  `SKILL.md`, 32 KiB body, 64 KiB of bodies per request),
  [ADR-0082](0082-manage-skills-in-the-settings-window.md) (the `settings`
  window's skill controls), and
  [ADR-0142](0142-record-a-skills-purpose-and-bind-one-review-skill-to-a-session.md)
  (a purpose changes only by removing and adding again)

## Context

A registered skill could only be replaced by removing it and importing its
folder again. That deleted its application setting and every workspace
override, so the operator had to set each one again, and for a moment the
name was not registered at all. There was no way to reinstall a skill whose
stored copy was damaged without the same loss.

A skill's `SKILL.md` was also limited to 64 KiB and its body to 32 KiB, and
the bodies selected for one request to 64 KiB. Skills written for other
agents exceed 32 KiB, and the operator could not import them.

## Decision

1. **Update.** `ControlStore::update_skill` takes a registered name and an
   operator-selected folder. The folder's name must be the skill's name
   (`skill_name_mismatch`, before anything is copied), and an unregistered
   name is `skill_not_found`. The folder is copied into a new package
   directory exactly as an import copies it, with the same checks and
   bounds, and nothing in it runs.
2. **One event.** A new control journal action, `skill_replaced`, carries
   the previous identifier and the new record. It replaces the record in
   place, so the skill keeps its listing position, and moves every
   enablement setting to the new identifier. Recording and replay both
   check that the previous skill exists, that the record is valid, that the
   name and purpose are unchanged, and that the new identifier is unused. A
   version without this action refuses a journal that has one.
3. **Settings and purpose carry over.** The update keeps the operator's
   application setting and workspace overrides, so the new text is loadable
   wherever the old text was. The purpose is the recorded one; it is never
   read from the package and cannot change through an update.
4. **Consent.** The trusted CLI's `skills update <name> <folder>
   --revision N` is the operator's own command and asks nothing. The
   `settings` window's **Update…** has Rust open a native folder dialog;
   when any scope enables the skill, a native confirmation then names the
   skill, the folder, and where it is enabled, and says that it stays
   enabled. An update of a skill that no scope enables needs no
   confirmation, because its text stays unloadable, as after an import.
5. **Withdrawal.** The identifier changes, so a running turn that loaded the
   previous text fails with `skill_withdrawn` at its next recheck, and a
   review session bound to it can no longer run a turn. A new session binds
   the new copy.
6. **Clean-up.** After the event is recorded, the previous package
   directory is deleted. If that fails, the CLI reports a
   `package_orphaned` warning and the window a `package_orphaned` error;
   the update stands and the old copy is inert. When the registry refuses,
   the new copy is deleted and the previous skill is unchanged. When the
   journal write's outcome is uncertain, the new copy is kept and the
   error is `registration_uncertain`, as for an import.
7. **Size.** A `SKILL.md` may be 128 KiB. The body bound equals the file
   bound, so the separate body check and its `body_too_large` code are
   gone. One request carries at most 256 KiB of skill bodies, two of the
   largest skills; up to four skills may still be selected. The 4 MiB
   assembled prompt bound is unchanged. The registry accepts a recorded
   `SKILL.md` of up to 131,072 bytes, so a version before this one refuses a
   journal that records a larger one.

## Alternatives considered

- **Reset the settings on update.** The planned contract asked for explicit
  enablement of a new version. Resetting is no different from remove and
  add. Keeping the settings with a native confirmation that says the skill
  stays enabled is the explicit consent, at the point of the change.
- **Keep the old version until the operator switches.** The planned
  contract also asked to keep the old pinned version until the replacement
  is chosen. That needs two records per name and a switch, and the registry
  holds one record per name. The update is atomic instead: either the old
  record or the new one is registered, never neither. Keeping old versions
  remains unimplemented.
- **Keep the identifier and change only the digests.** A review session's
  binding and a running turn's selection would then follow new text they
  never verified. A new identifier withdraws them.
- **Raise only the body bound.** A 32 KiB body with frontmatter already fits
  the old 64 KiB file, so only raising the file bound too admits skills
  larger than 32 KiB of body in a useful way. 128 KiB covers the large
  skills seen while keeping one request's skill text a small part of the
  4 MiB prompt bound.

## Consequences

- An operator can reinstall or update a skill without setting it up again.
- The new text reaches the model wherever the old text did, after the
  operator's command or confirmation, as untrusted skill text. It grants no
  permission.
- A selected skill can cost up to 128 KiB of the context, and a turn's
  selection up to 256 KiB. The context estimate counts it.
- A journal that records an update or a `SKILL.md` larger than 64 KiB
  cannot be read by an earlier version.
- The window's confirmation names the folder the operator chose, not its
  contents, and core opens that path again to import it, as an import
  does. A writer who can change the folder between the choice and the
  copy can change the text that stays enabled; one who can change it
  before the choice already could. The copy is checked like any import
  and is still untrusted text.
- A review started while the same skill is updated can record the previous
  identifier, as one started during a removal could. Its first turn then
  ends with `skill_withdrawn`, and the operator starts the review again.
- When the replacement record's write fails but the record survives, the
  update reports `registration_uncertain` for the new copy only, and the
  previous copy stays in private storage. It is inert: no record names it.
  Nothing yet deletes such copies.

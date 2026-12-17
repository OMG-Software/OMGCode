# Skills and settings

This document defines the skills manager. Version 0.39.0 implements its first
increment (Phase F1, [ADR-0057](adr/0057-import-skills-into-a-private-registry-and-load-them-on-explicit-selection.md)):
trusted CLI import into private storage, a registry in the control journal
with application and workspace enablement, and loading of an enabled skill
into one chat turn on explicit `chat --skill` selection. The rest of this
document remains planned unless the [implemented subset](#implemented-subset-phase-f1)
names it. Skills are reusable task instructions and resources. They are not
permission grants or trusted application extensions.

## Implemented subset (Phase F1)

- **Commands.** `omgcode skills add <folder> [--purpose general|review]
  --revision N`, `update <name> <folder> --revision N`, `list`, `show`,
  `enable`, `disable`, `inherit`, and `remove`.
  All are trusted CLI commands that print JSON, and each skill they print
  names its `purpose`. `show` prints the manifest, digests, sizes, source,
  settings, and the `SKILL.md` body as a JSON string. The desktop `settings` window
  imports, updates, enables, disables, and removes skills through the same
  core calls (ADR-0082, ADR-0168); it has no `show`, so it never displays a
  body.
- **Import.** The folder is read through the native broker with a pinned
  directory identity. A link, junction, reparse point, special file, multi-link
  file, hidden or non-portable name (`[A-Za-z0-9][A-Za-z0-9._-]{0,63}`, no
  trailing dot, no Windows device name), or a case-insensitive name collision
  refuses the whole import. The folder's name must equal the skill `name`.
  Bounds: 128 files, 64 directories, depth 4, 128 entries per directory,
  1 MiB per file, 4 MiB in total, 128 KiB for `SKILL.md` including its body,
  and 8 KiB of frontmatter (ADR-0168). Each file is read once; the same bytes are hashed and
  copied create-only into `<data_root>/skills-v1/packages/<skill_id>/`, which
  needs the same private data root as checkpoint storage. Empty directories
  are not copied. Nothing is executed and the source folder is never changed.
- **Format subset.** `saphyr-parser` supplies YAML events; OMGCode accepts one
  document with a block mapping of `name`, `description`, `license`,
  `compatibility`, `metadata` (a flat block mapping of scalars, at most 16
  entries), and `allowed-tools`. Aliases, anchors, tags, sequences, flow
  collections, other nesting, extra documents, duplicate keys, unknown keys,
  YAML directives, a byte order mark anywhere before the body, and NUL are
  refused. Scalars are literal text. A plain `null`, `Null`, `NULL`, `~`, or
  empty value makes an optional field absent; quoted text stays literal.
  `allowed-tools` is at most 1,024 bytes (`allowed_tools_too_long`); the
  other text limits count characters, as the specification does. It is
  stored and shown as advisory text and neither narrows nor widens any tool.
- **Registry.** `skill_added`, `skill_removed`, and `skill_enablement_set`
  records in the control journal, each revisioned and revalidated on replay.
  At most 64 skills, one per name. A new skill is disabled. A workspace override beats the application setting,
  and a skill with neither is disabled. `remove` records the removal first,
  then deletes the managed copy; a copy it cannot delete is reported and is
  inert. Each registered skill reserves journal room for its removal, so
  `remove` succeeds even when other changes have filled the journal. File
  reads and writes are refused once a permission withdrawal would no longer
  fit beside the grant and skill reserves. When the
  registration write's outcome is uncertain, `add` keeps the copy and reports
  `registration_uncertain` with its identifier; `skills list` shows whether
  it was recorded. An import never deletes a package directory it did not
  create. `list` and `show` refuse an unregistered `--workspace`. Unregistering a workspace
  drops its overrides in the same event (ADR-0081).
- **Update** ([ADR-0168](adr/0168-update-a-skill-in-place-and-allow-a-128-kib-skill-md.md)).
  `skills update <name> <folder>` and the window's **Update…** copy a new
  version of a registered skill's folder, whose name must be the skill's
  (`skill_name_mismatch` before any copy; `skill_not_found` for an
  unregistered name), with every import check and bound. One
  `skill_replaced` record then replaces the registration in place: the
  skill keeps its listing position, its purpose, and its application
  setting and workspace overrides, so the new text is loadable wherever the
  old was. Replay revalidates the record and refuses a changed name or
  purpose. The identifier changes, so a turn that loaded the old text ends
  with `skill_withdrawn` and a review session bound to it can no longer run
  a turn. The previous stored copy is then deleted; when it cannot be, the
  CLI warns `package_orphaned` and the update stands. A refused update
  deletes the new copy and leaves the skill as it was; an uncertain write
  keeps the new copy and reports `registration_uncertain`. The CLI prints the
  new skill with its settings, the previous record, and the new files. In
  the window an update of a skill that any scope enables first needs a
  native confirmation that names the skill and the folder. A version before
  0.107.0 refuses a journal that records an update.
- **Loading.** `omgcode chat --skill <name>` selects up to four skills for one
  turn, with at most 256 KiB of skill body in all (ADR-0168). Each must be registered and effectively enabled for the session's
  workspace, and its stored `SKILL.md` must match the recorded size and
  digest. The body is sent as one labelled, untrusted user-level message after
  the base prompt and saved preferences and before the history; the request
  manifest records each skill's identifier, name, and digest. Only a version 3
  session can select skills (`skill_session_version` otherwise). Skill messages
  are never added to the session history, replayed, or summarized; the
  recorded model reply can still repeat their text. Every turn rechecks the
  selection after compaction and before its first request. A tool-enabled turn
  also rechecks before each later model request and, under the settings lock
  that admits the operation, before each tool dispatch. The turn ends with
  `skill_withdrawn` when a selected skill's registry record was removed or
  replaced, its recorded digest changed, or it was disabled, including a
  disable followed by a re-enable: each skill's enablement changes are
  counted and compared with the count at load. The recheck reads the
  registry, not the stored copy. The turn keeps the body it verified at
  load, so deleting or editing the stored `SKILL.md` affects later loads
  only. The context estimate counts each skill message with its per-message
  overhead.
- **Desktop settings window** ([ADR-0082](adr/0082-manage-skills-in-the-settings-window.md)).
  **Import skill…** has Rust open a native folder dialog and call the same
  `import_skill` as `skills add`, with the revision the window read; the skill
  arrives disabled. A per-skill select sets the application setting and one per
  registered workspace sets its override (`enabled`, `disabled`, `inherit`), as
  `skills enable|disable|inherit`. Rust shows a native confirmation that names
  the skill before any change that leaves it enabled at that scope, including
  an inherit that ends enabled, because enabling makes its text loadable into a
  turn as untrusted text. Disabling asks nothing. **Remove** is confirmed
  natively, calls the same `remove_skill_and_package` as `skills remove`, and
  the confirmation says that the registration, its settings, and the stored
  copy are deleted and that the source folder is not touched. A stored copy
  that cannot be fully deleted fails the command with `package_orphaned`; the
  removal stands and the copy is inert. The window sends names, workspace
  identifiers, and the revision, never a path. It shows a skill's name, not
  its description or body. Selecting skills for a turn stays in the `main`
  window.
- **Purpose and review skills** ([ADR-0142](adr/0142-record-a-skills-purpose-and-bind-one-review-skill-to-a-session.md)).
  Each skill records a `purpose`, `general` (the default) or `review`, which
  the operator chooses at import and which is never read from the package.
  Changing it means removing the skill and adding it again; an update keeps
  it. The `skill_added`
  record carries `purpose` only for a review skill, so a version without the
  field refuses a journal that has one; replay revalidates it. Both purposes
  share the registry's names and its 64-skill limit.
  - A review skill has only the application setting: a workspace `enable`,
    `disable`, or `inherit` is refused with `review_skill_application_only`,
    also on replay.
  - The per-turn selection (`chat --skill` and the `main` window) offers and
    loads only general skills. Naming a review skill there is refused with
    `review_skill_not_selectable`.
  - A session created with a review skill binding (core only; see
    [reviews](reviews.md#review-skill)) records the skill's identifier, name,
    and `SKILL.md` digest in `session.started`. Binding refuses a missing
    skill (`skill_not_found`), a general one (`skill_not_review`), one that is
    not enabled for the application (`skill_unavailable`), and a changed
    stored copy (`package_tampered`).
  - Every turn of a bound session loads the bound skill as the same labelled
    untrusted message, with the same rechecks. It must still be the enabled
    review skill with the bound identifier and digest; otherwise the turn
    fails with `skill_withdrawn` before anything is recorded. Disabling it ends
    a running turn and refuses later ones; enabling it again lets the next
    turn run, because each turn loads it afresh with the current enablement
    count. Removing and adding it again does not, because the identifier is
    new. A bound session accepts no per-turn selection. The
    selection's shape is checked first in every session, so a malformed
    selection gets the same `skill_selection_invalid` or `invalid_request`
    as anywhere else, and a well-formed one is then refused with
    `skill_selection_not_offered`. The desktop's `session_skills` lists no
    skill for a bound session, read from the session index, so the composer
    offers none.
  - The `settings` window's **Review skills** page, under **Reviews**,
    imports with purpose `review` through its own command, shows only the
    application select (natively confirmed before it enables), **Update…**,
    and **Remove**,
    and lists no workspace. The **Skills** page lists only general skills. No
    review session can be created yet.
- **Not implemented:** Git sources, keeping an old version beside an update,
  session overrides, agent selection, resource loading, script execution,
  a skill description or body view in the desktop, cache invalidation beyond the
  request-only rule, and observing the end of dependent work: a command that
  is already running keeps running when a skill selected for its turn is
  withdrawn, and the runner's own admission step does not recheck skills.
  Each recheck is the admission point: a withdrawal after a check passes
  applies to the next request or dispatch, because the settings lock is not
  held for a whole model request or command.

## Bundled source packages

The [source catalog](../skills/README.md) includes the user-provided
[pull-request-review package](../skills/pull-request-review/SKILL.md).
Its instructions are preserved as package content. OMGCode does not register,
enable, or load it automatically; an operator can import it with
`skills add --purpose review`. The catalog records provenance and a content digest; it does not
replace the core-owned registry.

## Settings page and scope

Provide Add, Remove, Enable, and Disable controls. Each entry shows its name,
description, source, pinned revision/version, content digest, compatibility,
requested tools, enabled scope, and validation status. Show its instructions
and resource list before enablement. Render all imported text safely.

Store skill packages in application-managed, per-user storage outside the
task-writable workspace. Maintain a separate core-owned registry of enablement.
Support application defaults, workspace overrides, and session overrides, with
the narrower scope taking precedence. Show the effective set and any override.
A skill disabled in the effective set must not be selected or loaded.

Adding imports a validated immutable copy and leaves it disabled until the user
enables it. Initial sources are a selected local folder or an explicitly selected
Git source pinned to an immutable commit. Fetching a remote source requires its
own permitted network operation. Neither import nor update runs scripts,
installs dependencies, enables the package, or follows a mutable latest version.
An update replaces the registered version in one step and deletes the
previous managed copy once the replacement is recorded; no earlier version is
kept for rollback. It keeps the skill's settings, so an update of an enabled
skill needs the operator's consent to the new text: the window's native
confirmation, or the trusted CLI command itself
([ADR-0168](adr/0168-update-a-skill-in-place-and-allow-a-128-kib-skill-md.md)).
Reviewing source or content changes before an update, and keeping old pinned
versions, are not implemented.

Remove disables the registration and deletes its managed package when no active
reader needs it. It must not delete the user's original folder or Git repository.
Keep minimal audit identifiers under the history policy, not an executable copy
of a removed package. Do not promise to erase content already sent to a provider.

## Package format and validation

Adopt the [Agent Skills format](https://agentskills.io/specification) for the
initial package profile: a directory containing SKILL.md with YAML frontmatter
and a Markdown body. Validate the specification's required name and description,
field types/limits, naming rules, and directory-name match. Scripts, references,
and assets are optional. Preserve license and compatibility metadata.

OMGCode may reject unsafe or unsupported packages even when their metadata
is format-valid. Bound file count, total bytes, individual file sizes, parser
nesting, reference depth, and resource loading. Reject duplicate or ambiguous
metadata keys and unsafe YAML types. Do not fetch remote references implicitly.

For imports and resource reads, reject traversal, absolute paths, escaping
symlinks/junctions, unsafe hard links, and path-swap races. Copy authorized file
content into owned storage rather than retaining writable links to the source.
Apply the same rules to Git metadata, checkout behaviour, and any future archive
support. Validate content before publishing a registry entry. An interrupted
import must not leave a partially enabled package.

The format's experimental allowed-tools field is advisory metadata. It may
narrow tool selection within current policy. It cannot pre-approve execution,
change a permission switch, install a tool, or grant network or filesystem access.
Unsupported requirements must produce a visible compatibility result.

## Loading and execution

Load only minimal catalog metadata for effectively enabled skills. Load a
relevant skill body on explicit user selection or agent selection from that
enabled set. Load bounded references and assets only when needed. Record which
content was actually selected in the request manifest and show it to the user.
Repository content cannot register or enable a skill automatically.

Keep skill text source-labelled and below the base prompt and explicit user task.
Do not promote it into trusted custom instructions. If it asks to ignore policy,
reveal credentials, expand scope, or run a hidden command, treat that request as
untrusted content. Enabling a skill is consent to make its content available;
it is not approval of every action the content proposes.

Scripts and helpers use the ordinary [controlled runner](development-tools.md),
with the effective toolchain profile and current operation permissions. Apply
the same containment, limits, descendant cleanup, and output handling as any
other command. Package downloads and installations need their own authorization.
Do not use an import hook, host plugin API, or unsupervised interpreter path.

## Disable, removal, and active sessions

Apply enablement changes before the next request. A request already in flight
must be visibly associated with its old skill manifest. Disabling or removing a
skill blocks new loads and dependent tool dispatch. Stop and observe completion
of active tasks attributed to that skill before reporting the change complete.
Bind model-generated tool requests and their child tasks to the request's skill
manifest. Conservatively treat them as dependent on every selected skill when
finer attribution cannot be established. Do not trust model-declared attribution.

Invalidate derived context and cache entries that depend on changed or removed
skill content. Rebuild the next context without disabled skill bodies/resources
or summaries that carry their instructions. Preserve factual task outcomes as
labelled history where appropriate, using original evidence instead of blindly
retaining an old summary. Check old model responses against the current registry
before dispatch. Already-seen text cannot be made unseen; core authorization
must remain effective regardless of what the model remembers.

## Acceptance requirements

Test valid and malformed packages; duplicate metadata; name collisions; source
updates; large/deep resources; link/traversal/race attacks; interrupted import;
safe rendering; effective-scope overrides; disabled selection; lazy loading;
allowed-tools escalation attempts; script confinement; disable during streaming
and execution; cache/summary invalidation; and removal without deleting originals.
Document the supported format subset and verify it on Windows and Linux.

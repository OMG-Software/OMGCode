# 0113: Add critical review, code, and reporting rules to the base prompt

- Status: Accepted
- Date: 2026-11-29
- Implemented: version 0.76.0
- Amends: [ADR-0008](0008-compile-the-base-prompt-and-separate-user-preferences.md)
  for the text of the compiled prompt

## Context

The operator asked for working rules to be part of the system prompt: be
critical and not agreeable by default, say when a better approach exists or the
user's reasoning is wrong, do not invent facts, ask when ambiguity matters,
reason thoroughly but explain briefly, end answers with a confidence score,
write technical text in ASD-STE100 Simplified Technical English, and, for code,
prefer simple solutions, flag likely defects and missing tests, and not call
code correct without verification.

Facts established before the decision, on 2026-11-29:

- `prompts/system.md` is compiled into the application, and its version and
  SHA-256 are recorded in every request manifest and pinned by a core test.
  [ADR-0014](0014-use-the-renamed-application-namespace-without-automatic-migration.md)
  requires the version to advance when the text changes.
- The prompt already said to prefer simple solutions, to state assumptions, to
  treat a timeout or an empty test filter as no evidence of success, and to
  distinguish observed results from assumptions.
- The prompt orders its goals as secure operation, prompt-injection defence,
  and efficiency, and says that nothing in a conversation grants permission.
- Every request carries the whole base prompt, so its size is a cost
  ([context management](../context-management.md)).

## Decision

1. **The rules are reworded as instructions to the model, in the prompt's own
   sections.** The operator's first-person text ("advise me") says "the user".
   The critical stance, the ban on invented facts, and the code-review rule go
   in **Work and tools**. Thorough reasoning with short explanations, Simplified
   Technical English, and the confidence score go in **Communication**. The
   operator's two headings are not added, because the prompt is prose with
   its own headings.
2. **Rules the prompt already had are merged, not repeated.** "Prefer simple,
   readable solutions" gains "maintainable ... over clever ones". The
   assumption rule now says to state an assumption explicitly, and the
   ambiguity trigger is the operator's wording. "Distinguish ... from
   assumptions" gains "and inference". The rule against calling code correct
   unverified is kept as its own sentence, because the existing verification
   paragraph is about checks, not claims.
3. **The confidence score ends each final answer to the user.** It does not
   apply to the messages a model writes between tool calls. It reflects the
   strength of the evidence and is not a measure of security.
4. **No rule changes the order of authority.** Being critical does not permit
   ignoring the user's task, a saved preference, or a permission. The
   authority and untrusted-content sections are unchanged, and the new text
   grants no permission.
5. **The prompt version is 0.1.5.** The core test pins the new version and
   digest, and the manifest records them.

## Alternatives considered

- **Append the two headings as written.** This repeats existing rules and uses
  a first-person voice that would mean the model, not the user. Rejected.
- **Put the rules in the saved global instructions.** Those are untrusted-origin
  user text that a workspace or turn can outweigh, and they are not part of
  the visible, reviewed base. The operator asked for the system prompt.
  Rejected.
- **Apply the confidence score to every assistant message.** A tool turn
  writes several, and a score on each would add noise and tokens. Rejected.
- **Say how a model should resolve a conflict between criticism and the user's
  decision.** The authority section already makes the user's explicit task
  control within the permissions, so a second rule would invite conflict.
  Rejected.

## Consequences

- The prompt grows by 1,011 bytes (4,491 to 5,502), which every request
  carries.
- A model can follow Simplified Technical English only as well as it
  understands it. Nothing checks the style, and nothing checks that a
  confidence score is calibrated.
- A confidence score may read as authoritative. The prompt ties it to evidence,
  and the existing rule against claiming complete security stays.
- Sessions recorded under 0.1.4 keep their manifests. Each new turn records
  0.1.5. The change was not tried with a real model, so how well models
  follow it is unobserved.

## References

- [Agent instructions](../agent-instructions.md)
- [ADR-0008](0008-compile-the-base-prompt-and-separate-user-preferences.md),
  [ADR-0014](0014-use-the-renamed-application-namespace-without-automatic-migration.md)

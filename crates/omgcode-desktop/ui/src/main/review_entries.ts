import { utf8Length } from "../format";
import type {
  ReviewDraftAuthor,
  ReviewDraftSet,
  ReviewEvent,
  ReviewInfoView,
  ReviewStarted,
  TranscriptEntry,
} from "../ipc/types";

/**
 * The short text of a review event in the transcript (ADR-0144). Every string in an event is
 * untrusted: the repository, host name, path and PR context come from the host or the model. The
 * caller shows the result as a text node, never as markup, a link, or an image.
 */

const AUTHORS: Readonly<Record<ReviewDraftAuthor, string>> = {
  model: "the model",
  operator: "the operator",
};

/** Why a review closed, by the code the session journal records. */
const CLOSE_REASONS: Readonly<Record<string, string>> = {
  removed: "removed by the operator",
  host_removed: "its host was removed",
  host_changed: "its host record changed",
};

function count(value: number, one: string, many: string): string {
  return `${value} ${value === 1 ? one : many}`;
}

/** The number of changed files left without stored content, summed over the outcomes. */
export function incompleteTotal(incomplete: { [outcome: string]: number } | undefined): number {
  return Object.values(incomplete ?? {}).reduce((sum, files) => sum + files, 0);
}

/**
 * The incomplete outcomes core counts, as words. An outcome this table lacks shows its own name.
 * It is a `Map`, so a host-supplied name such as `constructor` cannot reach an object's own
 * members.
 */
const OUTCOME_LABELS: ReadonlyMap<string, string> = new Map([
  ["too_large", "Too large"],
  ["binary", "Binary"],
  ["unportable_path", "Unportable path"],
  ["link", "Link"],
  ["submodule", "Submodule"],
  ["lfs", "Git LFS"],
  ["budget_exhausted", "Fetch budget used up"],
  ["fetch_failed", "Fetch failed"],
]);

/** The words for an outcome, or its own name. The caller shows the result as a text node only. */
export function outcomeLabel(outcome: string): string {
  return OUTCOME_LABELS.get(outcome) ?? outcome;
}

/** The outcomes with at least one changed file, in the order `review_info` gave them. */
export function incompleteOutcomes(incomplete: {
  [outcome: string]: number;
}): Array<[string, number]> {
  return Object.entries(incomplete).filter(([, files]) => files > 0);
}

/**
 * The session header's note for a review whose changed-file list was cut (ADR-0144), or `null`.
 * Core keeps the first 1,000 files and records the host's total when the host reports one.
 */
export function partialNote(info: ReviewInfoView): string | null {
  if (!info.partial) {
    return null;
  }
  return info.total_files === null
    ? `Partial: ${info.changed_files} changed files, the host listed more`
    : `Partial: ${info.changed_files} of ${info.total_files} changed files`;
}

/**
 * The session header's note for changed files whose base or head content was not stored, with the
 * counts by outcome, or `null` when there are none.
 */
export function incompleteNote(info: ReviewInfoView): string | null {
  const outcomes = incompleteOutcomes(info.incomplete);
  const files = outcomes.reduce((sum, [, count]) => sum + count, 0);
  if (files <= 0) {
    return null;
  }
  const byOutcome = outcomes.map(([outcome, count]) => `${outcomeLabel(outcome)}: ${count}`);
  return `Incomplete: ${files} changed files without stored content (${byOutcome.join(", ")})`;
}

function filesText(started: ReviewStarted): string {
  const parts = [count(started.changed_files, "changed file", "changed files")];
  if (started.partial) {
    parts.push(
      started.total_files === undefined ? "partial" : `partial, ${started.total_files} in all`,
    );
  }
  const left = incompleteTotal(started.incomplete);
  if (left > 0) {
    parts.push(`${left} without stored content`);
  }
  return parts.join(", ");
}

function authorText(author: ReviewDraftAuthor): string {
  return AUTHORS[author] ?? String(author);
}

function lineText(draft: ReviewDraftSet): string {
  if (draft.line === undefined) {
    return "";
  }
  const first = draft.start_line === undefined ? "" : `${draft.start_line}-`;
  const side = draft.side === undefined ? "" : ` (${draft.side})`;
  return `:${first}${draft.line}${side}`;
}

function draftTarget(draft: ReviewDraftSet): string {
  return draft.kind === "summary"
    ? "summary comment"
    : `inline comment on ${draft.path ?? "a file"}${lineText(draft)}`;
}

/**
 * The line a review event shows. A `context` event has a block of its own (`contextSummary`), so
 * it only gets a short label here.
 */
export function reviewNote(event: ReviewEvent): string {
  switch (event.review_event) {
    case "started":
      return `Review started: ${event.started.target_repository}#${event.started.pull_request} on ${event.started.host.name}. ${filesText(event.started)}.`;
    case "context":
      return "PR context recorded";
    case "draft_set":
      return `Draft ${event.draft.revision <= 1 ? "added" : "revised"} by ${authorText(event.draft.author)}: ${draftTarget(event.draft)}`;
    case "draft_deleted":
      return `Draft deleted by ${authorText(event.deleted.author)}`;
    case "closed":
      return `Review closed: ${CLOSE_REASONS[event.closed.reason] ?? String(event.closed.reason)}. ${
        event.closed.folder_deleted ? "Its folder was deleted." : "Its folder was left."
      }`;
    default:
      // A later version may record an event this window does not know; it still shows a line.
      return "Review event";
  }
}

/** The collapsed block's one-line summary: what the message is and how big it was. */
export function contextSummary(text: string, complete: boolean): string {
  const size = `${utf8Length(text)} bytes`;
  return complete ? size : `${size}, file list cut short`;
}

/**
 * Whether the last `review.closed` entry says the review's folder was left. It is the journal's
 * word at the time the review closed; the operator's own removal in this window overrides it.
 */
export function folderLeftAfterClosing(entries: readonly TranscriptEntry[]): boolean {
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index];
    if (entry?.kind === "review" && entry.event.review_event === "closed") {
      return !entry.event.closed.folder_deleted;
    }
  }
  return false;
}

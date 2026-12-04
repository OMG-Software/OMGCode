import { utf8Length } from "../format";
import type {
  ReviewDraftAuthor,
  ReviewDraftSet,
  ReviewEvent,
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

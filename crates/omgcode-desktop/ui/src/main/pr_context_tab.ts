import { el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { toIpcError } from "../ipc/errors";
import type { ReviewInfoView } from "../ipc/types";
import type { PanelView } from "./panel_tab";

export const PR_CONTEXT_EMPTY = "Open a review session to see its pull request context.";
export const PR_CONTEXT_LOADING = "Reading the pull request…";
export const PR_CONTEXT_NONE = "No context message is recorded for this review.";
export const PR_CONTEXT_CUT_SHORT =
  "The changed-file list did not fit in this message. The model reads the rest through its read tool.";
export const PR_CONTEXT_CLOSED = "This review is closed, so its pull request details are gone.";
/** How many characters of a commit the tab shows. */
const COMMIT_SHORT = 12;

/** The incomplete outcomes core counts, as words. An outcome this list lacks shows its own name. */
const OUTCOME_LABELS: Readonly<Record<string, string>> = {
  too_large: "Too large",
  binary: "Binary",
  unportable_path: "Unportable path",
  link: "Link",
  submodule: "Submodule",
  lfs: "Git LFS",
  budget_exhausted: "Fetch budget used up",
  fetch_failed: "Fetch failed",
};

function row(label: string, value: string): HTMLElement {
  return el("div", { class: "ctx-total" }, el("dt", { text: label }), el("dd", { text: value }));
}

function shortCommit(commit: string): string {
  return commit.slice(0, COMMIT_SHORT);
}

/** The changed-file counts: how many, whether the list was cut, and how many lack content. */
function counts(info: ReviewInfoView): HTMLElement {
  const outcomes = Object.entries(info.incomplete).filter(([, files]) => files > 0);
  const incomplete = outcomes.reduce((sum, [, files]) => sum + files, 0);
  return el(
    "dl",
    { class: "ctx-totals", attrs: { "aria-label": "Changed files" } },
    row(
      "Changed files",
      info.total_files === null || info.total_files === info.changed_files
        ? String(info.changed_files)
        : `${info.changed_files} of ${info.total_files}`,
    ),
    row("Partial", info.partial ? "Yes, only the first changed files were kept" : "No"),
    row("Incomplete", String(incomplete)),
    ...outcomes.map(([outcome, files]) =>
      row(`Incomplete: ${OUTCOME_LABELS[outcome] ?? outcome}`, String(files)),
    ),
  );
}

function details(info: ReviewInfoView): HTMLElement {
  return el(
    "dl",
    { class: "ctx-totals", attrs: { "aria-label": "Pull request" } },
    row("Host", info.host_name),
    row("Repository", info.target_repository),
    info.source_repository === info.target_repository
      ? row("Pull request", `#${info.pull_request}`)
      : row("Pull request", `#${info.pull_request}, from ${info.source_repository}`),
    row("Base commit", shortCommit(info.base_commit)),
    row("Head commit", shortCommit(info.head_commit)),
  );
}

/** One read of `review_info`, drawn. Every string in it is untrusted and goes in as text. */
function report(info: ReviewInfoView): HTMLElement {
  return el(
    "div",
    { class: "ctx-report" },
    info.open ? null : el("p", { class: "ctx-scope", text: PR_CONTEXT_CLOSED }),
    details(info),
    counts(info),
    el("p", { class: "ctx-scope" }, el("strong", { text: "Context message" })),
    info.context === null
      ? el("p", { class: "ctx-empty", text: PR_CONTEXT_NONE })
      : el("pre", { class: "pr-context-text", text: info.context }),
    info.context !== null && info.context_complete === false
      ? el("p", { class: "ctx-scope", text: PR_CONTEXT_CUT_SHORT })
      : null,
  );
}

/**
 * The **PR context** tab of a review session (ADR-0144): the pull request's host, repository and
 * commits, the counts of changed files, partial and incomplete outcomes, and the context message
 * core recorded for the model, as plain preformatted text. It reads one command and draws text
 * nodes only: no Markdown, no link, no image. The host calls `showSession` when the open session
 * changes and `refresh` after a turn ends.
 */
export function createPrContextTab(): PanelView {
  let sessionId: string | null = null;
  let generation = 0;
  let disposed = false;

  const refreshButton = el("button", { class: "ctx-refresh", text: "Refresh" });
  refreshButton.type = "button";
  const body = el("div", { class: "ctx-body", attrs: { "aria-live": "polite" } });
  const element = el(
    "section",
    { class: "context-tab pr-context-tab", attrs: { "aria-label": "Pull request context" } },
    el(
      "div",
      { class: "ctx-header" },
      el("h2", { class: "card-title", text: "PR context" }),
      refreshButton,
    ),
    body,
  );

  function showEmpty(): void {
    refreshButton.disabled = true;
    body.removeAttribute("aria-busy");
    replaceChildren(body, el("p", { class: "ctx-empty", text: PR_CONTEXT_EMPTY }));
  }

  function load(): void {
    generation += 1;
    const mine = generation;
    if (sessionId === null) {
      showEmpty();
      return;
    }
    const target = sessionId;
    refreshButton.disabled = false;
    body.setAttribute("aria-busy", "true");
    if (body.querySelector(".ctx-report") === null) {
      replaceChildren(body, el("p", { class: "ctx-empty", text: PR_CONTEXT_LOADING }));
    }
    api.reviewInfo(target).then(
      (info) => {
        if (disposed || mine !== generation) {
          return;
        }
        body.removeAttribute("aria-busy");
        replaceChildren(body, report(info));
      },
      (reason: unknown) => {
        if (disposed || mine !== generation) {
          return;
        }
        body.removeAttribute("aria-busy");
        const failure = toIpcError(reason);
        replaceChildren(
          body,
          el("p", {
            class: "ctx-error",
            attrs: { role: "alert" },
            text: `The pull request could not be read: ${failure.message} (${failure.code})`,
          }),
        );
      },
    );
  }

  refreshButton.addEventListener("click", load);
  showEmpty();

  return {
    element,
    showSession(next) {
      if (disposed) {
        return;
      }
      if (next !== sessionId) {
        // Another review's context must not stay up while this one loads.
        replaceChildren(body);
      }
      sessionId = next;
      load();
    },
    refresh() {
      if (!disposed && sessionId !== null) {
        load();
      }
    },
    dispose() {
      disposed = true;
      generation += 1;
    },
  };
}

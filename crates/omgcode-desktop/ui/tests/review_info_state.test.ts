import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type { ReviewInfoView } from "../src/ipc/types";
import { createPrContextTab, PR_CONTEXT_LOADING } from "../src/main/pr_context_tab";
import {
  incompleteNote,
  incompleteOutcomes,
  outcomeLabel,
  partialNote,
} from "../src/main/review_entries";
import {
  createReviewHeader,
  REVIEW_LOADING,
  REVIEW_TITLE_GONE,
  type ReviewHeader,
} from "../src/main/review_header";
import { REVIEW_INFO_MAX_ATTEMPTS, REVIEW_INFO_RETRY_MS } from "../src/main/review_info_reader";
import {
  type FakeIpc,
  type Handler,
  HOSTILE_IMG,
  installFakeIpc,
  rejection,
  reviewInfo,
  session,
  settle,
} from "./helpers";

const OPEN = session({ session_id: "r-1", title: "owner/repo#12", review: "open" });
const OTHER = session({ session_id: "r-3", title: "owner/repo#14", review: "open" });
const CLOSED = session({ session_id: "r-2", title: "owner/repo#13", review: "closed" });
const PLAIN = session({ session_id: "s-1", title: "A plain session" });

const PARTIAL_LINE = "Partial: 1000 of 1500 changed files";
const INCOMPLETE_LINE =
  "Incomplete: 3 changed files without stored content (Binary: 2, Too large: 1)";

let ipc: FakeIpc;
let header: ReviewHeader | null = null;
let disposeTab: (() => void) | null = null;

function mountHeader(handlers: Record<string, Handler>): ReviewHeader {
  ipc = installFakeIpc(handlers);
  header = createReviewHeader({ onRemoved: () => undefined });
  document.body.replaceChildren(header.element);
  return header;
}

/** The lines the header adds for a partial or incomplete review, as their text. */
function countLines(): string[] {
  return Array.from(header?.element.querySelectorAll(".review-counts") ?? []).map(
    (line) => line.textContent ?? "",
  );
}

function title(): HTMLElement | null {
  return header?.element.querySelector(".review-title") ?? null;
}

function readsOf(sessionId: string): number {
  return ipc.callsTo("review_info").filter((call) => call.args.session_id === sessionId).length;
}

/** A handler that answers `busy` for its first `busyAnswers` reads, then `answer`. */
function busyThen(busyAnswers: number, answer: ReviewInfoView): Handler {
  let reads = 0;
  return () => {
    reads += 1;
    return reads <= busyAnswers ? rejection("busy", "The review is in use by a turn.") : answer;
  };
}

function mountTab(handlers: Record<string, Handler>): ReturnType<typeof createPrContextTab> {
  ipc = installFakeIpc(handlers);
  const tab = createPrContextTab();
  disposeTab = () => tab.dispose();
  document.body.replaceChildren(tab.element);
  return tab;
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  header?.dispose();
  header = null;
  disposeTab?.();
  disposeTab = null;
  setInvoker(null);
  vi.useRealTimers();
});

describe("the review header's partial and incomplete lines", () => {
  it("says how many of the host's changed files an open partial review kept", async () => {
    mountHeader({
      review_info: () => reviewInfo({ partial: true, total_files: 1500, changed_files: 1000 }),
    }).setSession(OPEN);
    await settle();
    expect(countLines()).toEqual([PARTIAL_LINE]);
    expect(title()?.textContent).toBe("Fix the flaky test");
  });

  it("says the host listed more when it reported no total", async () => {
    mountHeader({
      review_info: () => reviewInfo({ partial: true, total_files: null, changed_files: 1000 }),
    }).setSession(OPEN);
    await settle();
    expect(countLines()).toEqual(["Partial: 1000 changed files, the host listed more"]);
  });

  it("counts the files without stored content, with each outcome and its count", async () => {
    mountHeader({
      review_info: () => reviewInfo({ incomplete: { binary: 2, too_large: 1 } }),
    }).setSession(OPEN);
    await settle();
    expect(countLines()).toEqual([INCOMPLETE_LINE]);
  });

  it("shows both lines, partial first, when a review is both", async () => {
    mountHeader({
      review_info: () =>
        reviewInfo({
          partial: true,
          total_files: 1500,
          changed_files: 1000,
          incomplete: { binary: 2, too_large: 1 },
        }),
    }).setSession(OPEN);
    await settle();
    expect(countLines()).toEqual([PARTIAL_LINE, INCOMPLETE_LINE]);
  });

  it("shows nothing extra for a complete review, or for outcomes with no files", async () => {
    mountHeader({
      review_info: () => reviewInfo({ incomplete: { binary: 0 } }),
    }).setSession(OPEN);
    await settle();
    expect(countLines()).toEqual([]);
    expect(title()?.textContent).toBe("Fix the flaky test");
  });

  it("shows neither line for a closed review, whatever its counts were", async () => {
    mountHeader({
      review_info: () =>
        reviewInfo({
          open: false,
          title: null,
          partial: true,
          total_files: 1500,
          changed_files: 1000,
          incomplete: { binary: 2, too_large: 1 },
        }),
    }).setSession(CLOSED);
    await settle();
    expect(countLines()).toEqual([]);
    expect(header?.element.querySelector(".chip-closed")?.textContent).toBe("closed");
  });

  it("drops both lines the moment the open review is shown as closed", async () => {
    let answer = reviewInfo({ partial: true, total_files: 1500, changed_files: 1000 });
    const shown = mountHeader({ review_info: () => answer });
    shown.setSession(OPEN);
    await settle();
    expect(countLines()).toEqual([PARTIAL_LINE]);
    // The session list says closed before the closed review's answer arrives.
    answer = reviewInfo({ open: false, title: null, partial: true, total_files: 1500 });
    shown.setSession({ ...OPEN, review: "closed" });
    expect(countLines()).toEqual([]);
    await settle();
    expect(countLines()).toEqual([]);
  });

  it("drops the pull request's title the moment the open review is shown as closed, even when the read of the closed review fails", async () => {
    let reads = 0;
    const shown = mountHeader({
      review_info: () => {
        reads += 1;
        return reads === 1 ? reviewInfo() : rejection("internal", "The review could not be read.");
      },
    });
    shown.setSession(OPEN);
    await settle();
    expect(title()?.textContent).toBe("Fix the flaky test");
    shown.setSession({ ...OPEN, review: "closed" });
    expect(title()?.textContent).toBe(REVIEW_TITLE_GONE);
    expect(title()?.getAttribute("title")).toBe(REVIEW_TITLE_GONE);
    await settle();
    expect(readsOf("r-1")).toBe(2);
    expect(title()?.textContent).toBe(REVIEW_TITLE_GONE);
  });

  it("shows a host-controlled outcome name as text, never as markup", async () => {
    const hostile = "<img src=x onerror=1>";
    mountHeader({
      review_info: () => reviewInfo({ incomplete: { [hostile]: 2, constructor: 1, toString: 4 } }),
    }).setSession(OPEN);
    await settle();
    expect(countLines()).toEqual([
      `Incomplete: 7 changed files without stored content (${hostile}: 2, constructor: 1, toString: 4)`,
    ]);
    expect(header?.element.querySelector("img")).toBeNull();
    expect(header?.element.querySelector(".review-counts")?.childElementCount).toBe(0);
  });

  it("shows a hostile outcome in the PR context tab as text too", async () => {
    const tab = mountTab({
      review_info: () => reviewInfo({ incomplete: { [HOSTILE_IMG]: 2, constructor: 1 } }),
    });
    tab.showSession("r-1");
    await settle();
    expect(tab.element.textContent).toContain(`Incomplete: ${HOSTILE_IMG}`);
    expect(tab.element.textContent).toContain("Incomplete: constructor");
    expect(tab.element.querySelector("img")).toBeNull();
  });

  it("words the notes from one table of outcome labels", () => {
    expect(outcomeLabel("lfs")).toBe("Git LFS");
    expect(outcomeLabel("budget_exhausted")).toBe("Fetch budget used up");
    expect(outcomeLabel("later_outcome")).toBe("later_outcome");
    expect(outcomeLabel("constructor")).toBe("constructor");
    expect(incompleteOutcomes({ binary: 0, link: 2, lfs: -1 })).toEqual([["link", 2]]);
    expect(partialNote(reviewInfo())).toBeNull();
    expect(incompleteNote(reviewInfo())).toBeNull();
  });
});

describe("the review header while a turn runs", () => {
  it("shows the loading text on a busy answer, asks again each second, then shows the pull request", async () => {
    mountHeader({
      review_info: busyThen(
        3,
        reviewInfo({ partial: true, total_files: 1500, changed_files: 1000 }),
      ),
    }).setSession(OPEN);
    await settle();
    expect(readsOf("r-1")).toBe(1);
    expect(title()?.textContent).toBe(REVIEW_LOADING);
    expect(title()?.classList.contains("error")).toBe(false);
    await settle(REVIEW_INFO_RETRY_MS - 1);
    expect(readsOf("r-1")).toBe(1);
    await settle(1);
    expect(readsOf("r-1")).toBe(2);
    expect(title()?.textContent).toBe(REVIEW_LOADING);
    await settle(REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(3);
    await settle(REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(4);
    expect(title()?.textContent).toBe("Fix the flaky test");
    expect(title()?.classList.contains("error")).toBe(false);
    expect(countLines()).toEqual([PARTIAL_LINE]);
    // Answered: no further read.
    await settle(10 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(4);
  });

  it("gives up after the last attempt and shows the refusal as an error", async () => {
    mountHeader({
      review_info: () => rejection("busy", "The review is in use by a turn."),
    }).setSession(OPEN);
    await settle(2 * REVIEW_INFO_MAX_ATTEMPTS * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(REVIEW_INFO_MAX_ATTEMPTS);
    expect(title()?.textContent).toBe(
      "The pull request could not be read: The review is in use by a turn. (busy)",
    );
    expect(title()?.classList.contains("error")).toBe(true);
  });

  it("keeps showing an error that is not busy, and does not ask again", async () => {
    mountHeader({
      review_info: () => rejection("internal", "The review could not be read."),
    }).setSession(OPEN);
    await settle(10 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(1);
    expect(title()?.textContent).toBe(
      "The pull request could not be read: The review could not be read. (internal)",
    );
    expect(title()?.classList.contains("error")).toBe(true);
  });

  it("keeps the pull request it already shows while a later read is busy", async () => {
    let reads = 0;
    const shown = mountHeader({
      review_info: () => {
        reads += 1;
        return reads === 1 ? reviewInfo() : rejection("busy", "In use.");
      },
    });
    shown.setSession(OPEN);
    await settle();
    const button = header?.element.querySelector("button");
    shown.refresh();
    await settle(3 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBeGreaterThan(2);
    expect(title()?.textContent).toBe("Fix the flaky test");
    // The header is not redrawn on each retry, so the button the operator may press stays.
    expect(header?.element.querySelector("button")).toBe(button);
  });

  it("never has two reads out at once, even when asked again while one is out", async () => {
    let out = 0;
    let most = 0;
    let release: (value: ReviewInfoView) => void = () => undefined;
    const shown = mountHeader({
      review_info: () => {
        out += 1;
        most = Math.max(most, out);
        return new Promise<ReviewInfoView>((resolve) => {
          release = (value) => {
            out -= 1;
            resolve(value);
          };
        });
      },
    });
    shown.setSession(OPEN);
    await settle();
    shown.refresh();
    shown.refresh();
    await settle(5 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(1);
    release(reviewInfo());
    await settle();
    // The latest request starts once the one that was out has answered.
    expect(readsOf("r-1")).toBe(2);
    release(reviewInfo({ title: "Second read" }));
    await settle();
    expect(title()?.textContent).toBe("Second read");
    expect(readsOf("r-1")).toBe(2);
    expect(most).toBe(1);
  });

  it("stops asking when the session changes", async () => {
    const shown = mountHeader({
      review_info: () => rejection("busy", "In use."),
    });
    shown.setSession(OPEN);
    await settle(2 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(3);
    shown.setSession(PLAIN);
    await settle(10 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(3);
    expect(ipc.callsTo("review_info")).toHaveLength(3);
    expect(header?.element.hidden).toBe(true);
  });

  it("asks only about the new review once the session changes to another review", async () => {
    const shown = mountHeader({
      review_info: () => rejection("busy", "In use."),
    });
    shown.setSession(OPEN);
    await settle(REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(2);
    shown.setSession(OTHER);
    await settle(5 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(2);
    expect(readsOf("r-3")).toBe(6);
    expect(title()?.textContent).toBe(REVIEW_LOADING);
  });

  it("stops asking when it is disposed", async () => {
    const shown = mountHeader({
      review_info: () => rejection("busy", "In use."),
    });
    shown.setSession(OPEN);
    await settle(REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(2);
    shown.dispose();
    await settle(10 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(2);
  });
});

describe("the PR context tab while a turn runs", () => {
  it("shows the loading text on a busy answer, asks again each second, then shows the report", async () => {
    const tab = mountTab({ review_info: busyThen(2, reviewInfo()) });
    tab.showSession("r-1");
    await settle();
    expect(readsOf("r-1")).toBe(1);
    expect(tab.element.textContent).toContain(PR_CONTEXT_LOADING);
    expect(tab.element.querySelector(".ctx-error")).toBeNull();
    expect(tab.element.querySelector(".ctx-body")?.getAttribute("aria-busy")).toBe("true");
    await settle(REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(2);
    expect(tab.element.textContent).toContain(PR_CONTEXT_LOADING);
    await settle(REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(3);
    expect(tab.element.textContent).not.toContain(PR_CONTEXT_LOADING);
    expect(tab.element.textContent).toContain("owner/repo");
    expect(tab.element.querySelector(".ctx-body")?.hasAttribute("aria-busy")).toBe(false);
    await settle(10 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(3);
  });

  it("gives up after the last attempt and shows the refusal as an error", async () => {
    const tab = mountTab({ review_info: () => rejection("busy", "In use.") });
    tab.showSession("r-1");
    await settle(2 * REVIEW_INFO_MAX_ATTEMPTS * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(REVIEW_INFO_MAX_ATTEMPTS);
    expect(tab.element.querySelector(".ctx-error")?.textContent).toBe(
      "The pull request could not be read: In use. (busy)",
    );
  });

  it("keeps showing an error that is not busy, and does not ask again", async () => {
    const tab = mountTab({ review_info: () => rejection("not_found", "No such review.") });
    tab.showSession("r-1");
    await settle(10 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(1);
    expect(tab.element.querySelector(".ctx-error")?.textContent).toBe(
      "The pull request could not be read: No such review. (not_found)",
    );
  });

  it("keeps the report it shows while a refresh is busy", async () => {
    let reads = 0;
    const tab = mountTab({
      review_info: () => {
        reads += 1;
        return reads === 1 ? reviewInfo() : rejection("busy", "In use.");
      },
    });
    tab.showSession("r-1");
    await settle();
    tab.refresh();
    await settle(3 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBeGreaterThan(2);
    expect(tab.element.querySelector(".ctx-report")).not.toBeNull();
    expect(tab.element.querySelector(".ctx-error")).toBeNull();
  });

  it("never has two reads out at once, even when Refresh is pressed while one is out", async () => {
    let out = 0;
    let most = 0;
    const tab = mountTab({
      review_info: () => {
        out += 1;
        most = Math.max(most, out);
        return new Promise<never>((_, reject) => {
          setTimeout(() => {
            out -= 1;
            reject({ code: "busy", message: "In use." });
          }, 400);
        });
      },
    });
    tab.showSession("r-1");
    await settle();
    tab.element.querySelector<HTMLButtonElement>(".ctx-refresh")?.click();
    tab.element.querySelector<HTMLButtonElement>(".ctx-refresh")?.click();
    await settle(10 * REVIEW_INFO_RETRY_MS);
    expect(most).toBe(1);
    expect(readsOf("r-1")).toBeGreaterThan(2);
  });

  it("stops asking when the tab is hidden, and asks again from the start when it is shown", async () => {
    const tab = mountTab({ review_info: () => rejection("busy", "In use.") });
    tab.showSession("r-1");
    await settle(2 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(3);
    // A hidden tab is shown no session.
    tab.showSession(null);
    await settle(10 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(3);
    tab.showSession("r-1");
    await settle();
    expect(readsOf("r-1")).toBe(4);
  });

  it("stops asking about a session once another is shown", async () => {
    const tab = mountTab({ review_info: () => rejection("busy", "In use.") });
    tab.showSession("r-1");
    await settle(REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(2);
    tab.showSession("r-3");
    await settle(4 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(2);
    expect(readsOf("r-3")).toBe(5);
  });

  it("stops asking when it is disposed", async () => {
    const tab = mountTab({ review_info: () => rejection("busy", "In use.") });
    tab.showSession("r-1");
    await settle(REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(2);
    tab.dispose();
    await settle(10 * REVIEW_INFO_RETRY_MS);
    expect(readsOf("r-1")).toBe(2);
  });
});

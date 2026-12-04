import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type {
  ReviewEvent,
  ReviewInfoView,
  ReviewRemoveResult,
  ReviewStarted,
  SessionSummary,
  TranscriptEntry,
} from "../src/ipc/types";
import { type MainApp, startMain } from "../src/main/app";
import { composerState, REVIEW_CLOSED_NOTE } from "../src/main/model";
import {
  PR_CONTEXT_CLOSED,
  PR_CONTEXT_CUT_SHORT,
  PR_CONTEXT_NONE,
} from "../src/main/pr_context_tab";
import {
  contextSummary,
  folderLeftAfterClosing,
  incompleteTotal,
  reviewNote,
} from "../src/main/review_entries";
import {
  REMOVAL_DECLINED_NOTE,
  REMOVAL_INCOMPLETE_NOTE,
  REMOVE_LABEL,
  RETRY_LABEL,
  REVIEW_LOADING,
} from "../src/main/review_header";
import {
  buttonByText,
  type FakeIpc,
  type Handler,
  HOSTILE_IMG,
  hasButton,
  installFakeIpc,
  mainHandlers,
  mountRoot,
  page,
  rejection,
  session,
  settle,
  tree,
} from "./helpers";

const OPEN = session({ session_id: "r-1", title: "owner/repo#12", review: "open" });
const CLOSED = session({ session_id: "r-2", title: "owner/repo#13", review: "closed" });
const PLAIN = session({ session_id: "s-1", title: "A plain session" });

function started(overrides: Partial<ReviewStarted> = {}): ReviewStarted {
  return {
    review_id: "rev-1",
    host: { id: "h1", name: "github", kind: "github", rest_origin: "https://api.github.com" },
    target_repository: "owner/repo",
    source_repository: "owner/repo",
    pull_request: 12,
    base_commit: "0123456789abcdef0123456789abcdef01234567",
    head_commit: "fedcba9876543210fedcba9876543210fedcba98",
    changed_files: 3,
    partial: false,
    manifest_sha256: "a".repeat(64),
    ...overrides,
  };
}

function entry(seq: number, event: ReviewEvent): TranscriptEntry {
  return { seq, timestamp: "2026-01-02T10:00:00Z", kind: "review", event };
}

function info(overrides: Partial<ReviewInfoView> = {}): ReviewInfoView {
  return {
    review_id: "rev-1",
    open: true,
    host_name: "github",
    host_kind: "github",
    rest_origin: "https://api.github.com",
    target_repository: "owner/repo",
    source_repository: "owner/repo",
    pull_request: 12,
    base_commit: "0123456789abcdef0123456789abcdef01234567",
    head_commit: "fedcba9876543210fedcba9876543210fedcba98",
    changed_files: 3,
    total_files: null,
    partial: false,
    incomplete: {},
    title: "Fix the flaky test",
    author: "octocat",
    state: "open",
    context: null,
    context_complete: null,
    ...overrides,
  };
}

let app: MainApp | null = null;
let root: HTMLElement;
let ipc: FakeIpc;

/** The sessions the fake tree lists; a test can change a review's state in place. */
let reviews: SessionSummary[];

async function start(handlers: Record<string, Handler> = {}): Promise<void> {
  reviews = [OPEN, CLOSED].map((review) => ({ ...review }));
  ipc = installFakeIpc(
    mainHandlers({
      session_tree: () => tree([{ id: "g1", folder: "C:\\work", sessions: [PLAIN] }], 0, reviews),
      session_transcript: (args) => {
        const id = args.session_id as string;
        const found = [PLAIN, ...reviews].find((candidate) => candidate.session_id === id) ?? PLAIN;
        return page(found, [entry(1, { review_event: "started", started: started() })]);
      },
      review_info: (args) => info({ open: args.session_id !== "r-2" }),
      workspace_entries: () => ({ entries: [], truncated: false }),
      chat_status: (args) => ({
        session_id: args.session_id as string,
        state: "idle",
        outcome: null,
        error: null,
      }),
      ...handlers,
    }),
  );
  root = mountRoot();
  app = startMain(root);
  await settle();
}

async function open(id: string): Promise<void> {
  (root.querySelector(`[data-session-id="${id}"]`) as HTMLElement).click();
  await settle();
}

function visibleTabs(): string[] {
  return Array.from(root.querySelectorAll<HTMLElement>(".side-tabs [role='tab']"))
    .filter((tab) => !tab.hidden)
    .map((tab) => tab.textContent ?? "");
}

function visibleRail(): string[] {
  return Array.from(
    root.querySelectorAll<HTMLButtonElement>(".terminal-rail button[aria-label^='Show ']"),
  )
    .filter((button) => !button.hidden)
    .map((button) => button.getAttribute("aria-label") ?? "");
}

/** Expands the right-hand panel on a tab, through the tab's rail icon. */
function showPanel(name: string): void {
  (root.querySelector(`button[aria-label="Show ${name} panel"]`) as HTMLElement).click();
}

function bar(): HTMLElement {
  return root.querySelector(".review-bar") as HTMLElement;
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  app?.dispose();
  app = null;
  setInvoker(null);
  vi.useRealTimers();
});

describe("review session: the right-hand panel", () => {
  it("offers only Files, Context and PR context, and reads nothing for the other tabs", async () => {
    await start();
    expect(visibleTabs()).toEqual(["Terminal", "Files", "Git", "Processes", "Web", "Context"]);
    await open("r-1");
    expect(visibleTabs()).toEqual(["Files", "Context", "PR context"]);
    expect(visibleRail()).toEqual([
      "Show files panel",
      "Show context panel",
      "Show pr context panel",
    ]);
    // The tab strip does not offer, and no command reads, what a review session lacks.
    for (const command of [
      "terminal_open",
      "workspace_git_status",
      "session_processes",
      "session_web_audit",
    ]) {
      expect(ipc.callsTo(command)).toHaveLength(0);
    }
    const selected = root.querySelector('.side-tabs [role="tab"][aria-selected="true"]');
    expect(selected?.textContent).not.toBe("Terminal");
  });

  it("brings every tab back for a session that is not a review, and drops them again", async () => {
    await start();
    await open("r-1");
    await open("s-1");
    expect(visibleTabs()).toEqual(["Terminal", "Files", "Git", "Processes", "Web", "Context"]);
    await open("r-2");
    expect(visibleTabs()).toEqual(["Files", "Context", "PR context"]);
  });

  it("names the Files tab's folder as the review folder and reads it for an open review", async () => {
    await start();
    await open("r-1");
    showPanel("files");
    await settle();
    expect(root.querySelector(".files-title")?.textContent).toBe("Review folder");
    expect(ipc.callsTo("workspace_entries").map((call) => call.args.session_id)).toEqual(["r-1"]);
    await open("s-1");
    expect(root.querySelector(".files-title")?.textContent).toBe("Workspace");
  });

  it("says a closed review has no folder", async () => {
    await start({
      workspace_entries: () => rejection("review_closed", "The review is closed."),
    });
    await open("r-2");
    showPanel("files");
    await settle();
    // Core answers `review_closed`; the tab shows its own failure line and no listing.
    expect(root.querySelector(".files-error")?.textContent).toContain("could not be listed");
    expect(root.querySelector(".files-list")).toBeNull();
    expect(ipc.callsTo("workspace_entries").map((call) => call.args.session_id)).toEqual(["r-2"]);
  });

  it("keeps the model box and the workspace settings button apart from a review", async () => {
    await start();
    await open("r-1");
    expect(root.querySelector(".model-box")).not.toBeNull();
    const workspaceButton = root.querySelector<HTMLButtonElement>(
      'button[aria-label="Workspace settings"]',
    );
    expect(workspaceButton?.disabled).toBe(true);
    await open("s-1");
    expect(
      root.querySelector<HTMLButtonElement>('button[aria-label="Workspace settings"]')?.disabled,
    ).toBe(false);
  });
});

describe("review session: the header", () => {
  it("shows the pull request's title, host, repository and number as text", async () => {
    await start();
    await open("r-1");
    expect(bar().hidden).toBe(false);
    expect(bar().querySelector(".review-title")?.textContent).toBe("Fix the flaky test");
    expect(bar().querySelector(".pane-sub")?.textContent).toContain("github");
    expect(bar().querySelector(".pane-sub")?.textContent).toContain("owner/repo#12");
    expect(root.querySelector(".pane-header .eyebrow")?.textContent).toBe("Review session");
    expect(hasButton(bar(), REMOVE_LABEL)).toBe(true);
    expect(ipc.callsTo("review_info").every((call) => call.args.session_id === "r-1")).toBe(true);
  });

  it("is hidden for a session that is not a review", async () => {
    await start();
    await open("s-1");
    expect(bar().hidden).toBe(true);
    expect(bar().childElementCount).toBe(0);
    expect(ipc.callsTo("review_info")).toHaveLength(0);
    expect(root.querySelector(".pane-header .eyebrow")?.textContent).toBe("Session");
  });

  it("keeps a hostile title, a line break and a URL as text", async () => {
    const title = `${HOSTILE_IMG} fix\nsecond line https://evil.example/x`;
    await start({ review_info: () => info({ title, host_name: HOSTILE_IMG }) });
    await open("r-1");
    expect(bar().querySelector(".review-title")?.textContent).toBe(title);
    expect(bar().querySelector(".pane-sub")?.textContent).toContain(HOSTILE_IMG);
    expect(root.querySelector("img")).toBeNull();
    expect(bar().querySelector("a")).toBeNull();
  });

  it("says when the pull request could not be read", async () => {
    await start({ review_info: () => rejection("internal", "The review could not be read.") });
    await open("r-1");
    expect(bar().querySelector(".review-title")?.textContent).toBe(
      "The pull request could not be read: The review could not be read. (internal)",
    );
  });

  it("says a review is partial and incomplete, with its counts, for an open review only", async () => {
    await start({
      review_info: (args) =>
        info({
          open: args.session_id !== "r-2",
          partial: true,
          total_files: 1500,
          changed_files: 1000,
          incomplete: { binary: 2, too_large: 1 },
        }),
    });
    await open("r-1");
    expect(
      Array.from(bar().querySelectorAll(".review-counts"), (line) => line.textContent),
    ).toEqual([
      "Partial: 1000 of 1500 changed files",
      "Incomplete: 3 changed files without stored content (Binary: 2, Too large: 1)",
    ]);
    await open("r-2");
    expect(bar().querySelector(".review-counts")).toBeNull();
  });

  it("shows no count line for a complete review", async () => {
    await start();
    await open("r-1");
    expect(bar().querySelector(".review-counts")).toBeNull();
  });

  it("shows the loading text while a turn of the review runs, and the pull request after", async () => {
    let reads = 0;
    await start({
      review_info: () => {
        reads += 1;
        return reads === 1 ? rejection("busy", "The review is in use.") : info();
      },
    });
    await open("r-1");
    expect(bar().querySelector(".review-title")?.textContent).toBe(REVIEW_LOADING);
    expect(bar().querySelector(".review-title.error")).toBeNull();
    await settle(1000);
    expect(bar().querySelector(".review-title")?.textContent).toBe("Fix the flaky test");
  });

  it("shows a closed review as closed, with no Remove button", async () => {
    await start({ review_info: () => info({ open: false, title: null }) });
    await open("r-2");
    expect(bar().textContent).toContain("closed");
    expect(bar().querySelector(".chip-closed")?.textContent).toBe("closed");
    expect(hasButton(bar(), REMOVE_LABEL)).toBe(false);
    expect(hasButton(bar(), RETRY_LABEL)).toBe(false);
    expect(bar().querySelector(".review-title")?.textContent).toContain("title is not kept");
  });
});

describe("review session: removing a review", () => {
  function closing(result: ReviewRemoveResult): Handler {
    return () => {
      reviews = reviews.map((item) =>
        item.session_id === "r-1" ? { ...item, review: "closed" } : item,
      );
      return result;
    };
  }

  it("asks core to remove, shows the review closed, and disables the composer", async () => {
    await start({
      review_remove: closing({ closed: true, folder_deleted: true, code: null }),
      session_transcript: (args) => {
        const closed = reviews.find((item) => item.session_id === args.session_id)?.review;
        const found = args.session_id === "r-1" ? { ...OPEN, review: closed ?? "open" } : OPEN;
        return page(found as SessionSummary, [
          entry(1, { review_event: "started", started: started() }),
          ...(closed === "closed"
            ? [
                entry(2, {
                  review_event: "closed",
                  closed: { reason: "removed", folder_deleted: true },
                }),
              ]
            : []),
        ]);
      },
    });
    await open("r-1");
    expect(root.querySelector(".composer-note")?.textContent).toBe("");
    const before = ipc.callsTo("session_tree").length;
    buttonByText(bar(), REMOVE_LABEL).click();
    await settle();
    expect(ipc.callsTo("review_remove").map((call) => call.args)).toEqual([{ session_id: "r-1" }]);
    expect(bar().querySelector(".chip-closed")?.textContent).toBe("closed");
    expect(hasButton(bar(), REMOVE_LABEL)).toBe(false);
    expect(root.querySelector(".composer-note")?.textContent).toBe(REVIEW_CLOSED_NOTE);
    expect(root.querySelector<HTMLTextAreaElement>(".message-box")?.disabled).toBe(true);
    expect(ipc.callsTo("session_tree").length).toBeGreaterThan(before);
    // The row in the Reviews section is marked closed after the list is read again.
    expect(root.querySelector('[data-session-id="r-1"] .chip-closed')?.textContent).toBe("closed");
    expect(root.querySelector(".transcript")?.textContent).toContain("Review closed");
  });

  it("reads the Files tab and the PR context again once the review is closed", async () => {
    await start({
      review_remove: closing({ closed: true, folder_deleted: true, code: null }),
    });
    await open("r-1");
    showPanel("files");
    await settle();
    const listings = ipc.callsTo("workspace_entries").length;
    const infos = ipc.callsTo("review_info").length;
    buttonByText(bar(), REMOVE_LABEL).click();
    await settle();
    expect(ipc.callsTo("workspace_entries").length).toBeGreaterThan(listings);
    expect(ipc.callsTo("review_info").length).toBeGreaterThan(infos);
  });

  it("notes a left folder and retries until it is deleted", async () => {
    let calls = 0;
    await start({
      review_remove: () => {
        calls += 1;
        reviews = reviews.map((item) =>
          item.session_id === "r-1" ? { ...item, review: "closed" } : item,
        );
        return calls === 1
          ? { closed: true, folder_deleted: false, code: "review_removal_incomplete" }
          : { closed: true, folder_deleted: true, code: null };
      },
    });
    await open("r-1");
    buttonByText(bar(), REMOVE_LABEL).click();
    await settle();
    expect(bar().querySelector(".review-note")?.textContent).toBe(REMOVAL_INCOMPLETE_NOTE);
    expect(hasButton(bar(), REMOVE_LABEL)).toBe(false);
    buttonByText(bar(), RETRY_LABEL).click();
    await settle();
    expect(ipc.callsTo("review_remove")).toHaveLength(2);
    expect(hasButton(bar(), RETRY_LABEL)).toBe(false);
    expect(bar().querySelector(".review-note")?.textContent).not.toBe(REMOVAL_INCOMPLETE_NOTE);
    expect(bar().querySelector(".chip-closed")).not.toBeNull();
  });

  it("changes nothing when the native confirmation is declined", async () => {
    await start({ review_remove: () => rejection("cancelled", "The change was declined.") });
    await open("r-1");
    buttonByText(bar(), REMOVE_LABEL).click();
    await settle();
    expect(bar().querySelector(".review-note")?.textContent).toBe(REMOVAL_DECLINED_NOTE);
    expect(hasButton(bar(), REMOVE_LABEL)).toBe(true);
    expect(bar().querySelector(".chip-closed")).toBeNull();
    expect(root.querySelector(".composer-note")?.textContent).toBe("");
    // The operator can ask again.
    buttonByText(bar(), REMOVE_LABEL).click();
    await settle();
    expect(ipc.callsTo("review_remove")).toHaveLength(2);
  });

  it("shows another refusal by its message and code, and keeps the review open", async () => {
    await start({
      review_remove: () => rejection("review_session_failed", "The review is stuck."),
    });
    await open("r-1");
    buttonByText(bar(), REMOVE_LABEL).click();
    await settle();
    expect(bar().querySelector(".review-note")?.textContent).toBe(
      "The review is stuck. (review_session_failed)",
    );
    expect(hasButton(bar(), REMOVE_LABEL)).toBe(true);
  });

  it("asks once for a click, even when it is pressed twice quickly", async () => {
    let release: (value: ReviewRemoveResult) => void = () => undefined;
    await start({
      review_remove: () =>
        new Promise<ReviewRemoveResult>((resolve) => {
          release = resolve;
        }),
    });
    await open("r-1");
    const button = buttonByText(bar(), REMOVE_LABEL);
    button.click();
    await settle();
    expect(buttonByText(bar(), REMOVE_LABEL).disabled).toBe(true);
    buttonByText(bar(), REMOVE_LABEL).click();
    await settle();
    expect(ipc.callsTo("review_remove")).toHaveLength(1);
    release({ closed: false, folder_deleted: false, code: null });
    await settle();
    expect(bar().querySelector(".review-note")?.textContent).toBe("The review is still open.");
  });
});

describe("review session: the transcript", () => {
  const events: TranscriptEntry[] = [
    entry(1, {
      review_event: "started",
      started: started({
        target_repository: `owner/${HOSTILE_IMG}`,
        total_files: 1500,
        partial: true,
        incomplete: { too_large: 1, binary: 1 },
      }),
    }),
    entry(2, {
      review_event: "context",
      text: `Title: ${HOSTILE_IMG}\nSee https://evil.example/x and [a link](javascript:alert(1))\n# not a heading`,
      sha256: "b".repeat(64),
      complete: false,
    }),
    entry(3, {
      review_event: "draft_set",
      draft: {
        draft_id: "d1",
        revision: 1,
        author: "model",
        kind: "inline",
        path: `src/${HOSTILE_IMG}.rs`,
        side: "head",
        line: 14,
        start_line: 10,
        body: "never shown here",
      },
    }),
    entry(4, {
      review_event: "draft_set",
      draft: { draft_id: "d2", revision: 2, author: "operator", kind: "summary", body: "x" },
    }),
    entry(5, {
      review_event: "draft_deleted",
      deleted: { draft_id: "d1", revision: 3, author: "model" },
    }),
    entry(6, { review_event: "closed", closed: { reason: "removed", folder_deleted: false } }),
  ];

  async function openWith(entries: TranscriptEntry[], id = "r-2"): Promise<void> {
    await start({
      session_transcript: (args) =>
        page(
          [PLAIN, ...reviews].find((item) => item.session_id === args.session_id) ?? PLAIN,
          entries,
        ),
    });
    await open(id);
  }

  it("shows each review event as a short note, as text only", async () => {
    await openWith(events);
    const notes = Array.from(root.querySelectorAll(".transcript .review-note")).map(
      (node) => node.textContent ?? "",
    );
    expect(notes).toHaveLength(5);
    expect(notes[0]).toContain(`Review started: owner/${HOSTILE_IMG}#12 on github.`);
    expect(notes[0]).toContain("3 changed files, partial, 1500 in all, 2 without stored content");
    expect(notes[1]).toContain("Draft added by the model: inline comment on");
    expect(notes[1]).toContain("14 (head)");
    expect(notes[2]).toContain("Draft revised by the operator: summary comment");
    expect(notes[3]).toBe(
      reviewNote({
        review_event: "draft_deleted",
        deleted: { draft_id: "d1", revision: 3, author: "model" },
      }),
    );
    expect(notes[4]).toContain("Review closed: removed by the operator. Its folder was left.");
    // A draft's body is not repeated in the transcript.
    expect(root.querySelector(".transcript")?.textContent).not.toContain("never shown here");
    expect(root.querySelector(".transcript img")).toBeNull();
  });

  it("shows the PR context as a closed block of plain text", async () => {
    await openWith(events);
    const block = root.querySelector(".transcript details.review-context") as HTMLDetailsElement;
    expect(block.open).toBe(false);
    expect(block.querySelector("summary")?.textContent).toContain("PR context given to the model");
    expect(block.querySelector("summary")?.textContent).toContain("file list cut short");
    const body = block.querySelector("pre") as HTMLElement;
    expect(body.textContent).toBe(
      `Title: ${HOSTILE_IMG}\nSee https://evil.example/x and [a link](javascript:alert(1))\n# not a heading`,
    );
    // No Markdown, no link, no image, and no element made from the text.
    expect(block.querySelector("a, img, h1, strong, em, code")).toBeNull();
    expect(block.querySelector("pre")?.childElementCount).toBe(0);
  });

  it("tells the header whether the folder was left", async () => {
    await openWith(events);
    expect(folderLeftAfterClosing(events)).toBe(true);
    expect(hasButton(bar(), RETRY_LABEL)).toBe(true);
    expect(bar().querySelector(".review-note")?.textContent).toBe(REMOVAL_INCOMPLETE_NOTE);
  });

  it("describes events without a path or line", () => {
    expect(
      reviewNote({
        review_event: "draft_set",
        draft: { draft_id: "d", revision: 1, author: "model", kind: "inline", body: "" },
      }),
    ).toBe("Draft added by the model: inline comment on a file");
    expect(reviewNote({ review_event: "context", text: "t", sha256: "c", complete: true })).toBe(
      "PR context recorded",
    );
    expect(
      reviewNote({
        review_event: "closed",
        closed: { reason: "host_removed", folder_deleted: true },
      }),
    ).toBe("Review closed: its host was removed. Its folder was deleted.");
    expect(reviewNote({ review_event: "later" } as never)).toBe("Review event");
    expect(incompleteTotal(undefined)).toBe(0);
    expect(incompleteTotal({ a: 2, b: 3 })).toBe(5);
    expect(contextSummary("é", true)).toBe("2 bytes");
    expect(folderLeftAfterClosing([])).toBe(false);
  });
});

describe("review session: the composer", () => {
  it("is disabled with a note for a closed review, and open for an open one", () => {
    expect(composerState(CLOSED, false)).toMatchObject({
      visible: true,
      enabled: false,
      reason: REVIEW_CLOSED_NOTE,
      workspaceSettings: false,
    });
    expect(composerState(OPEN, false)).toMatchObject({ enabled: true, workspaceSettings: false });
    expect(composerState(PLAIN, false).workspaceSettings).toBeUndefined();
    expect(composerState({ ...CLOSED, archived: true }, false).visible).toBe(false);
  });

  it("shows the note under the message box of an opened closed review", async () => {
    await start();
    await open("r-2");
    expect(root.querySelector(".composer-note")?.textContent).toBe("This review is closed.");
    expect(root.querySelector<HTMLTextAreaElement>(".message-box")?.disabled).toBe(true);
  });
});

describe("review session: the PR context tab", () => {
  async function showTab(handlers: Record<string, Handler> = {}): Promise<void> {
    await start(handlers);
    await open("r-1");
    showPanel("pr context");
    await settle();
  }

  const tab = (): HTMLElement => root.querySelector(".pr-context-tab") as HTMLElement;

  it("reads the review only once it is shown, and shows the pull request", async () => {
    await start();
    await open("r-1");
    const readBeforeShown = ipc
      .callsTo("review_info")
      .filter((call) => call.args.session_id === "r-1").length;
    showPanel("pr context");
    await settle();
    expect(ipc.callsTo("review_info").length).toBeGreaterThanOrEqual(readBeforeShown);
    expect(tab().textContent).toContain("Pull request");
    expect(tab().textContent).toContain("github");
    expect(tab().textContent).toContain("owner/repo");
    expect(tab().textContent).toContain("#12");
    expect(tab().textContent).toContain("0123456789ab");
    expect(tab().textContent).toContain(PR_CONTEXT_NONE);
  });

  it("shows the context message as plain text, and says when it was cut short", async () => {
    const context = `${HOSTILE_IMG}\n# heading\nhttps://evil.example/x`;
    await showTab({
      review_info: () =>
        info({
          context,
          context_complete: false,
          partial: true,
          total_files: 1500,
          incomplete: { too_large: 2, weird_outcome: 1 },
        }),
    });
    const text = tab().querySelector("pre.pr-context-text") as HTMLElement;
    expect(text.textContent).toBe(context);
    expect(text.childElementCount).toBe(0);
    expect(tab().querySelector("img, a, h1")).toBeNull();
    expect(tab().textContent).toContain(PR_CONTEXT_CUT_SHORT);
    expect(tab().textContent).toContain("3 of 1500");
    expect(tab().textContent).toContain("Incomplete: Too large");
    expect(tab().textContent).toContain("Incomplete: weird_outcome");
  });

  it("says a closed review's details are gone", async () => {
    await showTab({ review_info: () => info({ open: false, title: null }) });
    expect(tab().textContent).toContain(PR_CONTEXT_CLOSED);
  });

  it("says why the pull request could not be read", async () => {
    await showTab({ review_info: () => rejection("not_found", "No such review.") });
    expect(tab().querySelector(".ctx-error")?.textContent).toBe(
      "The pull request could not be read: No such review. (not_found)",
    );
  });
});

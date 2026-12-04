import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type { SearchHit, SessionSummary, SessionTree } from "../src/ipc/types";
import { type MainApp, startMain } from "../src/main/app";
import { CLOSED_MARK, REVIEW_FOLDER_LABEL, REVIEWS_GROUP_ID } from "../src/main/tree";
import {
  buttonByLabel,
  buttonByText,
  type FakeIpc,
  type Handler,
  HOSTILE_IMG,
  installFakeIpc,
  mainHandlers,
  mountRoot,
  page,
  session,
  settle,
  tree,
} from "./helpers";

const MINUTES = 60_000;

function ago(minutes: number): string {
  return new Date(Date.now() - minutes * MINUTES).toISOString();
}

let app: MainApp | null = null;
let root: HTMLElement;
let ipc: FakeIpc;

async function start(handlers: Record<string, Handler> = {}): Promise<void> {
  ipc = installFakeIpc(mainHandlers(handlers));
  root = mountRoot();
  app = startMain(root);
  await settle();
}

const PLAIN = (): SessionSummary =>
  session({ session_id: "s-1", title: "A plain session", updated_at: ago(2) });
const OPEN = (): SessionSummary =>
  session({ session_id: "r-1", title: "owner/repo#12", review: "open", updated_at: ago(5) });
const CLOSED = (): SessionSummary =>
  session({ session_id: "r-2", title: "owner/repo#13", review: "closed", updated_at: ago(180) });

function treeWith(reviews: SessionSummary[], plain: SessionSummary[] = [PLAIN()]): SessionTree {
  return tree(
    plain.length === 0 ? [] : [{ id: "g1", folder: "C:\\work", sessions: plain }],
    0,
    reviews,
  );
}

function group(id: string): HTMLElement {
  return root.querySelector(`[data-kind="group"][data-group-id="${id}"]`) as HTMLElement;
}

function row(id: string): HTMLElement {
  return root.querySelector(`[data-session-id="${id}"]`) as HTMLElement;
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

describe("sidebar: the Reviews section", () => {
  it("lists reviews in a section of their own, after the workspace groups", async () => {
    await start({ session_tree: () => treeWith([OPEN(), CLOSED()]) });
    const groups = Array.from(root.querySelectorAll<HTMLElement>('[data-kind="group"]'));
    expect(groups.map((node) => node.dataset.groupId)).toEqual(["g1", REVIEWS_GROUP_ID]);
    const reviews = group(REVIEWS_GROUP_ID);
    expect(reviews.querySelector(".group-row .tree-title")?.textContent).toBe("Reviews");
    expect(reviews.querySelector(".group-row .count")?.textContent).toBe("2");
    expect(reviews.getAttribute("aria-expanded")).toBe("true");
    // No New session button: a review is not made in a workspace.
    expect(reviews.querySelector(".group-new")).toBeNull();
    expect(group("g1").querySelector(".group-new")).not.toBeNull();
  });

  it("never lists a review under a workspace group", async () => {
    await start({ session_tree: () => treeWith([OPEN(), CLOSED()]) });
    for (const id of ["r-1", "r-2"]) {
      expect(group("g1").querySelector(`[data-session-id="${id}"]`)).toBeNull();
      expect(group(REVIEWS_GROUP_ID).querySelector(`[data-session-id="${id}"]`)).not.toBeNull();
    }
    expect(group("g1").querySelector('[data-session-id="s-1"]')).not.toBeNull();
  });

  it("shows each review on one line with the time since its last update", async () => {
    await start({ session_tree: () => treeWith([OPEN(), CLOSED()]) });
    expect(row("r-1").querySelector(".tree-title")?.textContent).toBe("owner/repo#12");
    expect(row("r-1").querySelector(".tree-time")?.textContent).toBe("5m");
    expect(row("r-2").querySelector(".tree-time")?.textContent).toBe("3h");
    expect(row("r-1").querySelectorAll(".row")).toHaveLength(1);
  });

  it("marks a closed review as closed and an open one as nothing", async () => {
    await start({ session_tree: () => treeWith([OPEN(), CLOSED()]) });
    expect(row("r-2").querySelector(".chip-closed")?.textContent).toBe(CLOSED_MARK);
    expect(row("r-1").querySelector(".chip-closed")).toBeNull();
    expect(row("s-1").querySelector(".chip-closed")).toBeNull();
  });

  it("shows only the section when no workspace session exists, and nothing when neither does", async () => {
    await start({ session_tree: () => treeWith([OPEN()], []) });
    expect(root.querySelector(".tree")).not.toBeNull();
    expect(root.querySelector(".empty")).toBeNull();
    expect(root.querySelectorAll('[data-kind="group"]')).toHaveLength(1);
    app?.dispose();
    await start({ session_tree: () => treeWith([], []) });
    expect(root.querySelector(".tree")).toBeNull();
    expect(root.querySelector(".empty")).not.toBeNull();
    expect(group(REVIEWS_GROUP_ID)).toBeNull();
  });

  it("collapses with the other groups and keeps the state across redraws", async () => {
    await start({
      session_tree: (args) =>
        args.view === "archived"
          ? treeWith(
              [session({ session_id: "r-9", title: "old", review: "closed", archived: true })],
              [],
            )
          : treeWith([OPEN(), CLOSED()]),
    });
    (group(REVIEWS_GROUP_ID).querySelector(".group-row") as HTMLElement).click();
    await settle();
    expect(group(REVIEWS_GROUP_ID).getAttribute("aria-expanded")).toBe("false");
    expect(group(REVIEWS_GROUP_ID).querySelector<HTMLElement>(".tree-children")?.hidden).toBe(true);
    // The workspace group is not affected.
    expect(group("g1").getAttribute("aria-expanded")).toBe("true");
    // A redraw (switching the view and back) keeps it collapsed.
    const view = Array.from(root.querySelectorAll<HTMLDetailsElement>("details.popover")).find(
      (details) => details.querySelector("summary")?.textContent?.startsWith("View") === true,
    ) as HTMLDetailsElement;
    buttonByText(view, "Archived").click();
    await settle();
    expect(group(REVIEWS_GROUP_ID).getAttribute("aria-expanded")).toBe("false");
    expect(row("r-9")).not.toBeNull();
    buttonByText(view, "Active").click();
    await settle();
    expect(group(REVIEWS_GROUP_ID).getAttribute("aria-expanded")).toBe("false");
    (group(REVIEWS_GROUP_ID).querySelector(".group-row") as HTMLElement).click();
    await settle();
    expect(group(REVIEWS_GROUP_ID).getAttribute("aria-expanded")).toBe("true");
  });

  it("lists an archived review in the Archived view only", async () => {
    const archived = session({ session_id: "r-9", title: "old", review: "open", archived: true });
    await start({
      session_tree: (args) =>
        args.view === "archived" ? treeWith([archived], []) : treeWith([OPEN()]),
    });
    expect(row("r-9")).toBeNull();
    expect(row("r-1")).not.toBeNull();
  });

  it("opens a review from its row and offers Archive like any session", async () => {
    await start({
      session_tree: () => treeWith([OPEN()]),
      session_transcript: () => page(OPEN(), []),
      review_info: () => ({
        review_id: "rev",
        open: true,
        host_name: "github",
        host_kind: "github",
        rest_origin: "https://api.github.com",
        target_repository: "owner/repo",
        source_repository: "owner/repo",
        pull_request: 12,
        base_commit: "a".repeat(40),
        head_commit: "b".repeat(40),
        changed_files: 1,
        total_files: null,
        partial: false,
        incomplete: {},
        title: "T",
        author: null,
        state: null,
        context: null,
        context_complete: null,
      }),
      session_archive: () => ({ ...OPEN(), archived: true }),
    });
    row("r-1").click();
    await settle();
    expect(row("r-1").getAttribute("aria-selected")).toBe("true");
    expect(root.querySelector(".pane-header h2")?.textContent).toBe("owner/repo#12");
    expect(root.querySelector(".status-bar, .status-footer")?.textContent ?? "").toContain(
      REVIEW_FOLDER_LABEL,
    );
    const before = ipc.callsTo("session_tree").length;
    buttonByLabel(root.querySelector(".pane-header") as HTMLElement, "Archive").click();
    await settle();
    expect(ipc.callsTo("session_archive").map((call) => call.args)).toEqual([
      { session_id: "r-1" },
    ]);
    expect(ipc.callsTo("session_tree").length).toBeGreaterThan(before);
  });

  it("shows a hostile review title and a URL as text", async () => {
    const hostile = session({
      session_id: "r-h",
      title: `${HOSTILE_IMG}\nhttps://evil.example/x`,
      review: "open",
      updated_at: ago(1),
    });
    await start({ session_tree: () => treeWith([hostile]) });
    expect(row("r-h").querySelector(".tree-title")?.textContent).toBe(hostile.title);
    expect(root.querySelector(".tree img, .tree a")).toBeNull();
  });

  it("names a review search hit by its kind, not by a folder", async () => {
    const hit: SearchHit = {
      session: OPEN(),
      folder_display: "",
      seq: null,
      role: "title",
      snippet: [{ text: "owner/repo#12", matched: true }],
    };
    await start({
      session_tree: () => treeWith([OPEN()]),
      session_search: () => ({ hits: [hit], truncated: false }),
      session_transcript: () => page(OPEN(), []),
    });
    const search = root.querySelector<HTMLInputElement>("input.search") as HTMLInputElement;
    search.value = "owner";
    search.dispatchEvent(new Event("input", { bubbles: true }));
    await settle(400);
    expect(root.querySelector(".hit .hit-meta")?.textContent).toBe(REVIEW_FOLDER_LABEL);
  });
});

describe("sidebar: starting a review", () => {
  const skills: Handler = () => ({ skills: [{ name: "pr-review", description: "Reads a PR." }] });

  it("opens the New Review dialog from the button beside New session", async () => {
    await start({ review_skills: skills });
    const actions = root.querySelector(".sidebar-title-actions") as HTMLElement;
    const labels = Array.from(actions.querySelectorAll("button")).map(
      (button) => button.getAttribute("aria-label") ?? button.textContent,
    );
    expect(labels).toEqual(["New session", "New Review", "Collapse sessions panel"]);
    buttonByText(actions, "New Review").click();
    await settle();
    expect(ipc.callsTo("review_skills")).toHaveLength(1);
    const dialog = root.querySelector("dialog[open]") as HTMLElement;
    expect(dialog.querySelector("h2")?.textContent).toBe("New Review");
  });

  it("opens the same dialog from the collapsed rail", async () => {
    await start({ review_skills: skills });
    buttonByLabel(root, "Collapse sessions panel").click();
    const rail = root.querySelector(".sidebar-rail") as HTMLElement;
    buttonByLabel(rail, "New Review").click();
    await settle();
    expect(ipc.callsTo("review_skills")).toHaveLength(1);
    expect(root.querySelector("dialog[open] h2")?.textContent).toBe("New Review");
  });

  it("opens the review it made, selects its row, and reads the list again", async () => {
    const made = OPEN();
    let started = false;
    await start({
      review_skills: skills,
      review_start: () => {
        started = true;
        return { operation_id: "op-1" };
      },
      review_progress: () => ({
        operation_id: "op-1",
        state: "done",
        phase: "done",
        done: 3,
        total: 3,
        cancel_requested: false,
        error: null,
        session: made,
      }),
      session_tree: () => treeWith(started ? [made] : []),
      session_transcript: () => page(made, []),
      review_info: () => {
        throw { code: "internal", message: "later" };
      },
    });
    expect(row("r-1")).toBeNull();
    buttonByText(root.querySelector(".sidebar-title-actions") as HTMLElement, "New Review").click();
    await settle();
    const dialog = root.querySelector("dialog[open]") as HTMLElement;
    const address = dialog.querySelector<HTMLInputElement>('input[aria-label="Pull request URL"]');
    (address as HTMLInputElement).value = "https://github.com/owner/repo/pull/12";
    buttonByText(dialog, "Start review").click();
    await settle(600);
    expect(root.querySelector("dialog[open]")).toBeNull();
    expect(row("r-1")?.getAttribute("aria-selected")).toBe("true");
    expect(root.querySelector(".pane-header h2")?.textContent).toBe("owner/repo#12");
    expect(root.querySelector(".pane-header .eyebrow")?.textContent).toBe("Review session");
  });
});

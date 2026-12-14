import { describe, expect, it } from "vitest";
import type {
  ReviewInfoView,
  ReviewOperation,
  ReviewProgressView,
  ReviewRemoveResult,
  ReviewSkillList,
  SessionSetup,
  SessionSummary,
  SessionTree,
  SettingsOverview,
  TranscriptPage,
} from "../src/ipc/types";
import { createMockBackend } from "../src/mock/backend";

type Invoke = ReturnType<typeof createMockBackend>["invoke"];

const ADDRESS = "https://github.com/owner/repo/pull/12";

async function revision(invoke: Invoke): Promise<number> {
  return ((await invoke("settings_overview", {})) as SettingsOverview).revision;
}

/** Imports the mock's first sample review skill and enables it for the application. */
async function enableSkill(invoke: Invoke): Promise<string> {
  await invoke("settings_import_review_skill", { revision: await revision(invoke) });
  const overview = (await invoke("settings_overview", {})) as SettingsOverview;
  const name = overview.skills.find((skill) => skill.purpose === "review")?.name ?? "";
  await invoke("settings_set_skill_state", {
    revision: overview.revision,
    name,
    workspace_id: null,
    skill_state: "enabled",
  });
  return name;
}

function choice(setup: SessionSetup): { setup_id: string; model: string; reasoning_effort: null } {
  return { setup_id: setup.setup_id, model: setup.models[0]?.id ?? "", reasoning_effort: null };
}

async function prepare(invoke: Invoke): Promise<SessionSetup> {
  return (await invoke("session_setup", { provider: { kind: "follow" } })) as SessionSetup;
}

async function begin(
  invoke: Invoke,
  skill: string,
  address = ADDRESS,
  withSetup = true,
): Promise<ReviewOperation> {
  const setup = withSetup ? choice(await prepare(invoke)) : null;
  return (await invoke("review_start", { address, skill, setup })) as ReviewOperation;
}

async function poll(invoke: Invoke, id: string): Promise<ReviewProgressView> {
  return (await invoke("review_progress", { operation_id: id })) as ReviewProgressView;
}

/** Polls until the fetch is no longer running, and returns every view seen. */
async function drain(invoke: Invoke, id: string): Promise<ReviewProgressView[]> {
  const seen: ReviewProgressView[] = [];
  for (let step = 0; step < 40; step += 1) {
    const view = await poll(invoke, id);
    seen.push(view);
    if (view.state !== "running") {
      return seen;
    }
  }
  throw new Error("The fetch never finished");
}

async function finished(invoke: Invoke, address = ADDRESS): Promise<SessionSummary> {
  const skill = await enableSkill(invoke);
  const operation = await begin(invoke, skill, address);
  const last = (await drain(invoke, operation.operation_id)).at(-1);
  if (last?.session == null) {
    throw new Error("The fetch made no session");
  }
  return last.session;
}

async function treeOf(invoke: Invoke, view = "active"): Promise<SessionTree> {
  return (await invoke("session_tree", { view, sort: "updated", descending: true })) as SessionTree;
}

describe("mock review: skills", () => {
  it("offers only the review skills that are enabled for the application", async () => {
    const { invoke } = createMockBackend();
    expect(((await invoke("review_skills", {})) as ReviewSkillList).skills).toEqual([]);
    await invoke("settings_import_review_skill", { revision: await revision(invoke) });
    // Imported but not yet enabled: still not offered.
    expect(((await invoke("review_skills", {})) as ReviewSkillList).skills).toEqual([]);
    const name = await enableSkill(invoke);
    const skills = ((await invoke("review_skills", {})) as ReviewSkillList).skills;
    expect(skills.map((skill) => skill.name)).toContain(name);
    // The general skill the mock starts with is never a review skill.
    expect(skills.map((skill) => skill.name)).not.toContain("review-checklist");
  });
});

describe("mock review: starting", () => {
  it("walks the phases one progress call at a time, and ends with an open review", async () => {
    const { invoke } = createMockBackend();
    const skill = await enableSkill(invoke);
    const operation = await begin(invoke, skill);
    const seen = await drain(invoke, operation.operation_id);
    const phases = seen.map((view) => view.phase);
    expect(phases[0]).toBe("starting");
    expect(phases).toEqual(
      expect.arrayContaining([
        "pull_request",
        "changed_files",
        "head_tree",
        "file_versions",
        "manifest",
      ]),
    );
    expect(phases.at(-1)).toBe("done");
    const done = seen.filter((view) => view.phase === "file_versions").map((view) => view.done);
    expect(done).toEqual([0, 1, 2, 3]);
    expect(seen.every((view) => view.operation_id === operation.operation_id)).toBe(true);
    const last = seen.at(-1) as ReviewProgressView;
    expect(last).toMatchObject({ state: "done", error: null, cancel_requested: false });
    expect(last.session).toMatchObject({ review: "open", archived: false, status: "idle" });
    expect(
      seen.slice(0, -1).every((view) => view.state === "running" && view.session === null),
    ).toBe(true);
    // A later call answers the same.
    expect(await poll(invoke, operation.operation_id)).toEqual(last);
  });

  it("lists the new review under reviews, never in a group", async () => {
    const { invoke } = createMockBackend();
    const before = await treeOf(invoke);
    const made = await finished(invoke);
    const after = await treeOf(invoke);
    expect(after.reviews.map((review) => review.session_id)).toEqual([made.session_id]);
    expect(after.reviews[0]?.review).toBe("open");
    expect(after.groups.flatMap((group) => group.sessions).map((s) => s.session_id)).not.toContain(
      made.session_id,
    );
    expect(after.groups).toEqual(before.groups);
    expect(after.indexed_sessions).toBe(before.indexed_sessions + 1);
    expect(before.reviews).toEqual([]);
    expect((await treeOf(invoke, "archived")).reviews).toEqual([]);
  });

  it("records the started event, and the context at the first turn only", async () => {
    const { invoke } = createMockBackend();
    const made = await finished(invoke);
    const read = async (): Promise<TranscriptPage> =>
      (await invoke("session_transcript", {
        session_id: made.session_id,
        after_seq: null,
        limit: 50,
      })) as TranscriptPage;
    const first = await read();
    expect(first.session.review).toBe("open");
    expect(
      first.entries.map((entry) => (entry.kind === "review" ? entry.event.review_event : "?")),
    ).toEqual(["started"]);
    const info = (await invoke("review_info", { session_id: made.session_id })) as ReviewInfoView;
    expect(info).toMatchObject({ open: true, pull_request: 12, target_repository: "owner/repo" });
    expect(info.context).toBeNull();
    expect(info.title).not.toBeNull();
  });

  it("refuses what core refuses", async () => {
    const { invoke } = createMockBackend();
    const skill = await enableSkill(invoke);
    await expect(begin(invoke, skill, "not a url")).rejects.toMatchObject({
      code: "review_address_unrecognised",
    });
    await expect(begin(invoke, skill, "http://github.com/o/r/pull/1")).rejects.toMatchObject({
      code: "review_address_unrecognised",
    });
    await expect(begin(invoke, skill, `${ADDRESS}?q=${"a".repeat(2100)}`)).rejects.toMatchObject({
      code: "review_address_unrecognised",
    });
    await expect(
      begin(invoke, skill, "https://github.com/o/r/pull/1?ambiguous"),
    ).rejects.toMatchObject({
      code: "review_address_ambiguous",
    });
    await expect(begin(invoke, skill, "https://git.example/o/r/pull/1")).rejects.toMatchObject({
      code: "review_host_unknown",
    });
    await expect(begin(invoke, "not-a-skill", ADDRESS)).rejects.toMatchObject({
      code: "invalid_request",
    });
    await expect(
      invoke("review_start", {
        address: ADDRESS,
        skill,
        setup: { setup_id: "x", model: "m", reasoning_effort: null },
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
  });

  it("spends the setup: a second start with it is refused", async () => {
    const { invoke } = createMockBackend();
    const skill = await enableSkill(invoke);
    const setup = choice(await prepare(invoke));
    await invoke("review_start", { address: ADDRESS, skill, setup });
    await expect(invoke("review_start", { address: ADDRESS, skill, setup })).rejects.toMatchObject({
      code: "invalid_request",
    });
  });

  it("refuses a third start while two run, and allows one again after one ends", async () => {
    const { invoke } = createMockBackend();
    const skill = await enableSkill(invoke);
    const one = await begin(invoke, skill, ADDRESS, false);
    await begin(invoke, skill, "https://github.com/owner/repo/pull/13", false);
    await expect(
      begin(invoke, skill, "https://github.com/owner/repo/pull/14", false),
    ).rejects.toMatchObject({ code: "busy" });
    await drain(invoke, one.operation_id);
    await expect(
      begin(invoke, skill, "https://github.com/owner/repo/pull/14", false),
    ).resolves.toBeDefined();
  });

  it("uses a recorded review host for its own address", async () => {
    const { invoke } = createMockBackend();
    const skill = await enableSkill(invoke);
    await invoke("settings_add_review_host", {
      revision: await revision(invoke),
      name: "internal",
      kind: "gitlab_self_managed",
      base_url: "https://git.example",
      organization: null,
      token: "token-value",
    });
    const operation = await begin(invoke, skill, "https://git.example/o/r/pull/9", false);
    const made = (await drain(invoke, operation.operation_id)).at(-1)?.session;
    const info = (await invoke("review_info", { session_id: made?.session_id })) as ReviewInfoView;
    expect(info.host_name).toBe("internal");
  });
});

describe("mock review: failure and cancel", () => {
  it("fails part-way with a fixed message and code, and makes no session", async () => {
    const { invoke } = createMockBackend();
    const skill = await enableSkill(invoke);
    const operation = await begin(invoke, skill, "https://github.com/o/r/pull/5?fail");
    const seen = await drain(invoke, operation.operation_id);
    const last = seen.at(-1) as ReviewProgressView;
    expect(last).toMatchObject({
      state: "failed",
      session: null,
      error: { code: "review_host_unavailable" },
    });
    expect(last.error?.message).not.toBe("");
    expect(last.phase).toBe("file_versions");
    expect((await treeOf(invoke)).reviews).toEqual([]);
    // A failed run frees its slot.
    await expect(begin(invoke, skill, ADDRESS, false)).resolves.toBeDefined();
  });

  it("cancels: the request shows, the next poll ends it as cancelled, and no session is made", async () => {
    const { invoke } = createMockBackend();
    const skill = await enableSkill(invoke);
    const operation = await begin(invoke, skill);
    await poll(invoke, operation.operation_id);
    const asked = (await invoke("review_cancel", {
      operation_id: operation.operation_id,
    })) as ReviewProgressView;
    expect(asked).toMatchObject({ state: "running", cancel_requested: true });
    const ended = await poll(invoke, operation.operation_id);
    expect(ended).toMatchObject({ state: "cancelled", cancel_requested: true, session: null });
    expect((await treeOf(invoke)).reviews).toEqual([]);
    // Cancelling a finished fetch changes nothing.
    expect(await invoke("review_cancel", { operation_id: operation.operation_id })).toEqual(ended);
  });

  it("does not know an operation it never started", async () => {
    const { invoke } = createMockBackend();
    await expect(poll(invoke, "nope")).rejects.toMatchObject({ code: "not_found" });
    await expect(invoke("review_cancel", { operation_id: "nope" })).rejects.toMatchObject({
      code: "not_found",
    });
    await expect(invoke("review_progress", {})).rejects.toMatchObject({ code: "invalid_argument" });
  });
});

describe("mock review: a review session", () => {
  it("has no terminal, no registered workspace, and keeps its files in the review folder", async () => {
    const { invoke } = createMockBackend();
    const made = await finished(invoke);
    await expect(
      invoke("terminal_open", { session_id: made.session_id, on_event: () => undefined }),
    ).rejects.toMatchObject({ code: "terminal_unavailable" });
    await expect(
      invoke("settings_show_workspace", { session_id: made.session_id }),
    ).rejects.toMatchObject({
      code: "unknown_workspace",
    });
    expect(await invoke("session_context", { session_id: made.session_id })).toMatchObject({
      workspace_registered: false,
    });
    expect(await invoke("session_skills", { session_id: made.session_id })).toEqual({
      workspace_registered: false,
      skills: [],
    });
    const listing = (await invoke("workspace_entries", {
      session_id: made.session_id,
      path: [],
    })) as {
      entries: unknown[];
    };
    expect(listing.entries.length).toBeGreaterThan(0);
  });

  it("records the context at the first turn, and refuses a closed review's turn", async () => {
    const { invoke } = createMockBackend();
    const made = await finished(invoke);
    const status = (await invoke("connection_status", { session_id: made.session_id })) as {
      connection: { endpoint: string };
    };
    await invoke("chat_send", {
      session_id: made.session_id,
      message: "Review it",
      skills: [],
      settings: {
        endpoint: status.connection.endpoint,
        model: "m",
        context_tokens: 8192,
        max_output_tokens: 1024,
        max_tool_calls: 8,
        turn_timeout_seconds: 60,
        request_timeout_seconds: 60,
        instructions: "",
        compact_threshold: 200_000,
        auto_compact: true,
      },
    });
    const info = (await invoke("review_info", { session_id: made.session_id })) as ReviewInfoView;
    expect(info.context).toContain("owner/repo#12");
    expect(info.context_complete).toBe(true);
    const page = (await invoke("session_transcript", {
      session_id: made.session_id,
      after_seq: null,
      limit: 50,
    })) as TranscriptPage;
    expect(page.entries.filter((entry) => entry.kind === "review")).toHaveLength(2);
    await invoke("session_interrupt", { session_id: made.session_id });
    await invoke("review_remove", { session_id: made.session_id });
    await expect(
      invoke("chat_send", {
        session_id: made.session_id,
        message: "again",
        skills: [],
        settings: {},
      }),
    ).rejects.toMatchObject({ code: "review_closed" });
  });

  it("keeps the review state when archived and restored", async () => {
    const { invoke } = createMockBackend();
    const made = await finished(invoke);
    const archived = (await invoke("session_archive", {
      session_id: made.session_id,
    })) as SessionSummary;
    expect(archived).toMatchObject({ archived: true, review: "open" });
    expect((await treeOf(invoke, "archived")).reviews.map((s) => s.session_id)).toEqual([
      made.session_id,
    ]);
    expect((await treeOf(invoke)).reviews).toEqual([]);
    const restored = (await invoke("session_restore", {
      session_id: made.session_id,
    })) as SessionSummary;
    expect(restored).toMatchObject({ archived: false, review: "open" });
  });

  it("finds a review by its title and gives it no folder", async () => {
    const { invoke } = createMockBackend();
    const made = await finished(invoke);
    const found = (await invoke("session_search", {
      query: "owner/repo",
      view: "active",
      limit: 10,
    })) as {
      hits: Array<{ session: SessionSummary; folder_display: string }>;
    };
    const hit = found.hits.find((candidate) => candidate.session.session_id === made.session_id);
    expect(hit?.session.review).toBe("open");
    expect(hit?.folder_display).toBe("");
  });

  it("rejects review_info for a session that is not a review", async () => {
    const { invoke } = createMockBackend();
    await expect(
      invoke("review_info", { session_id: "00000000-0000-4000-8000-000000000001" }),
    ).rejects.toMatchObject({ code: "not_found" });
    await expect(invoke("review_remove", { session_id: "nope" })).rejects.toMatchObject({
      code: "not_found",
    });
  });
});

describe("mock review: hostile fixtures", () => {
  it("carries markup and a line break in the title, repository and context, never as structure", async () => {
    const { invoke } = createMockBackend();
    const made = await finished(invoke, "https://github.com/o/r/pull/5?hostile&fork&partial");
    const info = (await invoke("review_info", { session_id: made.session_id })) as ReviewInfoView;
    expect(info.title).toContain("<img");
    expect(info.title).toContain("\n");
    expect(info.target_repository).toContain("<img");
    expect(info.source_repository).toBe("contributor/r");
    expect(info).toMatchObject({ partial: true, total_files: 1500, changed_files: 3 });
    expect(info.incomplete).toEqual({ too_large: 1, binary: 1 });
  });
});

describe("mock review: removing", () => {
  it("closes the review, drops the title and the files, and keeps the session", async () => {
    const { invoke } = createMockBackend();
    const made = await finished(invoke);
    const result = (await invoke("review_remove", {
      session_id: made.session_id,
    })) as ReviewRemoveResult;
    expect(result).toEqual({ closed: true, folder_deleted: true, code: null });
    const tree = await treeOf(invoke);
    expect(tree.reviews[0]).toMatchObject({ session_id: made.session_id, review: "closed" });
    const info = (await invoke("review_info", { session_id: made.session_id })) as ReviewInfoView;
    expect(info).toMatchObject({ open: false, title: null, author: null, state: null });
    await expect(
      invoke("workspace_entries", { session_id: made.session_id, path: [] }),
    ).rejects.toMatchObject({ code: "review_closed" });
    const page = (await invoke("session_transcript", {
      session_id: made.session_id,
      after_seq: null,
      limit: 50,
    })) as TranscriptPage;
    const last = page.entries.at(-1);
    expect(last).toMatchObject({
      kind: "review",
      event: { review_event: "closed", closed: { reason: "removed", folder_deleted: true } },
    });
  });

  it("leaves the folder of a stubborn review once, then deletes it on retry", async () => {
    const { invoke } = createMockBackend();
    const made = await finished(invoke, "https://github.com/o/r/pull/5?stubborn");
    const first = (await invoke("review_remove", {
      session_id: made.session_id,
    })) as ReviewRemoveResult;
    expect(first).toEqual({
      closed: true,
      folder_deleted: false,
      code: "review_removal_incomplete",
    });
    expect(((await treeOf(invoke)).reviews[0] as SessionSummary).review).toBe("closed");
    const second = (await invoke("review_remove", {
      session_id: made.session_id,
    })) as ReviewRemoveResult;
    expect(second).toEqual({ closed: true, folder_deleted: true, code: null });
    const page = (await invoke("session_transcript", {
      session_id: made.session_id,
      after_seq: null,
      limit: 50,
    })) as TranscriptPage;
    const closed = page.entries.filter(
      (entry) => entry.kind === "review" && entry.event.review_event === "closed",
    );
    expect(closed).toHaveLength(2);
  });
});

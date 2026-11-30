import { describe, expect, it } from "vitest";
import type {
  ConnectionStatus,
  ContextBreakdown,
  SessionSetup,
  SessionSummary,
  SessionTree,
  SettingsOverview,
  WorkspaceList,
} from "../src/ipc/types";
import { createMockBackend } from "../src/mock/backend";

type Invoke = ReturnType<typeof createMockBackend>["invoke"];

const FIRST_SESSION = "00000000-0000-4000-8000-000000000001";
const SECOND_SESSION = "00000000-0000-4000-8000-000000000002";
const OLLAMA_ENDPOINT = "http://127.0.0.1:11434/v1";
const EVERY_EFFORT = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

async function prepare(invoke: Invoke, provider: Record<string, unknown>): Promise<SessionSetup> {
  return (await invoke("session_setup", { provider })) as SessionSetup;
}

async function revision(invoke: Invoke): Promise<number> {
  return ((await invoke("settings_overview", {})) as SettingsOverview).revision;
}

async function removeConnection(invoke: Invoke, name: string): Promise<void> {
  await invoke("settings_remove_connection", { revision: await revision(invoke), name });
}

async function addOllama(invoke: Invoke, name: string): Promise<void> {
  await invoke("settings_add_connection", {
    revision: await revision(invoke),
    name,
    kind: "ollama_local",
    endpoint: OLLAMA_ENDPOINT,
    api_key: null,
  });
}

async function addAnthropic(invoke: Invoke, name: string): Promise<void> {
  await invoke("settings_add_connection", {
    revision: await revision(invoke),
    name,
    kind: "anthropic",
    endpoint: null,
    api_key: "test-key-not-real",
  });
}

async function firstWorkspace(invoke: Invoke): Promise<string> {
  const { workspaces } = (await invoke("workspace_list", {})) as WorkspaceList;
  const first = workspaces[0];
  if (first === undefined) {
    throw new Error("The mock offers a workspace");
  }
  return first.workspace_id;
}

async function create(
  invoke: Invoke,
  setup: { setup_id: string; model: string; reasoning_effort: string | null } | null,
): Promise<SessionSummary> {
  return (await invoke("session_create", {
    workspace_id: await firstWorkspace(invoke),
    title: "Fresh",
    setup,
  })) as SessionSummary;
}

async function sessionCount(invoke: Invoke): Promise<number> {
  let total = 0;
  for (const view of ["active", "archived"]) {
    const tree = (await invoke("session_tree", {
      view,
      sort: "updated",
      descending: true,
    })) as SessionTree;
    total += tree.groups.reduce((sum, group) => sum + group.sessions.length, 0);
  }
  return total;
}

describe("mock session setup", () => {
  it("prepares Follow, the default endpoint, and a named profile, each under its own id", async () => {
    const { invoke } = createMockBackend();
    const saved = (await invoke("chat_defaults", {})) as { settings: { model: string } };

    const follow = await prepare(invoke, { kind: "follow" });
    expect(follow).toMatchObject({
      setup_id: "mock-setup-1",
      model: saved.settings.model,
      list_error: null,
    });
    expect(follow.models.length).toBeGreaterThan(0);
    expect(follow.reasoning_efforts).toEqual(EVERY_EFFORT);

    const local = await prepare(invoke, { kind: "default" });
    expect(local).toMatchObject({
      setup_id: "mock-setup-2",
      model: "",
      connection: { endpoint: "http://127.0.0.1:1234/v1", profile: null, kind: null },
    });

    const ollama = await prepare(invoke, { kind: "profile", name: "ollama" });
    expect(ollama).toMatchObject({
      setup_id: "mock-setup-3",
      model: "",
      connection: {
        endpoint: OLLAMA_ENDPOINT,
        profile: "ollama",
        kind: "ollama_local",
        subscription: false,
        source: "active",
        selectable: true,
      },
    });
    expect(ollama.models).toContainEqual({ id: "gpt-oss:120b-cloud", cloud_tag: true });
  });

  it("lists the hosted models and no effort for an Anthropic connection", async () => {
    const { invoke } = createMockBackend();
    await addAnthropic(invoke, "claude");
    const setup = await prepare(invoke, { kind: "profile", name: "claude" });
    expect(setup.connection).toMatchObject({ profile: "claude", kind: "anthropic" });
    expect(setup.models.map((model) => model.id)).toEqual(["gpt-oss:120b", "qwen3-coder:480b"]);
    expect(setup.reasoning_efforts).toEqual([]);
  });

  it("refuses a profile that is missing or that cannot be chosen", async () => {
    const { invoke } = createMockBackend();
    await expect(prepare(invoke, { kind: "profile", name: "missing" })).rejects.toMatchObject({
      code: "control",
    });

    // A ChatGPT connection signed out again stays recorded, but a session cannot choose it.
    await invoke("settings_sign_in_chatgpt", { revision: await revision(invoke), name: "chatgpt" });
    await expect(prepare(invoke, { kind: "profile", name: "chatgpt" })).resolves.toMatchObject({
      connection: { profile: "chatgpt", subscription: true },
    });
    await invoke("settings_sign_out_chatgpt", {
      revision: await revision(invoke),
      name: "chatgpt",
    });
    await expect(prepare(invoke, { kind: "profile", name: "chatgpt" })).rejects.toMatchObject({
      code: "control",
    });
  });

  it("refreshes a prepared setup under a new id and refuses any other id", async () => {
    const { invoke } = createMockBackend();
    await expect(
      prepare(invoke, { kind: "refresh", setup_id: "mock-setup-1" }),
    ).rejects.toMatchObject({ code: "invalid_request" });

    const first = await prepare(invoke, { kind: "profile", name: "ollama" });
    const refreshed = await prepare(invoke, { kind: "refresh", setup_id: first.setup_id });
    expect(refreshed).toEqual({ ...first, setup_id: "mock-setup-2" });
    // Only the latest id is current.
    await expect(
      prepare(invoke, { kind: "refresh", setup_id: first.setup_id }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    await expect(
      prepare(invoke, { kind: "refresh", setup_id: refreshed.setup_id }),
    ).resolves.toMatchObject({ setup_id: "mock-setup-3" });
  });

  it("refuses a refresh once the profile was removed or replaced, as core inspects it again", async () => {
    const { invoke } = createMockBackend();
    const prepared = await prepare(invoke, { kind: "profile", name: "ollama" });
    await removeConnection(invoke, "ollama");
    await expect(
      prepare(invoke, { kind: "refresh", setup_id: prepared.setup_id }),
    ).rejects.toMatchObject({ code: "stale_revision" });

    // Added again under the same name it is another profile, so the setup stays refused.
    await addOllama(invoke, "ollama");
    await expect(
      prepare(invoke, { kind: "refresh", setup_id: prepared.setup_id }),
    ).rejects.toMatchObject({ code: "stale_revision" });
  });
});

describe("mock session creation", () => {
  it("records the confirmed provider, model, and effort for the new session", async () => {
    const { invoke } = createMockBackend();
    const setup = await prepare(invoke, { kind: "profile", name: "ollama" });
    const before = await sessionCount(invoke);
    const created = await create(invoke, {
      setup_id: setup.setup_id,
      model: "lfm2.5:latest",
      reasoning_effort: "high",
    });
    expect(await sessionCount(invoke)).toBe(before + 1);

    const status = (await invoke("connection_status", {
      session_id: created.session_id,
    })) as ConnectionStatus;
    expect(status).toMatchObject({
      origin: "session",
      model: "lfm2.5:latest",
      reasoning_effort: "high",
      stale: false,
      connection: { profile: "ollama", endpoint: OLLAMA_ENDPOINT },
    });
  });

  it("accepts a profile that is unchanged, even when other connections change meanwhile", async () => {
    const { invoke } = createMockBackend();
    const setup = await prepare(invoke, { kind: "profile", name: "ollama" });
    await addOllama(invoke, "second");
    await removeConnection(invoke, "lms");
    await expect(
      create(invoke, {
        setup_id: setup.setup_id,
        model: "qwen2.5-coder:7b",
        reasoning_effort: null,
      }),
    ).resolves.toMatchObject({ title: "Fresh", status: "idle" });
  });

  it("creates with no setup, or with a null one, and records no choice", async () => {
    const { invoke } = createMockBackend();
    const plain = await create(invoke, null);
    const status = (await invoke("connection_status", {
      session_id: plain.session_id,
    })) as ConnectionStatus;
    expect(status.origin).toBe("default");
    const workspace = await firstWorkspace(invoke);
    await expect(
      invoke("session_create", { workspace_id: workspace, title: "Bare" }),
    ).resolves.toMatchObject({ title: "Bare" });
  });

  it("uses each setup once, and leaves the current setup alone when another id is sent", async () => {
    const { invoke } = createMockBackend();
    await expect(
      create(invoke, { setup_id: "mock-setup-1", model: "", reasoning_effort: null }),
    ).rejects.toMatchObject({ code: "invalid_request" });

    const setup = await prepare(invoke, { kind: "default" });
    await expect(
      create(invoke, { setup_id: "mock-setup-99", model: "", reasoning_effort: null }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    await expect(
      create(invoke, { setup_id: setup.setup_id, model: "", reasoning_effort: null }),
    ).resolves.toMatchObject({ title: "Fresh" });
    await expect(
      create(invoke, { setup_id: setup.setup_id, model: "", reasoning_effort: null }),
    ).rejects.toMatchObject({ code: "invalid_request" });
  });

  it("refuses an effort that the prepared connection does not take", async () => {
    const { invoke } = createMockBackend();
    await addAnthropic(invoke, "claude");
    const setup = await prepare(invoke, { kind: "profile", name: "claude" });
    const before = await sessionCount(invoke);
    await expect(
      create(invoke, { setup_id: setup.setup_id, model: "", reasoning_effort: "low" }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    expect(await sessionCount(invoke)).toBe(before);
    // The refusal leaves the setup usable for a choice that is valid.
    await expect(
      create(invoke, { setup_id: setup.setup_id, model: "", reasoning_effort: null }),
    ).resolves.toMatchObject({ title: "Fresh" });
  });

  it("refuses a profile removed after the setup, creates nothing, and consumes the setup", async () => {
    const { invoke } = createMockBackend();
    const setup = await prepare(invoke, { kind: "profile", name: "ollama" });
    await removeConnection(invoke, "ollama");
    const before = await sessionCount(invoke);
    const choice = { setup_id: setup.setup_id, model: "lfm2.5:latest", reasoning_effort: null };

    await expect(create(invoke, choice)).rejects.toMatchObject({ code: "stale_revision" });
    expect(await sessionCount(invoke)).toBe(before);
    // Core takes the setup before it inspects the provider, so the operator chooses again.
    await expect(create(invoke, choice)).rejects.toMatchObject({ code: "invalid_request" });
  });

  it("refuses a profile removed and added again under the same name", async () => {
    const { invoke } = createMockBackend();
    const setup = await prepare(invoke, { kind: "profile", name: "ollama" });
    await removeConnection(invoke, "ollama");
    await addOllama(invoke, "ollama");
    await expect(
      create(invoke, { setup_id: setup.setup_id, model: "", reasoning_effort: null }),
    ).rejects.toMatchObject({ code: "stale_revision" });
  });

  it("refuses a profile that can no longer be chosen", async () => {
    const { invoke } = createMockBackend();
    await invoke("settings_sign_in_chatgpt", { revision: await revision(invoke), name: "chatgpt" });
    const setup = await prepare(invoke, { kind: "profile", name: "chatgpt" });
    await invoke("settings_sign_out_chatgpt", {
      revision: await revision(invoke),
      name: "chatgpt",
    });
    await expect(
      create(invoke, { setup_id: setup.setup_id, model: "", reasoning_effort: null }),
    ).rejects.toMatchObject({ code: "stale_revision" });
  });

  it("re-checks no profile for Follow or the default endpoint", async () => {
    const { invoke } = createMockBackend();
    const follow = await prepare(invoke, { kind: "follow" });
    await removeConnection(invoke, "ollama");
    await expect(
      create(invoke, { setup_id: follow.setup_id, model: "", reasoning_effort: null }),
    ).resolves.toMatchObject({ title: "Fresh" });

    const local = await prepare(invoke, { kind: "default" });
    await removeConnection(invoke, "lms");
    await expect(
      create(invoke, { setup_id: local.setup_id, model: "", reasoning_effort: null }),
    ).resolves.toMatchObject({ title: "Fresh" });
  });
});

describe("mock context estimate totals", () => {
  const breakdown = async (invoke: Invoke, id: string): Promise<ContextBreakdown> =>
    (await invoke("session_context_breakdown", { session_id: id })) as ContextBreakdown;

  it("reports the recorded provider usage of a session that has some", async () => {
    const { invoke } = createMockBackend();
    expect(await breakdown(invoke, FIRST_SESSION)).toMatchObject({
      total_input_tokens: "18642",
      total_output_tokens: "2386",
      total_combined_tokens: "21028",
    });
  });

  it("reports no totals for a session without recorded usage", async () => {
    const { invoke } = createMockBackend();
    expect(await breakdown(invoke, SECOND_SESSION)).toMatchObject({
      total_input_tokens: null,
      total_output_tokens: null,
      total_combined_tokens: null,
    });
  });
});

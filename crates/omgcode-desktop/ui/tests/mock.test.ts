import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ChatDefaults,
  ChatEvent,
  ContainerGrantView,
  FileDiffView,
  SettingsOverview,
  WorkspaceList,
} from "../src/ipc/types";
import { changeCounts, diffRows } from "../src/main/diff_rows";
import {
  createMockBackend,
  endpointTakesEffort,
  isCustomEndpoint,
  isLocalEndpoint,
  MOCK_FILE_HANDLERS,
  mockReleasedGrants,
} from "../src/mock/backend";
import { HOSTILE, OMGCODE_MOCK_FIXTURE_MARKER } from "../src/mock/fixtures";

interface Detail {
  review_token: string | null;
  binding: string;
  tool: string | null;
  fields: Array<{ label: string }>;
}

describe("mock backend", () => {
  it("has a marker constant for the dist scan", () => {
    expect(OMGCODE_MOCK_FIXTURE_MARKER).toBe("OMGCODE_MOCK_FIXTURE_MARKER");
  });

  it("serves 12 sessions across both views and pages a long transcript", async () => {
    const { invoke } = createMockBackend();
    const count = async (view: string): Promise<number> => {
      const tree = (await invoke("session_tree", { view, sort: "updated", descending: true })) as {
        groups: Array<{ sessions: unknown[] }>;
      };
      return tree.groups.reduce((n, g) => n + g.sessions.length, 0);
    };
    expect((await count("active")) + (await count("archived"))).toBe(12);
    const first = (await invoke("session_transcript", {
      session_id: "00000000-0000-4000-8000-000000000001",
      after_seq: null,
      limit: 200,
    })) as { entries: unknown[]; next_after_seq: number | null };
    expect(first.entries).toHaveLength(200);
    expect(first.next_after_seq).toBe(200);
  });

  it("issues single-use review tokens and enforces decide rules", async () => {
    const { invoke } = createMockBackend();
    const exact = (await invoke("approval_detail", { id: "a1" })) as Detail;
    const token = exact.review_token;
    expect(token).not.toBeNull();
    await expect(
      invoke("approval_decide", {
        id: "a1",
        decision: "approve",
        writers_stopped: false,
        review_token: "nope",
      }),
    ).rejects.toMatchObject({ code: "review_mismatch" });
    await expect(
      invoke("approval_decide", {
        id: "a1",
        decision: "approve",
        writers_stopped: false,
        review_token: token,
      }),
    ).resolves.toMatchObject({ state: "approved" });
    await expect(
      invoke("approval_decide", {
        id: "a1",
        decision: "approve",
        writers_stopped: false,
        review_token: token,
      }),
    ).rejects.toMatchObject({ code: "approval_not_pending" });
    const stale = (await invoke("approval_detail", { id: "a3" })) as Detail;
    expect(stale.binding).toBe("stale");
    expect(stale.review_token).toBeNull();

    // Once decided, a record is shown from the records, read only (ADR-0167).
    const decided = (await invoke("approval_detail", { id: "a1" })) as Detail;
    expect(decided.binding).toBe("recorded");
    expect(decided.review_token).toBeNull();
    expect(decided.fields.map((field) => field.label)).toContain("Program");
  });

  it("reviews a multi-edit with numbered old and new text fields", async () => {
    const { invoke } = createMockBackend();
    const detail = (await invoke("approval_detail", { id: "a2" })) as Detail;
    expect(detail.tool).toBe("workspace_multi_edit_file");
    expect(detail.fields.map((field) => field.label)).toEqual([
      "File",
      "Edits",
      "Old text 1",
      "New text 1",
      "Old text 2",
      "New text 2",
    ]);
  });

  it("requires the acknowledgement for a file edit", async () => {
    const { invoke } = createMockBackend();
    const detail = (await invoke("approval_detail", { id: "a2" })) as Detail;
    await expect(
      invoke("approval_decide", {
        id: "a2",
        decision: "approve",
        writers_stopped: false,
        review_token: detail.review_token,
      }),
    ).rejects.toMatchObject({ code: "writers_not_stopped" });
  });

  it("rejects a chat endpoint that differs from chat_defaults", async () => {
    const { invoke } = createMockBackend();
    const { settings: defaults } = (await invoke("chat_defaults", {})) as {
      settings: { endpoint: string };
    };
    const send = (endpoint: string) =>
      invoke("chat_send", {
        session_id: "00000000-0000-4000-8000-000000000001",
        message: "hello",
        settings: { ...defaults, model: "m", endpoint },
        skills: [],
      });
    await expect(send("http://127.0.0.1:9/v1")).rejects.toEqual({
      code: "connection_changed",
      message: "The model connection changed in settings. Check the model name, then send again.",
    });
    await expect(send(defaults.endpoint)).resolves.toMatchObject({ state: "running" });
  });

  it("moves the chat endpoint to the connection chosen in settings, like core", async () => {
    const { invoke } = createMockBackend();
    const overview = (await invoke("settings_overview", {})) as { revision: number };
    await invoke("settings_select_connection", {
      revision: overview.revision,
      profile: "ollama",
    });
    const { settings } = (await invoke("chat_defaults", {})) as {
      settings: { endpoint: string };
    };
    expect(settings.endpoint).toBe("http://127.0.0.1:11434/v1");
    await expect(
      invoke("settings_select_connection", { revision: overview.revision, profile: null }),
    ).rejects.toMatchObject({ code: "stale_revision" });
  });

  it("serves a session's own connection and model, like core", async () => {
    const { invoke } = createMockBackend();
    const id = "00000000-0000-4000-8000-000000000001";
    const other = "00000000-0000-4000-8000-000000000002";
    type Status = {
      connection: { profile: string | null; endpoint: string };
      origin: string;
      model: string;
      choices: Array<{ name: string; active: boolean }>;
    };
    const before = (await invoke("connection_status", { session_id: id })) as Status;
    expect(before.connection.profile).toBeNull();
    expect(before.origin).toBe("default");
    expect(before.choices.map((choice) => choice.name)).toContain("ollama");
    expect(before.choices.every((choice) => !choice.active)).toBe(true);

    // A model alone keeps following the default; a provider choice is the session's own.
    await invoke("session_model_select", { session_id: id, model: "pre" });
    const after = (await invoke("connection_select", {
      session_id: id,
      profile: "ollama",
    })) as Status;
    expect(after.connection.profile).toBe("ollama");
    expect(after.origin).toBe("session");
    expect(after.model).toBe("");
    expect(after.choices.find((choice) => choice.active)?.name).toBe("ollama");
    const listed = (await invoke("chat_models", { session_id: id })) as {
      session_id: string;
      endpoint: string;
      kind: string;
    };
    expect(listed).toMatchObject({
      session_id: id,
      endpoint: "http://127.0.0.1:11434/v1",
      kind: "ollama_local",
    });

    // The other session and the global default are untouched.
    const untouched = (await invoke("connection_status", { session_id: other })) as Status;
    expect(untouched.connection.profile).toBeNull();
    const { settings } = (await invoke("chat_defaults", {})) as {
      settings: { endpoint: string };
    };
    expect(settings.endpoint).toBe("http://127.0.0.1:1234/v1");

    const chosen = (await invoke("session_model_select", {
      session_id: id,
      model: "lfm2.5:latest",
    })) as Status;
    expect(chosen.model).toBe("lfm2.5:latest");
    // The limit is 256 UTF-8 bytes, not 256 characters: 129 two-byte characters are refused.
    await expect(
      invoke("session_model_select", { session_id: id, model: "é".repeat(129) }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    await expect(
      invoke("session_model_select", { session_id: id, model: "é".repeat(128) }),
    ).resolves.toMatchObject({ model: "é".repeat(128) });
    await expect(
      invoke("session_model_select", { session_id: id, model: "a\nb" }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    await expect(
      invoke("connection_select", { session_id: id, profile: "missing" }),
    ).rejects.toMatchObject({ code: "control" });
    await expect(
      invoke("connection_select", { session_id: id, profile: "ollama" }),
    ).rejects.toMatchObject({ code: "control" });
    await expect(
      invoke("connection_select", { session_id: "nope", profile: null }),
    ).rejects.toMatchObject({ code: "not_found" });

    await expect(invoke("session_context", { session_id: id })).resolves.toMatchObject({
      branch: { state: "branch", name: "main" },
    });
  });

  it("records a session's reasoning effort only where its connection takes one, like core", async () => {
    const { invoke } = createMockBackend();
    const id = "00000000-0000-4000-8000-000000000001";
    type Status = {
      model: string;
      reasoning_effort: string | null;
      reasoning_efforts: string[];
    };
    const before = (await invoke("connection_status", { session_id: id })) as Status;
    expect(before.reasoning_effort).toBeNull();
    expect(before.reasoning_efforts).toEqual([
      "none",
      "minimal",
      "low",
      "medium",
      "high",
      "xhigh",
      "max",
    ]);

    // An effort alone keeps the session following the default, with its model.
    const chosen = (await invoke("session_effort_select", {
      session_id: id,
      reasoning_effort: "xhigh",
    })) as Status;
    expect(chosen.reasoning_effort).toBe("xhigh");
    expect(chosen.model).toBe(before.model);
    // A model choice keeps it; only the seven names are accepted.
    await expect(
      invoke("session_model_select", { session_id: id, model: "other" }),
    ).resolves.toMatchObject({ reasoning_effort: "xhigh" });
    await expect(
      invoke("session_effort_select", { session_id: id, reasoning_effort: "extreme" }),
    ).rejects.toMatchObject({ code: "invalid_argument" });

    // An Anthropic connection takes none, and choosing it clears the session's effort.
    const { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
    await invoke("settings_add_connection", {
      revision,
      name: "claude",
      kind: "anthropic",
      endpoint: null,
      api_key: "test-key-not-real",
    });
    const switched = (await invoke("connection_select", {
      session_id: id,
      profile: "claude",
    })) as Status;
    expect(switched.reasoning_effort).toBeNull();
    expect(switched.reasoning_efforts).toEqual([]);
    await expect(
      invoke("session_effort_select", { session_id: id, reasoning_effort: "low" }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    await expect(
      invoke("session_effort_select", { session_id: id, reasoning_effort: null }),
    ).resolves.toMatchObject({ reasoning_effort: null });

    // The endpoint decides, not the kind: a typed address that is exactly the Anthropic endpoint
    // takes the Anthropic rule, and any other typed address takes an effort.
    for (const [name, endpoint, takes] of [
      ["typed-anthropic", "https://api.anthropic.com/v1", false],
      ["typed-other", "https://llm.example.com/v1", true],
    ] as const) {
      const current = (await invoke("settings_overview", {})) as SettingsOverview;
      await invoke("settings_add_connection", {
        revision: current.revision,
        name,
        kind: "openai_compatible",
        endpoint,
        api_key: "test-key-not-real",
      });
      const typed = (await invoke("connection_select", {
        session_id: id,
        profile: name,
      })) as Status;
      expect(typed.reasoning_efforts.length > 0, endpoint).toBe(takes);
    }
  });

  // The cases core's `validate_base_url` decides (crates/omgcode-core/src/provider.rs tests).
  it.each([
    ["http://127.0.0.1:1234/v1", true],
    ["http://127.0.0.1:11434/v1/", true],
    ["http://127.9.8.7:65535/v1", true],
    ["http://[::1]:1234/v1", true],
    ["http://[0:0:0:0:0:0:0:1]:1234/v1/", true],
    ["http://[0::1]:1234/v1", true],
    ["http://127.0.0.1:0/v1", false],
    ["http://127.0.0.1:65536/v1", false],
    ["http://127.0.0.01:1234/v1", false],
    ["http://128.0.0.1:1234/v1", false],
    ["http://localhost:1234/v1", false],
    ["http://[::2]:1234/v1", false],
    ["http://[::ffff:127.0.0.1]:1234/v1", false],
    ["http://[1::2::1]:1234/v1", false],
    ["http://127.0.0.1/v1", false],
    ["https://127.0.0.1:1234/v1", false],
    ["http://user@127.0.0.1:1234/v1", false],
    ["http://127.0.0.1:1234/v1?x=1", false],
    ["http://127.0.0.1:1234/v1#x", false],
    ["http://127.0.0.1:1234/v2", false],
    [`http://127.0.0.1:1234/v1${String.fromCharCode(10)}`, false],
    [`http://127.0.0.1:1234/v1/${"a".repeat(240)}`, false],
  ])("decides the local endpoint %s as core does", (endpoint, accepted) => {
    expect(isLocalEndpoint(endpoint)).toBe(accepted);
  });

  // The same texts as core's `the_custom_rule_accepts_plain_https_base_urls` and
  // `the_custom_rule_refuses_anything_that_could_mislead_or_leak` (provider/hosted.rs).
  it.each([
    ["https://provider-api.example.org/v1", true],
    ["https://provider-api.example.org/v1/", true],
    ["https://provider-api.example.org", true],
    ["https://provider-api.example.org:8443/openai/v1", true],
    ["https://192.0.2.10/v1", true],
    ["https://[2001:db8::1]:8443/v1", true],
    ["http://provider-api.example.org/v1", false],
    ["HTTPS://provider-api.example.org/v1", false],
    ["https://Provider-API.example.org/v1", false],
    ["https://provider-api.example.org:443/v1", false],
    ["https://provider-api.example.org:0/v1", false],
    ["https://127.0.0.1:8443/v1", false],
    ["https://127.1.2.3/v1", false],
    ["https://0.0.0.0:8443/v1", false],
    ["https://[::1]:9443/v1", false],
    ["https://[::]/v1", false],
    ["https://[::ffff:7f00:1]/v1", false],
    ["https://localhost:8443/v1", false],
    ["https://llm.localhost/v1", false],
    ["https://localhost.:8443/v1", false],
    ["https://llm.localhost./v1", false],
    ["https://127.example.org/v1", true],
    ["https://user@provider-api.example.org/v1", false],
    ["https://user:pass@provider-api.example.org/v1", false],
    ["https://provider-api.example.org/v1?key=1", false],
    ["https://provider-api.example.org/v1#f", false],
    ["https://provider-api.example.org/v1/../v2", false],
    ["https://provider-api.example.org/./v1", false],
    ["https://provider-api.example.org//v1", false],
    ["https://provider-api.example.org/v%31", false],
    ["https://exämple.org/v1", false],
    [" https://provider-api.example.org/v1", false],
    [`https://provider-api.example.org/v1${String.fromCharCode(10)}`, false],
    ["https://provider-api.example.org/v 1", false],
    ["https:///v1", false],
    ["https://", false],
    ["ftp://provider-api.example.org/v1", false],
    ["", false],
    [`https://example.org/${"a".repeat(250)}`, false],
  ])("decides the typed endpoint %s as core does", (endpoint, accepted) => {
    expect(isCustomEndpoint(endpoint)).toBe(accepted);
  });

  // Core's `EFFORT_ENDPOINTS` and parse order (ADR-0102): an allowlist, so an endpoint core does
  // not name, or cannot parse, takes none.
  it.each([
    ["http://127.0.0.1:1234/v1", true],
    ["https://ollama.com/v1", true],
    ["https://api.openai.com/v1", true],
    ["https://api.openai.com/v1/", true],
    ["https://generativelanguage.googleapis.com/v1beta/openai", true],
    ["https://api.moonshot.ai/v1", true],
    ["https://api.minimax.io/v1", true],
    ["https://openrouter.ai/api/v1", true],
    ["https://api.z.ai/api/paas/v4", true],
    ["https://api.x.ai/v1", true],
    ["https://llm.example.com/v1", true],
    ["https://api.anthropic.com/v1", false],
    ["https://api.anthropic.com/v1/", false],
    ["https://api.deepseek.com", false],
    ["https://api.hunyuan.cloud.tencent.com/v1", false],
    ["https://api.llama.com/compat/v1", false],
    ["https://tinker.thinkingmachines.dev/services/tinker-prod/oai/api/v1", false],
    ["http://llm.example.com/v1", false],
    ["not an endpoint", false],
    ["", false],
  ])("decides whether %s takes a reasoning effort as core does", (endpoint, takes) => {
    expect(endpointTakesEffort(endpoint)).toBe(takes);
  });

  it("grants, changes, and removes a folder like core, and refuses what core refuses", async () => {
    const { invoke } = createMockBackend();
    const start = (await invoke("settings_overview", {})) as SettingsOverview;
    const workspace = start.workspaces[0];
    if (workspace === undefined) {
      throw new Error("the mock has a workspace");
    }
    const id = workspace.workspace_id;
    const before = workspace.granted_folders.length;

    // Nothing ticked is refused, as core refuses a grant that names no operation.
    await expect(
      invoke("settings_add_granted_folder", {
        revision: start.revision,
        workspace_id: id,
        read: false,
        write: false,
        execute: false,
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    // A stale revision is refused, as the window's own change would be.
    await expect(
      invoke("settings_add_granted_folder", {
        revision: start.revision - 1,
        workspace_id: id,
        read: true,
        write: false,
        execute: false,
      }),
    ).rejects.toMatchObject({ code: "stale_revision" });

    const added = (await invoke("settings_add_granted_folder", {
      revision: start.revision,
      workspace_id: id,
      read: true,
      write: true,
      execute: false,
    })) as SettingsOverview;
    const granted = added.workspaces[0]?.granted_folders ?? [];
    expect(granted).toHaveLength(before + 1);
    const folder = granted[granted.length - 1];
    if (folder === undefined) {
      throw new Error("the folder was added");
    }
    expect(folder).toMatchObject({ read: true, write: true, execute: false });

    const changed = (await invoke("settings_set_granted_folder_access", {
      revision: added.revision,
      grant_id: folder.id,
      read: false,
      write: false,
      execute: true,
    })) as SettingsOverview;
    expect(changed.workspaces[0]?.granted_folders.find((f) => f.id === folder.id)).toMatchObject({
      read: false,
      write: false,
      execute: true,
    });
    await expect(
      invoke("settings_set_granted_folder_access", {
        revision: changed.revision,
        grant_id: folder.id,
        read: false,
        write: false,
        execute: false,
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    await expect(
      invoke("settings_remove_granted_folder", {
        revision: changed.revision,
        grant_id: "00000000-0000-4000-8002-0000000000ff",
      }),
    ).rejects.toMatchObject({ code: "control" });

    const removed = (await invoke("settings_remove_granted_folder", {
      revision: changed.revision,
      grant_id: folder.id,
    })) as SettingsOverview;
    expect(removed.workspaces[0]?.granted_folders).toHaveLength(before);
  });

  it("refuses a seventeenth folder, as core does", async () => {
    const { invoke } = createMockBackend();
    let overview = (await invoke("settings_overview", {})) as SettingsOverview;
    const id = overview.workspaces[0]?.workspace_id;
    for (let held = overview.workspaces[0]?.granted_folders.length ?? 0; held < 16; held += 1) {
      overview = (await invoke("settings_add_granted_folder", {
        revision: overview.revision,
        workspace_id: id,
        read: true,
        write: false,
        execute: false,
      })) as SettingsOverview;
    }
    await expect(
      invoke("settings_add_granted_folder", {
        revision: overview.revision,
        workspace_id: id,
        read: true,
        write: false,
        execute: false,
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
  });

  it("records an IPv6 loopback connection and refuses port 0", async () => {
    const { invoke } = createMockBackend();
    let { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
    const added = (await invoke("settings_add_connection", {
      revision,
      name: "v6",
      kind: "ollama_local",
      endpoint: "http://[::1]:11434/v1/",
    })) as SettingsOverview;
    expect(added.provider_profiles.some((p) => p.name === "v6")).toBe(true);
    revision = added.revision;
    await expect(
      invoke("settings_add_connection", {
        revision,
        name: "zero",
        kind: "lm_studio",
        endpoint: "http://127.0.0.1:0/v1",
      }),
    ).rejects.toMatchObject({ code: "control" });
  });

  it("refuses an API key with a control character or over 16 KiB on both key routes", async () => {
    const { invoke } = createMockBackend();
    const { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
    const added = (await invoke("settings_add_connection", {
      revision,
      name: "cloud",
      kind: "ollama_cloud",
      endpoint: null,
      api_key: "test-key-not-real",
    })) as SettingsOverview;
    // 16 KiB of UTF-8 bytes: 5462 three-byte characters is one byte over.
    for (const key of ["a\nb", "a\u0000b", "k".repeat(16 * 1024 + 1), "€".repeat(5462)]) {
      await expect(
        invoke("settings_add_connection", {
          revision: added.revision,
          name: "other",
          kind: "ollama_cloud",
          endpoint: null,
          api_key: key,
        }),
      ).rejects.toMatchObject({ code: "invalid_request" });
      await expect(
        invoke("settings_set_api_key", { revision: added.revision, name: "cloud", api_key: key }),
      ).rejects.toMatchObject({ code: "invalid_request" });
    }
    // Nothing was recorded by the refused calls.
    const after = (await invoke("settings_overview", {})) as SettingsOverview;
    expect(after.revision).toBe(added.revision);
    await expect(
      invoke("settings_set_api_key", {
        revision: added.revision,
        name: "cloud",
        api_key: "k".repeat(16 * 1024),
      }),
    ).resolves.toMatchObject({ revision: added.revision + 1 });
  });

  it("keeps a session whose profile was removed stale until a provider is chosen again", async () => {
    const { invoke } = createMockBackend();
    const id = "00000000-0000-4000-8000-000000000001";
    await invoke("connection_select", { session_id: id, profile: "ollama" });
    const { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
    await invoke("settings_remove_connection", { revision, name: "ollama" });

    const status = (await invoke("connection_status", { session_id: id })) as {
      stale: boolean;
      connection: { profile: string | null; endpoint: string };
    };
    expect(status.stale).toBe(true);
    expect(status.connection).toMatchObject({
      profile: "ollama",
      endpoint: "http://127.0.0.1:11434/v1",
    });
    const { settings: defaults } = (await invoke("chat_defaults", {})) as {
      settings: Record<string, unknown>;
    };
    const send = () =>
      invoke("chat_send", {
        session_id: id,
        message: "hello",
        settings: { ...defaults, model: "m", endpoint: status.connection.endpoint },
        skills: [],
      });
    await expect(send()).rejects.toMatchObject({ code: "session_connection_stale" });
    await expect(invoke("chat_models", { session_id: id })).rejects.toMatchObject({
      code: "session_connection_stale",
    });

    // Added again under the same name at another endpoint: offered, but not active, as in Rust.
    const { revision: next } = (await invoke("settings_overview", {})) as SettingsOverview;
    await invoke("settings_add_connection", {
      revision: next,
      name: "ollama",
      kind: "ollama_local",
      endpoint: "http://127.0.0.1:11435/v1",
      api_key: null,
    });
    const replaced = (await invoke("connection_status", { session_id: id })) as {
      stale: boolean;
      choices: Array<{ name: string; active: boolean }>;
    };
    expect(replaced.stale).toBe(true);
    expect(replaced.choices.map((choice) => choice.name)).toContain("ollama");
    expect(replaced.choices.some((choice) => choice.active)).toBe(false);

    // Choosing again clears it.
    const chosen = (await invoke("connection_select", { session_id: id, profile: null })) as {
      stale: boolean;
    };
    expect(chosen.stale).toBe(false);
  });

  it("creates a session worktree, offers it after the archive, and removes it (ADR-0164)", async () => {
    const { invoke } = createMockBackend();
    const before = (await invoke("settings_overview", {})) as SettingsOverview;
    expect(before.worktree_root).toBeNull();
    expect(before.worktree_root_default).toBe(`${before.development_root}/.worktrees`);
    const parent = before.workspaces[0]?.workspace_id;
    const created = (await invoke("session_create", {
      workspace_id: parent,
      title: "Fix the build",
      setup: null,
      worktree: true,
      fetch: false,
    })) as { session_id: string };
    const { workspaces } = (await invoke("workspace_list", {})) as WorkspaceList;
    const child = workspaces.find((w) => w.parent_workspace_id === parent);
    expect(child?.folder_display).toMatch(/\/\.worktrees\/.+-fix-the-build-[0-9a-f]{6}$/);
    const recorded = (await invoke("settings_overview", {})) as SettingsOverview;
    expect(recorded.worktree_root).toBe(before.worktree_root_default);
    // A worktree follows its parent: its own preferences cannot change.
    await expect(
      invoke("settings_set_permissions", {
        workspace_id: child?.workspace_id,
        revision: recorded.revision,
        permissions: {},
      }),
    ).rejects.toMatchObject({ code: "worktree_follows_parent" });

    // No offer while the session is active.
    expect(await invoke("worktree_offer", { session_id: created.session_id })).toBeNull();
    await invoke("session_archive", { session_id: created.session_id });
    const offer = (await invoke("worktree_offer", { session_id: created.session_id })) as {
      folder: string;
      branch: string;
    };
    expect(offer.folder).toBe(child?.folder_display);
    expect(offer.branch).toMatch(/^omgcode\/fix-the-build-[0-9a-f]{6}$/);
    expect(
      await invoke("worktree_remove", { session_id: created.session_id, delete_branch: true }),
    ).toEqual({ branch: "deleted" });
    const after = (await invoke("workspace_list", {})) as WorkspaceList;
    expect(after.workspaces.some((w) => w.parent_workspace_id === parent)).toBe(false);
    expect(await invoke("worktree_offer", { session_id: created.session_id })).toBeNull();
  });

  it("leaves no worktree workspace when a worktree session's setup has expired (ADR-0164)", async () => {
    const { invoke } = createMockBackend();
    const before = (await invoke("workspace_list", {})) as WorkspaceList;
    const parent = before.workspaces[0]?.workspace_id;
    await expect(
      invoke("session_create", {
        workspace_id: parent,
        title: "Fix the build",
        setup: { setup_id: "mock-setup-expired", model: "m", reasoning_effort: null },
        worktree: true,
        fetch: false,
      }),
    ).rejects.toMatchObject({
      code: "invalid_request",
      message: "Provider setup expired. Choose the provider again.",
    });
    expect(await invoke("workspace_list", {})).toEqual(before);
  });

  it("refuses a fetch without task networking and chooses and resets the worktree root", async () => {
    const { invoke } = createMockBackend();
    const overview = (await invoke("settings_overview", {})) as SettingsOverview;
    const closed = overview.workspaces.find((w) => w.task_network === "deny");
    await expect(
      invoke("session_create", {
        workspace_id: closed?.workspace_id,
        title: "t",
        worktree: true,
        fetch: true,
      }),
    ).rejects.toMatchObject({ code: "worktree_fetch_failed" });
    await expect(
      invoke("settings_reset_worktree_root", { revision: overview.revision }),
    ).rejects.toMatchObject({ code: "worktree_root_not_recorded" });
    const chosen = (await invoke("settings_choose_worktree_root", {
      revision: overview.revision,
    })) as SettingsOverview;
    expect(chosen.worktree_root).toBe("/home/worktrees");
    const reset = (await invoke("settings_reset_worktree_root", {
      revision: chosen.revision,
    })) as SettingsOverview;
    expect(reset.worktree_root).toBeNull();
  });

  it("chooses a workspace's account for a new session's fetch (ADR-0183)", async () => {
    const { invoke } = createMockBackend();
    const { workspaces, revision } = (await invoke("settings_overview", {})) as SettingsOverview;
    const id = workspaces[0]?.workspace_id;
    let next = revision;
    for (const name of ["work", "personal"]) {
      const added = (await invoke("settings_add_review_host", {
        revision: next,
        name,
        kind: "github",
        base_url: null,
        organization: null,
        token: "t",
      })) as SettingsOverview;
      next = added.revision;
    }
    const select = (account: string) =>
      invoke("workspace_account_select", { workspace_id: id, account });
    expect(await select("work")).toEqual(["work"]);
    expect(await select("personal")).toEqual(["personal"]);
    const { revision: changed } = (await invoke("settings_overview", {})) as SettingsOverview;
    expect(changed).toBe(next + 2);
    // An account already in use changes nothing.
    expect(await select("personal")).toEqual(["personal"]);
    expect(((await invoke("settings_overview", {})) as SettingsOverview).revision).toBe(changed);
    await expect(select("absent")).rejects.toMatchObject({ code: "control" });
    const listed = (await invoke("workspace_list", {})) as WorkspaceList;
    expect(listed.workspaces[0]?.source_control_accounts).toEqual(["personal"]);
    expect(listed.source_control_accounts.map((account) => account.name)).toEqual([
      "work",
      "personal",
    ]);
    expect(Object.keys(listed.source_control_accounts[0] ?? {})).toEqual(["name", "host"]);
  });

  it("opens Workspace settings for the workspace a new session belongs to", async () => {
    const { invoke } = createMockBackend();
    const { workspaces } = (await invoke("workspace_list", {})) as WorkspaceList;
    const second = workspaces[1]?.workspace_id;
    expect(second).toBeDefined();
    const created = (await invoke("session_create", { workspace_id: second, title: "two" })) as {
      session_id: string;
    };
    await invoke("settings_show_workspace", { session_id: created.session_id });
    const { scope } = (await invoke("settings_overview", {})) as SettingsOverview;
    expect(scope).toEqual({ workspace_id: second });
  });

  it("offers a Claude Code connection per session with its models and efforts, like core", async () => {
    // Given a recorded Claude Code connection, which can never be the global connection.
    const { invoke } = createMockBackend();
    const id = "00000000-0000-4000-8000-000000000001";
    const { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
    await expect(
      invoke("settings_add_connection", {
        revision,
        name: "claude",
        kind: "claude_code",
        endpoint: null,
        api_key: null,
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    const added = (await invoke("settings_add_claude_code", {
      revision,
      name: "claude",
    })) as SettingsOverview;
    const recorded = added.provider_profiles.find((profile) => profile.name === "claude");
    expect(recorded).toMatchObject({ kind: "claude_code", selectable: false, endpoint: null });
    // On Windows Add also grants the four folders, as Rust does (ADR-0111).
    expect(recorded?.claude_code?.grants).toHaveLength(added.container_grants_supported ? 4 : 0);
    await expect(
      invoke("settings_select_connection", { revision: added.revision, profile: "claude" }),
    ).rejects.toMatchObject({ code: "control" });

    // When a session chooses it.
    type Status = {
      connection: { endpoint: string; kind: string | null };
      choices: Array<{ name: string; endpoint: string; kind: string }>;
      reasoning_efforts: string[];
    };
    const before = (await invoke("connection_status", { session_id: id })) as Status;
    expect(before.choices).toContainEqual(
      expect.objectContaining({
        name: "claude",
        kind: "claude_code",
        endpoint: "claude-code:claude",
      }),
    );
    const chosen = (await invoke("connection_select", {
      session_id: id,
      profile: "claude",
    })) as Status;

    // Then the session reports the label, the five efforts, and the fixed aliases.
    expect(chosen.connection).toMatchObject({
      endpoint: "claude-code:claude",
      kind: "claude_code",
    });
    expect(chosen.reasoning_efforts).toEqual(["low", "medium", "high", "xhigh", "max"]);
    const listed = (await invoke("chat_models", { session_id: id })) as {
      models: Array<{ id: string; cloud_tag: boolean }>;
    };
    expect(listed.models.map((model) => model.id)).toEqual([
      "sonnet",
      "opus",
      "haiku",
      "fable",
      "sonnet[1m]",
      "opus[1m]",
    ]);
    expect(listed.models.every((model) => !model.cloud_tag)).toBe(true);
  });

  it("grants and revokes a Claude Code connection, and refuses removal while it holds grants", async () => {
    const { invoke } = createMockBackend();
    let { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
    ({ revision } = (await invoke("settings_add_claude_code", {
      revision,
      name: "claude",
    })) as SettingsOverview);
    const granted = (await invoke("settings_grant_claude_code", {
      revision,
      name: "claude",
    })) as SettingsOverview;
    const setup = granted.provider_profiles.find((p) => p.name === "claude")?.claude_code;
    expect(setup?.grants.map((grant) => grant.role)).toEqual([
      "program",
      "configuration",
      "runtime",
      "relay",
    ]);
    await expect(
      invoke("settings_remove_connection", { revision: granted.revision, name: "claude" }),
    ).rejects.toMatchObject({ code: "control" });
    const revoked = (await invoke("settings_revoke_claude_code", {
      revision: granted.revision,
      name: "claude",
    })) as SettingsOverview;
    expect(revoked.provider_profiles.find((p) => p.name === "claude")?.claude_code?.grants).toEqual(
      [],
    );
    await expect(
      invoke("settings_grant_claude_code", { revision: revoked.revision, name: "ollama" }),
    ).rejects.toMatchObject({ code: "control" });
  });

  it("keeps a Claude Code choice stale when its connection is added again under the same name", async () => {
    // Given a session that chose a Claude Code connection, which was then removed and added again.
    const { invoke } = createMockBackend();
    const id = "00000000-0000-4000-8000-000000000001";
    let { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
    ({ revision } = (await invoke("settings_add_claude_code", {
      revision,
      name: "claude",
    })) as SettingsOverview);
    await invoke("connection_select", { session_id: id, profile: "claude" });
    ({ revision } = (await invoke("settings_revoke_claude_code", {
      revision,
      name: "claude",
    })) as SettingsOverview);
    ({ revision } = (await invoke("settings_remove_connection", {
      revision,
      name: "claude",
    })) as SettingsOverview);
    await invoke("settings_add_claude_code", { revision, name: "claude" });

    // Then the same label is not the confirmed connection: turns are refused until it is chosen.
    type Status = { stale: boolean; choices: Array<{ name: string; active: boolean }> };
    const replaced = (await invoke("connection_status", { session_id: id })) as Status;
    expect(replaced.stale).toBe(true);
    expect(replaced.choices).toContainEqual(
      expect.objectContaining({ name: "claude", active: false }),
    );
    await expect(invoke("chat_models", { session_id: id })).rejects.toMatchObject({
      code: "session_connection_stale",
    });
    const chosen = (await invoke("connection_select", {
      session_id: id,
      profile: "claude",
    })) as Status;
    expect(chosen.stale).toBe(false);
    expect(chosen.choices).toContainEqual(
      expect.objectContaining({ name: "claude", active: true }),
    );
  });

  it("adds Ollama Cloud with a key, replaces the key, and removes a bound profile", async () => {
    const { invoke } = createMockBackend();
    let { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
    const cloud = (fields: Record<string, unknown>) =>
      invoke("settings_add_connection", {
        revision,
        name: "cloud",
        kind: "ollama_cloud",
        endpoint: null,
        api_key: "test-key-not-real",
        ...fields,
      });
    // Like Rust: a key and no endpoint for the cloud, an endpoint and no key for a local kind.
    await expect(cloud({ api_key: null })).rejects.toMatchObject({ code: "invalid_request" });
    await expect(cloud({ endpoint: "https://example.com/v1" })).rejects.toMatchObject({
      code: "invalid_request",
    });
    await expect(
      invoke("settings_add_connection", {
        revision,
        name: "box",
        kind: "ollama_local",
        endpoint: "http://127.0.0.1:11500/v1",
        api_key: "test-key-not-real",
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    const added = (await cloud({})) as SettingsOverview;
    expect(added.provider_profiles.at(-1)).toEqual({
      name: "cloud",
      account_label: null,
      kind: "ollama_cloud",
      auth: "api_key",
      endpoint: "https://ollama.com/v1",
      credential_bound: true,
      selectable: true,
      active: false,
    });
    // Nothing returned holds the key.
    expect(JSON.stringify(added)).not.toContain("test-key-not-real");
    revision = added.revision;

    await expect(
      invoke("settings_set_api_key", { revision, name: "ollama", api_key: "test-key-not-real" }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    await expect(
      invoke("settings_set_api_key", { revision, name: "missing", api_key: "test-key-not-real" }),
    ).rejects.toMatchObject({ code: "control" });
    const rotated = (await invoke("settings_set_api_key", {
      revision,
      name: "cloud",
      api_key: "test-key-not-real-2",
    })) as SettingsOverview;
    expect(JSON.stringify(rotated)).not.toContain("test-key-not-real");

    const removed = (await invoke("settings_remove_connection", {
      revision: rotated.revision,
      name: "cloud",
    })) as SettingsOverview;
    expect(removed.provider_profiles.some((p) => p.name === "cloud")).toBe(false);
  });

  it("refuses a chat request without a skills list, like the Rust command", async () => {
    const { invoke } = createMockBackend();
    const { settings: defaults } = (await invoke("chat_defaults", {})) as {
      settings: { endpoint: string };
    };
    await expect(
      invoke("chat_send", {
        session_id: "00000000-0000-4000-8000-000000000001",
        message: "hello",
        settings: { ...defaults, model: "m" },
      }),
    ).rejects.toEqual({ code: "invalid_argument", message: "Missing skills." });
  });

  describe("chat_subscribe", () => {
    const SESSION = "00000000-0000-4000-8000-000000000001";

    beforeEach(() => {
      vi.useFakeTimers();
    });
    afterEach(() => {
      vi.useRealTimers();
    });

    async function send(invoke: ReturnType<typeof createMockBackend>["invoke"]): Promise<void> {
      const { settings: defaults } = (await invoke("chat_defaults", {})) as {
        settings: { endpoint: string };
      };
      await invoke("chat_send", {
        session_id: SESSION,
        message: "hello",
        settings: { ...defaults, model: "m" },
        skills: [],
      });
    }

    it("resolves with null and rejects a missing channel object", async () => {
      const { invoke } = createMockBackend();
      await expect(
        invoke("chat_subscribe", { on_event: { onmessage: () => undefined } }),
      ).resolves.toBeNull();
      await expect(invoke("chat_subscribe", {})).rejects.toMatchObject({
        code: "invalid_argument",
      });
    });

    it("pushes request_started, deltas, then finished when the turn completes", async () => {
      const { invoke } = createMockBackend();
      const events: ChatEvent[] = [];
      await invoke("chat_subscribe", { on_event: { onmessage: (e: ChatEvent) => events.push(e) } });
      await send(invoke);
      expect(events.map((e) => e.kind)).toEqual(["request_started"]);
      await vi.advanceTimersByTimeAsync(1999);
      const kinds = events.map((e) => e.kind);
      expect(kinds.filter((k) => k === "delta").length).toBeGreaterThanOrEqual(3);
      expect(kinds).not.toContain("finished");
      await vi.advanceTimersByTimeAsync(1);
      expect(events[events.length - 1]).toEqual({ kind: "finished", session_id: SESSION });
      const text = events.flatMap((e) => (e.kind === "delta" ? [e.text] : [])).join("");
      expect(text).toBe("This is a mock reply.");
      const status = (await invoke("chat_status", { session_id: SESSION })) as { state: string };
      expect(status.state).toBe("completed");
    });

    it("ends a cancelled turn at once as failed with the cancelled code", async () => {
      const { invoke } = createMockBackend();
      const events: ChatEvent[] = [];
      await invoke("chat_subscribe", { on_event: { onmessage: (e: ChatEvent) => events.push(e) } });
      await send(invoke);
      await vi.advanceTimersByTimeAsync(1000);
      const before = events.filter((e) => e.kind === "delta").length;
      const status = await invoke("chat_cancel", { session_id: SESSION });
      const failed = {
        session_id: SESSION,
        state: "failed",
        outcome: null,
        error: { code: "cancelled", message: "turn was cancelled" },
      };
      expect(status).toEqual(failed);
      await vi.advanceTimersByTimeAsync(5000);
      expect(await invoke("chat_status", { session_id: SESSION })).toEqual(failed);
      expect(events.filter((e) => e.kind === "delta")).toHaveLength(before);
      expect(events.filter((e) => e.kind === "finished")).toEqual([
        { kind: "finished", session_id: SESSION },
      ]);
      expect(events[events.length - 1]).toEqual({ kind: "finished", session_id: SESSION });
    });

    it("replays the preview of a running turn when subscribing", async () => {
      const { invoke } = createMockBackend();
      await send(invoke);
      await vi.advanceTimersByTimeAsync(1000);
      const events: ChatEvent[] = [];
      await invoke("chat_subscribe", { on_event: { onmessage: (e: ChatEvent) => events.push(e) } });
      await vi.advanceTimersByTimeAsync(0);
      expect(events[0]).toEqual({ kind: "request_started", session_id: SESSION, request: 1 });
      expect(events[1]).toMatchObject({
        kind: "delta",
        request: 1,
        text: expect.stringContaining("This"),
      });
    });

    it("replaces the first subscription", async () => {
      const { invoke } = createMockBackend();
      const first: ChatEvent[] = [];
      const second: ChatEvent[] = [];
      await invoke("chat_subscribe", { on_event: { onmessage: (e: ChatEvent) => first.push(e) } });
      await invoke("chat_subscribe", { on_event: { onmessage: (e: ChatEvent) => second.push(e) } });
      await send(invoke);
      expect(first).toEqual([]);
      expect(second).toHaveLength(1);
    });
  });

  describe("settings", () => {
    const WORKSPACE = "77777777-7777-4777-8777-777777777777";
    const FLAGS = {
      model_tools: true,
      read: "allow",
      write: "allow",
      execute: "prompt",
      task_network: "deny",
      host_services: "deny",
      web_fetch: "deny",
      write_tools: {
        edit: "allow",
        multi_edit: "allow",
        create: "allow",
        rename: "allow",
        delete: "prompt",
        create_directory: "allow",
      },
    };

    it("applies each change after the revision check and bumps the revision", async () => {
      const { invoke } = createMockBackend();
      const start = (await invoke("settings_overview", {})) as SettingsOverview;
      const root = (await invoke("settings_choose_root", {
        revision: start.revision,
      })) as SettingsOverview;
      expect(root.revision).toBe(start.revision + 1);
      expect(root.development_root).toBe("/home/dev");

      const changed = (await invoke("settings_set_permissions", {
        workspace_id: WORKSPACE,
        revision: root.revision,
        permissions: FLAGS,
      })) as SettingsOverview;
      expect(changed.workspaces[0]).toMatchObject(FLAGS);

      const cached = (await invoke("settings_choose_package_cache", {
        workspace_id: WORKSPACE,
        revision: changed.revision,
      })) as SettingsOverview;
      expect(cached.workspaces[0]?.package_cache_root).toBe("/home/dev/.cache/omgcode-packages");
      const cleared = (await invoke("settings_clear_package_cache", {
        workspace_id: WORKSPACE,
        revision: cached.revision,
      })) as SettingsOverview;
      expect(cleared.workspaces[0]?.package_cache_root).toBeNull();
      expect(cleared.revision).toBe(start.revision + 4);
    });

    it("sets, refuses, and clears the commit identity like core (ADR-0134)", async () => {
      const { invoke } = createMockBackend();
      const start = (await invoke("settings_overview", {})) as SettingsOverview;
      expect(start.git_identity).toBeNull();
      await expect(
        invoke("settings_clear_git_identity", { revision: start.revision }),
      ).rejects.toMatchObject({ code: "control" });

      const set = (await invoke("settings_set_git_identity", {
        revision: start.revision,
        name: "Ada Lovelace",
        email: "ada@example.com",
      })) as SettingsOverview;
      expect(set.git_identity).toEqual({ name: "Ada Lovelace", email: "ada@example.com" });
      expect(set.revision).toBe(start.revision + 1);

      for (const [name, email] of [
        ["", "ada@example.com"],
        ["n".repeat(129), "ada@example.com"],
        ["Ada <x>", "ada@example.com"],
        [" Ada", "ada@example.com"],
        ["Ada\u0007", "ada@example.com"],
        ["Ada", "ab"],
        ["Ada", `${"e".repeat(255)}`],
        ["Ada", "ada@example.com "],
        ["Ada", "a>b@example.com"],
      ]) {
        await expect(
          invoke("settings_set_git_identity", { revision: set.revision, name, email }),
        ).rejects.toMatchObject({ code: "control" });
      }
      await expect(
        invoke("settings_set_git_identity", {
          revision: start.revision,
          name: "Grace",
          email: "grace@example.com",
        }),
      ).rejects.toMatchObject({ code: "stale_revision" });

      const cleared = (await invoke("settings_clear_git_identity", {
        revision: set.revision,
      })) as SettingsOverview;
      expect(cleared.git_identity).toBeNull();
      expect(cleared.revision).toBe(set.revision + 1);
    });

    it("keeps a web host allowlist like core: canonical, unique, validated, revisioned", async () => {
      const { invoke } = createMockBackend();
      const hosts = async (): Promise<[number, string[]]> => {
        const overview = (await invoke("settings_overview", {})) as SettingsOverview;
        const found = overview.workspaces.find((w) => w.workspace_id === WORKSPACE);
        return [overview.revision, found?.web_fetch_hosts ?? []];
      };
      const [start, before] = await hosts();
      const added = (await invoke("settings_add_web_fetch_host", {
        workspace_id: WORKSPACE,
        revision: start,
        pattern: "New.Example.COM.",
      })) as SettingsOverview;
      expect(added.revision).toBe(start + 1);
      expect(added.workspaces[0]?.web_fetch_hosts).toEqual([...before, "new.example.com"]);
      const refused: Array<[string, string]> = [
        ["", "web_host_empty"],
        ["localhost", "web_host_reserved"],
        ["10.0.0.1", "web_host_ip_literal"],
        ["single", "web_host_too_few_labels"],
        ["bad_host.example.com", "web_host_bad_character"],
        ["-a.example.com", "web_host_bad_label"],
        ["café.example.com", "web_host_not_ascii"],
        ["NEW.example.com", "web_host_duplicate"],
      ];
      for (const [pattern, code] of refused) {
        await expect(
          invoke("settings_add_web_fetch_host", {
            workspace_id: WORKSPACE,
            revision: added.revision,
            pattern,
          }),
        ).rejects.toMatchObject({ code });
      }
      await expect(
        invoke("settings_remove_web_fetch_host", {
          workspace_id: WORKSPACE,
          revision: added.revision,
          pattern: "absent.example.com",
        }),
      ).rejects.toMatchObject({ code: "web_host_not_listed" });
      await expect(
        invoke("settings_remove_web_fetch_host", {
          workspace_id: WORKSPACE,
          revision: added.revision - 1,
          pattern: "new.example.com",
        }),
      ).rejects.toMatchObject({ code: "stale_revision" });
      const removed = (await invoke("settings_remove_web_fetch_host", {
        workspace_id: WORKSPACE,
        revision: added.revision,
        pattern: "NEW.example.com",
      })) as SettingsOverview;
      expect(removed.workspaces[0]?.web_fetch_hosts).toEqual(before);
    });

    it("unregisters a workspace like core: revisioned, and the sessions stay", async () => {
      const { invoke } = createMockBackend();
      const start = (await invoke("settings_overview", {})) as SettingsOverview;
      const sessions = (await invoke("session_tree", {
        view: "active",
        sort: "updated",
        descending: true,
      })) as { indexed_sessions: number };
      await expect(
        invoke("settings_unregister_workspace", {
          workspace_id: WORKSPACE,
          revision: start.revision - 1,
        }),
      ).rejects.toMatchObject({ code: "stale_revision" });
      await expect(
        invoke("settings_unregister_workspace", {
          workspace_id: "missing",
          revision: start.revision,
        }),
      ).rejects.toMatchObject({ code: "unknown_workspace" });

      const removed = (await invoke("settings_unregister_workspace", {
        workspace_id: WORKSPACE,
        revision: start.revision,
      })) as SettingsOverview;
      expect(removed.revision).toBe(start.revision + 1);
      expect(removed.workspaces.some((w) => w.workspace_id === WORKSPACE)).toBe(false);
      const after = (await invoke("session_tree", {
        view: "active",
        sort: "updated",
        descending: true,
      })) as { indexed_sessions: number };
      expect(after.indexed_sessions).toBe(sessions.indexed_sessions);
      await expect(
        invoke("settings_unregister_workspace", {
          workspace_id: WORKSPACE,
          revision: removed.revision,
        }),
      ).rejects.toMatchObject({ code: "unknown_workspace" });
    });

    it("refuses a stale revision and an unknown workspace", async () => {
      const { invoke } = createMockBackend();
      const { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
      await expect(
        invoke("settings_choose_root", { revision: revision - 1 }),
      ).rejects.toMatchObject({ code: "stale_revision" });
      await expect(
        invoke("settings_clear_package_cache", { workspace_id: "missing", revision }),
      ).rejects.toMatchObject({ code: "unknown_workspace" });
      const after = (await invoke("settings_overview", {})) as SettingsOverview;
      expect(after.revision).toBe(revision);
    });

    it("adds, chooses, and removes local connections with core's refusals", async () => {
      const { invoke } = createMockBackend();
      let { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
      const add = (fields: Record<string, unknown>) =>
        invoke("settings_add_connection", {
          revision,
          name: "box",
          kind: "ollama_local",
          endpoint: "http://127.0.0.1:11500/v1",
          ...fields,
        });
      await expect(add({ kind: "bogus" })).rejects.toMatchObject({ code: "invalid_argument" });
      // A named hosted provider takes a key and no endpoint (ADR-0092).
      await expect(add({ kind: "openai" })).rejects.toMatchObject({ code: "invalid_request" });
      await expect(add({ endpoint: "http://example.com:11434/v1" })).rejects.toMatchObject({
        code: "control",
      });
      await expect(add({ name: "ollama" })).rejects.toMatchObject({ code: "control" });

      const added = (await add({})) as SettingsOverview;
      expect(added.revision).toBe(revision + 1);
      expect(added.provider_profiles.at(-1)).toEqual({
        name: "box",
        account_label: null,
        kind: "ollama_local",
        auth: "none",
        endpoint: "http://127.0.0.1:11500/v1",
        credential_bound: false,
        selectable: true,
        active: false,
      });
      revision = added.revision;

      await expect(
        invoke("settings_select_connection", { revision, profile: 7 }),
      ).rejects.toMatchObject({ code: "invalid_argument" });
      await expect(
        invoke("settings_select_connection", { revision, profile: "missing" }),
      ).rejects.toMatchObject({ code: "control" });
      const chosen = (await invoke("settings_select_connection", {
        revision,
        profile: "box",
      })) as SettingsOverview;
      expect(chosen.connection).toMatchObject({ profile: "box", kind: "ollama_local" });
      revision = chosen.revision;

      await expect(
        invoke("settings_remove_connection", { revision, name: "missing" }),
      ).rejects.toMatchObject({ code: "control" });
      // Removing the active connection returns to the default, as core's event does.
      const removed = (await invoke("settings_remove_connection", {
        revision,
        name: "box",
      })) as SettingsOverview;
      expect(removed.provider_profiles.map((p) => p.name)).toEqual(["lms", "ollama"]);
      expect(removed.connection).toMatchObject({ profile: null, kind: null, source: "active" });
      const defaults = (await invoke("chat_defaults", {})) as { settings: { endpoint: string } };
      expect(defaults.settings.endpoint).toBe(removed.connection.endpoint);
    });

    it("names the workspace it registered, reusing one whose folder is chosen again", async () => {
      const { invoke } = createMockBackend();
      const register = async (revision: number): Promise<SettingsOverview> =>
        (await invoke("settings_register_workspace", { revision })) as SettingsOverview;
      const { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
      const first = await register(revision);
      const firstAdded = first.workspaces.at(-1);
      expect(first.registered_workspace_id).toBe(firstAdded?.workspace_id);
      const second = await register(first.revision);
      const secondAdded = second.workspaces.at(-1);
      expect(second.registered_workspace_id).toBe(secondAdded?.workspace_id);
      // Removing the first makes the simulated dialog pick the second's folder again.
      const removed = (await invoke("settings_unregister_workspace", {
        revision: second.revision,
        workspace_id: firstAdded?.workspace_id,
      })) as SettingsOverview;
      const again = await register(removed.revision);
      expect(again.workspaces).toHaveLength(removed.workspaces.length);
      expect(again.registered_workspace_id).toBe(secondAdded?.workspace_id);
      // Only the registration's reply names it.
      const read = (await invoke("settings_overview", {})) as SettingsOverview;
      expect(read.registered_workspace_id).toBeUndefined();
    });

    it("lists a registered workspace for a new session", async () => {
      const { invoke } = createMockBackend();
      const { revision } = (await invoke("settings_overview", {})) as SettingsOverview;
      const registered = (await invoke("settings_register_workspace", {
        revision,
      })) as SettingsOverview;
      const added = registered.workspaces.at(-1);
      expect(added).toMatchObject({
        model_tools: true,
        read: "allow",
        write: "allow",
        execute: "allow",
        host_services: "prompt",
        task_network: "prompt",
        web_fetch: "allow",
      });
      const list = (await invoke("workspace_list", {})) as WorkspaceList;
      expect(list.development_root_set).toBe(true);
      expect(list.workspaces.map((w) => w.workspace_id)).toEqual(
        registered.workspaces.map((w) => w.workspace_id),
      );
      expect(list.workspaces.at(-1)).toEqual({
        workspace_id: added?.workspace_id,
        folder_display: added?.folder_display,
        model_tools: true,
        read: "allow",
        write: "allow",
        execute: "allow",
        parent_workspace_id: null,
        source_control_accounts: [],
      });
    });
  });
});

describe("mock chat defaults (ADR-0080)", () => {
  it("keeps each window's saved fields when the other window saves", async () => {
    const { invoke } = createMockBackend();
    await invoke("settings_save_chat_defaults", {
      defaults: {
        context_tokens: 65_536,
        max_output_tokens: 2048,
        max_tool_calls: 32,
        turn_timeout_seconds: 300,
        request_timeout_seconds: 120,
        instructions: "Be brief.",
      },
    });
    const saved = (await invoke("chat_preferences_save", {
      preferences: { compact_threshold: 512_000, auto_compact: false, enter_to_send: false },
    })) as ChatDefaults;
    expect(saved.settings).toMatchObject({
      context_tokens: 65_536,
      instructions: "Be brief.",
      compact_threshold: 512_000,
      auto_compact: false,
    });
    expect(saved.enter_to_send).toBe(false);
    const overview = (await invoke("settings_overview", {})) as SettingsOverview;
    expect(overview.chat.defaults.context_tokens).toBe(65_536);
    expect(overview.chat.defaults.request_timeout_seconds).toBe(120);
    expect(saved.settings.request_timeout_seconds).toBe(120);
    expect(overview.chat.source).toBe("saved");
    await expect(
      invoke("chat_preferences_save", {
        preferences: { compact_threshold: 6000, auto_compact: false, enter_to_send: true },
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
  });

  it("reports the context size ceiling and refuses a larger saved size (ADR-0126)", async () => {
    const { invoke } = createMockBackend();
    const overview = (await invoke("settings_overview", {})) as SettingsOverview;
    expect(overview.chat.context_tokens_max).toBe(2_000_000);
    const defaults = { ...overview.chat.defaults };
    await expect(
      invoke("settings_save_chat_defaults", {
        defaults: { ...defaults, context_tokens: 2_000_001 },
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    const saved = (await invoke("settings_save_chat_defaults", {
      defaults: { ...defaults, context_tokens: 2_000_000 },
    })) as SettingsOverview;
    expect(saved.chat.defaults.context_tokens).toBe(2_000_000);
  });

  it("stores a workspace's instructions without changing the revision", async () => {
    const { invoke } = createMockBackend();
    const before = (await invoke("settings_overview", {})) as SettingsOverview;
    const id = before.workspaces[1]?.workspace_id ?? "";
    const after = (await invoke("settings_set_workspace_instructions", {
      workspace_id: id,
      instructions: "Use tabs.",
    })) as SettingsOverview;
    expect(after.revision).toBe(before.revision);
    expect(after.workspaces[1]?.instructions).toBe("Use tabs.");
  });

  it("refuses workspace instructions that do not fit beside the global text, in UTF-8 bytes", async () => {
    const { invoke } = createMockBackend();
    const before = (await invoke("settings_overview", {})) as SettingsOverview;
    const id = before.workspaces[0]?.workspace_id ?? "";
    const saved = before.workspaces[0]?.instructions;
    // No global text: 16 KiB less the 24-byte workspace heading.
    const room = before.workspaces[0]?.instructions_max_bytes ?? 0;
    expect(room).toBe(16 * 1024 - 24);
    // 5,454 three-byte characters are 16,362 bytes, though only 5,454 UTF-16 units.
    for (const instructions of ["i".repeat(room + 1), "€".repeat(5454)]) {
      await expect(
        invoke("settings_set_workspace_instructions", { workspace_id: id, instructions }),
      ).rejects.toMatchObject({ code: "invalid_request" });
    }
    const after = (await invoke("settings_overview", {})) as SettingsOverview;
    expect(after.workspaces[0]?.instructions).toBe(saved);
    // The room itself fits.
    await invoke("settings_set_workspace_instructions", {
      workspace_id: id,
      instructions: "i".repeat(room),
    });
  });

  it("keeps the global and every workspace text sendable together", async () => {
    const { invoke } = createMockBackend();
    const start = (await invoke("settings_overview", {})) as SettingsOverview;
    const id = start.workspaces[0]?.workspace_id ?? "";
    await invoke("settings_set_workspace_instructions", {
      workspace_id: id,
      instructions: "w".repeat(10_000),
    });
    const overview = (await invoke("settings_overview", {})) as SettingsOverview;
    // Both headings and the blank line take 47 bytes.
    const globalRoom = 16 * 1024 - 47 - 10_000;
    expect(overview.chat.instructions_max_bytes).toBe(globalRoom);
    const defaults = { ...overview.chat.defaults, context_tokens: 8192 };
    await expect(
      invoke("settings_save_chat_defaults", {
        defaults: { ...defaults, instructions: "g".repeat(globalRoom + 1) },
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    const saved = (await invoke("settings_save_chat_defaults", {
      defaults: { ...defaults, instructions: "g".repeat(globalRoom) },
    })) as SettingsOverview;
    // With that global text saved, the workspace has exactly its own text's room.
    expect(saved.workspaces[0]?.instructions_max_bytes).toBe(10_000);
  });
});

describe("mock workspace_entries", () => {
  const session_id = "00000000-0000-4000-8000-000000000001";

  it("lists one directory, directories first, and refuses what Rust refuses", async () => {
    const { invoke } = createMockBackend();
    const root = (await invoke("workspace_entries", { session_id, path: [] })) as {
      entries: Array<{ name: string; kind: string }>;
      truncated: boolean;
    };
    expect(root.truncated).toBe(false);
    const kinds = root.entries.map((entry) => entry.kind);
    expect(kinds).toEqual(
      [...kinds].sort((a, b) => Number(a !== "directory") - Number(b !== "directory")),
    );
    expect(root.entries.map((entry) => entry.name)).toContain("src");
    const nested = (await invoke("workspace_entries", { session_id, path: ["src", "main"] })) as {
      entries: Array<{ name: string }>;
    };
    expect(nested.entries.map((entry) => entry.name)).toEqual(["app.ts", "layout.ts"]);
    for (const path of [[".."], ["."], [""], ["a/b"], [".OMGCode"], ["missing"], ["Cargo.toml"]]) {
      await expect(invoke("workspace_entries", { session_id, path })).rejects.toMatchObject({
        code: "invalid_request",
      });
    }
    await expect(
      invoke("workspace_entries", { session_id: "nope", path: [] }),
    ).rejects.toMatchObject({
      code: "not_found",
    });
  });

  it("refuses a separator or NUL in a name but accepts the digit zero", async () => {
    const { invoke } = createMockBackend();
    for (const path of [["a/b"], ["a\\b"], ["a\u0000b"]]) {
      await expect(invoke("workspace_entries", { session_id, path })).rejects.toMatchObject({
        code: "invalid_request",
        message: "The folder path is not acceptable.",
      });
    }
    // A name with a zero passes the path check and fails only because the fake tree lacks it.
    await expect(
      invoke("workspace_entries", { session_id, path: ["v0.56"] }),
    ).rejects.toMatchObject({
      code: "invalid_request",
      message: "The folder could not be listed.",
    });
  });
});

describe("mock workspace files (ADR-0155)", () => {
  const session_id = "00000000-0000-4000-8000-000000000001";

  it("views text, binary, and too large files, and a file only Git lists", async () => {
    const { invoke } = createMockBackend();
    const readme = (await invoke("workspace_file_view", { session_id, path: ["README.md"] })) as {
      state: string;
      text: string;
      max_bytes: number;
    };
    expect(readme).toMatchObject({ state: "text", max_bytes: 1024 * 1024 });
    expect(readme.text).toContain("README.md");
    expect(await invoke("workspace_file_view", { session_id, path: [HOSTILE.img] })).toMatchObject({
      state: "binary",
      text: "",
    });
    expect(await invoke("workspace_file_view", { session_id, path: ["Cargo.toml"] })).toMatchObject(
      { state: "too_large", text: "" },
    );
    expect(
      await invoke("workspace_file_view", { session_id, path: ["src", "main.rs"] }),
    ).toMatchObject({ state: "text" });
  });

  it("refuses what Rust refuses, a folder, and a missing file", async () => {
    const { invoke } = createMockBackend();
    const refused = [
      [],
      "README.md",
      Array.from({ length: 33 }, () => "a"),
      [7],
      [""],
      ["."],
      [".."],
      [".OMGCode"],
      ["a/b"],
      ["a\\b"],
      ["a\u0000b"],
      ["x".repeat(256)],
    ];
    for (const path of refused) {
      await expect(invoke("workspace_file_view", { session_id, path })).rejects.toMatchObject({
        code: "invalid_request",
        message: "The file path is not acceptable.",
      });
    }
    await expect(
      invoke("workspace_file_view", { session_id, path: ["src"] }),
    ).rejects.toMatchObject({
      code: "invalid_request",
      message: expect.stringContaining("Only an ordinary file"),
    });
    for (const path of [["missing.txt"], ["README.md", "below"]]) {
      await expect(invoke("workspace_file_view", { session_id, path })).rejects.toMatchObject({
        code: "not_found",
      });
    }
    await expect(
      invoke("workspace_file_view", { session_id: "nope", path: ["README.md"] }),
    ).rejects.toMatchObject({ code: "not_found" });
  });

  it("compares a file with HEAD in runs that add up to both texts (ADR-0160)", async () => {
    const { invoke } = createMockBackend();
    for (const path of [["src", "main.rs"], ["README.md"]]) {
      const view = (await invoke("workspace_file_diff", { session_id, path })) as FileDiffView;
      expect(view.state).toBe("text");
      expect(view.in_head).toBe(true);
      const rows = diffRows(view);
      expect(rows).not.toBeNull();
      const counts = changeCounts(rows ?? []);
      expect(counts.added).toBeGreaterThan(0);
      expect(counts.removed).toBeGreaterThan(0);
    }
    await expect(
      invoke("workspace_file_diff", { session_id, path: ["missing.txt"] }),
    ).rejects.toMatchObject({ code: "not_found" });
    await expect(invoke("workspace_file_diff", { session_id, path: [".."] })).rejects.toMatchObject(
      { code: "invalid_request" },
    );
    const large = (await invoke("workspace_file_diff", {
      session_id,
      path: ["Cargo.toml"],
    })) as FileDiffView;
    expect(large.state).toBe("too_large");
  });

  it("lists two applications and opens only a listed one", async () => {
    const { invoke } = createMockBackend();
    const listed = (await invoke("workspace_file_handlers", {
      session_id,
      path: ["README.md"],
    })) as { handlers: Array<{ id: string }>; note: string | null };
    expect(listed.handlers.map((handler) => handler.id)).toEqual(
      MOCK_FILE_HANDLERS.map((handler) => handler.id),
    );
    expect(listed.note).toBeNull();
    await expect(
      invoke("workspace_file_handlers", { session_id, path: ["missing"] }),
    ).rejects.toMatchObject({ code: "not_found" });
    expect(
      await invoke("workspace_file_open_with", {
        session_id,
        path: ["README.md"],
        handler_id: MOCK_FILE_HANDLERS[0]?.id,
      }),
    ).toBeNull();
    await expect(
      invoke("workspace_file_open_with", {
        session_id,
        path: ["README.md"],
        handler_id: "org.example.other.desktop",
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    await expect(
      invoke("workspace_file_open_with", {
        session_id,
        path: [".."],
        handler_id: MOCK_FILE_HANDLERS[0]?.id,
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });
  });
});

describe("mock ChatGPT sign-in (ADR-0093)", () => {
  it("signs a ChatGPT connection in and out, and refuses to remove it while signed in", async () => {
    const { invoke } = createMockBackend();
    const start = (await invoke("settings_overview", {})) as SettingsOverview;
    const signed = (await invoke("settings_sign_in_chatgpt", {
      revision: start.revision,
      name: "chatgpt",
    })) as SettingsOverview;
    expect(signed.provider_profiles.find((p) => p.name === "chatgpt")).toMatchObject({
      kind: "openai",
      auth: "subscription",
      endpoint: "https://api.openai.com/v1",
      credential_bound: true,
      account_label: "person@example.test",
    });
    await expect(
      invoke("settings_sign_in_chatgpt", {
        revision: signed.revision,
        name: "chatgpt",
      }),
    ).rejects.toMatchObject({ code: "control" });
    await expect(
      invoke("settings_sign_in_chatgpt", {
        revision: signed.revision,
        name: "ollama",
      }),
    ).rejects.toMatchObject({ code: "control" });
    await expect(
      invoke("settings_remove_connection", {
        revision: signed.revision,
        name: "chatgpt",
      }),
    ).rejects.toMatchObject({ code: "control" });
    await expect(invoke("settings_cancel_chatgpt_sign_in", {})).resolves.toBeNull();
    const out = (await invoke("settings_sign_out_chatgpt", {
      revision: signed.revision,
      name: "chatgpt",
    })) as { overview: SettingsOverview; revoked: boolean };
    expect(out.revoked).toBe(true);
    expect(out.overview.provider_profiles.find((p) => p.name === "chatgpt")).toMatchObject({
      credential_bound: false,
      account_label: null,
    });
    await expect(
      invoke("settings_sign_out_chatgpt", {
        revision: out.overview.revision,
        name: "chatgpt",
      }),
    ).rejects.toMatchObject({ code: "credential" });
  });
});

describe("mock unassignment releases grants as core does (ADR-0107)", () => {
  const grant = (
    directory: string,
    overrides: Partial<ContainerGrantView> = {},
  ): ContainerGrantView => ({
    grant_id: directory,
    workspace_id: "app",
    directory,
    access: "read_execute",
    state: "active",
    ...overrides,
  });
  const released = (grants: ContainerGrantView[], needs: string[] = []) =>
    mockReleasedGrants(grants, "app", ["/toolchains/rust"], needs).map((entry) => entry.directory);

  it("releases a grant on a folder that holds the root, not only one on the root", () => {
    expect(released([grant("/toolchains/rust"), grant("/toolchains")])).toEqual([
      "/toolchains/rust",
      "/toolchains",
    ]);
  });

  it("releases a pending or revoking parent grant, as core revokes it in any state", () => {
    expect(
      released([
        grant("/toolchains", { state: "pending" }),
        grant("/toolchains/rust", { state: "revoking" }),
      ]),
    ).toEqual(["/toolchains", "/toolchains/rust"]);
    expect(released([grant("/toolchains", { state: "pending" })], ["/toolchains/node"])).toEqual(
      [],
    );
  });

  it("keeps a parent grant that a still-assigned root or the cache root relies on", () => {
    expect(released([grant("/toolchains")], ["/toolchains/node"])).toEqual([]);
    expect(released([grant("/toolchains")], ["/toolchains/cache"])).toEqual([]);
  });

  it("releases it when another active grant covers that root, but not a pending one", () => {
    expect(
      released([grant("/toolchains"), grant("/toolchains/node")], ["/toolchains/node"]),
    ).toEqual(["/toolchains"]);
    expect(
      released(
        [grant("/toolchains"), grant("/toolchains/node", { state: "pending" })],
        ["/toolchains/node"],
      ),
    ).toEqual([]);
  });

  it("leaves other workspaces, read-write grants, and look-alike folders alone", () => {
    expect(
      released([
        grant("/toolchains", { workspace_id: "other" }),
        grant("/toolchains", { access: "read_write" }),
        grant("/toolchains/rust-old"),
        grant("/toolchains/ru"),
      ]),
    ).toEqual([]);
  });
});

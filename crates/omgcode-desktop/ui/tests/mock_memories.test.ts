import { describe, expect, it } from "vitest";
import type { MemoriesView } from "../src/ipc/types";
import { createMockBackend } from "../src/mock/backend";

type Invoke = ReturnType<typeof createMockBackend>["invoke"];

const FIXED_NOW = Date.parse("2026-12-17T09:00:00Z");

async function read(invoke: Invoke): Promise<MemoriesView> {
  return (await invoke("settings_memories", {})) as MemoriesView;
}

describe("the mock backend's memories (ADR-0169)", () => {
  it("starts empty, lists registered workspaces, and keeps both switches", async () => {
    const { invoke } = createMockBackend(() => FIXED_NOW);
    const view = await read(invoke);
    expect(view.memories).toEqual([]);
    expect(view.use_memories).toBe(true);
    expect(view.proposals).toBe(true);
    expect(view.workspaces.length).toBeGreaterThan(0);

    const switched = (await invoke("settings_set_memory_switches", {
      use_memories: false,
    })) as MemoriesView;
    expect(switched.use_memories).toBe(false);
    expect(switched.proposals).toBe(true);
    // A change to proposals alone keeps use off.
    const both = (await invoke("settings_set_memory_switches", {
      proposals: false,
    })) as MemoriesView;
    expect(both.use_memories).toBe(false);
    expect(both.proposals).toBe(false);
  });

  it("adds, edits, and deletes with Rust's revision checks", async () => {
    const { invoke } = createMockBackend(() => FIXED_NOW);
    const workspace = (await read(invoke)).workspaces[0]?.workspace_id ?? "";
    const added = (await invoke("settings_memory_add", {
      scope: "workspace",
      workspace_id: workspace,
      text: "  Use the locked lockfile. ",
      enabled: true,
      always: false,
    })) as MemoriesView;
    const first = added.memories[0];
    expect(first).toMatchObject({
      revision: 1,
      scope: "workspace",
      workspace_id: workspace,
      workspace_registered: true,
      text: "Use the locked lockfile.",
      source: "operator",
      created_at: "2026-12-17T09:00:00.000Z",
    });
    const id = first?.id ?? "";

    const edited = (await invoke("settings_memory_update", {
      id,
      revision: 1,
      scope: "global",
      workspace_id: null,
      text: "Prefer metric units.",
      enabled: false,
      always: true,
    })) as MemoriesView;
    expect(edited.memories[0]).toMatchObject({
      id,
      revision: 2,
      scope: "global",
      enabled: false,
      always: true,
    });

    await expect(invoke("settings_memory_delete", { id, revision: 1 })).rejects.toMatchObject({
      code: "memory_conflict",
    });
    await expect(
      invoke("settings_memory_delete", { id: "missing", revision: 2 }),
    ).rejects.toMatchObject({ code: "memory_not_found" });
    const removed = (await invoke("settings_memory_delete", { id, revision: 2 })) as MemoriesView;
    expect(removed.memories).toEqual([]);
  });

  it("refuses blank text and a scope that does not match its workspace", async () => {
    const { invoke } = createMockBackend(() => FIXED_NOW);
    await expect(
      invoke("settings_memory_add", { scope: "global", workspace_id: null, text: "   " }),
    ).rejects.toMatchObject({ code: "memory_text_invalid" });
    await expect(
      invoke("settings_memory_add", { scope: "workspace", workspace_id: null, text: "x" }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    await expect(
      invoke("settings_memory_add", { scope: "global", workspace_id: "w", text: "x" }),
    ).rejects.toMatchObject({ code: "invalid_request" });
    expect((await read(invoke)).memories).toEqual([]);
  });

  it("refuses what core's check refuses: too long, control characters, and credentials", async () => {
    const { invoke } = createMockBackend(() => FIXED_NOW);
    const add = (text: string) =>
      invoke("settings_memory_add", { scope: "global", workspace_id: null, text });
    await expect(add("é".repeat(1025))).rejects.toMatchObject({ code: "memory_text_invalid" });
    await expect(add("bell\u0007")).rejects.toMatchObject({ code: "memory_text_invalid" });
    await expect(add("token ghp_abc")).rejects.toMatchObject({
      code: "memory_looks_like_credential",
    });
    await expect(add("key AKIAABCDEFGHIJKLMNOP")).rejects.toMatchObject({
      code: "memory_looks_like_credential",
    });
    // Blank padding is trimmed before the limit, and tabs and line feeds are kept.
    await add(`${" ".repeat(7000)}${"x".repeat(2048)}\n`);
    await add("one\ttwo\nthree");
    expect((await read(invoke)).memories).toHaveLength(2);
  });

  it("reads each memory's registration and escaped text when it returns the page", async () => {
    const { invoke } = createMockBackend(() => FIXED_NOW);
    const workspace = (await read(invoke)).workspaces[0]?.workspace_id ?? "";
    const added = (await invoke("settings_memory_add", {
      scope: "global",
      workspace_id: null,
      text: "Prefer\u200B SI units.",
    })) as MemoriesView;
    const first = added.memories[0];
    expect(first?.workspace_registered).toBe(false);
    expect(first?.display_text).toBe("Prefer\\u{200b} SI units.");
    const moved = (await invoke("settings_memory_update", {
      id: first?.id,
      revision: 1,
      scope: "workspace",
      workspace_id: workspace,
      text: "Prefer SI units.",
    })) as MemoriesView;
    expect(moved.memories[0]?.workspace_registered).toBe(true);
  });

  it("previews a draft as core does: trimmed, escaped, unforgeable, and bounded", async () => {
    const { invoke } = createMockBackend(() => FIXED_NOW);
    const preview = (text: string) =>
      invoke("settings_memory_preview", { text }) as Promise<{ display_text: string }>;
    expect((await preview("  Prefer\u200B SI.\t ")).display_text).toBe("Prefer\\u{200b} SI.");
    // Literal text that looks like an escape cannot pass for one.
    expect((await preview("a \\u{202e} b")).display_text).toBe("a \\u{5c}u{202e} b");
    // A backslash before an escaped character is escaped too.
    expect((await preview("x\\\u202E")).display_text).toBe("x\\u{5c}\\u{202e}");
    expect((await preview("tab\there")).display_text).toBe("tab\\u{0009}here");
    await expect(preview("é".repeat(4097))).rejects.toMatchObject({ code: "invalid_request" });
    expect((await preview("e".repeat(8192))).display_text).toHaveLength(8192);
  });
});

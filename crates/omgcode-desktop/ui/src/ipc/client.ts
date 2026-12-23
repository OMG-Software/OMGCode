import { Channel, invoke } from "@tauri-apps/api/core";
import { IpcFailure, toIpcError } from "./errors";
import type {
  AppInfo,
  ChatDefaults,
  ChatModels,
  ChatSettings,
  ChatStatus,
  ComposerPreferences,
  ConnectionStatus,
  ContextBreakdown,
  FileDiffView,
  FileHandlers,
  FileView,
  GitStatusView,
  ReasoningEffort,
  ReviewInfoView,
  ReviewOperation,
  ReviewProgressView,
  ReviewRemoveResult,
  ReviewSkillList,
  SearchResult,
  SessionContext,
  SessionProcesses,
  SessionSetup,
  SessionSetupChoice,
  SessionSetupProvider,
  SessionSkills,
  SessionSummary,
  SessionTree,
  SessionWebAudit,
  TerminalOpened,
  TranscriptPage,
  TreeSort,
  TreeView,
  UpdateDownloadResult,
  UpdateView,
  WorkspaceList,
  WorkspaceListing,
  WorktreeOffer,
  WorktreeRemoval,
} from "./types";

/** The only module that imports `@tauri-apps/api`. All IPC goes through `invokeCommand`. */
export type Invoker = (command: string, args: Record<string, unknown>) => Promise<unknown>;

export const NO_HOST_MESSAGE = "This page must run inside OMGCode.";

let injected: Invoker | null = null;

/** Replaces the transport. Tests inject a fake; `null` restores the default. */
export function setInvoker(invoker: Invoker | null): void {
  injected = invoker;
}

function tauriPresent(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/** True when a transport exists: an injected fake, Tauri, or the development mock. */
export function hostAvailable(): boolean {
  return injected !== null || tauriPresent() || import.meta.env.DEV;
}

async function resolveInvoker(): Promise<Invoker> {
  if (injected !== null) {
    return injected;
  }
  if (tauriPresent()) {
    return (command, args) => invoke(command, args);
  }
  if (import.meta.env.DEV) {
    const mock = await import("../mock/backend");
    return mock.mockInvoke;
  }
  throw new IpcFailure({ code: "no_host", message: NO_HOST_MESSAGE });
}

/** Runs one command. Rejects with `IpcFailure`; the message is untrusted text. */
export async function invokeCommand<T>(command: string, args: Record<string, unknown>): Promise<T> {
  try {
    const invoker = await resolveInvoker();
    return (await invoker(command, args)) as T;
  } catch (reason) {
    throw new IpcFailure(toIpcError(reason));
  }
}

/**
 * Calls a command whose only argument, `on_event`, is a push channel. Inside Tauri it is a real
 * `Channel`; an injected invoker or the development mock receives a plain `{ onmessage }`
 * object instead. `onMessage` receives raw, untrusted values and must validate them.
 */
export async function invokeWithChannel(
  command: string,
  onMessage: (value: unknown) => void,
): Promise<void> {
  if (injected === null && tauriPresent()) {
    const channel = new Channel<unknown>();
    channel.onmessage = onMessage;
    await invokeCommand<null>(command, { on_event: channel });
    return;
  }
  await invokeCommand<null>(command, { on_event: { onmessage: onMessage } });
}

/** The push channel of one terminal, in the form the active transport takes (see `invokeWithChannel`). */
function terminalChannel(onMessage: (value: unknown) => void): unknown {
  if (injected === null && tauriPresent()) {
    const channel = new Channel<unknown>();
    channel.onmessage = onMessage;
    return channel;
  }
  return { onmessage: onMessage };
}

export const api = {
  appInfo: () => invokeCommand<AppInfo>("app_info", {}),
  /**
   * The update check's result (ADR-0162). Rust asks GitHub only while the check is on and at most
   * once every six hours; otherwise it answers with the last result.
   */
  updateCheck: () => invokeCommand<UpdateView>("update_check", {}),
  /**
   * Saves one package of the newer release where a native save dialog Rust opens says, after its
   * size and SHA-256 check out. Sends the package name from the last result, never a path or URL.
   */
  updateDownload: (name: string) =>
    invokeCommand<UpdateDownloadResult>("update_download", { name }),
  /** Hides the notice for the version the check found. */
  updateDismiss: (version: string) => invokeCommand<UpdateView>("update_dismiss", { version }),
  sessionTree: (view: TreeView, sort: TreeSort, descending: boolean) =>
    invokeCommand<SessionTree>("session_tree", { view, sort, descending }),
  sessionSearch: (query: string, view: TreeView, limit: number) =>
    invokeCommand<SearchResult>("session_search", { query, view, limit }),
  sessionTranscript: (sessionId: string, afterSeq: number | null, limit: number) =>
    invokeCommand<TranscriptPage>("session_transcript", {
      session_id: sessionId,
      after_seq: afterSeq,
      limit,
    }),
  sessionArchive: (sessionId: string) =>
    invokeCommand<SessionSummary>("session_archive", { session_id: sessionId }),
  sessionRestore: (sessionId: string) =>
    invokeCommand<SessionSummary>("session_restore", { session_id: sessionId }),
  sessionInterrupt: (sessionId: string) =>
    invokeCommand<SessionSummary>("session_interrupt", { session_id: sessionId }),
  workspaceList: () => invokeCommand<WorkspaceList>("workspace_list", {}),
  /**
   * Lets a workspace use a recorded source control account after a native confirmation Rust shows,
   * and answers with the names of the accounts it then uses (ADR-0183). No token is sent or shown.
   */
  workspaceAccountSelect: (workspaceId: string, account: string) =>
    invokeCommand<string[]>("workspace_account_select", { workspace_id: workspaceId, account }),
  /**
   * Creates a session. With `worktree`, Rust first makes a Git worktree of the workspace on a new
   * branch from its main branch and runs the session there; `fetch` first runs one confined
   * `git fetch origin` (ADR-0164). The webview names the workspace, never a folder or branch.
   */
  sessionCreate: (
    workspaceId: string,
    title: string,
    setup: SessionSetupChoice,
    worktree: boolean,
    fetch: boolean,
  ) =>
    invokeCommand<SessionSummary>("session_create", {
      workspace_id: workspaceId,
      title,
      setup,
      worktree,
      fetch,
    }),
  /**
   * The worktree of an archived session that Rust may remove, or `null` (ADR-0164). Folder and
   * branch are display text only and are never sent back.
   */
  worktreeOffer: (sessionId: string) =>
    invokeCommand<WorktreeOffer | null>("worktree_offer", { session_id: sessionId }),
  /**
   * Removes an archived session's worktree after a native confirmation Rust shows; with
   * `deleteBranch`, its branch too when merged. Sends the session only.
   */
  worktreeRemove: (sessionId: string, deleteBranch: boolean) =>
    invokeCommand<WorktreeRemoval>("worktree_remove", {
      session_id: sessionId,
      delete_branch: deleteBranch,
    }),
  /** Confirms a provider, when chosen explicitly, and lists models before creating a session. */
  sessionSetup: (provider: SessionSetupProvider) =>
    invokeCommand<SessionSetup>("session_setup", { provider }),
  /**
   * The review skills the **New Review** dialog offers: effectively enabled ones only (ADR-0142,
   * ADR-0144). Names and descriptions are untrusted text.
   */
  reviewSkills: () => invokeCommand<ReviewSkillList>("review_skills", {}),
  /**
   * Starts fetching a review on its own thread. Rust parses the address, redeems `setup` as
   * `session_create` does, and answers at once; poll `reviewProgress` with the identifier. The
   * webview sends the address the operator typed and the name of a listed skill, nothing else.
   */
  reviewStart: (address: string, skill: string, setup: SessionSetupChoice | null) =>
    invokeCommand<ReviewOperation>("review_start", { address, skill, setup }),
  reviewProgress: (operationId: string) =>
    invokeCommand<ReviewProgressView>("review_progress", { operation_id: operationId }),
  /** Asks a running fetch to stop; the answer is its progress, which ends as `cancelled`. */
  reviewCancel: (operationId: string) =>
    invokeCommand<ReviewProgressView>("review_cancel", { operation_id: operationId }),
  /** The review session's pull request, host, counts and recorded context message (ADR-0144). */
  reviewInfo: (sessionId: string) =>
    invokeCommand<ReviewInfoView>("review_info", { session_id: sessionId }),
  /**
   * Closes a review and deletes its folder after a native confirmation Rust shows (ADR-0144). The
   * session stays. Calling it again on a closed review retries the deletion, with a new confirmation.
   */
  reviewRemove: (sessionId: string) =>
    invokeCommand<ReviewRemoveResult>("review_remove", { session_id: sessionId }),
  chatDefaults: () => invokeCommand<ChatDefaults>("chat_defaults", {}),
  /** The models the session's connection reports (ADR-0066, ADR-0071). */
  chatModels: (sessionId: string) =>
    invokeCommand<ChatModels>("chat_models", { session_id: sessionId }),
  /** Saves the composer's own chat defaults; every other saved field keeps its value. */
  chatPreferencesSave: (preferences: ComposerPreferences) =>
    invokeCommand<ChatDefaults>("chat_preferences_save", { preferences }),
  chatSend: (sessionId: string, message: string, settings: ChatSettings, skills: string[]) =>
    invokeCommand<ChatStatus>("chat_send", { session_id: sessionId, message, settings, skills }),
  sessionSkills: (sessionId: string) =>
    invokeCommand<SessionSkills>("session_skills", { session_id: sessionId }),
  /** One directory of the session's workspace; `path` is relative name components (ADR-0083). */
  workspaceEntries: (sessionId: string, path: string[]) =>
    invokeCommand<WorkspaceListing>("workspace_entries", { session_id: sessionId, path }),
  /** The whole text of one workspace file, up to 1 MiB, read-only (ADR-0155). */
  workspaceFileView: (sessionId: string, path: string[]) =>
    invokeCommand<FileView>("workspace_file_view", { session_id: sessionId, path }),
  /**
   * One workspace file compared by line with its version in `HEAD`, which Rust reads in process
   * with no program run (ADR-0160). Read-only.
   */
  workspaceFileDiff: (sessionId: string, path: string[]) =>
    invokeCommand<FileDiffView>("workspace_file_diff", { session_id: sessionId, path }),
  /** The applications that can open one workspace file. Starts nothing (ADR-0155). */
  workspaceFileHandlers: (sessionId: string, path: string[]) =>
    invokeCommand<FileHandlers>("workspace_file_handlers", { session_id: sessionId, path }),
  /**
   * Opens one workspace file in a listed application. Rust looks the application up again and
   * asks for a native confirmation that names it and the file before anything starts (ADR-0155).
   */
  workspaceFileOpenWith: (sessionId: string, path: string[], handlerId: string) =>
    invokeCommand<null>("workspace_file_open_with", {
      session_id: sessionId,
      path,
      handler_id: handlerId,
    }),
  /** What the session's next turn would send, by part (ADR-0087). Sends nothing to a model. */
  sessionContextBreakdown: (sessionId: string) =>
    invokeCommand<ContextBreakdown>("session_context_breakdown", { session_id: sessionId }),
  sessionContext: (sessionId: string) =>
    invokeCommand<SessionContext>("session_context", { session_id: sessionId }),
  /** The session's command-tool calls, newest first (ADR-0086). Read-only. */
  sessionProcesses: (sessionId: string) =>
    invokeCommand<SessionProcesses>("session_processes", { session_id: sessionId }),
  /** The session's web fetches and the actions after the first one (ADR-0098). Read-only. */
  sessionWebAudit: (sessionId: string) =>
    invokeCommand<SessionWebAudit>("session_web_audit", { session_id: sessionId }),
  /**
   * Starts the operator's shell in the session's workspace folder after a native confirmation, and
   * pushes its output to `onMessage` (ADR-0124). Inside Tauri the push channel is a real `Channel`;
   * an injected invoker or the mock receives a plain `{ onmessage }` object. The webview names no
   * program and no folder. `onMessage` receives raw, untrusted values and must validate them.
   */
  terminalOpen: (
    sessionId: string,
    cols: number,
    rows: number,
    onMessage: (value: unknown) => void,
  ) =>
    invokeCommand<TerminalOpened>("terminal_open", {
      session_id: sessionId,
      cols,
      rows,
      on_event: terminalChannel(onMessage),
    }),
  /** Sends the operator's keystrokes or paste (at most 64 KiB) to a terminal. */
  terminalInput: (terminalId: string, data: string) =>
    invokeCommand<null>("terminal_input", { terminal_id: terminalId, data }),
  terminalResize: (terminalId: string, cols: number, rows: number) =>
    invokeCommand<null>("terminal_resize", { terminal_id: terminalId, cols, rows }),
  /**
   * Tells a terminal how many bytes of its output the screen has parsed. It stops sending at 1 MiB
   * unacknowledged, which stops it reading the shell. An ended terminal is not an error.
   */
  terminalAck: (terminalId: string, bytes: number) =>
    invokeCommand<null>("terminal_ack", { terminal_id: terminalId, bytes }),
  /** Closes a terminal; closing one that is already closed is not an error. */
  terminalClose: (terminalId: string) =>
    invokeCommand<null>("terminal_close", { terminal_id: terminalId }),
  /** The Git branch and changed paths of the session's workspace, read with no program run. */
  workspaceGitStatus: (sessionId: string) =>
    invokeCommand<GitStatusView>("workspace_git_status", { session_id: sessionId }),
  /** The session's connection and model; `null` describes the default when no session is open. */
  connectionStatus: (sessionId: string | null) =>
    invokeCommand<ConnectionStatus>("connection_status", { session_id: sessionId }),
  /**
   * Names a profile, or `null` for the default, for one session; Rust asks for a native
   * confirmation first and records the choice only on Yes.
   */
  connectionSelect: (sessionId: string, profile: string | null) =>
    invokeCommand<ConnectionStatus>("connection_select", { session_id: sessionId, profile }),
  /** Records the session's model. No dialog: a model grants nothing. */
  sessionModelSelect: (sessionId: string, model: string) =>
    invokeCommand<ConnectionStatus>("session_model_select", { session_id: sessionId, model }),
  sessionEffortSelect: (sessionId: string, effort: ReasoningEffort | null) =>
    invokeCommand<ConnectionStatus>("session_effort_select", {
      session_id: sessionId,
      reasoning_effort: effort,
    }),
  chatStatus: (sessionId: string) =>
    invokeCommand<ChatStatus>("chat_status", { session_id: sessionId }),
  chatCancel: (sessionId: string) =>
    invokeCommand<ChatStatus>("chat_cancel", { session_id: sessionId }),
  approvalsSummary: () => invokeCommand<{ pending: number }>("approvals_summary", {}),
  approvalsShowWindow: () => invokeCommand<null>("approvals_show_window", {}),
  settingsShowWindow: () => invokeCommand<null>("settings_show_window", {}),
  /** Shows the settings window scoped to the session's workspace; Rust resolves the workspace. */
  settingsShowWorkspace: (sessionId: string) =>
    invokeCommand<null>("settings_show_workspace", { session_id: sessionId }),
};

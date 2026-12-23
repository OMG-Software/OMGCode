/** Wire types shared with the Rust core. Field names are snake_case on purpose. */

export interface IpcError {
  code: string;
  message: string;
}

export type SessionStatus = "idle" | "running" | "turn_open" | "busy" | "invalid";

/** Whether a review session's review is still open; `null` on every other session (ADR-0144). */
export type SessionReviewState = "open" | "closed";

export interface SessionSummary {
  session_id: string;
  title: string;
  created_at: string | null;
  updated_at: string | null;
  status: SessionStatus;
  archived: boolean;
  event_count: number;
  invalid_code: string | null;
  /** `open` or `closed` for a review session, `null` for every other session. */
  review: SessionReviewState | null;
}

export interface WorkspaceGroup {
  group_id: string;
  folder_display: string;
  sessions: SessionSummary[];
}

export interface SessionTree {
  groups: WorkspaceGroup[];
  /**
   * The review sessions, open or closed. A review session is in this list only, never in a
   * workspace group (ADR-0144).
   */
  reviews: SessionSummary[];
  indexed_sessions: number;
  skipped_entries: number;
}

export type TreeView = "active" | "archived";
export type TreeSort = "updated" | "created" | "title";

export interface SnippetPart {
  text: string;
  matched: boolean;
}

export interface SearchHit {
  session: SessionSummary;
  folder_display: string;
  seq: number | null;
  role: "user" | "assistant" | "tool" | "summary" | "title";
  snippet: SnippetPart[];
}

export interface SearchResult {
  hits: SearchHit[];
  truncated: boolean;
}

interface EntryBase {
  seq: number;
  timestamp: string;
}

export type TranscriptEntry = EntryBase &
  (
    | {
        kind: "message";
        role: "user" | "assistant" | "tool";
        source: string;
        text: string;
        call_id: string | null;
      }
    | { kind: "turn_started"; request_id: string }
    | { kind: "turn_completed"; request_id: string }
    | { kind: "turn_failed"; request_id: string; code: string | null }
    | {
        kind: "tool_requested";
        request_id: string;
        call_id: string;
        tool: string;
        arguments: string;
      }
    | {
        kind: "tool_completed";
        request_id: string;
        call_id: string;
        outcome: "succeeded" | "failed" | "denied";
        code: string | null;
        output_bytes: number;
      }
    | {
        kind: "request_manifest";
        request_id: string;
        model: string;
        prompt_version: string;
        tools: string[];
      }
    | { kind: "context_compacted"; summary: string; compacted_messages: number; model: string }
    | { kind: "review"; event: ReviewEvent }
    | { kind: "session_archived" }
    | { kind: "session_restored" }
  );

/** The host a review is bound to, as `review.started` records it. Every text is untrusted. */
export interface ReviewHostRef {
  id: string;
  name: string;
  kind: ReviewHostKind;
  rest_origin: string;
}

/** `review.started`: what the review reviews. Every text is untrusted. */
export interface ReviewStarted {
  review_id: string;
  host: ReviewHostRef;
  target_repository: string;
  source_repository: string;
  pull_request: number;
  base_commit: string;
  head_commit: string;
  changed_files: number;
  /** Absent when the host reported no total. */
  total_files?: number;
  partial: boolean;
  /** Changed files without stored content, by outcome name; absent when none. */
  incomplete?: { [outcome: string]: number };
  manifest_sha256: string;
}

export type ReviewDraftAuthor = "model" | "operator";

/** `review.draft_set`: one revision of one draft. The body is untrusted model output. */
export interface ReviewDraftSet {
  draft_id: string;
  revision: number;
  author: ReviewDraftAuthor;
  kind: "summary" | "inline";
  path?: string;
  side?: "head" | "base";
  line?: number;
  start_line?: number;
  body: string;
}

/** `review.draft_deleted`. */
export interface ReviewDraftDeleted {
  draft_id: string;
  revision: number;
  author: ReviewDraftAuthor;
}

/** Why a review closed, as the session journal spells it. */
export type ReviewCloseReason = "removed" | "host_removed" | "host_changed";

/**
 * One review event of a session journal (ADR-0144), tagged by `review_event`. The context text
 * and every other string is untrusted and is shown as text.
 */
export type ReviewEvent =
  | { review_event: "started"; started: ReviewStarted }
  | { review_event: "context"; text: string; sha256: string; complete: boolean }
  | { review_event: "draft_set"; draft: ReviewDraftSet }
  | { review_event: "draft_deleted"; deleted: ReviewDraftDeleted }
  | {
      review_event: "closed";
      closed: { reason: ReviewCloseReason; folder_deleted: boolean };
    };

export interface TranscriptPage {
  session: SessionSummary;
  folder_display: string;
  entries: TranscriptEntry[];
  next_after_seq: number | null;
  incomplete_tail: boolean;
}

export interface ChatSettings {
  endpoint: string;
  model: string;
  context_tokens: number;
  max_output_tokens: number;
  max_tool_calls: number;
  turn_timeout_seconds: number;
  /** Chat completion timeout: each model request's deadline in seconds (ADR-0150). */
  request_timeout_seconds: number;
  /** The global custom instructions; Rust adds the session workspace's own (ADR-0080). */
  instructions: string;
  compact_threshold: number;
  auto_compact: boolean;
  /** The reasoning effort the turn sends; `null` or absent sends none (ADR-0102). */
  reasoning_effort?: ReasoningEffort | null;
}

/**
 * A documented reasoning effort (ADR-0102), from the least reasoning to the most. Rust refuses
 * any other name. "No effort" is `null`, which is not the provider's own `none`.
 */
export type ReasoningEffort = "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";

export interface ContextMeter {
  estimated_tokens: number;
  trigger_tokens: number;
  context_tokens: number;
  compacted: boolean;
}

export interface ChatOutcome {
  finish_reason: string;
  tools_mode: "enabled" | "disabled";
  tools_disabled_reason: string | null;
  rounds: number;
  tool_calls: number;
  withheld_tool_results: number;
  context: ContextMeter | null;
}

export interface ChatStatus {
  session_id: string;
  state: "idle" | "running" | "cancelling" | "completed" | "failed";
  outcome: ChatOutcome | null;
  error: IpcError | null;
}

/** How a workspace preference is treated (ADR-0063). */
export type Access = "deny" | "prompt" | "allow";

/** Per-tool limits that can only narrow the workspace `write` preference. */
export interface WriteToolAccess {
  edit: Access;
  multi_edit: Access;
  create: Access;
  rename: Access;
  delete: Access;
  create_directory: Access;
}

export interface WorkspaceChoice {
  workspace_id: string;
  folder_display: string;
  model_tools: boolean;
  read: Access;
  write: Access;
  execute: Access;
  /**
   * For a session worktree, the workspace it was made from, whose settings it follows (ADR-0164);
   * `null` for an ordinary workspace. A worktree workspace gets no further worktree.
   */
  parent_workspace_id: string | null;
  /** The names of the source control accounts the workspace uses (ADR-0183). */
  source_control_accounts: string[];
}

/** A recorded source control account, by name and host only (ADR-0183). */
export interface SourceControlAccountChoice {
  name: string;
  /** The host in words, such as `GitHub`; display text only. */
  host: string;
}

export interface WorkspaceList {
  development_root_set: boolean;
  workspaces: WorkspaceChoice[];
  /** Every recorded source control account. */
  source_control_accounts: SourceControlAccountChoice[];
}

export interface AppInfo {
  version: string;
  platform: "windows" | "linux" | "other";
  model_tools_supported: boolean;
}

/** The state of the update check (ADR-0162). */
export type UpdateState = "off" | "not_checked" | "up_to_date" | "available" | "failed";

/** One package a newer release offers for this platform. The name is the release's file name. */
export interface UpdatePackageView {
  name: string;
  size: number;
  recommended: boolean;
}

/**
 * The update check's switch, this build's version, and the last result (ADR-0162). Every text
 * field is from Rust; package names and versions passed the release name grammar.
 */
export interface UpdateView {
  enabled: boolean;
  current_version: string;
  state: UpdateState;
  latest_version: string | null;
  /** RFC 3339 in UTC. */
  checked_at: string | null;
  /** While `available`: this platform's packages, the recommended one first. */
  packages: UpdatePackageView[];
  /** Whether the operator dismissed the notice for `latest_version`. */
  dismissed: boolean;
  error: { code: string; message: string } | null;
}

/** Where a saved memory applies (ADR-0169). */
export type MemoryScopeKind = "global" | "workspace";

/** A store switch on the Memories page (ADR-0169). */
export type MemorySwitch = "use_memories" | "proposals";

/** How a memory was first saved: typed by the operator, or a model's approved proposal. */
export type MemorySourceKind = "operator" | "model_proposal";

/** One saved memory. The text is operator-approved but untrusted; it is shown as text only. */
export interface MemoryView {
  id: string;
  revision: number;
  scope: MemoryScopeKind;
  workspace_id: string | null;
  /** Whether that workspace is registered; a memory of an unregistered one is never sent. */
  workspace_registered: boolean;
  /** The saved text, for the editor and for change requests only. */
  text: string;
  /** The text as the list shows it, escaped by core so invisible characters are visible. */
  display_text: string;
  enabled: boolean;
  /** Whether every request in its scope carries it, ahead of the keyword match. */
  always: boolean;
  source: MemorySourceKind;
  source_session_id: string | null;
  /** RFC 3339 in UTC. */
  created_at: string;
  updated_at: string;
}

/** A draft as the memory list would show it, escaped by core. */
export interface MemoryPreview {
  display_text: string;
}

/** A workspace a memory can belong to. */
export interface MemoryWorkspaceView {
  workspace_id: string;
  folder_display: string;
}

/** The Memories page (ADR-0169): the two switches and every saved memory, newest change first. */
export interface MemoriesView {
  use_memories: boolean;
  proposals: boolean;
  /** Why the store could not be read; nothing can be changed until it can. */
  error: IpcError | null;
  workspaces: MemoryWorkspaceView[];
  memories: MemoryView[];
  max_text_bytes: number;
  max_memories: number;
}

/** The fields a memory is saved with. */
export interface MemoryDraft {
  scope: MemoryScopeKind;
  workspace_id: string | null;
  text: string;
  enabled: boolean;
  always: boolean;
}

/** A saved update package: its file name only, never its folder. */
export interface UpdateDownloadResult {
  file_name: string;
  sha256: string;
  bytes: number;
}

export type ApprovalState = "pending" | "approved" | "denied" | "consumed" | "expired";
export type ApprovalOperation =
  | "command"
  | "file_read"
  | "file_write"
  | "git_push"
  | "git_write"
  | "memory"
  | "network";

export interface ApprovalView {
  id: string;
  session_id: string;
  session_title: string | null;
  folder_display: string | null;
  operation: ApprovalOperation;
  summary: string;
  state: ApprovalState;
  created_unix: number;
  expires_unix: number;
  request_sha256: string;
  writers_stopped: boolean;
}

export interface ApprovalList {
  now_unix: number;
  approvals: ApprovalView[];
}

export interface ApprovalField {
  label: string;
  value: string;
  multiline: boolean;
}

/** What `approval_decide` accepts. `allow_host` also lists the fetch's host (ADR-0110). */
export type ApprovalDecision = "approve" | "deny" | "allow_host";

/** Whether Allow host is offered for a reviewed web fetch, or why not (ADR-0110). */
export type AllowHostState = "offered" | "not_allow" | "full" | "unavailable";

/**
 * `offered` carries the exact host Allow host would list. `not_allow`: Web fetch is not Allow,
 * so a listed host would still ask. `full`: the allowlist holds the most hosts it can.
 * `unavailable`: the host is listed already or is not a valid host name.
 */
export type AllowHostView =
  | { state: "offered"; host: string }
  | { state: Exclude<AllowHostState, "offered"> };

export interface ApprovalDetail {
  approval: ApprovalView;
  /**
   * `exact`, `stale`, and `not_found` describe a pending record's live review. A decided record
   * is `recorded` (its request from the session's records, read only), `ambiguous`, or
   * `not_found` (ADR-0167).
   */
  binding: "exact" | "stale" | "not_found" | "recorded" | "ambiguous";
  tool: string | null;
  fields: ApprovalField[];
  review_token: string | null;
  /** Whether a turn waits on this approval now; approving then runs the call in that turn. */
  waiting: boolean;
  /** Only for a pending, exact web fetch review. Advisory: Rust checks the decision again. */
  allow_host: AllowHostView | null;
}

/**
 * Event pushed through the chat subscription channel. The text is untrusted model output and is
 * provisional: it is not the recorded reply and may be discarded.
 */
export type ChatEvent =
  | { kind: "request_started"; session_id: string; request: number }
  | { kind: "delta"; session_id: string; request: number; text: string }
  | { kind: "preview_truncated"; session_id: string; request: number }
  | { kind: "finished"; session_id: string };

function isCount(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

/** Checks the shape of a pushed value. Callers ignore anything that fails. */
export function isChatEvent(value: unknown): value is ChatEvent {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const record = value as Record<string, unknown>;
  if (typeof record.session_id !== "string") {
    return false;
  }
  switch (record.kind) {
    case "finished":
      return true;
    case "request_started":
    case "preview_truncated":
      return isCount(record.request);
    case "delta":
      return isCount(record.request) && typeof record.text === "string";
    default:
      return false;
  }
}

/** What `terminal_open` returns once the shell has started (ADR-0124). Both strings are display-safe. */
export interface TerminalOpened {
  terminal_id: string;
  /** The program Rust started. The webview never names one. */
  shell: string;
  /** The workspace folder it started in. */
  folder: string;
}

/**
 * What a running terminal pushes: output as base64 of raw bytes, or the shell's end. Every value is
 * untrusted display data, validated by `isTerminalEvent` before it is used.
 */
export type TerminalEvent =
  | { kind: "output"; terminal_id: string; data: string }
  | { kind: "exited"; terminal_id: string; code: number | null };

/** Checks the shape of a pushed terminal value. Callers ignore anything that fails. */
export function isTerminalEvent(value: unknown): value is TerminalEvent {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const record = value as Record<string, unknown>;
  if (typeof record.terminal_id !== "string") {
    return false;
  }
  if (record.kind === "output") {
    return typeof record.data === "string";
  }
  return (
    record.kind === "exited" &&
    (record.code === null || (typeof record.code === "number" && Number.isInteger(record.code)))
  );
}

/**
 * The chat defaults the composer saves (ADR-0080). The budgets and the global instructions are
 * saved by the settings window and keep their values.
 */
export interface ComposerPreferences {
  compact_threshold: number;
  auto_compact: boolean;
  /** Enter sends and Shift+Enter adds a newline; otherwise Ctrl+Enter sends (ADR-0062). */
  enter_to_send: boolean;
}

/** The chat defaults the settings window saves beside the model connection (ADR-0080). */
export interface ChatBudgets {
  context_tokens: number;
  max_output_tokens: number;
  max_tool_calls: number;
  turn_timeout_seconds: number;
  /** Chat completion timeout: each model request's deadline in seconds (ADR-0150). */
  request_timeout_seconds: number;
  /** Global custom instructions for every workspace. */
  instructions: string;
}

export type PreferencesSource = "defaults" | "saved" | "unreadable";

export interface ChatDefaults {
  settings: ChatSettings;
  tool_call_limit_max: number;
  turn_timeout_seconds_max: number;
  preferences: PreferencesSource;
  /** A composer keyboard choice, not a turn setting (ADR-0062). */
  enter_to_send: boolean;
  /** The range the composer's compaction slider offers (ADR-0080). */
  compact_threshold_min: number;
  compact_threshold_max: number;
  /** The slider's step from `compact_threshold_min` (ADR-0091). */
  compact_threshold_step: number;
}

/** One model the next turn's connection reports (ADR-0066). */
export interface ModelChoice {
  /** The exact id sent as `model`. Untrusted provider text. */
  id: string;
  /** The id carries Ollama's cloud tag: a naming convention, not proof either way. */
  cloud_tag: boolean;
}

/** The models of a session's connection, sorted by id (ADR-0071). */
export interface ChatModels {
  /** The session that asked. An answer for a session that is no longer shown is discarded. */
  session_id: string;
  /** The endpoint that was asked, for display only. Never compared with another endpoint. */
  endpoint: string;
  /** The provider kind of the profile that was asked, or `null` for the launch or default endpoint. */
  kind: string | null;
  models: ModelChoice[];
}

/** Skills enabled for a session's workspace. Names only. */
export interface SessionSkills {
  workspace_registered: boolean;
  skills: string[];
}

/**
 * One folder outside a workspace that the operator granted to it (ADR-0118). Display text and
 * flags: the window receives no path it could send back, and a change names the grant by `id`.
 */
export interface GrantedFolderView {
  id: string;
  /** The short name the model addresses the folder by. */
  name: string;
  /** Display-safe folder text. */
  folder_display: string;
  read: boolean;
  write: boolean;
  execute: boolean;
}

/**
 * Whether the model Git tools, which run in the Git worker, are offered for a workspace, and
 * if not, the first missing piece (ADR-0139). `grants_unsettled`, `folder_unavailable`,
 * `folder_not_granted`, and `workspace_not_granted` occur on Windows only.
 */
export type GitWorkerState =
  | "ready"
  | "no_program"
  | "unavailable"
  | "grants_unsettled"
  | "folder_unavailable"
  | "folder_not_granted"
  | "workspace_not_granted";

export interface GitWorkerView {
  state: GitWorkerState;
  /** Display-safe text of the worker program's folder when `state` is `folder_not_granted`. */
  folder_display: string | null;
}

/** The three operations a granted folder allows. */
export interface FolderFlags {
  read: boolean;
  write: boolean;
  execute: boolean;
}

export interface WorkspaceSettingsView {
  workspace_id: string;
  /**
   * For a session worktree, the workspace whose settings it follows (ADR-0164); `null` for an
   * ordinary workspace. A worktree's own settings cannot be changed (`worktree_follows_parent`).
   */
  parent_workspace_id: string | null;
  /** For a session worktree, its branch, display text; `null` otherwise. */
  worktree_branch: string | null;
  folder_display: string;
  model_tools: boolean;
  read: Access;
  write: Access;
  execute: Access;
  task_network: Access;
  host_services: Access;
  /** The model `web_fetch` tool: one HTTPS GET of a public page. */
  web_fetch: Access;
  /** The model Git write tool: stage, commit, and branches (ADR-0134). Reading follows `read`. */
  git: Access;
  /** Whether the Git tools, which run in the Git worker, are offered (ADR-0139). */
  git_worker: GitWorkerView;
  /**
   * The workspace's allowed web hosts, canonical pattern text in the order added: an exact name
   * or `*.` and a name for its subdomains. Configuration only; it grants nothing while
   * `web_fetch` is `deny`.
   */
  web_fetch_hosts: string[];
  /** The folders outside the workspace it may use, in the order granted, at most 16. */
  granted_folders: GrantedFolderView[];
  write_tools: WriteToolAccess;
  /**
   * The names of the toolchain profiles assigned to the workspace, in the order assigned
   * (ADR-0107). Its commands can use only these.
   */
  profiles: string[];
  /**
   * The names of the source control accounts the workspace uses (ADR-0149), in the order
   * selected. Its model's remote `git` commands, and `gh` for a GitHub account, get their tokens.
   * Names only; every token stays in Rust.
   */
  source_control_accounts: string[];
  package_cache_root: string | null;
  /** The workspace's custom instructions (ADR-0080); `null` when the saved file is unreadable. */
  instructions: string | null;
  /**
   * Largest text this workspace's save accepts: 16 KiB less the global text and headings;
   * `null` when the saved global text cannot be read now, so the room is unknown.
   */
  instructions_max_bytes: number | null;
}

/** The complete preference set a permissions change sends. Every field is required. */
export interface PermissionFlags {
  model_tools: boolean;
  read: Access;
  write: Access;
  execute: Access;
  task_network: Access;
  host_services: Access;
  web_fetch: Access;
  git: Access;
  write_tools: WriteToolAccess;
}

export type ConnectionSource = "environment" | "profile" | "active" | "injected";

export interface ConnectionView {
  /** The endpoint the next chat turn uses. */
  endpoint: string;
  source: ConnectionSource;
  /** The profile in use, or `null` for the launch or default endpoint. */
  profile: string | null;
  /** That profile's provider kind, as the CLI names it. */
  kind: string | null;
  /** Whether this profile uses a subscription sign-in. */
  subscription?: boolean;
  /** Whether this window may choose the active connection (no launch argument fixed it). */
  selectable: boolean;
}

/** One connection the main window's composer may offer (ADR-0071). Never a credential. */
export interface ConnectionChoice {
  name: string;
  /** The provider kind's stored spelling, such as `lm_studio` or `deepseek`. */
  kind: string;
  endpoint: string;
  subscription?: boolean;
  active: boolean;
}

/** Where a session's connection comes from (ADR-0071). */
export type ConnectionOrigin = "launch" | "session" | "default";

/**
 * A session's model connection (ADR-0064, ADR-0071). `choices` is empty when a launch argument
 * fixed the connection.
 */
export interface ConnectionStatus {
  connection: ConnectionView;
  origin: ConnectionOrigin;
  /** The model chosen for the session, or the saved chat preference's model when it has none. */
  model: string;
  /** The reasoning effort chosen for the session, or `null` for none (ADR-0102). */
  reasoning_effort: ReasoningEffort | null;
  /** The efforts the connection takes; empty when it takes none (ADR-0102). */
  reasoning_efforts: ReasoningEffort[];
  /** The recorded choice no longer holds; the next turn is refused until the operator chooses again. */
  stale: boolean;
  /** The per-session choices file could not be read and is treated as empty. */
  session_choices_unreadable: boolean;
  choices: ConnectionChoice[];
}

export type SessionSetupProvider =
  | { kind: "follow" }
  | { kind: "default" }
  | { kind: "profile"; name: string }
  | { kind: "refresh"; setup_id: string };

export interface SessionSetup {
  setup_id: string;
  connection: ConnectionView;
  model: string;
  models: ModelChoice[];
  reasoning_efforts: ReasoningEffort[];
  list_error: string | null;
}

export interface SessionSetupChoice {
  setup_id: string;
  model: string;
  reasoning_effort: ReasoningEffort | null;
}

export type BranchState = "branch" | "detached" | "none" | "unavailable";

/** A workspace's Git branch, read from `HEAD` for display only. */
export interface BranchView {
  state: BranchState;
  /** The branch name, or the abbreviated commit when detached. */
  name: string | null;
  /** A fixed reason when `state` is `unavailable`. */
  note: string | null;
}

/** What the status bar shows about a session's workspace. */
export interface SessionContext {
  workspace_registered: boolean;
  branch: BranchView;
}

/** The parts of a context estimate, in display order (ADR-0087). */
export type ContextPartId =
  | "system"
  | "global_instructions"
  | "workspace_instructions"
  | "tools"
  | "summary"
  | "history"
  | "memories"
  | "skills"
  | "framing";

/** One part of the estimate. It holds numbers and a fixed code, never instruction or message text. */
export interface ContextPart {
  id: ContextPartId;
  /** Conservative token estimate; zero when the part is not included. */
  tokens: number;
  /** Whether the next turn would send this part. */
  included: boolean;
  /** For `history`: the retained messages after the compaction boundary. */
  messages?: number;
  /** A fixed code that says why the part is not included. */
  reason?: string;
}

/** What the open session's next turn would send, by part. Nothing was sent or recorded. */
export interface ContextBreakdown {
  session_id: string;
  parts: ContextPart[];
  /** The sum of the parts. */
  estimated_input_tokens: number;
  max_output_tokens: number;
  /** The estimate at which compaction triggers. */
  effective_trigger: number;
  /** The saved compaction threshold; the trigger is lower only when the context size is. */
  compact_threshold: number;
  /**
   * Set only when the saved context size, not the threshold, keeps the trigger below the
   * threshold: the smallest context size at which the threshold would apply. Rust computes it.
   */
  context_needed_for_threshold: number | null;
  /** The saved context capacity, or `null` when none is saved. */
  context_tokens: number | null;
  auto_compaction: boolean;
  estimate_scope: string;
  /** Exact decimal counts from the session journal. A missing count is null. */
  total_input_tokens: string | null;
  total_output_tokens: string | null;
  total_combined_tokens: string | null;
}

export type ProcessState = "running" | "finished" | "unfinished" | "refused";

export type ProcessResultKind =
  | "exited"
  | "signalled"
  | "deadline_exceeded"
  | "cancelled"
  | "revoked"
  | "not_started"
  | "supervision_failed"
  | "cleanup_unconfirmed"
  | "limit_exceeded";

export type ProcessLimit = "memory" | "processes" | "cpu_time" | "disk";

/** How a recorded run ended. */
export interface ProcessResult {
  kind: ProcessResultKind;
  exit_code: number | null;
  signal: number | null;
}

/**
 * One command-tool call of a session (ADR-0086). Every text field is untrusted model data:
 * render it as text only. No output, environment value, or credential is ever returned.
 */
export interface ProcessEntry {
  call_id: string;
  state: ProcessState;
  /** RFC 3339. */
  started_at: string;
  finished_at: string | null;
  duration_ms: number | null;
  program: string | null;
  /** Escaped to one line each and bounded; `null` when unknown. */
  arguments: string[] | null;
  /** Whether the program or arguments were shortened or dropped to a bound. */
  text_truncated: boolean;
  argument_count: number | null;
  profile: string | null;
  result: ProcessResult | null;
  limit: ProcessLimit | null;
  /** The refusal reason, or the failure code of a finished call with no run result. */
  reason: string | null;
}

/** The open session's command-tool calls, newest first, at most 100. */
export interface SessionProcesses {
  entries: ProcessEntry[];
  /**
   * Whether older calls may exist that are not listed: more than 100 matched, or the record
   * window was full, so older records were not read.
   */
  truncated: boolean;
  /** Whether the run journal could be joined. */
  run_details: "available" | "unavailable" | "busy";
}

export type WebAuditOutcome = "succeeded" | "failed" | "uncertain" | "unfinished" | "refused";

/** One target of a web audit entry: validated text, or a withheld value known only by length. */
export type WebAuditTarget = { kind: "text"; text: string } | { kind: "withheld"; bytes: number };

/**
 * One model call listed by the web audit (ADR-0098): a `web_fetch` call, or an action made after
 * the session's first successful fetch. Every text field is untrusted: render it as text only.
 */
export interface WebAuditEntry {
  call_id: string;
  /** RFC 3339. */
  time: string;
  /** The tool's wire name: `network` for a fetch, otherwise for example `read_file`. */
  tool: string;
  is_fetch: boolean;
  after_web_content: boolean;
  targets: WebAuditTarget[];
  outcome: WebAuditOutcome;
  /** The refusal reason, or the finish code of an executed call. */
  reason: string | null;
  /** `null` for a refusal. */
  authorization: "standing_allow" | "approval" | null;
  /** A command call's program and arguments, from the session journal; escaped and bounded. */
  program: string | null;
  arguments: string[] | null;
  argument_count: number | null;
  /** Whether any text was shortened or dropped to a bound. */
  text_truncated: boolean;
}

/** The open session's web fetches and later actions, newest first, at most 100. */
export interface SessionWebAudit {
  entries: WebAuditEntry[];
  /** Whether older calls may exist that are not listed. */
  truncated: boolean;
}

/** `HEAD`-to-index state of a changed path (ADR-0085). */
export type GitIndexState = "added" | "modified" | "deleted" | "renamed" | "type_change";

/** Index-to-worktree state of a changed path (ADR-0085). */
export type GitWorktreeState = "modified" | "deleted" | "untracked" | "conflicted";

/** One changed path. `path` is display text, never a path to open. */
export interface GitPathView {
  /** Relative to the workspace; a trailing `/` marks an untracked folder. */
  path: string;
  /**
   * The path names a file that can be viewed or opened when split at `/` (ADR-0155): valid
   * Unicode shown unchanged, not a folder, not deleted. Rust checks the components again.
   */
  openable: boolean;
  index: GitIndexState | null;
  worktree: GitWorktreeState | null;
}

/** What the Git status tab shows about a session's workspace (ADR-0085). */
export interface GitStatusView {
  branch: BranchView;
  state: "ready" | "not_repository" | "unavailable";
  /** A fixed reason when `state` is `unavailable`. */
  note: string | null;
  /** Sorted by path, at most 1,000. */
  paths: GitPathView[];
  truncated: boolean;
}

export interface ProviderProfileView {
  name: string;
  kind: string;
  auth: string;
  endpoint: string | null;
  credential_bound: boolean;
  /** A local LM Studio or Ollama profile with a recorded endpoint (ADR-0064). */
  selectable: boolean;
  /** Whether it is the active connection. */
  active: boolean;
  /** For a signed-in ChatGPT connection, the account's email, for display only (ADR-0093). */
  account_label: string | null;
  /** For a Claude Code connection, its program, sign-in folder, and grants (ADR-0111). */
  claude_code?: ClaudeCodeView;
}

/** A recorded Claude Code connection's setup, for display only (ADR-0111). */
export interface ClaudeCodeView {
  program: string;
  config_folder: string;
  /** The container grants not confirmed revoked; always empty outside Windows. */
  grants: ClaudeCodeGrantView[];
}

/** One grant to a Claude Code connection's container (ADR-0109). */
export interface ClaudeCodeGrantView {
  role: "program" | "configuration" | "runtime" | "relay";
  directory: string;
  state: "pending" | "active" | "revoking";
}

/**
 * The answer to `settings_chatgpt_sign_in_address` (ADR-0127): the address of the running ChatGPT
 * sign-in, or `null` before its browser step begins or when none runs.
 */
export interface ChatGptSignInAddress {
  address: string | null;
}

/** The answer to `settings_sign_out_chatgpt` (ADR-0093). */
export interface ChatGptSignOutResult {
  overview: SettingsOverview;
  /** Whether OpenAI confirmed the revocation; the local sign-out is recorded either way. */
  revoked: boolean;
}

/** A local provider the settings window may record (ADR-0064). */
export type LocalProviderKind = "lm_studio" | "ollama_local";

/** A hosted provider with one fixed endpoint that Rust supplies (ADR-0071, ADR-0092). */
export type FixedHostedKind =
  | "ollama_cloud"
  | "anthropic"
  | "openai"
  | "google"
  | "meta"
  | "moonshot"
  | "tencent"
  | "thinking_machines"
  | "minimax"
  | "open_router"
  | "z_ai"
  | "deepseek"
  | "xai";

/**
 * A provider the settings window may add: a local one, a named hosted one, or any
 * OpenAI-compatible service at an HTTPS address the operator types (ADR-0092).
 */
export type NewConnectionKind = LocalProviderKind | FixedHostedKind | "openai_compatible";

/**
 * A provider that drives a program on this computer: the operator's signed-in Claude Code CLI
 * (ADR-0109). The settings window adds one through its own command, whose native dialogs choose
 * the program and the sign-in folder, and only a session can choose it (ADR-0111).
 */
export type ProgramProviderKind = "claude_code";

/** Every provider kind core records. */
export type ProviderKind = NewConnectionKind | ProgramProviderKind;

export interface ToolchainProfileView {
  name: string;
  platform: "linux" | "windows";
  read_only_roots: string[];
  path_entries: string[];
  environment_names: string[];
}

export interface PackageProfileView {
  name: string;
  origins: string[];
  credentials_bound: number;
}

export interface ContainerGrantView {
  grant_id: string;
  workspace_id: string;
  directory: string;
  access: "read_execute" | "read_write";
  state: "pending" | "active" | "revoking";
}

/**
 * What the selected workspace's container needs before a run can read one proposed root
 * (ADR-0103). `not_applicable` off Windows or with no workspace selected.
 */
export type RootGrantNeed =
  | "not_applicable"
  | "readable"
  | "needs_grant"
  | "needs_administrator"
  | "unknown";

export type ToolchainFamily =
  | "rust"
  | "c_cpp"
  | "java"
  | "python"
  | "perl"
  | "go"
  | "node"
  | "dot_net"
  | "ruby"
  | "git"
  | "github_cli";

/**
 * One toolchain profile proposal that Rust made by reading install folders (ADR-0103). Every
 * string is display-safe text; none is ever sent back. A change names a proposal by `digest`.
 */
export interface ToolchainProposalView {
  digest: string;
  family: ToolchainFamily;
  family_label: string;
  name: string;
  version: string | null;
  read_only_roots: Array<{ folder: string; grant: RootGrantNeed }>;
  path_entries: string[];
  environment: Array<{ name: string; value: string }>;
  notes: string[];
  /** Why core would refuse to add it now, or `null`. */
  refusal: string | null;
  /** A profile with this name is already recorded. */
  recorded: boolean;
}

/** The reply to the three discovery commands. */
export interface ToolchainDiscovery {
  overview: SettingsOverview;
  /** The workspace the roots report container access for, or `null`. */
  workspace_id: string | null;
  /**
   * Windows with a workspace: whether it has the active read-write grant on its own folder that
   * every run needs. `null` otherwise.
   */
  workspace_grant_active: boolean | null;
  proposals: ToolchainProposalView[];
  /** Installations found and not proposed: more than eight under one name, or 32 in all. */
  omitted: number;
}

/**
 * What a skill is for, chosen by the operator at import and never read from the package
 * (ADR-0142). A `general` skill is selected per chat turn; a `review` skill is bound when a review
 * is created and is never offered for a turn.
 */
export type SkillPurpose = "general" | "review";

export interface SkillSettingView {
  name: string;
  purpose: SkillPurpose;
  application: boolean | null;
  /** Always empty for a `review` skill, which has only the application setting. */
  workspace_overrides: Array<{ workspace_id: string; enabled: boolean }>;
}

/** The read-only configuration shown in the settings window only. */
export interface ChatDefaultsView {
  defaults: ChatBudgets;
  source: PreferencesSource;
  /** Largest context size a save accepts: 2,000,000 tokens (ADR-0126). */
  context_tokens_max: number;
  /** Largest output reserve Rust's request type holds (a 32-bit count). */
  max_output_tokens_max: number;
  tool_call_limit_max: number;
  turn_timeout_seconds_max: number;
  /** Largest chat completion timeout a save accepts: 3600 seconds (ADR-0150). */
  request_timeout_seconds_max: number;
  /**
   * Largest global instruction text a save accepts, in UTF-8 bytes: 16 KiB less the longest
   * saved workspace text and the headings a turn adds (ADR-0080); `null` when a workspace's
   * saved text cannot be read now, so the room is unknown.
   */
  instructions_max_bytes: number | null;
}

/** The name and email the model Git tool commits with. Configuration only; it grants nothing. */
export interface GitIdentityView {
  name: string;
  email: string;
}

/**
 * The code hosts a review can read from (ADR-0143), spelled as the control journal and the trusted
 * CLI spell them. Four take an operator-typed base URL; `azure_devops` takes an organization.
 */
export type ReviewHostKind =
  | "github"
  | "github_enterprise"
  | "gitlab"
  | "gitlab_self_managed"
  | "azure_devops"
  | "azure_devops_server"
  | "bitbucket_cloud"
  | "bitbucket_data_center";

/**
 * One source control account (ADR-0143, ADR-0149). It never carries a token or an identifier: a
 * change names the account by its name and the settings revision.
 */
export interface ReviewHostView {
  name: string;
  kind: ReviewHostKind;
  /** A short label for the kind, as Rust shows it in a confirmation. */
  kind_label: string;
  /** The operator-typed base URL of a self-hosted kind, display-safe. */
  base_url: string | null;
  /** The organization of an `azure_devops` host, display-safe. */
  organization: string | null;
  /** The one origin the token is sent to. */
  rest_origin: string;
  /**
   * Whether the token can be read from protected storage now. A token that cannot be read stops
   * every operation on the host, with no fallback.
   */
  token_readable: boolean;
  /**
   * The username of the account's Git Credential Manager login, or `null` when OMGCode stores
   * its token (ADR-0149). GCM keeps that login's token; core reads it just before each use.
   */
  credential_manager: string | null;
  /** The username Git sends with the token over HTTPS, display-safe. */
  username: string;
  /** The GitHub sign-in that holds the token, or `null` for a pasted token (ADR-0148). */
  sign_in: GitHubSignInView | null;
}

/** A review host's GitHub sign-in (ADR-0148). It holds no token. */
export interface GitHubSignInView {
  /** The account's login, display-safe. */
  login: string;
  /** The scopes GitHub granted. */
  scopes: string[];
  /** The OAuth app's client ID, which is public. */
  client_id: string;
  /** The page where the operator ends the app's access on GitHub. Shown as text, never a link. */
  revoke_page: string;
}

/**
 * The answer to `settings_github_sign_in_code` (ADR-0148): the code of the running GitHub sign-in
 * and the fixed page to type it on, or `null`s before GitHub issued it or when none runs. The
 * device code and every token stay in Rust.
 */
export interface GitHubSignInCode {
  code: string | null;
  address: string | null;
}

export interface SettingsOverview {
  revision: number;
  development_root: string | null;
  /**
   * The worktree root the operator chose, or the one recorded when the first session worktree was
   * made (ADR-0164); `null` when none is recorded and `worktree_root_default` applies.
   */
  worktree_root: string | null;
  /** `<development root>/.worktrees`, used when no root is recorded; `null` without a root. */
  worktree_root_default: string | null;
  workspaces: WorkspaceSettingsView[];
  connection: ConnectionView;
  provider_profiles: ProviderProfileView[];
  toolchain_profiles: ToolchainProfileView[];
  /**
   * The platform a toolchain profile must name to run, and so to be assigned, here; `null` where
   * no profile runs.
   */
  profile_platform: ToolchainProfileView["platform"] | null;
  package_profiles: PackageProfileView[];
  container_grants: ContainerGrantView[];
  /** Whether this computer can record container grants (Windows only). */
  container_grants_supported: boolean;
  skills: SkillSettingView[];
  /** The source control accounts (ADR-0143, ADR-0149), without tokens. */
  review_hosts: ReviewHostView[];
  /** The chat defaults shown beside the model connection (ADR-0080). */
  chat: ChatDefaultsView;
  /** The application's Git commit identity (ADR-0134), or `null` when none is recorded. */
  git_identity: GitIdentityView | null;
  /** The workspace the window is scoped to (ADR-0071), or `null` for the full view. Display only. */
  scope: { workspace_id: string } | null;
  /**
   * Whether the first-run setup guide was finished or skipped (ADR-0152). While it is not, the
   * settings window opens on the guide. It grants nothing.
   */
  setup_finished: boolean;
  /**
   * The workspace a registration recorded, new or the existing one for the same folder (ADR-0152).
   * Present only in the reply to a workspace registration. It grants nothing.
   */
  registered_workspace_id?: string;
}

/** What one entry of a workspace directory is. `other` covers links and special entries. */
export type WorkspaceEntryKind = "directory" | "file" | "other";

/** One name in a workspace directory (ADR-0083). The name is untrusted text. */
export interface WorkspaceEntry {
  name: string;
  kind: WorkspaceEntryKind;
  /** The native name is not valid Unicode: `name` is for display and is never sent back. */
  lossy: boolean;
  /**
   * A directory Rust would list next: its name, joined to the listed path, passes the same
   * checks as a request. False for files, other entries, lossy names, and refused names.
   */
  openable: boolean;
}

/** One directory of the open session's workspace: names and kinds, directories first. */
export interface WorkspaceListing {
  entries: WorkspaceEntry[];
  /** More entries exist than were returned. */
  truncated: boolean;
}

/** A read-only view of one workspace file (ADR-0155). `text` is untrusted and shown as text. */
export interface FileView {
  state: "text" | "binary" | "too_large";
  /** The whole file when `state` is `text`, else empty. */
  text: string;
  /** The largest file shown, in bytes. */
  max_bytes: number;
}

/** Consecutive lines that differ the same way between `HEAD` and the working file (ADR-0160). */
export interface DiffRunView {
  kind: "same" | "removed" | "added";
  /** At least one. */
  lines: number;
}

/**
 * A workspace file compared with its version in `HEAD` (ADR-0160). A line ends after each `\n`,
 * and a last line without one is still a line; the `same` and `removed` runs count the lines of
 * `old_text`, and the `same` and `added` runs those of `new_text`. Both texts are untrusted.
 */
export interface FileDiffView {
  state: "text" | "binary" | "too_large" | "not_repository" | "unavailable";
  /** A fixed reason when `state` is `unavailable`. */
  note: string | null;
  /** Whether `HEAD` holds the file; when it does not, every line is added. */
  in_head: boolean;
  old_text: string;
  new_text: string;
  runs: DiffRunView[];
  /** The working file's CRLF endings were compared as LF. */
  line_endings_normalized: boolean;
  /** The largest side compared, in bytes. */
  max_bytes: number;
}

/** One application that can open a file (ADR-0155). The name is display text. */
export interface FileHandlerView {
  /** Sent back unchanged to `workspace_file_open_with`; Rust looks it up again. */
  id: string;
  name: string;
  /** The desktop's default application for this file type. */
  default: boolean;
}

/** The applications that can open one file, default first. */
export interface FileHandlers {
  handlers: FileHandlerView[];
  /** Why none is offered when that is not because none is installed. */
  note: string | null;
}

/** One effectively enabled review skill (ADR-0142, ADR-0144). Name and description are untrusted. */
export interface ReviewSkillView {
  name: string;
  description: string;
}

/** The skills the **New Review** dialog offers: effectively enabled review skills only. */
export interface ReviewSkillList {
  skills: ReviewSkillView[];
}

/** A started review fetch: poll `review_progress` with this identifier. */
export interface ReviewOperation {
  operation_id: string;
}

export type ReviewOperationState = "running" | "done" | "failed" | "cancelled";

/** The phases of a review fetch, in order. Rust may name another; the dialog then shows its code. */
export type ReviewFetchPhase =
  | "starting"
  | "pull_request"
  | "changed_files"
  | "head_tree"
  | "file_versions"
  | "manifest"
  | "done";

/** Where a review fetch is. `error` is fixed text from core, never text from the host. */
export interface ReviewProgressView {
  operation_id: string;
  state: ReviewOperationState;
  phase: ReviewFetchPhase;
  /** Files done in the current phase. */
  done: number;
  /** Changed files. */
  total: number;
  cancel_requested: boolean;
  error: IpcError | null;
  /** The new review session, only when `state` is `done`. */
  session: SessionSummary | null;
}

/** An archived session's worktree that `main` may offer to remove (ADR-0164). Display text only. */
export interface WorktreeOffer {
  folder: string;
  branch: string;
}

/** What happened to a removed worktree's branch (ADR-0164). Unmerged work is never deleted. */
export type WorktreeBranchOutcome =
  | "deleted"
  | "kept"
  | "kept_not_merged"
  | "kept_no_identity"
  | "kept_unavailable";

/** What `worktree_remove` did. */
export interface WorktreeRemoval {
  branch: WorktreeBranchOutcome;
}

/** What `review_remove` did. The review stays closed even when `code` names a left folder. */
export interface ReviewRemoveResult {
  closed: boolean;
  folder_deleted: boolean;
  /** `review_removal_incomplete` when the folder is left; the operator can retry. */
  code: string | null;
}

/**
 * What a review session shows about its pull request. Every string except the identifiers and
 * numbers is untrusted host text, rendered with `textContent` only.
 */
export interface ReviewInfoView {
  review_id: string;
  open: boolean;
  host_name: string;
  host_kind: string;
  rest_origin: string;
  target_repository: string;
  source_repository: string;
  pull_request: number;
  base_commit: string;
  head_commit: string;
  changed_files: number;
  total_files: number | null;
  partial: boolean;
  /** Changed files without stored content, by outcome name. */
  incomplete: { [outcome: string]: number };
  /** From `review.json`; `null` once the review is closed. */
  title: string | null;
  author: string | null;
  state: string | null;
  /** The recorded PR context message, or `null` when none is recorded (core records it when the review starts). */
  context: string | null;
  context_complete: boolean | null;
}

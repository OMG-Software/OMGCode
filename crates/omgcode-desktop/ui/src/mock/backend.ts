import { trimLikeRust, utf8Length } from "../format";
import type { Invoker } from "../ipc/client";
import { CANCELLED_CODE } from "../ipc/errors";
import type {
  ApprovalDetail,
  ApprovalView,
  ChatBudgets,
  ChatDefaults,
  ChatDefaultsView,
  ChatEvent,
  ChatModels,
  ChatOutcome,
  ChatSettings,
  ChatStatus,
  ClaudeCodeGrantView,
  ComposerPreferences,
  ConnectionStatus,
  ConnectionView,
  ContainerGrantView,
  ContextBreakdown,
  ContextPart,
  ContextPartId,
  FileDiffView,
  FileHandlerView,
  FileView,
  FixedHostedKind,
  FolderFlags,
  GrantedFolderView,
  MemoriesView,
  MemoryView,
  PermissionFlags,
  ProcessEntry,
  ReasoningEffort,
  ReviewHostKind,
  ReviewHostView,
  RootGrantNeed,
  SearchHit,
  SessionProcesses,
  SessionSetup,
  SessionSetupChoice,
  SessionSetupProvider,
  SessionSummary,
  SessionWebAudit,
  SettingsOverview,
  SnippetPart,
  TerminalOpened,
  ToolchainDiscovery,
  ToolchainProfileView,
  ToolchainProposalView,
  TreeSort,
  TreeView,
  UpdateView,
  WebAuditEntry,
  WorkspaceListing,
  WorkspaceSettingsView,
} from "../ipc/types";
import {
  FIXED_ENDPOINTS,
  isFixedHostedKind,
  isHostedKind,
  isLocalKind,
  isProgramKind,
  NEW_CONNECTION_KINDS,
} from "../providers";
import {
  buildFixtures,
  type FixtureSession,
  HOSTILE,
  MOCK_WORKSPACE_TREE,
  OMGCODE_MOCK_FIXTURE_MARKER,
} from "./fixtures";
import { createMockReviews } from "./review";

/** In-memory stand-in for the Rust core. Used only by the development server. */
export const MOCK_BACKEND_NAME = OMGCODE_MOCK_FIXTURE_MARKER;

const CHAT_DURATION_MS = 2000;
const MOCK_REPLY_PIECES = ["This ", "is a ", "mock ", "reply."];
const TOKEN_LIFETIME_MS = 120_000;
const MOCK_ENDPOINT = "http://127.0.0.1:1234/v1";
/** The folder of the mock's Git worker program, as an extracted Windows release keeps it. */
const MOCK_WORKER_FOLDER = "C:\\Users\\you\\Downloads\\omgcode-windows-x86_64";
/** Core's `stale_revision` text, which a setup whose provider changed is refused with. */
const STALE_PROFILE_MESSAGE =
  "The settings changed since this window read them. Review the current values and try again.";
/** A mock session's record that follows the global default (a model chosen, no provider). */
const FOLLOW = Symbol("follow");
/** The models and efforts Rust offers for a Claude Code connection (ADR-0111). */
export const CLAUDE_CODE_MODELS = ["sonnet", "opus", "haiku", "fable", "sonnet[1m]", "opus[1m]"];
export const CLAUDE_CODE_EFFORTS: readonly ReasoningEffort[] = [
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
];

/** The endpoint label a Claude Code connection records for a session, as Rust writes it. */
function claudeCodeLabel(name: string): string {
  return `claude-code:${name}`;
}

/** What a session records for a profile: its endpoint, or a Claude Code connection's label. */
function sessionEndpoint(profile: { name: string; kind: string; endpoint: string | null }) {
  return isProgramKind(profile.kind) ? claudeCodeLabel(profile.name) : profile.endpoint;
}

/** Whether a session may choose the profile: one core lets be chosen, or a Claude Code one. */
function sessionSelectable(profile: {
  kind: string;
  selectable: boolean;
  endpoint: string | null;
}): boolean {
  return isProgramKind(profile.kind) || (profile.selectable && profile.endpoint !== null);
}
/** Every effort core accepts, in its order (ADR-0102). */
const REASONING_EFFORTS: readonly ReasoningEffort[] = [
  "none",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
];
/** The fixed hosted kinds whose documented endpoint takes `reasoning_effort`: core's `EFFORT_ENDPOINTS` (ADR-0102). */
const EFFORT_KINDS: ReadonlySet<FixedHostedKind> = new Set<FixedHostedKind>([
  "ollama_cloud",
  "openai",
  "google",
  "moonshot",
  "minimax",
  "open_router",
  "z_ai",
  "xai",
]);

interface Fail {
  code: string;
  message: string;
}

/**
 * A stand-in for core's `display_safe` (`escape_text` in `turn/review.rs`): control, zero-width,
 * and direction characters other than the line feed become `\u{xxxx}` escapes with at least four
 * hex digits, and a backslash that begins `u{` or stands before an escaped character becomes
 * `\u{5c}`, so literal text cannot forge an escape. Core's hidden-format list is longer; this
 * mock covers the common ones.
 */
function displaySafe(text: string): string {
  const hidden = (code: number): boolean =>
    (code < 0x20 && code !== 0x0a) ||
    (code >= 0x7f && code <= 0x9f) ||
    code === 0xad ||
    (code >= 0x200b && code <= 0x200f) ||
    (code >= 0x202a && code <= 0x202e) ||
    (code >= 0x2060 && code <= 0x2069) ||
    code === 0xfeff;
  const characters = Array.from(text);
  const escaped: boolean[] = new Array(characters.length).fill(false);
  // Right to left, so a backslash can see whether its successor is escaped.
  for (let index = characters.length - 1; index >= 0; index -= 1) {
    const character = characters[index] ?? "";
    escaped[index] =
      character === "\\"
        ? (characters[index + 1] === "u" && characters[index + 2] === "{") ||
          (escaped[index + 1] ?? false)
        : hidden(character.codePointAt(0) ?? 0);
  }
  return characters
    .map((character, index) => {
      if (!escaped[index]) {
        return character;
      }
      if (character === "\\") {
        return "\\u{5c}";
      }
      return `\\u{${(character.codePointAt(0) ?? 0).toString(16).padStart(4, "0")}}`;
    })
    .join("");
}

/** Core's credential markers (`looks_like_credential`), besides an AWS access key identifier. */
const CREDENTIAL_MARKERS = [
  "PRIVATE KEY-----",
  "sk-ant-",
  "sk-proj-",
  "ghp_",
  "gho_",
  "github_pat_",
  "glpat-",
  "xoxb-",
  "xoxp-",
];

/** The largest draft the preview accepts: four times the 2,048-byte save limit, as in Rust. */
const MAX_PREVIEW_BYTES = 4 * 2048;

function fail(code: string, message: string): never {
  const error: Fail = { code, message };
  throw error;
}

function str(args: Record<string, unknown>, key: string): string {
  const value = args[key];
  return typeof value === "string" ? value : fail("invalid_argument", `Missing ${key}.`);
}

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

/** Rust's bounds on a `workspace_entries` path (ADR-0083). */
const MOCK_PATH_DEPTH_MAX = 32;
const MOCK_COMPONENT_CHARS_MAX = 255;

/** Rust's bound on the patterns in a workspace's host allowlist (ADR-0098, ADR-0110). */
const MOCK_WEB_HOSTS_MAX = 100;
/** Rust's bound on the folders one workspace may be granted (ADR-0118). */
const MOCK_FOLDERS_MAX = 16;

/**
 * The platform the mock's toolchain profiles name. It matches its container grants, which exist
 * only on Windows, so every sample profile can be assigned.
 */
const MOCK_PLATFORM: ToolchainProfileView["platform"] = "windows";

/** Like core: suffixes that never name a public host, refused as a name or beneath one. */
const MOCK_WEB_HOST_RESERVED = [
  "localhost",
  "local",
  "internal",
  "home.arpa",
  "lan",
  "localdomain",
  "onion",
];

/** The canonical text of a typed host pattern, refused with core's stable `web_host_*` code. */
function mockWebHostPattern(text: string): string {
  if (text === "") {
    fail("web_host_empty", "the host pattern is empty");
  }
  if (Array.from(text).some((c) => c.charCodeAt(0) > 0x7f)) {
    fail("web_host_not_ascii", "the host pattern must be ASCII");
  }
  const lowered = text.toLowerCase();
  const unwrapped = lowered.endsWith(".") ? lowered.slice(0, -1) : lowered;
  const wildcard = unwrapped.startsWith("*.");
  const name = wildcard ? unwrapped.slice(2) : unwrapped;
  if (name === "") {
    fail("web_host_empty", "the host pattern is empty");
  }
  if (name.length > 253) {
    fail("web_host_too_long", "the host pattern is longer than 253 bytes");
  }
  if (!/^[a-z0-9.-]*$/.test(name)) {
    fail("web_host_bad_character", "use only letters, digits, hyphens, dots, and one leading `*.`");
  }
  const labels = name.split(".");
  if (labels.some((l) => l === "" || l.length > 63 || l.startsWith("-") || l.endsWith("-"))) {
    fail(
      "web_host_bad_label",
      "each label must be 1 to 63 bytes and must not start or end with a hyphen",
    );
  }
  const last = labels[labels.length - 1] ?? "";
  if (/^[0-9]+$/.test(last) || /^0x[0-9a-f]*$/.test(last)) {
    fail("web_host_ip_literal", "an IP address is not a host pattern");
  }
  if (MOCK_WEB_HOST_RESERVED.some((s) => name === s || name.endsWith(`.${s}`))) {
    fail("web_host_reserved", "local and private names are not allowed");
  }
  if (labels.length < 2) {
    fail("web_host_too_few_labels", "the pattern needs at least two labels after any `*.`");
  }
  return wildcard ? `*.${name}` : name;
}

/** Lists one directory of the fake workspace, refusing a path as Rust does. */
function mockWorkspaceEntries(path: unknown): WorkspaceListing {
  if (!Array.isArray(path) || path.length > MOCK_PATH_DEPTH_MAX) {
    fail("invalid_request", "The folder path is not acceptable.");
  }
  let directory: Record<string, unknown> = MOCK_WORKSPACE_TREE;
  for (const part of path) {
    if (
      typeof part !== "string" ||
      part === "" ||
      part === "." ||
      part === ".." ||
      part.toLowerCase() === ".omgcode" ||
      // A separator or NUL, as Rust refuses; the digit zero is an ordinary character.
      part.includes("/") ||
      part.includes("\\") ||
      part.includes("\u0000") ||
      part.length > MOCK_COMPONENT_CHARS_MAX
    ) {
      fail("invalid_request", "The folder path is not acceptable.");
    }
    const next = Object.hasOwn(directory, part) ? directory[part] : undefined;
    if (typeof next !== "object" || next === null) {
      fail("invalid_request", "The folder could not be listed.");
    }
    directory = next as Record<string, unknown>;
  }
  const entries = Object.entries(directory).map(([name, value]) => ({
    name,
    kind: value === null ? ("file" as const) : ("directory" as const),
    lossy: false,
    // Every mock name passes Rust's checks, so folders can be listed and files viewed (ADR-0155).
    openable: true,
  }));
  entries.sort(
    (a, b) =>
      Number(a.kind !== "directory") - Number(b.kind !== "directory") ||
      a.name.toLowerCase().localeCompare(b.name.toLowerCase()),
  );
  return { entries, truncated: false };
}
/** Changed files the mock's Git status lists that are not in its file tree. */
const MOCK_GIT_ONLY_FILES = ["src/main.rs", "src/merge.rs", "notes/<b>x</b>.txt"];

/** The mock's applications for every file (ADR-0155); Rust lists the desktop's own. */
export const MOCK_FILE_HANDLERS: readonly FileHandlerView[] = [
  { id: "org.example.editor.desktop", name: "Mock Editor", default: true },
  { id: "org.example.viewer.desktop", name: "Mock Viewer", default: false },
];

/**
 * Resolves a `workspace_file_*` path as Rust would (ADR-0155): non-empty, each component
 * acceptable, naming a file of the mock tree or a file the mock's Git status lists.
 */
function mockWorkspaceFile(path: unknown): string[] {
  if (!Array.isArray(path) || path.length === 0 || path.length > MOCK_PATH_DEPTH_MAX) {
    fail("invalid_request", "The file path is not acceptable.");
  }
  let node: unknown = MOCK_WORKSPACE_TREE;
  for (const part of path) {
    if (
      typeof part !== "string" ||
      part === "" ||
      part === "." ||
      part === ".." ||
      part.toLowerCase() === ".omgcode" ||
      part.includes("/") ||
      part.includes("\\") ||
      part.includes("\u0000") ||
      part.length > MOCK_COMPONENT_CHARS_MAX
    ) {
      fail("invalid_request", "The file path is not acceptable.");
    }
    const directory =
      typeof node === "object" && node !== null ? (node as Record<string, unknown>) : {};
    node = Object.hasOwn(directory, part) ? directory[part] : undefined;
  }
  const parts = path as string[];
  if (node === null || MOCK_GIT_ONLY_FILES.includes(parts.join("/"))) {
    return parts;
  }
  if (typeof node === "object") {
    fail(
      "invalid_request",
      "The file could not be read. Only an ordinary file inside the workspace, not a folder, link, or special file, can be opened.",
    );
  }
  fail("not_found", "file not found");
}

function mockFileView(path: unknown): FileView {
  const parts = mockWorkspaceFile(path);
  const name = parts[parts.length - 1] ?? "";
  const max_bytes = 1024 * 1024;
  // The tree's markup-named entry stands in for an image.
  if (name === HOSTILE.img) {
    return { state: "binary", text: "", max_bytes };
  }
  if (name === "Cargo.toml") {
    return { state: "too_large", text: "", max_bytes };
  }
  const text = `// ${parts.join("/")}\n// A mock file. <script>alert(1)</script> stays text.\n\nfn main() {\n    println!("hello");\n}\n`;
  return { state: "text", text, max_bytes };
}

/**
 * A fixed comparison with `HEAD` (ADR-0160) for every text file: a changed line, a long line for
 * Wrap lines, and a removed and an added block. The untracked file is new; the tree's
 * markup-named entry and `Cargo.toml` stand in for a binary and a large side.
 */
function mockFileDiff(path: unknown): FileDiffView {
  const parts = mockWorkspaceFile(path);
  const name = parts[parts.length - 1] ?? "";
  const max_bytes = 1024 * 1024;
  const empty: FileDiffView = {
    state: "text",
    note: null,
    in_head: true,
    old_text: "",
    new_text: "",
    runs: [],
    line_endings_normalized: false,
    max_bytes,
  };
  if (name === HOSTILE.img) {
    return { ...empty, state: "binary" };
  }
  if (name === "Cargo.toml") {
    return { ...empty, state: "too_large" };
  }
  const header = `// ${parts.join("/")}\n`;
  if (parts[0] === "notes") {
    return {
      ...empty,
      in_head: false,
      new_text: `${header}A new note. <script>alert(1)</script> stays text.\n`,
      runs: [{ kind: "added", lines: 2 }],
    };
  }
  const long =
    'let message = "A long line that wraps when Wrap lines is on, so the end of each visual row it continues past shows a mark";';
  return {
    ...empty,
    old_text: `${header}fn main() {\n    println!("hello");\n    let old = 1;\n    let gone = 2;\n}\n`,
    new_text: `${header}fn main() {\n    println!("hello, world");\n    ${long}\n}\n\nfn added() {}\n`,
    runs: [
      { kind: "same", lines: 2 },
      { kind: "removed", lines: 3 },
      { kind: "added", lines: 2 },
      { kind: "same", lines: 1 },
      { kind: "added", lines: 2 },
    ],
  };
}

function snippet(text: string, query: string): SnippetPart[] | null {
  const index = text.toLowerCase().indexOf(query.toLowerCase());
  if (index < 0) {
    return null;
  }
  const start = Math.max(0, index - 40);
  const end = Math.min(text.length, index + query.length + 40);
  const parts: SnippetPart[] = [];
  const before = text.slice(start, index);
  const after = text.slice(index + query.length, end);
  if (before !== "") {
    parts.push({ text: (start > 0 ? "\u2026" : "") + before, matched: false });
  }
  parts.push({ text: text.slice(index, index + query.length), matched: true });
  if (after !== "") {
    parts.push({ text: after + (end < text.length ? "\u2026" : ""), matched: false });
  }
  return parts;
}

interface ChatRecord {
  status: ChatStatus;
  timer: ReturnType<typeof setTimeout> | null;
  deltaTimers: Array<ReturnType<typeof setTimeout>>;
  preview: string;
}

/** The object a caller passes as `on_event`: a plain stand-in for a Tauri channel. */
interface Subscriber {
  onmessage: (value: unknown) => void;
}

function isSubscriber(value: unknown): value is Subscriber {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { onmessage?: unknown }).onmessage === "function"
  );
}

/** The composer's compaction slider range (ADR-0080), as Rust reports it. */
const COMPACT_MIN = 128_000;
const COMPACT_MAX = 1_000_000;
/** Largest context size a save accepts (ADR-0126): twice the slider's largest threshold. */
const CONTEXT_TOKENS_MAX = 2_000_000;
/** The bound Rust puts on each saved custom instruction text, in UTF-8 bytes. */
const INSTRUCTIONS_MAX_BYTES = 16 * 1024;
/** The largest value of Rust's `u32`, the type of the output reserve. */
const U32_MAX = 4_294_967_295;
/** Bytes of Rust's `Workspace instructions:` heading line. */
const WORKSPACE_HEADING_BYTES = 24;
/** Bytes both headings and the blank line between the texts add. */
const BOTH_HEADINGS_BYTES = 47;

/** The one saved chat defaults file: the settings window's fields and the composer's. */
type MockPreferences = ChatBudgets & ComposerPreferences & { model: string };

const BUILT_IN_PREFERENCES: MockPreferences = {
  model: "qwen2.5-coder",
  // The built-in chat budgets of the real backend (ADR-0129, ADR-0150).
  context_tokens: 1_100_000,
  max_output_tokens: 256_000,
  max_tool_calls: 500,
  turn_timeout_seconds: 1800,
  request_timeout_seconds: 1800,
  instructions: "",
  compact_threshold: 400_000,
  auto_compact: true,
  enter_to_send: true,
};

/** A sample toolchain proposal of the mock's discovery (ADR-0103). */
interface MockProposal {
  family: ToolchainProposalView["family"];
  family_label: string;
  name: string;
  version: string | null;
  roots: string[];
  path_entries: string[];
  environment: Array<{ name: string; value: string }>;
  notes: string[];
}

const MOCK_OFFLINE_NOTE =
  "Runs are offline unless the trusted CLI passes --network, and model runs never are. Dependencies that are not already in the workspace, such as crates from crates.io, fail to download.";

const MOCK_PROPOSALS: readonly MockProposal[] = [
  {
    family: "rust",
    family_label: "Rust",
    name: "rust",
    version: "stable-x86_64-unknown-linux-gnu",
    roots: ["/home/dev/.rustup/toolchains/stable-x86_64-unknown-linux-gnu", "/usr"],
    path_entries: ["/home/dev/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin", "/usr/bin"],
    environment: [],
    notes: [MOCK_OFFLINE_NOTE],
  },
  {
    family: "go",
    family_label: "Go",
    name: "go",
    version: "1.23.4",
    roots: ["/usr/local/go", "/usr"],
    path_entries: ["/usr/local/go/bin", "/usr/bin"],
    environment: [
      { name: "GOROOT", value: "/usr/local/go" },
      { name: "GOTOOLCHAIN", value: "local" },
      { name: "GOENV", value: "off" },
      { name: "GOFLAGS", value: "-buildvcs=false" },
    ],
    notes: [MOCK_OFFLINE_NOTE],
  },
  {
    family: "python",
    family_label: "Python",
    name: "python",
    version: "3.12",
    roots: ["/usr"],
    path_entries: ["/usr/bin"],
    environment: [],
    notes: [],
  },
  {
    family: "java",
    family_label: "Java",
    name: "java",
    version: "21.0.2",
    roots: ["/usr/lib/jvm/java-21-openjdk-amd64", "/usr"],
    path_entries: ["/usr/lib/jvm/java-21-openjdk-amd64/bin", "/usr/bin"],
    environment: [{ name: "JAVA_HOME", value: "/usr/lib/jvm/java-21-openjdk-amd64" }],
    notes: [
      "This is a Java runtime without javac; it runs Java programs but cannot compile them.",
      "Not acceptance-tested: OMGCode has not run this family's build inside the confined runner.",
    ],
  },
];

/** Whether `inner` is the folder `outer` or lies beneath it, by the recorded path text. */
function mockHolds(outer: string, inner: string): boolean {
  return inner === outer || inner.startsWith(outer.endsWith("/") ? outer : `${outer}/`);
}

/**
 * Like core (ADR-0107): the grants of `workspaceId` that end when a profile with the read-only
 * `roots` leaves it. A candidate is a read-execute grant on one of those roots or on a folder that
 * holds one. It is kept while a folder in `needs`, the roots of the profiles still assigned and the
 * package cache root, relies on it: that folder is the grant's own, or lies beneath it while no
 * other active grant of the workspace outside the candidates is on or above that folder.
 * A candidate may be in any state: core revokes a pending or revoking grant too, and keeps it,
 * `revoking`, only when its access-list change fails, which the mock, like its revoke command,
 * never models.
 */
export function mockReleasedGrants(
  grants: readonly ContainerGrantView[],
  workspaceId: string,
  roots: readonly string[],
  needs: readonly string[],
): ContainerGrantView[] {
  const own = grants.filter((grant) => grant.workspace_id === workspaceId);
  const candidates = own.filter(
    (grant) =>
      grant.access === "read_execute" && roots.some((root) => mockHolds(grant.directory, root)),
  );
  const cover = own.filter((grant) => grant.state === "active" && !candidates.includes(grant));
  const needed = (grant: ContainerGrantView): boolean =>
    needs.some(
      (folder) =>
        folder === grant.directory ||
        (mockHolds(grant.directory, folder) &&
          !cover.some((other) => mockHolds(other.directory, folder))),
    );
  return candidates.filter((grant) => !needed(grant));
}

/** A stable sample digest: 64 copies of one hex digit. */
function mockDigest(index: number): string {
  return ((index % 15) + 1).toString(16).repeat(64);
}

/** Creates a fresh mock core. `now` supplies milliseconds since the epoch. */
export function createMockBackend(now: () => number = Date.now): { invoke: Invoker } {
  const { groups, sessions } = buildFixtures(now());
  const byId = new Map<string, FixtureSession>(sessions.map((s) => [s.summary.session_id, s]));
  const chats = new Map<string, ChatRecord>();
  const tokens = new Map<string, { id: string; expires: number }>();
  let subscriber: Subscriber | null = null;
  /** The mock's terminals: a fake shell that runs nothing (ADR-0124). */
  const terminals = new Map<string, { sink: Subscriber; line: string }>();
  /** Counts every terminal ever opened, so an identifier is never reused after a close. */
  let terminalSerial = 0;
  /** The saved chat defaults, as Rust keeps them in one file; `null` until something is saved. */
  let savedPreferences: MockPreferences | null = null;
  let nextSkillFolder = 0;
  let nextReviewSkillFolder = 0;
  let mockFolders = 0;
  // Grant identifiers come from this counter, never from the list's length, so a revoked
  // grant's identifier is never reused (core gives each grant a new UUID).
  let grantsMade = 0;
  let foldersMade = 0;
  /** The next sample folder a mock dialog "chooses". */
  const nextMockFolder = (kind: string): string => {
    mockFolders += 1;
    return `/opt/mock/${kind}-${mockFolders}`;
  };
  /**
   * Each session's own provider (a profile name, `null` for the default), the endpoint confirmed
   * for it, as Rust records it, the identity of the profile it confirmed, and its model.
   */
  type SessionChoice = {
    profile: string | null | typeof FOLLOW;
    endpoint: string | null;
    profileId: number | null;
    model: string;
    effort: ReasoningEffort | null;
  };
  const sessionChoices = new Map<string, SessionChoice>();
  let sessionSetup: { choices: SessionChoice; result: SessionSetup } | null = null;
  let setupCount = 0;
  /**
   * Each recorded profile's identity, as core's profile identifier: a profile removed and added
   * again under the same name is another object, so another identity.
   */
  const profileIds = new WeakMap<object, number>();
  let lastProfileId = 0;
  function identityOf(profile: object): number {
    let id = profileIds.get(profile);
    if (id === undefined) {
      lastProfileId += 1;
      id = lastProfileId;
      profileIds.set(profile, id);
    }
    return id;
  }
  /** The workspace each session created here belongs to, as core records it. */
  const sessionWorkspaces = new Map<string, string>();
  const settings: SettingsOverview = initialSettings();
  const nowUnix = (): number => Math.floor(now() / 1000);
  /** The update check (ADR-0162): off until turned on, then a newer version is found. */
  const updates: UpdateView = {
    enabled: false,
    current_version: "0.0.0-mock",
    state: "off",
    latest_version: null,
    checked_at: null,
    packages: [],
    dismissed: false,
    error: null,
  };
  /** Saved memories (ADR-0169): kept in this mock only, with Rust's revision checks. */
  const memories: MemoriesView = {
    use_memories: true,
    proposals: true,
    error: null,
    workspaces: [],
    memories: [],
    max_text_bytes: 2048,
    max_memories: 500,
  };
  let lastMemoryId = 0;
  function memoriesView(): MemoriesView {
    memories.workspaces = settings.workspaces
      .filter((w) => w.parent_workspace_id === null)
      .map((w) => ({ workspace_id: w.workspace_id, folder_display: w.folder_display }));
    // As Rust does, each memory's registration is read now, not kept from
    // when it was saved, and the list text escapes invisible characters.
    const registered = new Set(settings.workspaces.map((w) => w.workspace_id));
    for (const memory of memories.memories) {
      memory.workspace_registered =
        memory.workspace_id !== null && registered.has(memory.workspace_id);
      memory.display_text = displaySafe(memory.text);
    }
    return clone(memories);
  }
  function memoryFields(
    args: Record<string, unknown>,
  ): Omit<
    MemoryView,
    | "id"
    | "revision"
    | "source"
    | "source_session_id"
    | "created_at"
    | "updated_at"
    | "workspace_registered"
    | "display_text"
  > {
    // Core's `check_text`: trimmed, not empty, at most the save limit, no control character but
    // a line feed or tab, and none of the credential markers it knows.
    const text = typeof args.text === "string" ? trimLikeRust(args.text) : "";
    if (text.length === 0) {
      fail("memory_text_invalid", "A memory needs some text.");
    }
    if (utf8Length(text) > memories.max_text_bytes) {
      fail("memory_text_invalid", "A memory can be at most 2 KiB of text.");
    }
    if (
      Array.from(text).some((char) => {
        const code = char.codePointAt(0) ?? 0;
        return (code < 0x20 || (code >= 0x7f && code <= 0x9f)) && char !== "\n" && char !== "\t";
      })
    ) {
      fail(
        "memory_text_invalid",
        "A memory cannot contain control characters other than line breaks and tabs.",
      );
    }
    if (
      CREDENTIAL_MARKERS.some((marker) => text.includes(marker)) ||
      /AKIA[A-Z0-9]{16}/.test(text)
    ) {
      fail(
        "memory_looks_like_credential",
        "The text looks like a credential, and memories never store credentials.",
      );
    }
    const workspace = typeof args.workspace_id === "string" ? args.workspace_id : null;
    const scope = args.scope === "workspace" ? "workspace" : "global";
    if ((scope === "workspace") !== (workspace !== null)) {
      fail("invalid_request", "A workspace memory names one workspace, and a global memory none.");
    }
    return {
      scope,
      workspace_id: workspace,
      text,
      enabled: args.enabled === true,
      always: args.always === true,
    };
  }
  function memoryAt(args: Record<string, unknown>): MemoryView {
    const found = memories.memories.find((m) => m.id === args.id);
    if (found === undefined) {
      fail("memory_not_found", "No memory has this identifier.");
    }
    if (found.revision !== args.revision) {
      fail("memory_conflict", "The memory changed since it was read; reload and try again.");
    }
    return found;
  }
  function checkUpdates(): void {
    updates.state = "available";
    updates.latest_version = "999.0.0";
    updates.checked_at = new Date(now()).toISOString();
    updates.packages = [
      { name: "omgcode-999.0.0-fedora45-x86_64.rpm", size: 31457280, recommended: true },
      { name: "omgcode-999.0.0-ubuntu-x86_64.tar.gz", size: 29360128, recommended: false },
    ];
  }

  const approvals: ApprovalView[] = [
    approval("a1", "command", "cargo test -p omgcode-core", 600, 1, "Fix a flaky CI test"),
    approval(
      "a2",
      "file_write",
      `multi-edit src/lib.rs (2 edits): 120 -> 118 bytes ${HOSTILE.script}`,
      300,
      1,
      "Refactor the session index",
    ),
    approval(
      "a3",
      "file_write",
      "Replace 1 occurrence in src/main.rs",
      900,
      9,
      `${HOSTILE.rtl} review`,
    ),
    approval(
      "a4",
      "network",
      "Fetch https://docs.example.com/guide?page=2",
      450,
      1,
      "Read the API guide",
    ),
  ];

  function approval(
    id: string,
    operation: ApprovalView["operation"],
    summaryText: string,
    ttl: number,
    n: number,
    title: string,
  ): ApprovalView {
    return {
      id,
      session_id: `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`,
      session_title: title,
      folder_display: "C:\\work\\omgcode",
      operation,
      summary: summaryText,
      state: "pending",
      created_unix: Math.floor(now() / 1000) - 30,
      expires_unix: Math.floor(now() / 1000) + ttl,
      request_sha256: id.padEnd(64, "0"),
      writers_stopped: false,
    };
  }

  function emit(event: ChatEvent): void {
    try {
      subscriber?.onmessage(event);
    } catch {
      // A failing subscriber must not break the mock turn.
    }
  }

  function clearDeltas(record: ChatRecord): void {
    for (const timer of record.deltaTimers) {
      clearTimeout(timer);
    }
    record.deltaTimers = [];
  }

  /** Pushes text from the fake shell as the base64 of its bytes, as Rust does. */
  function terminalSay(id: string, text: string): void {
    const sink = terminals.get(id)?.sink;
    if (sink === undefined) {
      return;
    }
    const bytes = new TextEncoder().encode(text);
    sink.onmessage({
      kind: "output",
      terminal_id: id,
      data: btoa(String.fromCharCode(...bytes)),
    });
  }

  function terminalOpen(args: Record<string, unknown>): TerminalOpened {
    const sink = args.on_event;
    const sessionId = str(args, "session_id");
    session(sessionId);
    if (reviews.isReview(sessionId)) {
      fail("terminal_unavailable", "A review session has no terminal.");
    }
    if (!isSubscriber(sink)) {
      fail("invalid_argument", "Missing on_event.");
    }
    if (terminals.size >= 4) {
      fail("invalid_request", "4 terminals are open. Close one to start another.");
    }
    terminalSerial += 1;
    const id = `00000000-0000-4000-8000-${String(terminalSerial).padStart(12, "0")}`;
    terminals.set(id, { sink, line: "" });
    // Like Rust, output is pushed after the command has resolved.
    void Promise.resolve().then(() =>
      terminalSay(id, "mock shell: it echoes what you type and runs nothing.\r\n$ "),
    );
    return { terminal_id: id, shell: "mock-shell", folder: "/mock/workspace" };
  }

  function terminalInput(args: Record<string, unknown>): null {
    const id = str(args, "terminal_id");
    const shell = terminals.get(id) ?? fail("not_found", "The terminal was not found.");
    for (const character of str(args, "data")) {
      if (character === "\r") {
        const line = shell.line;
        shell.line = "";
        if (line === "exit") {
          shell.sink.onmessage({ kind: "exited", terminal_id: id, code: 0 });
          return null;
        }
        terminalSay(id, `\r\nmock: ${line}\r\n$ `);
      } else if (character === "\x7f") {
        if (shell.line !== "") {
          shell.line = shell.line.slice(0, -1);
          terminalSay(id, "\b \b");
        }
      } else if (character >= " ") {
        shell.line += character;
        terminalSay(id, character);
      }
    }
    return null;
  }

  function subscribe(value: unknown): null {
    if (!isSubscriber(value)) {
      fail("invalid_argument", "Missing on_event.");
    }
    subscriber = value;
    // Like the core, push after the command has resolved: replay every running turn.
    void Promise.resolve().then(() => {
      for (const [id, record] of chats) {
        if (record.status.state !== "running" && record.status.state !== "cancelling") {
          continue;
        }
        emit({ kind: "request_started", session_id: id, request: 1 });
        if (record.preview !== "") {
          emit({ kind: "delta", session_id: id, request: 1, text: record.preview });
        }
      }
    });
    return null;
  }

  function session(id: string): FixtureSession {
    return byId.get(id) ?? fail("not_found", "No such session.");
  }

  function tree(view: TreeView, sort: TreeSort, descending: boolean): unknown {
    const key = (s: SessionSummary): string =>
      sort === "title"
        ? s.title.toLowerCase()
        : ((sort === "created" ? s.created_at : s.updated_at) ?? "");
    const out = groups
      .map((g) => ({
        group_id: g.group_id,
        folder_display: g.folder_display,
        sessions: g.session_ids
          .map((id) => session(id).summary)
          .filter((s) => (view === "archived") === s.archived)
          .sort((a, b) => key(a).localeCompare(key(b)) * (descending ? -1 : 1)),
      }))
      .filter((g) => g.sessions.length > 0);
    // A review session is never in a group (ADR-0144): the tree lists it under `reviews`.
    const reviewList = reviews
      .sessions()
      .map((item) => item.summary)
      .filter((s) => (view === "archived") === s.archived)
      .sort((a, b) => key(a).localeCompare(key(b)) * (descending ? -1 : 1));
    return clone({
      groups: out,
      reviews: reviewList,
      indexed_sessions: sessions.length,
      skipped_entries: 1,
    });
  }

  function search(query: string, view: TreeView, limit: number): unknown {
    const hits: SearchHit[] = [];
    let truncated = false;
    const q = query.trim();
    const places: Array<{ folder: string; ids: string[] }> = [
      ...groups.map((g) => ({ folder: g.folder_display, ids: g.session_ids })),
      { folder: "", ids: reviews.sessions().map((item) => item.summary.session_id) },
    ];
    for (const group of places) {
      for (const id of group.ids) {
        const item = session(id);
        if ((view === "archived") !== item.summary.archived) {
          continue;
        }
        const found: Array<Omit<SearchHit, "session" | "folder_display">> = [];
        const titleHit = snippet(item.summary.title, q);
        if (titleHit !== null) {
          found.push({ seq: null, role: "title", snippet: titleHit });
        }
        for (const entry of item.entries) {
          if (entry.kind === "message" || entry.kind === "context_compacted") {
            const text = entry.kind === "message" ? entry.text : entry.summary;
            const part = snippet(text, q);
            if (part !== null) {
              found.push({
                seq: entry.seq,
                role: entry.kind === "message" ? entry.role : "summary",
                snippet: part,
              });
            }
          }
        }
        for (const hit of found.slice(0, 3)) {
          if (hits.length >= limit) {
            truncated = true;
            break;
          }
          hits.push({ session: clone(item.summary), folder_display: group.folder, ...hit });
        }
      }
    }
    return { hits, truncated };
  }

  function transcript(id: string, after: number | null, limit: number): unknown {
    const item = session(id);
    if (item.summary.status === "busy") {
      fail("busy", "Another process holds this journal.");
    }
    if (item.summary.status === "invalid") {
      fail("invalid_journal", "The journal failed validation.");
    }
    const rest = item.entries.filter((e) => e.seq > (after ?? 0));
    const page = rest.slice(0, limit);
    const last = page[page.length - 1];
    const group = groups.find((g) => g.session_ids.includes(id));
    return clone({
      session: item.summary,
      folder_display: group?.folder_display ?? "",
      entries: page,
      next_after_seq: rest.length > page.length && last !== undefined ? last.seq : null,
      incomplete_tail: item.incomplete_tail && rest.length <= limit,
    });
  }

  function append(item: FixtureSession, role: "user" | "assistant", text: string): void {
    const last = item.entries[item.entries.length - 1];
    item.entries.push({
      seq: (last?.seq ?? 0) + 1,
      timestamp: new Date(now()).toISOString(),
      kind: "message",
      role,
      source: "chat",
      text,
      call_id: null,
    });
    item.summary.event_count = item.entries.length;
    item.summary.updated_at = new Date(now()).toISOString();
  }

  /** Records the request manifest, so a reply is labelled with the model as in a real journal. */
  function appendManifest(item: FixtureSession, model: string): void {
    const last = item.entries[item.entries.length - 1];
    item.entries.push({
      seq: (last?.seq ?? 0) + 1,
      timestamp: new Date(now()).toISOString(),
      kind: "request_manifest",
      request_id: `mock-${item.entries.length}`,
      model,
      prompt_version: "mock",
      tools: [],
    });
  }

  function settle(id: string, record: ChatRecord, modelFails: boolean, cancelled: boolean): void {
    finishTurn(id, record, modelFails, cancelled);
    emit({ kind: "finished", session_id: id });
  }

  function finishTurn(
    id: string,
    record: ChatRecord,
    modelFails: boolean,
    cancelled: boolean,
  ): void {
    const item = session(id);
    item.summary.status = "idle";
    record.timer = null;
    clearDeltas(record);
    if (modelFails) {
      record.status = {
        session_id: id,
        state: "failed",
        outcome: null,
        error: {
          code: "provider_unreachable",
          message: "The model endpoint could not be reached.",
        },
      };
      return;
    }
    append(item, "assistant", cancelled ? "(cancelled)" : "This is a mock reply.");
    const outcome: ChatOutcome = {
      finish_reason: cancelled ? "cancelled" : "stop",
      tools_mode: "disabled",
      tools_disabled_reason: "workspace has model tools turned off",
      rounds: 1,
      tool_calls: 0,
      withheld_tool_results: 0,
      context: {
        estimated_tokens: 1200,
        trigger_tokens: 6000,
        context_tokens: 8192,
        compacted: false,
      },
    };
    record.status = { session_id: id, state: "completed", outcome, error: null };
  }

  function chatSend(id: string, message: string, settings: ChatSettings): ChatStatus {
    const item = session(id);
    reviews.requireOpen(id);
    if (item.summary.status !== "idle" || item.summary.archived) {
      fail("session_not_idle", "The session cannot take a message now.");
    }
    if (staleChoice(id)) {
      fail(
        "session_connection_stale",
        "The connection chosen for this session changed or was removed. Choose the provider again, then send.",
      );
    }
    if (settings.endpoint !== effectiveConnection(id).endpoint) {
      fail(
        "connection_changed",
        "The model connection changed in settings. Check the model name, then send again.",
      );
    }
    if (message.trim() === "" || settings.model.trim() === "") {
      fail("invalid_argument", "A message and a model are required.");
    }
    const effort = settings.reasoning_effort ?? null;
    if (effort !== null && !acceptedEfforts(id).includes(effort)) {
      fail("invalid_request", "This connection does not take a reasoning effort.");
    }
    reviews.noteTurn(id);
    appendManifest(item, settings.model);
    append(item, "user", message);
    item.summary.status = "running";
    const record: ChatRecord = {
      status: { session_id: id, state: "running", outcome: null, error: null },
      timer: null,
      deltaTimers: [],
      preview: "",
    };
    record.timer = setTimeout(
      () => settle(id, record, settings.model === "fail", false),
      CHAT_DURATION_MS,
    );
    chats.set(id, record);
    emit({ kind: "request_started", session_id: id, request: 1 });
    MOCK_REPLY_PIECES.forEach((piece, index) => {
      const at = (CHAT_DURATION_MS * (index + 1)) / (MOCK_REPLY_PIECES.length + 1);
      record.deltaTimers.push(
        setTimeout(() => {
          record.preview += piece;
          emit({ kind: "delta", session_id: id, request: 1, text: piece });
        }, at),
      );
    });
    return clone(record.status);
  }

  function chatCancel(id: string): ChatStatus {
    const record = chats.get(id);
    if (record === undefined || record.status.state !== "running") {
      fail("not_running", "No turn is running.");
    }
    if (record.timer !== null) {
      clearTimeout(record.timer);
    }
    clearDeltas(record);
    session(id).summary.status = "idle";
    record.timer = null;
    record.status = {
      session_id: id,
      state: "failed",
      outcome: null,
      error: { code: CANCELLED_CODE, message: "turn was cancelled" },
    };
    emit({ kind: "finished", session_id: id });
    return clone(record.status);
  }

  function detail(id: string): ApprovalDetail {
    const view = approvals.find((a) => a.id === id) ?? fail("not_found", "No such approval.");
    const pending = view.state === "pending";
    // A decided record is shown from the records, never stale (ADR-0167).
    const stale = pending && view.id === "a3";
    const issueToken = pending && !stale;
    const token = issueToken ? `token-${id}-${now()}` : null;
    if (token !== null) {
      for (const [key, value] of tokens) {
        if (value.id === id) {
          tokens.delete(key);
        }
      }
      tokens.set(token, { id, expires: now() + TOKEN_LIFETIME_MS });
    }
    const networkFields = [
      { label: "URL", value: "https://docs.example.com/guide?page=2", multiline: false },
      { label: "Host", value: "docs.example.com", multiline: false },
      { label: "Host on the allowlist now", value: "no", multiline: false },
      { label: "Offset", value: "0", multiline: false },
      { label: "Maximum bytes", value: "12288", multiline: false },
    ];
    const fields =
      view.operation === "network"
        ? networkFields
        : view.operation === "command"
          ? [
              { label: "Program", value: "cargo", multiline: false },
              {
                label: "Arguments",
                value: `test\n-p\nomgcode-core\n${HOSTILE.img}`,
                multiline: true,
              },
              { label: "Working folder", value: view.folder_display ?? "", multiline: false },
            ]
          : [
              { label: "File", value: "src/lib.rs", multiline: false },
              { label: "Edits", value: "2", multiline: false },
              { label: "Old text 1", value: `fn old() {}\n${HOSTILE.script}`, multiline: true },
              { label: "New text 1", value: "fn new() {}", multiline: true },
              { label: "Old text 2", value: "const A: u8 = 1;", multiline: true },
              { label: "New text 2", value: "const A: u8 = 2;", multiline: true },
            ];
    if (!pending) {
      return clone({
        approval: view,
        binding: "recorded",
        tool: toolOf(view),
        // A decided record repeats nothing read live, such as the allowlist.
        fields: fields.filter((field) => field.label !== "Host on the allowlist now"),
        review_token: null,
        waiting: false,
        allow_host: null,
      });
    }
    return clone({
      approval: view,
      binding: stale ? "stale" : "exact",
      tool: stale ? null : toolOf(view),
      fields: stale ? [] : fields,
      review_token: token,
      waiting: !stale && (view.operation === "command" || view.operation === "network"),
      // As if Web fetch were Allow and the host unlisted, so Allow host shows (ADR-0110).
      allow_host:
        issueToken && view.operation === "network"
          ? { state: "offered", host: "docs.example.com" }
          : null,
    });
  }

  function toolOf(view: ApprovalView): string {
    if (view.operation === "command") {
      return "workspace_run_command";
    }
    return view.operation === "network" ? "web_fetch" : "workspace_multi_edit_file";
  }

  function decide(args: Record<string, unknown>): ApprovalView {
    const view =
      approvals.find((a) => a.id === str(args, "id")) ?? fail("not_found", "No such approval.");
    if (view.state !== "pending" || view.expires_unix <= nowUnix()) {
      fail("approval_not_pending", "The approval is not pending.");
    }
    if (args.decision === "deny") {
      view.state = "denied";
      return clone(view);
    }
    const token = typeof args.review_token === "string" ? tokens.get(args.review_token) : undefined;
    if (token === undefined || token.id !== view.id) {
      fail("review_mismatch", "The review token does not match this approval.");
    }
    if (token.expires <= now()) {
      fail("review_expired", "The review token expired.");
    }
    tokens.delete(str(args, "review_token"));
    if (args.decision === "allow_host") {
      // Rust spends the token first, then needs the host its review kept; the mock has no
      // native dialog and records no host.
      if (view.operation !== "network") {
        fail("allow_host_unavailable", "This review offered no host to allow.");
      }
      view.state = "approved";
      return clone(view);
    }
    if (view.operation === "file_write" && args.writers_stopped !== true) {
      fail("writers_not_stopped", "Confirm that other writers are stopped.");
    }
    view.state = "approved";
    view.writers_stopped = args.writers_stopped === true;
    return clone(view);
  }

  /**
   * Redeems the new-session dialog's setup, which is single use, as core's `take_session_setup`
   * does for `session_create` and `review_start`: it takes the setup first, then inspects the
   * provider again, so a profile removed or replaced since the setup refuses the call and the
   * operator has to choose the provider again.
   */
  function redeemSetup(selected: SessionSetupChoice): SessionChoice {
    if (sessionSetup === null || selected.setup_id !== sessionSetup.result.setup_id) {
      fail("invalid_request", "Provider setup expired. Choose the provider again.");
    }
    const effort = selected.reasoning_effort;
    if (effort !== null && !sessionSetup.result.reasoning_efforts.includes(effort)) {
      fail("invalid_request", "This connection does not take that reasoning effort.");
    }
    const prepared = sessionSetup;
    sessionSetup = null;
    if (!setupProfileCurrent(prepared.choices)) {
      fail("stale_revision", STALE_PROFILE_MESSAGE);
    }
    return { ...prepared.choices, model: selected.model, effort };
  }

  /** The pull request reviews (ADR-0144): the six `review_*` commands and the sessions they make. */
  const reviews = createMockReviews<SessionChoice>({
    now,
    settings,
    sessions,
    byId,
    redeem: redeemSetup,
    adopt: (sessionId, choice) => {
      sessionChoices.set(sessionId, choice);
    },
    stopTurn: (sessionId) => {
      if (chats.get(sessionId)?.status.state === "running") {
        chatCancel(sessionId);
      }
    },
  });

  const invoke: Invoker = (command, args) => {
    try {
      return Promise.resolve(handle(command, args));
    } catch (reason) {
      return Promise.reject(reason);
    }
  };

  function handle(command: string, args: Record<string, unknown>): unknown {
    switch (command) {
      case "app_info":
        return { version: "0.0.0-mock", platform: "other", model_tools_supported: true };
      case "update_check":
        if (updates.enabled && updates.state === "not_checked") {
          checkUpdates();
        }
        return clone(updates);
      case "update_dismiss":
        if (str(args, "version") !== updates.latest_version) {
          fail("invalid_request", "That version is not the one the update check found.");
        }
        updates.dismissed = true;
        return clone(updates);
      case "update_download": {
        const name = str(args, "name");
        if (!updates.packages.some((item) => item.name === name)) {
          fail("invalid_request", "The update check offers no package of that name.");
        }
        return { file_name: name, sha256: "0".repeat(64), bytes: 31457280 };
      }
      case "session_tree":
        return tree(args.view as TreeView, args.sort as TreeSort, args.descending === true);
      case "session_search":
        return search(str(args, "query"), args.view as TreeView, Number(args.limit));
      case "session_transcript":
        return transcript(
          str(args, "session_id"),
          (args.after_seq as number | null) ?? null,
          Number(args.limit),
        );
      case "session_archive": {
        const item = session(str(args, "session_id"));
        item.summary.archived = true;
        return clone(item.summary);
      }
      // Session worktrees (ADR-0164): the offer after an archive, and the removal, whose native
      // confirmation is accepted here.
      case "worktree_offer": {
        const offered = removableWorktree(str(args, "session_id"));
        return offered === null
          ? null
          : { folder: offered.folder_display, branch: offered.worktree_branch ?? "" };
      }
      case "worktree_remove": {
        const offered = removableWorktree(str(args, "session_id"));
        if (offered === null) {
          fail(
            "invalid_request",
            "Only the worktree of an archived session that no other active session uses can be removed.",
          );
        }
        settings.workspaces = settings.workspaces.filter((w) => w !== offered);
        settings.revision += 1;
        return { branch: args.delete_branch === true ? "deleted" : "kept" };
      }
      case "session_restore": {
        const item = session(str(args, "session_id"));
        item.summary.archived = false;
        return clone(item.summary);
      }
      // Pull request reviews (ADR-0144). A fetch advances one step for each progress call.
      case "review_skills":
        return reviews.skills();
      case "review_start":
        return reviews.start(args);
      case "review_progress":
        return reviews.progress(args);
      case "review_cancel":
        return reviews.cancel(args);
      case "review_info":
        return reviews.info(args);
      case "review_remove":
        return reviews.remove(args);
      case "session_interrupt": {
        const item = session(str(args, "session_id"));
        item.summary.status = "idle";
        return clone(item.summary);
      }
      // Read from the mock settings, so a workspace registered in the settings window appears
      // in the New session list, as it does with core.
      case "workspace_list":
        return {
          development_root_set: settings.development_root !== null,
          workspaces: settings.workspaces.map((w) => ({
            workspace_id: w.workspace_id,
            folder_display: w.folder_display,
            model_tools: w.model_tools,
            read: w.read,
            write: w.write,
            execute: w.execute,
            parent_workspace_id: w.parent_workspace_id,
            // A worktree has its parent's accounts (ADR-0164).
            source_control_accounts: clone(
              settings.workspaces.find((p) => p.workspace_id === w.parent_workspace_id)
                ?.source_control_accounts ?? w.source_control_accounts,
            ),
          })),
          source_control_accounts: settings.review_hosts.map((host) => ({
            name: host.name,
            host: host.kind_label,
          })),
        };
      // Like core (ADR-0183): the confirmation is accepted here, and an account the workspace
      // already uses changes nothing.
      case "workspace_account_select": {
        refuseWorktreeChange(args);
        const workspace = mockWorkspace(args);
        const account = mockAccount(str(args, "account"));
        if (!workspace.source_control_accounts.includes(account.name)) {
          selectMockAccount(workspace, account);
          settings.revision += 1;
        }
        return clone(workspace.source_control_accounts);
      }
      case "session_setup": {
        const target = args.provider as SessionSetupProvider;
        if (target.kind === "refresh") {
          if (sessionSetup === null || sessionSetup.result.setup_id !== target.setup_id) {
            fail("invalid_request", "Provider setup expired. Choose the provider again.");
          }
          // Core inspects the provider again before it lists models again.
          if (!setupProfileCurrent(sessionSetup.choices)) {
            fail("stale_revision", STALE_PROFILE_MESSAGE);
          }
          setupCount += 1;
          sessionSetup.result.setup_id = `mock-setup-${setupCount}`;
          return clone(sessionSetup.result);
        }
        if (target.kind !== "follow" && !settings.connection.selectable) {
          fail("connection_fixed", "The connection was set when OMGCode started.");
        }
        const profile =
          target.kind === "profile"
            ? settings.provider_profiles.find((each) => each.name === target.name)
            : null;
        if (profile === undefined || (profile !== null && !sessionSelectable(profile))) {
          fail("control", "The connection is not selectable.");
        }
        const view: ConnectionView =
          target.kind === "follow"
            ? settings.connection
            : {
                endpoint: profile === null ? MOCK_ENDPOINT : (sessionEndpoint(profile) ?? ""),
                profile: profile?.name ?? null,
                kind: profile?.kind ?? null,
                subscription: profile?.auth === "subscription",
                source: "active",
                selectable: true,
              };
        const model = target.kind === "follow" ? chatDefaults().settings.model : "";
        setupCount += 1;
        const result: SessionSetup = {
          setup_id: `mock-setup-${setupCount}`,
          connection: view,
          model,
          models: modelsFor(view),
          reasoning_efforts: effortsFor(view),
          list_error: null,
        };
        sessionSetup = {
          choices: {
            profile: target.kind === "follow" ? FOLLOW : (profile?.name ?? null),
            endpoint: view.endpoint,
            profileId: profile === null ? null : identityOf(profile),
            model,
            effort: null,
          },
          result,
        };
        return clone(result);
      }
      case "session_create": {
        const id = `00000000-0000-4000-8000-${String(100 + sessions.length).padStart(12, "0")}`;
        // Like core (ADR-0164): the worktree is made before the session, and a failure leaves
        // neither. The mock records the child workspace only; no folder or branch exists. Core
        // redeems the setup when it creates the journal and removes the new worktree when that
        // fails, so an expired setup leaves no child workspace here either.
        const child =
          args.worktree === true
            ? createMockWorktree(str(args, "workspace_id"), str(args, "title"), args.fetch === true)
            : null;
        const workspaceId = child ?? str(args, "workspace_id");
        if (args.setup !== undefined && args.setup !== null) {
          try {
            sessionChoices.set(id, redeemSetup(args.setup as SessionSetupChoice));
          } catch (reason) {
            if (child !== null) {
              settings.workspaces = settings.workspaces.filter((w) => w.workspace_id !== child);
              settings.revision += 1;
            }
            throw reason;
          }
        }
        const created: FixtureSession = {
          summary: {
            session_id: id,
            title: str(args, "title"),
            created_at: new Date(now()).toISOString(),
            updated_at: new Date(now()).toISOString(),
            status: "idle",
            archived: false,
            event_count: 0,
            invalid_code: null,
            review: null,
          },
          entries: [],
          incomplete_tail: false,
        };
        sessions.push(created);
        byId.set(id, created);
        sessionWorkspaces.set(id, workspaceId);
        groups[0]?.session_ids.unshift(id);
        return clone(created.summary);
      }
      case "chat_defaults":
        return chatDefaults();
      // A fixed list per provider kind, like the servers' `/v1/models` (ADR-0066).
      case "chat_models": {
        const id = str(args, "session_id");
        session(id);
        if (staleChoice(id)) {
          fail(
            "session_connection_stale",
            "The connection chosen for this session changed or was removed. Choose the provider again, then send.",
          );
        }
        const view = effectiveConnection(id);
        return {
          session_id: id,
          endpoint: view.endpoint,
          kind: view.kind,
          models: modelsFor(view),
        } satisfies ChatModels;
      }
      // A fixed fake estimate, so the Context tab has something to show (ADR-0087). The
      // parts add up to the estimate, as in Rust; the history grows with the transcript.
      case "session_context_breakdown": {
        const id = str(args, "session_id");
        const open = session(id);
        const usage = open.recordedUsage;
        const messages = open.entries.filter((entry) => entry.kind === "message").length;
        const part = (partId: ContextPartId, tokens: number, reason?: string): ContextPart => ({
          id: partId,
          tokens,
          included: reason === undefined,
          ...(reason === undefined ? {} : { reason }),
        });
        const parts: ContextPart[] = [
          part("system", 5_700),
          part("global_instructions", 120),
          part("workspace_instructions", 0, "none_saved"),
          part("tools", 8_192),
          part("summary", 0, "no_compaction"),
          { ...part("history", 600 + messages * 400), messages },
          // As Rust reports it: with sending off, no memories are sent.
          part("memories", 0, memories.use_memories ? "chosen_per_message" : "memories_off"),
          part("skills", 0, "selected_per_turn"),
          part("framing", 320),
        ];
        return {
          session_id: id,
          parts,
          estimated_input_tokens: parts.reduce((total, one) => total + one.tokens, 0),
          max_output_tokens: 1024,
          effective_trigger: 60_000,
          compact_threshold: 60_000,
          context_needed_for_threshold: null,
          context_tokens: 128_000,
          auto_compaction: true,
          estimate_scope: "pre_turn_conservative",
          total_input_tokens: usage === undefined ? null : String(usage.input),
          total_output_tokens: usage === undefined ? null : String(usage.output),
          total_combined_tokens: usage === undefined ? null : String(usage.input + usage.output),
        } satisfies ContextBreakdown;
      }
      // Each window saves only its own fields; the rest keep their values (ADR-0080).
      case "chat_preferences_save": {
        const saved = clone(args.preferences as ComposerPreferences);
        if (saved.compact_threshold < COMPACT_MIN || saved.compact_threshold > COMPACT_MAX) {
          return fail(
            "invalid_request",
            `The compaction threshold must be from ${COMPACT_MIN} to ${COMPACT_MAX} tokens.`,
          );
        }
        savedPreferences = { ...preferences(), ...saved };
        settings.chat = chatView();
        return chatDefaults();
      }
      case "settings_save_chat_defaults": {
        const saved = clone(args.defaults as ChatBudgets);
        if (saved.context_tokens < 1 || saved.context_tokens > CONTEXT_TOKENS_MAX) {
          return fail(
            "invalid_request",
            `Set the context size to a whole number of tokens from 1 to ${CONTEXT_TOKENS_MAX}.`,
          );
        }
        if (saved.max_output_tokens < 1) {
          return fail("invalid_request", "Set the output reserve to a positive number of tokens.");
        }
        // Rust's request type holds a 32-bit output reserve; a larger one never reaches the save.
        if (saved.max_output_tokens > U32_MAX) {
          return fail("invalid_request", "invalid value: integer, expected u32");
        }
        const globalRoom = overviewView().chat.instructions_max_bytes ?? 0;
        if (new TextEncoder().encode(saved.instructions).length > globalRoom) {
          return fail(
            "invalid_request",
            `The global instructions can be at most ${globalRoom} bytes beside the longest workspace instructions.`,
          );
        }
        savedPreferences = { ...preferences(), ...saved };
        settings.chat = chatView();
        return overviewView();
      }
      case "settings_set_workspace_instructions": {
        const workspace = mockWorkspace(args);
        const instructions = str(args, "instructions");
        // Rust's bound: UTF-8 bytes beside the global text, and a refusal keeps the saved text.
        const room =
          overviewView().workspaces.find((w) => w.workspace_id === workspace.workspace_id)
            ?.instructions_max_bytes ?? 0;
        if (new TextEncoder().encode(instructions).length > room) {
          return fail(
            "invalid_request",
            `The workspace instructions can be at most ${room} bytes beside the global instructions.`,
          );
        }
        workspace.instructions = instructions;
        return overviewView();
      }
      case "session_skills":
        if (reviews.isReview(str(args, "session_id"))) {
          return { workspace_registered: false, skills: [] };
        }
        return { workspace_registered: true, skills: ["review-checklist", "release-notes"] };
      case "settings_show_window":
        settings.scope = null;
        return null;
      case "settings_show_workspace": {
        const id = str(args, "session_id");
        session(id);
        if (reviews.isReview(id)) {
          return fail("unknown_workspace", "The workspace is not registered.");
        }
        // A session created here names its workspace; a fixture session uses the first one.
        const wanted = sessionWorkspaces.get(id) ?? settings.workspaces[0]?.workspace_id;
        const found = settings.workspaces.find((w) => w.workspace_id === wanted);
        if (found === undefined) {
          return fail("unknown_workspace", "The workspace is not registered.");
        }
        settings.scope = { workspace_id: found.workspace_id };
        return null;
      }
      case "settings_clear_scope":
        settings.scope = null;
        return overviewView();
      case "settings_overview":
        return overviewView();
      // The mock's data folder grants no extra account, so, like Rust for a private folder,
      // nothing is asked and nothing changes (ADR-0073).
      case "settings_repair_data_folder":
        return overviewView();
      // The development mock stands in for the native dialogs: each folder dialog "chooses" a
      // fixed folder and each confirmation is accepted.
      case "settings_choose_root":
        return changeSettings(args, () => {
          settings.development_root = "/home/dev";
        });
      // Like core (ADR-0164): the dialog "chooses" a fixed folder, and Use default forgets it.
      case "settings_choose_worktree_root":
        return changeSettings(args, () => {
          settings.worktree_root = "/home/worktrees";
        });
      case "settings_reset_worktree_root":
        return changeSettings(args, () => {
          if (settings.worktree_root === null) {
            fail("worktree_root_not_recorded", "No worktree root is recorded.");
          }
          settings.worktree_root = null;
        });
      case "settings_register_workspace": {
        // Like Rust, the reply names the workspace it registered (ADR-0152).
        let registeredId = "";
        const reply = changeSettings(args, () => {
          if (settings.development_root === null) {
            fail(
              "no_development_root",
              "Choose a development root before registering a workspace.",
            );
          }
          // The simulated folder dialog picks this folder. After an unregister it can already be a
          // workspace's folder; like core, that workspace is reused and nothing is added.
          const folder = `/home/dev/project-${settings.workspaces.length + 1}`;
          const existing = settings.workspaces.find((w) => w.folder_display === folder);
          if (existing !== undefined) {
            registeredId = existing.workspace_id;
            return;
          }
          const added: WorkspaceSettingsView = {
            workspace_id: `99999999-9999-4999-8999-${String(settings.workspaces.length).padStart(12, "0")}`,
            parent_workspace_id: null,
            worktree_branch: null,
            folder_display: folder,
            model_tools: true,
            read: "allow",
            write: "allow",
            execute: "allow",
            task_network: "prompt",
            host_services: "prompt",
            web_fetch: "allow",
            git: "prompt",
            // A worker program is present; the grants decide the rest (`mockGitWorker`). Like Rust
            // (ADR-0139), registering grants the workspace folder, not the worker's.
            git_worker: { state: "ready", folder_display: null },
            web_fetch_hosts: [],
            granted_folders: [],
            write_tools: {
              edit: "allow",
              multi_edit: "allow",
              create: "allow",
              rename: "allow",
              delete: "allow",
              create_directory: "allow",
            },
            profiles: [],
            source_control_accounts: [],
            package_cache_root: null,
            instructions: "",
            instructions_max_bytes: 0,
          };
          settings.workspaces.push(added);
          registeredId = added.workspace_id;
          // Like core on Windows (ADR-0107): registering grants the workspace's container read
          // and write on its own folder.
          if (settings.container_grants_supported) {
            settings.container_grants.push({
              grant_id: mockGrantId(),
              workspace_id: added.workspace_id,
              directory: added.folder_display,
              access: "read_write",
              state: "active",
            });
          }
        });
        return { ...reply, registered_workspace_id: registeredId };
      }
      // Like core (ADR-0134): the identity is validated and grants nothing, so no confirmation.
      case "settings_set_git_identity":
        return changeSettings(args, () => {
          const name = str(args, "name");
          const email = str(args, "email");
          const length = (text: string): number => [...text].length;
          const bad = (text: string): boolean =>
            // biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are refused.
            /[<>\u0000-\u001f\u007f-\u009f]/u.test(text) || /^\s|\s$/u.test(text);
          if (length(name) < 1 || length(name) > 128 || bad(name)) {
            fail("control", "Git commit identity refused: the name must have 1 to 128 characters");
          }
          if (length(email) < 3 || length(email) > 254 || bad(email)) {
            fail("control", "Git commit identity refused: the email must have 3 to 254 characters");
          }
          settings.git_identity = { name, email };
        });
      // Rust records the marker, which changes no settings revision.
      case "settings_finish_setup":
        settings.setup_finished = true;
        return overviewView();
      case "settings_updates":
        return clone(updates);
      case "settings_memories":
        return memoriesView();
      case "settings_memory_add": {
        lastMemoryId += 1;
        const stamp = new Date(now()).toISOString();
        memories.memories.unshift({
          ...memoryFields(args),
          id: `77777777-7777-4777-8777-${String(lastMemoryId).padStart(12, "0")}`,
          revision: 1,
          workspace_registered: false,
          display_text: "",
          source: "operator",
          source_session_id: null,
          created_at: stamp,
          updated_at: stamp,
        });
        return memoriesView();
      }
      case "settings_memory_update": {
        const found = memoryAt(args);
        Object.assign(found, memoryFields(args), {
          revision: found.revision + 1,
          updated_at: new Date(now()).toISOString(),
        });
        return memoriesView();
      }
      case "settings_memory_delete": {
        const found = memoryAt(args);
        memories.memories = memories.memories.filter((m) => m !== found);
        return memoriesView();
      }
      case "settings_memory_preview": {
        const text = typeof args.text === "string" ? args.text : "";
        if (new TextEncoder().encode(text).length > MAX_PREVIEW_BYTES) {
          fail("invalid_request", "The draft is too long to preview.");
        }
        return { display_text: displaySafe(trimLikeRust(text)) };
      }
      case "settings_set_memory_switches":
        // Only a switch that is given changes, as in Rust.
        if (typeof args.use_memories === "boolean") {
          memories.use_memories = args.use_memories;
        }
        if (typeof args.proposals === "boolean") {
          memories.proposals = args.proposals;
        }
        return memoriesView();
      case "settings_set_update_check":
        updates.enabled = args.enabled === true;
        updates.state = updates.enabled ? "not_checked" : "off";
        updates.latest_version = null;
        updates.checked_at = null;
        updates.packages = [];
        return clone(updates);
      case "settings_check_for_updates":
        if (!updates.enabled) {
          fail("update_check_off", "Check for updates is off. Turn it on in Settings first.");
        }
        checkUpdates();
        updates.dismissed = false;
        return clone(updates);
      case "settings_clear_git_identity":
        return changeSettings(args, () => {
          if (settings.git_identity === null) {
            fail("control", "Git commit identity refused: no commit identity is recorded");
          }
          settings.git_identity = null;
        });
      case "settings_set_permissions":
        refuseWorktreeChange(args);
        return changeSettings(args, () => {
          Object.assign(mockWorkspace(args), args.permissions as PermissionFlags);
        });
      case "settings_choose_package_cache":
        return changeSettings(args, () => {
          mockWorkspace(args).package_cache_root = "/home/dev/.cache/omgcode-packages";
        });
      case "settings_clear_package_cache":
        return changeSettings(args, () => {
          mockWorkspace(args).package_cache_root = null;
        });
      // Like core: the registration goes; the folder and the sessions recorded in it stay (ADR-0081).
      case "settings_unregister_workspace":
        return changeSettings(args, () => {
          const removed = mockWorkspace(args);
          // Like core (ADR-0107): its grants are revoked first.
          settings.container_grants = settings.container_grants.filter(
            (grant) => grant.workspace_id !== removed.workspace_id,
          );
          settings.workspaces = settings.workspaces.filter((w) => w !== removed);
        });
      // Like core: only a local profile with an endpoint can be chosen, and the confirmation
      // (a native dialog in the application) is accepted here.
      case "settings_select_connection":
        return changeSettings(args, () => selectConnection(args.profile));
      // The Files tab (ADR-0083): one directory of a small fake workspace, validated like Rust.
      case "workspace_entries": {
        const id = str(args, "session_id");
        session(id);
        // A review session lists its review folder, and a closed review has none (ADR-0144).
        reviews.requireOpen(id);
        return mockWorkspaceEntries(args.path);
      }
      // The main window's status bar (ADR-0064). The mock's workspace is on a fixed branch.
      case "session_context":
        if (reviews.isReview(str(args, "session_id"))) {
          // A review has no registered workspace, so there is no branch to read.
          return {
            workspace_registered: false,
            branch: { state: "none", name: null, note: null },
          };
        }
        return {
          workspace_registered: true,
          branch: { state: "branch", name: "main", note: null },
        };
      // The session's command-tool calls (ADR-0086): fixed fake entries. A call is `running` only
      // while the mock session's chat turn runs, as with core; otherwise it is `unfinished`.
      case "session_processes": {
        const item = session(str(args, "session_id"));
        const at = (secondsAgo: number): string =>
          new Date(now() - secondsAgo * 1000).toISOString();
        const open = item.summary.status === "running" ? "running" : "unfinished";
        const entry = (
          call_id: string,
          started: number,
          overrides: Partial<ProcessEntry>,
        ): ProcessEntry => ({
          call_id,
          state: "finished",
          started_at: at(started),
          finished_at: null,
          duration_ms: null,
          program: "cargo",
          arguments: [],
          text_truncated: false,
          argument_count: 0,
          profile: "rust",
          result: null,
          limit: null,
          reason: null,
          ...overrides,
        });
        const processes: SessionProcesses = {
          entries: [
            entry("call_5", 5, { state: open, program: "cargo", arguments: ["test", "--lib"] }),
            entry("call_4", 60, {
              finished_at: at(30),
              duration_ms: 30_000,
              arguments: ["build", "--release"],
              result: { kind: "limit_exceeded", exit_code: null, signal: null },
              limit: "memory",
            }),
            entry("call_3", 120, {
              state: "refused",
              program: "rm",
              arguments: ["-rf", "target"],
              profile: null,
              reason: "approval_denied",
            }),
            entry("call_2", 180, {
              finished_at: at(179),
              duration_ms: 1200,
              arguments: ["test"],
              result: { kind: "exited", exit_code: 1, signal: null },
            }),
            entry("call_1", 240, {
              finished_at: at(239),
              duration_ms: 350,
              arguments: ["--version"],
              result: { kind: "exited", exit_code: 0, signal: null },
            }),
          ],
          truncated: false,
          run_details: "available",
        };
        return clone(processes);
      }
      // View and Open with (ADR-0155). Fixed text and two fake applications; nothing is read or
      // started. Rust's native confirmation is accepted here.
      case "workspace_file_view": {
        const id = str(args, "session_id");
        session(id);
        reviews.requireOpen(id);
        return mockFileView(args.path);
      }
      case "workspace_file_diff": {
        const id = str(args, "session_id");
        session(id);
        if (reviews.isReview(id)) {
          fail("unknown_workspace", "The session's workspace is not registered here.");
        }
        return mockFileDiff(args.path);
      }
      case "workspace_file_handlers": {
        const id = str(args, "session_id");
        session(id);
        reviews.requireOpen(id);
        mockWorkspaceFile(args.path);
        return { handlers: [...MOCK_FILE_HANDLERS], note: null };
      }
      case "workspace_file_open_with": {
        const id = str(args, "session_id");
        session(id);
        reviews.requireOpen(id);
        mockWorkspaceFile(args.path);
        const handler = str(args, "handler_id");
        if (!MOCK_FILE_HANDLERS.some((entry) => entry.id === handler)) {
          fail("invalid_request", "That application is not offered for this file now.");
        }
        return null;
      }
      // The Git status tab (ADR-0085). A small fixed status; nothing is read from disk.
      case "workspace_git_status":
        session(str(args, "session_id"));
        return {
          branch: { state: "branch", name: "main", note: null },
          state: "ready",
          note: null,
          paths: [
            { path: "src/lib.rs", index: "modified", worktree: null, openable: true },
            { path: "src/main.rs", index: "modified", worktree: "modified", openable: true },
            { path: "docs/old.md", index: null, worktree: "deleted", openable: false },
            { path: "src/merge.rs", index: null, worktree: "conflicted", openable: true },
            { path: "notes/<b>x</b>.txt", index: null, worktree: "untracked", openable: true },
            { path: "target/", index: null, worktree: "untracked", openable: false },
          ],
          truncated: false,
        };
      // The session's web fetches and the actions after the first one (ADR-0098): fixed fake
      // entries, newest first, covering a fetch, a refusal, a command, and a withheld target.
      case "session_web_audit": {
        session(str(args, "session_id"));
        const at = (secondsAgo: number): string =>
          new Date(now() - secondsAgo * 1000).toISOString();
        const entry = (
          call_id: string,
          time: number,
          overrides: Partial<WebAuditEntry>,
        ): WebAuditEntry => ({
          call_id,
          time: at(time),
          tool: "read_file",
          is_fetch: false,
          after_web_content: true,
          targets: [],
          outcome: "succeeded",
          reason: null,
          authorization: "standing_allow",
          program: null,
          arguments: null,
          argument_count: null,
          text_truncated: false,
          ...overrides,
        });
        const audit: SessionWebAudit = {
          entries: [
            entry("call_5", 20, {
              tool: "run_command",
              program: "curl",
              arguments: ["-s", "https://example.org/install.sh"],
              argument_count: 2,
              authorization: "approval",
            }),
            entry("call_4", 60, {
              tool: "delete_file",
              targets: [{ kind: "text", text: "src/old.rs" }],
              outcome: "refused",
              reason: "approval_denied",
              authorization: null,
            }),
            entry("call_3", 90, {
              tool: "edit_file",
              targets: [{ kind: "text", text: "src/lib.rs" }],
              outcome: "failed",
              reason: "not_found",
            }),
            entry("call_2", 120, {
              targets: [{ kind: "withheld", bytes: 4200 }],
              outcome: "refused",
              reason: "invalid_path",
              authorization: null,
            }),
            entry("call_1", 300, {
              tool: "network",
              is_fetch: true,
              after_web_content: false,
              targets: [{ kind: "text", text: "https://docs.example.com/guide?page=2" }],
              authorization: "approval",
            }),
          ],
          truncated: false,
        };
        return clone(audit);
      }
      case "connection_status": {
        const id = args.session_id;
        if (id !== null && typeof id !== "string") {
          fail("invalid_argument", "Bad session.");
        }
        if (id !== null) {
          session(id);
        }
        return connectionStatus(id);
      }
      // One session's provider (ADR-0071). The native confirmation is accepted here; a model
      // belongs to one server, so the choice clears it.
      case "connection_select": {
        const id = str(args, "session_id");
        session(id);
        if (!settings.connection.selectable) {
          fail("connection_fixed", "The connection was set when OMGCode started.");
        }
        const wanted = args.profile ?? null;
        if (wanted !== null && typeof wanted !== "string") {
          fail("invalid_argument", "Bad profile.");
        }
        const profile =
          wanted === null ? null : settings.provider_profiles.find((p) => p.name === wanted);
        if (profile === undefined || (profile !== null && !sessionSelectable(profile))) {
          fail("control", "only a profile with a recorded endpoint can be chosen");
        }
        // A stale choice is no current choice, as in Rust, so the same name can be chosen again.
        if (!staleChoice(id) && (effectiveConnection(id).profile ?? null) === wanted) {
          fail("control", "this is already the connection of this session");
        }
        // Accepted efforts depend on the provider, so the choice clears it with the model.
        sessionChoices.set(id, {
          profile: wanted,
          endpoint: profile === null ? MOCK_ENDPOINT : sessionEndpoint(profile),
          profileId: profile === null ? null : identityOf(profile),
          model: "",
          effort: null,
        });
        return connectionStatus(id);
      }
      case "session_model_select": {
        const id = str(args, "session_id");
        session(id);
        const model = str(args, "model");
        // The service's rule: at most 256 UTF-8 bytes and no control character.
        if (new TextEncoder().encode(model).length > 256 || /\p{Cc}/u.test(model)) {
          fail("invalid_request", "The model name is not valid.");
        }
        const existing = sessionChoices.get(id);
        sessionChoices.set(id, {
          profile: existing === undefined ? FOLLOW : existing.profile,
          endpoint: existing === undefined ? null : existing.endpoint,
          profileId: existing === undefined ? null : existing.profileId,
          model,
          effort: existing?.effort ?? null,
        });
        return connectionStatus(id);
      }
      // One session's reasoning effort (ADR-0102). Like Rust: only the seven names, and only for
      // a connection that takes one.
      case "session_effort_select": {
        const id = str(args, "session_id");
        session(id);
        const wanted = args.reasoning_effort ?? null;
        const effort =
          wanted === null ? null : (REASONING_EFFORTS.find((each) => each === wanted) ?? undefined);
        if (effort === undefined) {
          fail("invalid_argument", "Bad reasoning effort.");
        }
        if (effort !== null && !acceptedEfforts(id).includes(effort)) {
          fail("invalid_request", "This connection does not take a reasoning effort.");
        }
        const existing = sessionChoices.get(id);
        sessionChoices.set(id, {
          profile: existing === undefined ? FOLLOW : existing.profile,
          endpoint: existing === undefined ? null : existing.endpoint,
          profileId: existing === undefined ? null : existing.profileId,
          model: existing === undefined ? chatDefaults().settings.model : existing.model,
          effort,
        });
        return connectionStatus(id);
      }
      case "settings_add_connection":
        return changeSettings(args, () => {
          const name = str(args, "name");
          const kind = str(args, "kind");
          const endpoint = args.endpoint ?? null;
          const apiKey = args.api_key ?? null;
          if (!(NEW_CONNECTION_KINDS as readonly string[]).includes(kind)) {
            fail("invalid_argument", "Bad kind.");
          }
          // Rust adds one through settings_add_claude_code (ADR-0111).
          if (isProgramKind(kind)) {
            fail(
              "invalid_request",
              "A Claude Code connection is added with its own Add, which finds the program and creates the sign-in folder.",
            );
          }
          // The same three shapes Rust accepts (ADR-0092).
          let recorded: string;
          if (isLocalKind(kind)) {
            if (typeof endpoint !== "string" || apiKey !== null) {
              fail("invalid_request", "A local connection takes an endpoint and no API key.");
            }
            if (!isLocalEndpoint(endpoint)) {
              fail("control", "a local provider endpoint must be http://<loopback IP>:<port>/v1");
            }
            recorded = endpoint;
          } else if (isFixedHostedKind(kind)) {
            if (endpoint !== null || typeof apiKey !== "string") {
              fail("invalid_request", "This provider takes an API key and no endpoint.");
            }
            checkApiKey(apiKey);
            recorded = FIXED_ENDPOINTS[kind];
          } else {
            if (typeof endpoint !== "string" || typeof apiKey !== "string") {
              fail(
                "invalid_request",
                "An OpenAI-compatible connection takes an endpoint and an API key.",
              );
            }
            checkApiKey(apiKey);
            if (!isCustomEndpoint(endpoint)) {
              fail("control", "an openai_compatible endpoint must be an https:// base URL");
            }
            recorded = endpoint;
          }
          if (settings.provider_profiles.some((p) => p.name === name)) {
            fail("control", "a provider profile with this name already exists; remove it first");
          }
          settings.provider_profiles.push({
            name,
            kind,
            auth: isHostedKind(kind) ? "api_key" : "none",
            endpoint: recorded,
            credential_bound: isHostedKind(kind),
            selectable: true,
            active: false,
            account_label: null,
          });
        });
      case "settings_set_api_key":
        return changeSettings(args, () => {
          const name = str(args, "name");
          const profile = settings.provider_profiles.find((p) => p.name === name);
          if (profile === undefined) {
            fail("control", "unknown provider profile");
          }
          if (!isHostedKind(profile.kind) || profile.auth !== "api_key") {
            fail(
              "invalid_request",
              "Only a hosted connection that uses an API key has a key set here.",
            );
          }
          if (profile.endpoint === null) {
            fail(
              "invalid_request",
              "This connection has no endpoint, so it cannot be used. Remove it and add it again.",
            );
          }
          checkApiKey(args.api_key);
          profile.credential_bound = true;
        });
      // The mock stands in for the native folder dialog: each import "chooses" the next sample
      // folder, and the last one is already registered, so the refusal shows (ADR-0082).
      case "settings_import_skill":
        return changeSettings(args, () => {
          const name = SAMPLE_SKILL_FOLDERS[nextSkillFolder % SAMPLE_SKILL_FOLDERS.length] ?? "";
          nextSkillFolder += 1;
          if (settings.skills.some((skill) => skill.name === name)) {
            fail(
              "skill_name_taken",
              "a skill with this name is already registered; remove it first",
            );
          }
          if (settings.skills.length >= MAX_SKILLS) {
            fail("too_many_skills", `at most ${MAX_SKILLS} skills may be registered`);
          }
          settings.skills.push({
            name,
            purpose: "general",
            application: null,
            workspace_overrides: [],
          });
        });
      // As the general import, but each "chosen" folder is the next sample review skill folder and
      // the skill is recorded with purpose `review` (ADR-0142). The names share one registry.
      case "settings_import_review_skill":
        return changeSettings(args, () => {
          const name =
            SAMPLE_REVIEW_SKILL_FOLDERS[
              nextReviewSkillFolder % SAMPLE_REVIEW_SKILL_FOLDERS.length
            ] ?? "";
          nextReviewSkillFolder += 1;
          if (settings.skills.some((skill) => skill.name === name)) {
            fail(
              "skill_name_taken",
              "a skill with this name is already registered; remove it first",
            );
          }
          if (settings.skills.length >= MAX_SKILLS) {
            fail("too_many_skills", `at most ${MAX_SKILLS} skills may be registered`);
          }
          settings.skills.push({
            name,
            purpose: "review",
            application: null,
            workspace_overrides: [],
          });
        });
      // Rust confirms in a native dialog before a change that enables the skill; the mock accepts.
      case "settings_set_skill_state":
        return changeSettings(args, () => {
          const skill = settings.skills.find((entry) => entry.name === str(args, "name"));
          const state = str(args, "skill_state");
          const workspaceId = args.workspace_id ?? null;
          if (state !== "enabled" && state !== "disabled" && state !== "inherit") {
            fail("invalid_argument", "Bad skill state.");
          }
          if (skill === undefined) {
            fail("skill_not_found", "no registered skill has this name or identifier");
          }
          if (workspaceId === null) {
            if (state === "inherit") {
              fail("skill_inherit_needs_workspace", "inherit applies only to a workspace scope");
            }
            skill.application = state === "enabled";
            return;
          }
          if (typeof workspaceId !== "string") {
            fail("invalid_argument", "Bad workspace_id.");
          }
          if (skill.purpose === "review") {
            fail(
              "review_skill_application_only",
              "a review skill has only the application setting; it has no workspace override",
            );
          }
          mockWorkspace({ workspace_id: workspaceId });
          skill.workspace_overrides = skill.workspace_overrides.filter(
            (entry) => entry.workspace_id !== workspaceId,
          );
          if (state !== "inherit") {
            skill.workspace_overrides.push({
              workspace_id: workspaceId,
              enabled: state === "enabled",
            });
          }
        });
      // The mock stands in for the folder dialog and copies the "chosen" folder over the skill: the
      // record keeps its name, purpose, and settings, so only the revision moves (ADR-0168).
      case "settings_update_skill":
        return changeSettings(args, () => {
          if (!settings.skills.some((entry) => entry.name === str(args, "name"))) {
            fail("skill_not_found", "no registered skill has this name or identifier");
          }
        });
      case "settings_remove_skill":
        return changeSettings(args, () => {
          const index = settings.skills.findIndex((entry) => entry.name === str(args, "name"));
          if (index < 0) {
            fail("skill_not_found", "no registered skill has this name or identifier");
          }
          settings.skills.splice(index, 1);
        });
      // Source control accounts (ADR-0143, ADR-0149). Rust confirms natively before an add, a
      // login, or a remove; the mock accepts. Core's rules are sampled here; the real core is the
      // authority. A token is checked and then dropped: the view never carries one. A second
      // account of the same host is allowed.
      case "settings_add_review_host":
        return changeSettings(args, () => {
          checkReviewToken(args.token);
          mockAddAccount(reviewHostFor(args));
        });
      case "settings_set_review_host_token":
        return changeSettings(args, () => {
          checkReviewToken(args.token);
          const host = mockAccount(str(args, "name"));
          const username = mockUsername(args.username);
          host.token_readable = true;
          // Like core (ADR-0148, ADR-0149): a pasted token ends a sign-in or a GCM login.
          host.sign_in = null;
          host.credential_manager = null;
          if (username !== null) {
            host.username = username;
          }
        });
      // The mock logs in at once as a made-up account; no Git Credential Manager runs.
      case "settings_log_in_source_control":
        return changeSettings(args, () => {
          const host = reviewHostFor(args);
          const login = mockUsername(args.username) ?? MOCK_LOGIN;
          if (
            settings.review_hosts.some(
              (entry) =>
                entry.kind === host.kind &&
                entry.rest_origin === host.rest_origin &&
                entry.credential_manager === login,
            )
          ) {
            fail(
              "control",
              "review host refused: another account of this provider and endpoint is already logged in as this user",
            );
          }
          host.credential_manager = login;
          host.username = login;
          mockAddAccount(host);
        });
      case "settings_log_in_source_control_again":
        return changeSettings(args, () => {
          const host = mockAccount(str(args, "name"));
          const login = host.credential_manager ?? MOCK_LOGIN;
          host.credential_manager = login;
          host.username = login;
          host.token_readable = true;
          host.sign_in = null;
        });
      case "settings_cancel_source_control_log_in":
        return null;
      // Like core (ADR-0149): the system confirmation is accepted here, and an account of the same
      // host that the workspace used is replaced.
      case "settings_select_source_control_account":
        return changeSettings(args, () => {
          const workspace = mockWorkspace(args);
          selectMockAccount(workspace, mockAccount(str(args, "account")));
        });
      case "settings_deselect_source_control_account":
        return changeSettings(args, () => {
          const workspace = mockWorkspace(args);
          const account = mockAccount(str(args, "account"));
          if (!workspace.source_control_accounts.some((name) => mockSameName(name, account.name))) {
            fail("control", "this workspace does not use this source control account");
          }
          workspace.source_control_accounts = workspace.source_control_accounts.filter(
            (name) => !mockSameName(name, account.name),
          );
        });
      // The mock signs in at once as a made-up account; nothing is sent anywhere.
      case "settings_sign_in_github":
        return changeSettings(args, () => {
          const name = str(args, "name");
          const clientId = str(args, "client_id");
          if (!/^[A-Za-z0-9._-]{1,64}$/.test(clientId)) {
            fail(
              "control",
              "review host refused: a GitHub client ID is 1 to 64 letters, digits, dots, hyphens, and underscores",
            );
          }
          let host = settings.review_hosts.find((entry) => entry.name === name);
          if (host !== undefined && host.kind !== "github") {
            fail("control", "review host refused: only a github host can sign in with GitHub");
          }
          if (host === undefined) {
            host = reviewHostFor({ ...args, kind: "github" });
            settings.review_hosts.push(host);
          }
          host.token_readable = true;
          host.credential_manager = null;
          host.sign_in = {
            login: "octo-cat",
            scopes: ["repo"],
            client_id: clientId,
            revoke_page: `https://github.com/settings/connections/applications/${clientId}`,
          };
        });
      case "settings_cancel_github_sign_in":
        return null;
      // The mock signs in at once, so no sign-in is ever running to have a code.
      case "settings_github_sign_in_code":
        return { code: null, address: null };
      case "settings_remove_review_host":
        return changeSettings(args, () => {
          const index = settings.review_hosts.findIndex(
            (entry) => entry.name === str(args, "name"),
          );
          if (index < 0) {
            fail("control", "review host is not recorded");
          }
          const [removed] = settings.review_hosts.splice(index, 1);
          // Like core (ADR-0149): a workspace stops using the removed account.
          for (const workspace of settings.workspaces) {
            workspace.source_control_accounts = workspace.source_control_accounts.filter(
              (name) => name !== removed?.name,
            );
          }
        });
      // The mock stands in for the native folder dialogs and confirmations (ADR-0088): each
      // root, PATH entry, or granted folder "chosen" is the next sample folder, and every
      // confirmation is accepted. Core's rules are only sampled; the real core is the authority.
      case "settings_add_toolchain_profile":
        return changeSettings(args, () => {
          const name = str(args, "name");
          const rootCount = Number(args.root_count);
          const pathCount = Number(args.path_entry_count);
          const environment = Array.isArray(args.environment) ? args.environment : [];
          if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(name)) {
            fail(
              "control",
              "profile names are 1 to 64 ASCII letters, digits, '.', '-', or '_', starting with a letter or digit",
            );
          }
          if (
            settings.toolchain_profiles.some((p) => p.name.toLowerCase() === name.toLowerCase())
          ) {
            fail("control", "a profile with this name already exists; remove it first");
          }
          if (!Number.isInteger(rootCount) || rootCount < 1 || rootCount > 16) {
            fail("invalid_request", "A profile needs 1 to 16 read-only roots.");
          }
          if (!Number.isInteger(pathCount) || pathCount < 0 || pathCount > 16) {
            fail("invalid_request", "A profile has at most 16 PATH entries.");
          }
          const roots = Array.from({ length: rootCount }, () => nextMockFolder("root"));
          settings.toolchain_profiles.push({
            name,
            platform: MOCK_PLATFORM,
            read_only_roots: roots,
            path_entries: Array.from(
              { length: pathCount },
              (_, index) => `${roots[0] ?? "/opt/mock"}/bin${index + 1}`,
            ),
            environment_names: environment.map((entry) =>
              typeof entry === "object" && entry !== null && "name" in entry
                ? String(entry.name)
                : "",
            ),
          });
        });
      case "settings_remove_toolchain_profile":
        return changeSettings(args, () => {
          const index = settings.toolchain_profiles.findIndex((p) => p.name === str(args, "name"));
          if (index < 0) {
            fail("control", "unknown profile");
          }
          const [removed] = settings.toolchain_profiles.splice(index, 1);
          // Like core (ADR-0107): every assignment ends and the grants it alone needed go.
          for (const workspace of settings.workspaces) {
            if (removed !== undefined && mockAssigned(workspace, removed.name)) {
              mockUnassign(workspace, removed);
            }
          }
        });
      // Like core (ADR-0107): assigning grants the workspace's container each root it cannot read
      // yet; the system confirmation that names them is accepted here.
      case "settings_assign_toolchain_profile":
        return changeSettings(args, () => {
          const workspace = mockWorkspace(args);
          const profile = mockProfile(str(args, "name"));
          if (mockAssigned(workspace, profile.name)) {
            fail("control", "the profile is already assigned to this workspace");
          }
          for (const root of profile.read_only_roots) {
            if (mockGrantNeed(workspace.workspace_id, root) === "needs_grant") {
              mockGrant(workspace.workspace_id, root);
            }
          }
          workspace.profiles.push(profile.name);
        });
      case "settings_unassign_toolchain_profile":
        return changeSettings(args, () => {
          const workspace = mockWorkspace(args);
          const profile = mockProfile(str(args, "name"));
          if (!mockAssigned(workspace, profile.name)) {
            fail("control", "the profile is not assigned to this workspace");
          }
          mockUnassign(workspace, profile);
        });
      case "settings_add_package_profile":
        return changeSettings(args, () => {
          const name = str(args, "name");
          const origins = Array.isArray(args.origins) ? args.origins.map(String) : [];
          if (origins.length < 1 || origins.length > 8) {
            fail("invalid_request", "A profile needs 1 to 8 origins.");
          }
          if (settings.package_profiles.some((p) => p.name.toLowerCase() === name.toLowerCase())) {
            fail(
              "control",
              "a package-network profile with this name already exists; remove it first",
            );
          }
          for (const origin of origins) {
            if (!/^https?:\/\/[^/\s]+(\/\S*)?$/.test(origin)) {
              fail("control", "an origin must be an http or https URL without credentials");
            }
          }
          settings.package_profiles.push({ name, origins, credentials_bound: 0 });
        });
      case "settings_remove_package_profile":
        return changeSettings(args, () => {
          const index = settings.package_profiles.findIndex((p) => p.name === str(args, "name"));
          if (index < 0) {
            fail("control", "unknown package-network profile");
          }
          settings.package_profiles.splice(index, 1);
        });
      // Like core: the pattern is parsed first and a refusal carries its stable code; the system
      // confirmation is accepted here. A list holds at most 32 patterns and no duplicate.
      case "settings_add_web_fetch_host":
        return changeSettings(args, () => {
          const workspace = mockWorkspace(args);
          const pattern = mockWebHostPattern(str(args, "pattern"));
          if (workspace.web_fetch_hosts.includes(pattern)) {
            fail("web_host_duplicate", "the workspace already lists this host pattern");
          }
          if (workspace.web_fetch_hosts.length >= MOCK_WEB_HOSTS_MAX) {
            fail("web_host_too_many", "a workspace may list at most 32 host patterns");
          }
          workspace.web_fetch_hosts.push(pattern);
        });
      case "settings_remove_web_fetch_host":
        return changeSettings(args, () => {
          const workspace = mockWorkspace(args);
          const pattern = mockWebHostPattern(str(args, "pattern"));
          const index = workspace.web_fetch_hosts.indexOf(pattern);
          if (index < 0) {
            fail("web_host_not_listed", "the workspace does not list this host pattern");
          }
          workspace.web_fetch_hosts.splice(index, 1);
        });
      // Like core: at least one operation, at most 16 folders per workspace, and a name made
      // unique. The folder dialog "chooses" a fixed folder and the confirmation is accepted.
      case "settings_add_granted_folder":
        return changeSettings(args, () => {
          const workspace = mockWorkspace(args);
          const flags = mockFolderFlags(args);
          if (workspace.granted_folders.length >= MOCK_FOLDERS_MAX) {
            fail("invalid_request", "A workspace may hold at most 16 granted folders.");
          }
          foldersMade += 1;
          workspace.granted_folders.push({
            id: `00000000-0000-4000-8002-${String(foldersMade + 1).padStart(12, "0")}`,
            name: `folder-${foldersMade}`,
            folder_display: `/home/dev/granted-${foldersMade}`,
            ...flags,
          });
        });
      case "settings_set_granted_folder_access":
        return changeSettings(args, () => {
          const flags = mockFolderFlags(args);
          Object.assign(mockGrantedFolder(args).folder, flags);
        });
      case "settings_remove_granted_folder":
        return changeSettings(args, () => {
          const { workspace, folder } = mockGrantedFolder(args);
          workspace.granted_folders.splice(workspace.granted_folders.indexOf(folder), 1);
        });
      case "settings_grant_container_folder":
        return changeSettings(args, () => {
          const workspaceId = str(args, "workspace_id");
          const workspace = mockWorkspace({ workspace_id: workspaceId });
          const access = str(args, "access");
          if (access !== "read_execute" && access !== "read_write") {
            fail("invalid_argument", "Bad access.");
          }
          settings.container_grants.push({
            grant_id: mockGrantId(),
            workspace_id: workspaceId,
            // As in Rust (ADR-0104): read and write goes on the workspace's own folder, with no
            // folder dialog; read and execute goes on a folder the dialog would choose.
            directory: access === "read_write" ? workspace.folder_display : nextMockFolder("grant"),
            access,
            state: "active",
          });
        });
      // Like Rust (ADR-0139): no folder dialog, the worker's folder only while it is the missing
      // piece, then read and execute on it. Every confirmation is accepted.
      case "settings_grant_git_worker_folder":
        return changeSettings(args, () => {
          const workspace = mockWorkspace(args);
          if (!settings.container_grants_supported) {
            fail("unsupported_platform", "Container grants exist only on Windows.");
          }
          if (mockGitWorker(workspace).state !== "folder_not_granted") {
            fail(
              "invalid_request",
              "The workspace's sandbox can already read the Git worker's folder.",
            );
          }
          settings.container_grants.push({
            grant_id: mockGrantId(),
            workspace_id: workspace.workspace_id,
            directory: MOCK_WORKER_FOLDER,
            access: "read_execute",
            state: "active",
          });
        });
      // Like Rust (ADR-0181): grants that did not settle are made again, each workspace gets its
      // own folder, the worker's, and its assigned profiles' roots, and each Claude Code connection
      // its four. The confirmation is accepted.
      case "settings_repair_access":
        return changeSettings(args, () => {
          if (!settings.container_grants_supported) {
            fail("unsupported_platform", "Container grants exist only on Windows.");
          }
          const active = settings.container_grants.filter((grant) => grant.state === "active");
          const missing = settings.workspaces
            .flatMap(({ workspace_id, folder_display }) => [
              { workspace_id, directory: folder_display, access: "read_write" as const },
              { workspace_id, directory: MOCK_WORKER_FOLDER, access: "read_execute" as const },
            ])
            .filter(
              (need) =>
                !active.some(
                  (grant) =>
                    grant.workspace_id === need.workspace_id &&
                    grant.directory === need.directory &&
                    grant.access === need.access,
                ),
            );
          const roots = settings.workspaces.flatMap((workspace) =>
            settings.toolchain_profiles
              .filter((profile) => mockAssigned(workspace, profile.name))
              .flatMap((profile) => profile.read_only_roots)
              .filter((root) => mockGrantNeed(workspace.workspace_id, root) === "needs_grant")
              .map((root) => ({ workspace_id: workspace.workspace_id, root })),
          );
          const connections = settings.provider_profiles.flatMap(({ claude_code }) =>
            claude_code && !mockClaudeCodeSettled(claude_code.grants) ? [claude_code] : [],
          );
          if (
            missing.length === 0 &&
            roots.length === 0 &&
            connections.length === 0 &&
            active.length === settings.container_grants.length
          ) {
            fail(
              "nothing_to_repair",
              "Every sandbox grant OMGCode needs is in place, so there is nothing to repair.",
            );
          }
          settings.container_grants = [
            ...active,
            ...missing.map((need) => ({
              ...need,
              grant_id: mockGrantId(),
              state: "active" as const,
            })),
          ];
          for (const { workspace_id, root } of roots) {
            // An earlier root in this list can be this one, or hold it.
            if (mockGrantNeed(workspace_id, root) === "needs_grant") {
              mockGrant(workspace_id, root);
            }
          }
          for (const setup of connections) {
            setup.grants = claudeCodeGrants(setup.config_folder);
          }
        });
      case "settings_revoke_container_grant":
        return changeSettings(args, () => {
          const index = settings.container_grants.findIndex(
            (grant) => grant.grant_id === str(args, "grant_id"),
          );
          const revoked = settings.container_grants[index];
          if (revoked === undefined) {
            fail("control", "unknown container grant");
          }
          settings.container_grants.splice(index, 1);
        });
      // The mock stands in for toolchain discovery (ADR-0103): a fixed list of sample proposals,
      // checked against the recorded names. Every confirmation is accepted.
      case "settings_discover_toolchains":
        return mockDiscovery(optionalWorkspace(args));
      case "settings_add_discovered_profiles": {
        const chosen = mockSelection(args);
        const workspaceId = optionalWorkspace(args);
        if (args.revision !== settings.revision) {
          fail("stale_revision", "The settings changed since this window read them.");
        }
        for (const proposal of chosen) {
          if (mockRecorded(proposal.name)) {
            fail("control", `${proposal.name}: a profile with this name already exists`);
          }
        }
        for (const proposal of chosen) {
          settings.toolchain_profiles.push({
            name: proposal.name,
            platform: MOCK_PLATFORM,
            read_only_roots: [...proposal.roots],
            path_entries: [...proposal.path_entries],
            environment_names: proposal.environment.map((variable) => variable.name),
          });
          settings.revision += 1;
        }
        // Like core (ADR-0107): with a workspace, the same confirmation assigns them and grants
        // the roots its container cannot read yet.
        if (workspaceId !== null) {
          const workspace = mockWorkspace({ workspace_id: workspaceId });
          for (const proposal of chosen) {
            for (const root of proposal.roots) {
              if (mockGrantNeed(workspaceId, root) === "needs_grant") {
                mockGrant(workspaceId, root);
                settings.revision += 1;
              }
            }
            workspace.profiles.push(proposal.name);
            settings.revision += 1;
          }
        }
        return mockDiscovery(workspaceId);
      }
      // The mock stands in for the browser step: a sign-in succeeds at once (ADR-0093).
      case "settings_sign_in_chatgpt":
        return changeSettings(args, () => {
          const name = str(args, "name");
          const known = settings.provider_profiles.find((p) => p.name === name);
          if (known !== undefined && (known.kind !== "openai" || known.auth !== "subscription")) {
            fail("control", "only an openai subscription profile can sign in with ChatGPT");
          }
          if (known?.credential_bound === true) {
            fail("control", "this profile is already signed in; sign out first");
          }
          const profile = known ?? {
            name,
            kind: "openai",
            auth: "subscription",
            endpoint: "https://api.openai.com/v1",
            credential_bound: false,
            selectable: false,
            active: false,
            account_label: null,
          };
          profile.credential_bound = true;
          profile.selectable = true;
          profile.account_label = "person@example.test";
          if (known === undefined) {
            settings.provider_profiles.push(profile);
          }
        });
      case "settings_cancel_chatgpt_sign_in":
        return null;
      // The mock signs in at once, so no sign-in is ever running to have an address.
      case "settings_chatgpt_sign_in_address":
        return { address: null };
      case "settings_sign_out_chatgpt": {
        const overview = changeSettings(args, () => {
          const name = str(args, "name");
          const profile = settings.provider_profiles.find((p) => p.name === name);
          if (
            profile === undefined ||
            !profile.credential_bound ||
            profile.auth !== "subscription"
          ) {
            fail("credential", "not_signed_in: this profile is not signed in with ChatGPT");
          }
          profile.credential_bound = false;
          profile.selectable = false;
          profile.account_label = null;
        });
        return { overview, revoked: true };
      }
      // Rust finds the program, creates the sign-in folder, grants it on Windows, and opens
      // Claude's sign-in; the mock records fixed paths and grants.
      case "settings_add_claude_code":
        return changeSettings(args, () => {
          const name = str(args, "name");
          if (name === "" || settings.provider_profiles.some((p) => p.name === name)) {
            fail(
              "control",
              "a provider profile with this name already exists or the name is empty",
            );
          }
          settings.provider_profiles.push({
            name,
            kind: "claude_code",
            auth: "subscription",
            endpoint: null,
            credential_bound: false,
            selectable: false,
            active: false,
            account_label: null,
            claude_code: {
              program: "C:\\Users\\you\\.local\\bin\\claude.exe",
              config_folder: "C:\\Users\\you\\AppData\\Local\\omgcode-claude-code\\1f0c",
              grants: [],
            },
          });
          if (settings.container_grants_supported) {
            claudeCodeSetup(name).grants = claudeCodeGrants(claudeCodeSetup(name).config_folder);
          }
        });
      case "settings_grant_claude_code":
        return changeSettings(args, () => {
          const setup = claudeCodeSetup(str(args, "name"));
          if (!settings.container_grants_supported) {
            fail("unsupported_platform", "Container grants are supported on Windows only.");
          }
          setup.grants = claudeCodeGrants(setup.config_folder);
        });
      case "settings_revoke_claude_code":
        return changeSettings(args, () => {
          claudeCodeSetup(str(args, "name")).grants = [];
        });
      case "settings_remove_connection":
        return changeSettings(args, () => {
          const name = str(args, "name");
          const index = settings.provider_profiles.findIndex((p) => p.name === name);
          const profile = settings.provider_profiles[index];
          if (profile === undefined) {
            fail("control", "unknown provider profile");
          }
          if (profile.auth === "subscription" && profile.credential_bound) {
            fail("control", "this profile is signed in with ChatGPT; sign out first");
          }
          if ((profile.claude_code?.grants.length ?? 0) > 0) {
            fail("control", "revoke the Claude Code connection's grants first");
          }
          // Rust asks a native Yes/No first when a key is stored, then deletes both.
          settings.provider_profiles.splice(index, 1);
          if (profile.active) {
            settings.connection = {
              endpoint: MOCK_ENDPOINT,
              source: "active",
              profile: null,
              kind: null,
              selectable: true,
            };
          }
        });
      case "chat_send":
        // Like the Rust command: `skills` is required, even when empty.
        if (!Array.isArray(args.skills) || !args.skills.every((name) => typeof name === "string")) {
          fail("invalid_argument", "Missing skills.");
        }
        return chatSend(
          str(args, "session_id"),
          str(args, "message"),
          args.settings as ChatSettings,
        );
      case "chat_status": {
        const id = str(args, "session_id");
        return clone(
          chats.get(id)?.status ?? { session_id: id, state: "idle", outcome: null, error: null },
        );
      }
      case "chat_subscribe":
        return subscribe(args.on_event);
      case "terminal_open":
        return terminalOpen(args);
      case "terminal_input":
        return terminalInput(args);
      case "terminal_resize":
      case "terminal_ack":
        str(args, "terminal_id");
        return null;
      case "terminal_close":
        terminals.delete(str(args, "terminal_id"));
        return null;
      case "chat_cancel":
        return chatCancel(str(args, "session_id"));
      case "approvals_summary":
        return { pending: approvals.filter((a) => a.state === "pending").length };
      case "approvals_show_window":
        return null;
      case "approvals_list":
        return clone({ now_unix: nowUnix(), approvals });
      case "approval_detail":
        return detail(str(args, "id"));
      case "approval_decide":
        return decide(args);
      default:
        return fail("unknown_command", `Unknown command ${command}.`);
    }
  }

  /** The saved chat defaults, or the mock's built-in ones. */
  function preferences(): MockPreferences {
    return clone(savedPreferences ?? BUILT_IN_PREFERENCES);
  }

  function chatDefaults(): ChatDefaults {
    const { enter_to_send, ...turnSettings } = preferences();
    return {
      settings: { endpoint: currentEndpoint(), ...turnSettings } satisfies ChatSettings,
      tool_call_limit_max: 1000,
      turn_timeout_seconds_max: 3600,
      preferences: savedPreferences === null ? "defaults" : "saved",
      enter_to_send,
      compact_threshold_min: COMPACT_MIN,
      compact_threshold_max: COMPACT_MAX,
      compact_threshold_step: 8_000,
    };
  }

  /**
   * The overview as Rust returns it, with each instruction room worked out as Rust does
   * (ADR-0080): what is left of 16 KiB beside the other text and the headings a turn adds.
   */
  function overviewView(): SettingsOverview {
    const view = clone(settings);
    view.worktree_root_default = defaultWorktreeRoot();
    const bytes = (text: string): number => new TextEncoder().encode(text).length;
    const global = bytes(preferences().instructions);
    for (const workspace of view.workspaces) {
      const used = global === 0 ? WORKSPACE_HEADING_BYTES : BOTH_HEADINGS_BYTES + global;
      workspace.instructions_max_bytes = Math.max(0, INSTRUCTIONS_MAX_BYTES - used);
      workspace.git_worker = mockGitWorker(workspace);
    }
    const longest = Math.max(0, ...view.workspaces.map((w) => bytes(w.instructions ?? "")));
    view.chat.instructions_max_bytes =
      longest === 0
        ? INSTRUCTIONS_MAX_BYTES
        : Math.max(0, INSTRUCTIONS_MAX_BYTES - BOTH_HEADINGS_BYTES - longest);
    return view;
  }

  /** The chat defaults the settings window shows (ADR-0080). */
  function chatView(): ChatDefaultsView {
    const saved = preferences();
    return {
      defaults: {
        context_tokens: saved.context_tokens,
        max_output_tokens: saved.max_output_tokens,
        max_tool_calls: saved.max_tool_calls,
        turn_timeout_seconds: saved.turn_timeout_seconds,
        request_timeout_seconds: saved.request_timeout_seconds,
        instructions: saved.instructions,
      },
      source: savedPreferences === null ? "defaults" : "saved",
      context_tokens_max: CONTEXT_TOKENS_MAX,
      max_output_tokens_max: U32_MAX,
      tool_call_limit_max: 1000,
      turn_timeout_seconds_max: 3600,
      request_timeout_seconds_max: 3600,
      instructions_max_bytes: INSTRUCTIONS_MAX_BYTES,
    };
  }

  /** A recorded Claude Code connection's setup, or a refusal as core gives one. */
  /** The four grants Rust records for a Claude Code connection on Windows (ADR-0111). */
  function claudeCodeGrants(configFolder: string): ClaudeCodeGrantView[] {
    return [
      { role: "program", directory: "C:\\Users\\you\\.local\\bin", state: "active" },
      { role: "configuration", directory: configFolder, state: "active" },
      { role: "runtime", directory: "C:\\Data\\claude-code\\run", state: "active" },
      { role: "relay", directory: "C:\\OMGCode", state: "active" },
    ];
  }

  /** Whether a Claude Code connection holds an active grant for each of its four roles. */
  function mockClaudeCodeSettled(grants: readonly ClaudeCodeGrantView[]): boolean {
    return claudeCodeGrants("").every(({ role }) =>
      grants.some((grant) => grant.role === role && grant.state === "active"),
    );
  }

  function claudeCodeSetup(name: string) {
    const setup = settings.provider_profiles.find((p) => p.name === name)?.claude_code;
    if (setup === undefined) {
      fail("control", "the provider profile is not a Claude Code connection");
    }
    return setup;
  }

  /** The endpoint the next mock turn uses: the active connection's, or the default. */
  function currentEndpoint(): string {
    return settings.connection.endpoint;
  }

  /** Makes `wanted` (a profile name, or `null` for the default) the active connection. */
  function selectConnection(wanted: unknown): void {
    if (wanted !== null && typeof wanted !== "string") {
      fail("invalid_argument", "Bad profile.");
    }
    const profile =
      wanted === null ? null : settings.provider_profiles.find((p) => p.name === wanted);
    if (profile === undefined || (profile !== null && !profile.selectable)) {
      fail("control", "only a local profile with a recorded endpoint can be chosen");
    }
    for (const each of settings.provider_profiles) {
      each.active = each === profile;
    }
    settings.connection = {
      endpoint: profile?.endpoint ?? MOCK_ENDPOINT,
      source: "active",
      profile: profile?.name ?? null,
      kind: profile?.kind ?? null,
      subscription: profile?.auth === "subscription",
      selectable: true,
    };
  }

  /**
   * Whether a session's own choice can no longer be used as recorded: its profile is gone, cannot
   * be chosen, or has another endpoint (ADR-0071 decision 7), or, for a Claude Code connection,
   * is another profile under the same name (ADR-0111). Rust then refuses its turns.
   */
  function staleChoice(sessionId: string | null): boolean {
    const choice = sessionId === null ? undefined : sessionChoices.get(sessionId);
    if (!settings.connection.selectable || choice === undefined || choice.profile === FOLLOW) {
      return false;
    }
    if (choice.profile === null) {
      return choice.endpoint !== MOCK_ENDPOINT;
    }
    const profile = settings.provider_profiles.find((each) => each.name === choice.profile);
    return (
      profile === undefined ||
      !sessionSelectable(profile) ||
      sessionEndpoint(profile) !== choice.endpoint ||
      (isProgramKind(profile.kind) && identityOf(profile) !== choice.profileId)
    );
  }

  /**
   * Whether a prepared setup's named profile is still the one the setup confirmed: present, still
   * selectable, and the same recorded object (a profile removed and added again is another
   * identity). Follow and the default endpoint name no profile, so nothing is re-checked.
   */
  function setupProfileCurrent(choices: SessionChoice): boolean {
    if (typeof choices.profile !== "string") {
      return true;
    }
    const profile = settings.provider_profiles.find((each) => each.name === choices.profile);
    return (
      profile !== undefined &&
      sessionSelectable(profile) &&
      identityOf(profile) === choices.profileId
    );
  }

  /** The connection a session's next turn uses: its own choice, or the global default. */
  function effectiveConnection(sessionId: string | null): ConnectionView {
    const choice = sessionId === null ? undefined : sessionChoices.get(sessionId);
    if (!settings.connection.selectable || choice === undefined || choice.profile === FOLLOW) {
      return settings.connection;
    }
    const profile = settings.provider_profiles.find((each) => each.name === choice.profile);
    return {
      // A stale choice shows what was recorded, which the next turn refuses.
      endpoint: choice.endpoint ?? profile?.endpoint ?? MOCK_ENDPOINT,
      source: "active",
      profile: choice.profile,
      kind: profile?.kind ?? null,
      subscription: profile?.auth === "subscription",
      selectable: true,
    };
  }

  /** The efforts a session's connection takes: all, or none where core's endpoint rule takes none. */
  function acceptedEfforts(sessionId: string | null): ReasoningEffort[] {
    return effortsFor(effectiveConnection(sessionId));
  }

  function effortsFor(view: ConnectionView): ReasoningEffort[] {
    if (isProgramKind(view.kind)) {
      return [...CLAUDE_CODE_EFFORTS];
    }
    return endpointTakesEffort(view.endpoint) ? [...REASONING_EFFORTS] : [];
  }

  function modelsFor(view: ConnectionView): ChatModels["models"] {
    if (isProgramKind(view.kind)) {
      return CLAUDE_CODE_MODELS.map((id) => ({ id, cloud_tag: false }));
    }
    if (isHostedKind(view.kind)) {
      return [
        { id: "gpt-oss:120b", cloud_tag: false },
        { id: "qwen3-coder:480b", cloud_tag: false },
      ];
    }
    if (view.kind === "ollama_local") {
      return [
        { id: "gpt-oss:120b-cloud", cloud_tag: true },
        { id: "lfm2.5:latest", cloud_tag: false },
        { id: "qwen2.5-coder:7b", cloud_tag: false },
      ];
    }
    return [
      { id: "google/gemma-4-e4b", cloud_tag: false },
      { id: "qwen2.5-coder", cloud_tag: false },
    ];
  }

  /** What the composer reads for a session (ADR-0071). */
  function connectionStatus(sessionId: string | null): ConnectionStatus {
    const choice = sessionId === null ? undefined : sessionChoices.get(sessionId);
    const view = effectiveConnection(sessionId);
    const own = choice !== undefined && choice.profile !== FOLLOW;
    const stale = staleChoice(sessionId);
    const choices = settings.connection.selectable
      ? settings.provider_profiles.filter(sessionSelectable).map((profile) => ({
          name: profile.name,
          kind: profile.kind,
          endpoint: sessionEndpoint(profile) ?? "",
          subscription: profile.auth === "subscription",
          // A replacement under the same name is offered, but active only once chosen again.
          active: !stale && profile.name === view.profile,
        }))
      : [];
    return clone({
      connection: view,
      origin: !settings.connection.selectable ? "launch" : own ? "session" : "default",
      model: choice === undefined ? chatDefaults().settings.model : choice.model,
      reasoning_effort: choice?.effort ?? null,
      reasoning_efforts: acceptedEfforts(sessionId),
      stale,
      session_choices_unreadable: false,
      choices,
    } satisfies ConnectionStatus);
  }

  /** Applies one mock settings change after the same revision check as core. */
  /** Lets `workspace` use `account`, which replaces an account of the same host. */
  function selectMockAccount(workspace: WorkspaceSettingsView, account: ReviewHostView): void {
    const sameHost = (name: string): boolean => {
      const other = settings.review_hosts.find((entry) => mockSameName(entry.name, name));
      return other?.kind === account.kind && other.rest_origin === account.rest_origin;
    };
    workspace.source_control_accounts = [
      ...workspace.source_control_accounts.filter((name) => !sameHost(name)),
      account.name,
    ];
  }

  /** Like core (ADR-0164): a session worktree follows its parent, so its own settings stay. */
  function refuseWorktreeChange(args: Record<string, unknown>): void {
    if (mockWorkspace(args).parent_workspace_id !== null) {
      fail(
        "worktree_follows_parent",
        "This workspace is a session worktree. Change the workspace it came from instead.",
      );
    }
  }

  /**
   * Records a session worktree of `parentId` as core does (ADR-0164): a child workspace that keeps
   * the parent's preferences, on a new branch in the worktree root. A fetch needs task networking.
   */
  function createMockWorktree(parentId: string, title: string, fetch: boolean): string {
    const parent = mockWorkspace({ workspace_id: parentId });
    if (parent.parent_workspace_id !== null) {
      fail("worktree_parent_is_worktree", "A session worktree cannot have its own worktree.");
    }
    if (fetch && parent.task_network === "deny") {
      fail(
        "worktree_fetch_failed",
        "git fetch origin needs task networking for the workspace and an assigned Git toolchain profile.",
      );
    }
    const root = settings.worktree_root ?? defaultWorktreeRoot();
    if (root === null) {
      fail("no_development_root", "Choose a development root first.");
    }
    settings.worktree_root = root;
    const slug =
      title
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/^-|-$/g, "") // runs are already one dash
        .slice(0, 40) || "session";
    const suffix = (0xa00000 + settings.workspaces.length).toString(16).slice(-6);
    const parentName = parent.folder_display.split(/[\\/]/).pop() ?? "workspace";
    const child: WorkspaceSettingsView = {
      ...clone(parent),
      workspace_id: `77777777-7777-4777-8777-${String(settings.workspaces.length).padStart(12, "0")}`,
      parent_workspace_id: parent.workspace_id,
      worktree_branch: `omgcode/${slug}-${suffix}`,
      folder_display: `${root}/${parentName}-${slug}-${suffix}`,
      package_cache_root: null,
    };
    settings.workspaces.push(child);
    settings.revision += 1;
    return child.workspace_id;
  }

  /** `<development root>/.worktrees`, or `null` without a development root. */
  function defaultWorktreeRoot(): string | null {
    return settings.development_root === null ? null : `${settings.development_root}/.worktrees`;
  }

  /**
   * The worktree workspace of an archived session that no other active session uses, as core
   * finds it for `worktree_offer`; `null` otherwise.
   */
  function removableWorktree(sessionId: string): WorkspaceSettingsView | null {
    const item = session(sessionId);
    const workspaceId = sessionWorkspaces.get(sessionId);
    const workspace = settings.workspaces.find((w) => w.workspace_id === workspaceId);
    if (
      !item.summary.archived ||
      workspace === undefined ||
      workspace.parent_workspace_id === null
    ) {
      return null;
    }
    const shared = [...sessionWorkspaces].some(
      ([other, id]) =>
        other !== sessionId && id === workspaceId && byId.get(other)?.summary.archived === false,
    );
    return shared ? null : workspace;
  }

  function changeSettings(args: Record<string, unknown>, change: () => void): SettingsOverview {
    if (args.revision !== settings.revision) {
      fail("stale_revision", "The settings changed since this window read them.");
    }
    change();
    settings.revision += 1;
    return overviewView();
  }

  /** The optional `workspace_id` of a discovery request; a registered one or `null`. */
  function optionalWorkspace(args: Record<string, unknown>): string | null {
    if (args.workspace_id === null || args.workspace_id === undefined) {
      return null;
    }
    return mockWorkspace(args).workspace_id;
  }

  function mockRecorded(name: string): boolean {
    return settings.toolchain_profiles.some((p) => p.name.toLowerCase() === name.toLowerCase());
  }

  function mockProfile(name: string): ToolchainProfileView {
    const found = settings.toolchain_profiles.find(
      (p) => p.name.toLowerCase() === name.toLowerCase(),
    );
    if (found === undefined) {
      fail("control", "unknown profile");
    }
    return found;
  }

  function mockAssigned(workspace: WorkspaceSettingsView, name: string): boolean {
    return workspace.profiles.some((p) => p.toLowerCase() === name.toLowerCase());
  }

  function mockSameName(left: string, right: string): boolean {
    return left.toLowerCase() === right.toLowerCase();
  }

  /** The recorded account named `name`, or the refusal core gives. */
  function mockAccount(name: string): ReviewHostView {
    const host = settings.review_hosts.find((entry) => mockSameName(entry.name, name));
    if (host === undefined) {
      fail("control", "review host is not recorded");
    }
    return host;
  }

  /** Records `host` under core's count and name rules (ADR-0143, ADR-0149). */
  function mockAddAccount(host: ReviewHostView): void {
    if (settings.review_hosts.length >= MAX_REVIEW_HOSTS) {
      fail("control", "review host refused: at most 16 review hosts can be recorded");
    }
    if (settings.review_hosts.some((entry) => entry.name === host.name)) {
      fail("control", "review host refused: a review host with this name is already recorded");
    }
    settings.review_hosts.push(host);
  }

  function mockGrantId(): string {
    grantsMade += 1;
    return `00000000-0000-4000-8001-${String(grantsMade).padStart(12, "0")}`;
  }

  /** Records one active read-execute grant, as a confirmed grant ends up in core. */
  function mockGrant(workspaceId: string, directory: string): void {
    settings.container_grants.push({
      grant_id: mockGrantId(),
      workspace_id: workspaceId,
      directory,
      access: "read_execute",
      state: "active",
    });
  }

  /**
   * Like core (ADR-0107): the assignment ends, and the grants `mockReleasedGrants` finds that no
   * profile still assigned, and not the package cache root, needs are revoked.
   */
  function mockUnassign(workspace: WorkspaceSettingsView, profile: ToolchainProfileView): void {
    workspace.profiles = workspace.profiles.filter(
      (name) => name.toLowerCase() !== profile.name.toLowerCase(),
    );
    const needs = settings.toolchain_profiles
      .filter((other) => mockAssigned(workspace, other.name))
      .flatMap((other) => other.read_only_roots);
    if (workspace.package_cache_root !== null) {
      needs.push(workspace.package_cache_root);
    }
    const released = new Set(
      mockReleasedGrants(
        settings.container_grants,
        workspace.workspace_id,
        profile.read_only_roots,
        needs,
      ),
    );
    settings.container_grants = settings.container_grants.filter((grant) => !released.has(grant));
  }

  /** Home folders need a grant; `/usr/local` needs an administrator; the rest is readable. */
  function mockGrantNeed(workspaceId: string | null, folder: string): RootGrantNeed {
    if (workspaceId === null || !settings.container_grants_supported) {
      return "not_applicable";
    }
    if (
      settings.container_grants.some(
        (grant) => grant.workspace_id === workspaceId && folder.startsWith(grant.directory),
      )
    ) {
      return "readable";
    }
    if (folder.startsWith("/home/")) {
      return "needs_grant";
    }
    return folder.startsWith("/usr/local/") ? "needs_administrator" : "readable";
  }

  function mockDiscovery(workspaceId: string | null): ToolchainDiscovery {
    const proposals: ToolchainProposalView[] = MOCK_PROPOSALS.map((sample, index) => {
      const recorded = mockRecorded(sample.name);
      return {
        digest: mockDigest(index),
        family: sample.family,
        family_label: sample.family_label,
        name: sample.name,
        version: sample.version,
        read_only_roots: sample.roots.map((folder) => ({
          folder,
          grant: mockGrantNeed(workspaceId, folder),
        })),
        path_entries: [...sample.path_entries],
        environment: sample.environment.map((variable) => ({ ...variable })),
        notes: [...sample.notes],
        refusal: recorded ? "a profile with this name already exists; remove it first" : null,
        recorded,
      };
    });
    const active =
      workspaceId === null || !settings.container_grants_supported
        ? null
        : settings.container_grants.some(
            (grant) =>
              grant.workspace_id === workspaceId &&
              grant.access === "read_write" &&
              grant.state === "active",
          );
    return {
      overview: overviewView(),
      workspace_id: workspaceId,
      workspace_grant_active: active,
      proposals,
      omitted: 0,
    };
  }

  /** The sample proposals a request selects, as Rust checks a selection: 1 to 8 known digests. */
  function mockSelection(args: Record<string, unknown>): MockProposal[] {
    const digests = Array.isArray(args.digests) ? args.digests.map(String) : [];
    if (
      digests.length < 1 ||
      digests.length > 8 ||
      new Set(digests).size !== digests.length ||
      !digests.every((digest) => /^[0-9a-f]{64}$/.test(digest))
    ) {
      fail("invalid_request", "Select 1 to 8 proposals at a time.");
    }
    return digests.map((digest) => {
      const found = MOCK_PROPOSALS.find((_, at) => mockDigest(at) === digest);
      if (found === undefined) {
        fail("discovery_changed", "The installed toolchains or the proposals changed.");
      }
      return found;
    });
  }

  /** The three flags of a granted-folder request; at least one is set, as core requires. */
  function mockFolderFlags(args: Record<string, unknown>): FolderFlags {
    const flags = {
      read: args.read === true,
      write: args.write === true,
      execute: args.execute === true,
    };
    if (!flags.read && !flags.write && !flags.execute) {
      fail("invalid_request", "Choose at least one of read, write, and execute.");
    }
    return flags;
  }

  /** The granted folder a request names, with the workspace that holds it. */
  function mockGrantedFolder(args: Record<string, unknown>): {
    workspace: WorkspaceSettingsView;
    folder: GrantedFolderView;
  } {
    const id = str(args, "grant_id");
    for (const workspace of settings.workspaces) {
      const folder = workspace.granted_folders.find((candidate) => candidate.id === id);
      if (folder !== undefined) {
        return { workspace, folder };
      }
    }
    return fail("control", "container grant refused: no such granted folder");
  }

  /**
   * The Git worker's state for a workspace, derived from the recorded grants on every read, as
   * core does (ADR-0139): an unsettled grant first, then the worker's folder, then the workspace's
   * own read-write grant. The stored `git_worker` says only what the grants cannot: that there is
   * no worker program (`no_program`) or no usable folder (`unavailable`).
   */
  function mockGitWorker(workspace: WorkspaceSettingsView): WorkspaceSettingsView["git_worker"] {
    const stored = workspace.git_worker;
    if (stored.state === "no_program" || stored.state === "unavailable") {
      return { state: stored.state, folder_display: null };
    }
    if (!settings.container_grants_supported) {
      return { state: "ready", folder_display: null };
    }
    const grants = settings.container_grants.filter(
      (grant) => grant.workspace_id === workspace.workspace_id,
    );
    if (grants.some((grant) => grant.state !== "active")) {
      return { state: "grants_unsettled", folder_display: null };
    }
    if (!grants.some((grant) => grant.directory === MOCK_WORKER_FOLDER)) {
      return { state: "folder_not_granted", folder_display: MOCK_WORKER_FOLDER };
    }
    return grants.some((grant) => grant.access === "read_write")
      ? { state: "ready", folder_display: null }
      : { state: "workspace_not_granted", folder_display: null };
  }

  function mockWorkspace(args: Record<string, unknown>): WorkspaceSettingsView {
    const id = str(args, "workspace_id");
    const found = settings.workspaces.find((w) => w.workspace_id === id);
    if (found === undefined) {
      fail("unknown_workspace", "The workspace is not registered.");
    }
    return found;
  }

  function initialSettings(): SettingsOverview {
    const workspace = "77777777-7777-4777-8777-777777777777";
    return {
      revision: 12,
      development_root: "/home/dev",
      worktree_root: null,
      worktree_root_default: null,
      workspaces: [
        {
          workspace_id: workspace,
          parent_workspace_id: null,
          worktree_branch: null,
          folder_display: "/home/dev/omgcode",
          model_tools: true,
          read: "allow",
          write: "prompt",
          execute: "deny",
          task_network: "deny",
          host_services: "deny",
          web_fetch: "prompt",
          git: "prompt",
          // A worker program is present, and no grant is recorded, so `mockGitWorker` shows the
          // case ADR-0139 fixes: the sandbox cannot read the worker's folder yet.
          git_worker: { state: "ready", folder_display: null },
          web_fetch_hosts: ["docs.example.com", "*.example.org"],
          granted_folders: [
            {
              id: "00000000-0000-4000-8002-000000000001",
              name: "reference",
              folder_display: "/home/dev/reference",
              read: true,
              write: false,
              execute: false,
            },
          ],
          write_tools: {
            edit: "allow",
            multi_edit: "allow",
            create: "allow",
            rename: "allow",
            delete: "prompt",
            create_directory: "allow",
          },
          profiles: [],
          source_control_accounts: [],
          package_cache_root: null,
          instructions: "Run the tests before answering.",
          instructions_max_bytes: 0,
        },
        {
          workspace_id: "88888888-8888-4888-8888-888888888888",
          parent_workspace_id: null,
          worktree_branch: null,
          folder_display: HOSTILE.rtl,
          model_tools: false,
          read: "deny",
          write: "deny",
          execute: "deny",
          task_network: "deny",
          host_services: "deny",
          web_fetch: "deny",
          git: "deny",
          git_worker: { state: "no_program", folder_display: null },
          web_fetch_hosts: [],
          granted_folders: [],
          write_tools: {
            edit: "allow",
            multi_edit: "allow",
            create: "allow",
            rename: "allow",
            delete: "allow",
            create_directory: "allow",
          },
          profiles: [],
          source_control_accounts: [],
          package_cache_root: null,
          instructions: "",
          instructions_max_bytes: 0,
        },
      ],
      connection: {
        endpoint: MOCK_ENDPOINT,
        source: "active",
        profile: null,
        kind: null,
        selectable: true,
      },
      provider_profiles: [
        {
          name: "lms",
          kind: "lm_studio",
          auth: "api_key",
          endpoint: MOCK_ENDPOINT,
          credential_bound: true,
          selectable: true,
          active: false,
          account_label: null,
        },
        {
          name: "ollama",
          kind: "ollama_local",
          auth: "none",
          endpoint: "http://127.0.0.1:11434/v1",
          credential_bound: false,
          selectable: true,
          active: false,
          account_label: null,
        },
      ],
      toolchain_profiles: [
        {
          name: "rust",
          platform: MOCK_PLATFORM,
          read_only_roots: ["/home/dev/.rustup"],
          path_entries: [],
          environment_names: ["RUSTUP_HOME"],
        },
      ],
      profile_platform: MOCK_PLATFORM,
      package_profiles: [],
      container_grants: [],
      container_grants_supported: true,
      skills: [
        {
          name: "review-checklist",
          purpose: "general",
          application: true,
          workspace_overrides: [{ workspace_id: workspace, enabled: false }],
        },
      ],
      review_hosts: [],
      chat: chatView(),
      git_identity: null,
      scope: null,
      // The mock starts set up, so the pages show first; **Setup guide** opens the guide.
      setup_finished: true,
    };
  }

  return { invoke };
}

export const mockInvoke: Invoker = createMockBackend().invoke;

/** The sample folders the mock's skill import cycles through; the last is already registered. */
const SAMPLE_SKILL_FOLDERS = ["release-notes", "api-docs", "review-checklist"];

/**
 * The sample folders the mock's review skill import cycles through; the last has a general skill's
 * name, so the shared registry's refusal shows (ADR-0142).
 */
const SAMPLE_REVIEW_SKILL_FOLDERS = ["pr-review", "security-review", "review-checklist"];

/** The most skills core registers. */
const MAX_SKILLS = 64;

/** The most bytes a recorded provider endpoint may have, as in core. */
const MAX_ENDPOINT_BYTES = 256;

/**
 * The mock's copy of core's local endpoint rule (`validate_base_url` with the profile length bound):
 * `http://<loopback IP>:<port>/v1`, with an optional trailing slash, a port from 1 to 65535, and no
 * user information, query, or fragment. Core remains the authority; this keeps the development mock
 * from accepting or refusing what the application would not.
 */
export function isLocalEndpoint(endpoint: string): boolean {
  return isLocalEndpointText(endpoint);
}

/**
 * The mock's copy of core's effort rule (`ModelEndpoint::takes_reasoning_effort`, ADR-0102), in
 * core's parse order. The endpoint decides, not the profile kind: a fixed endpoint, with or without
 * one trailing `/`, takes an effort only where its provider documents one, even when typed as an
 * `openai_compatible` address; any other typed address and a loopback endpoint take one; anything
 * else takes none.
 */
export function endpointTakesEffort(endpoint: string): boolean {
  for (const [kind, fixed] of Object.entries(FIXED_ENDPOINTS) as [FixedHostedKind, string][]) {
    if (endpoint === fixed || endpoint === `${fixed}/`) {
      return EFFORT_KINDS.has(kind);
    }
  }
  return isCustomEndpoint(endpoint) || isLocalEndpoint(endpoint);
}

/**
 * The mock's copy of core's typed-endpoint rule for `openai_compatible` (`validate_custom_url`,
 * ADR-0092), step by step. The browser's `URL` follows the same WHATWG standard as the `url` crate,
 * so "written exactly as the parser writes it" carries over: a `.` or `..` segment, an upper-case
 * host, a default port, or a non-ASCII host is rewritten by the parser and therefore refused.
 */
export function isCustomEndpoint(endpoint: string): boolean {
  if (
    new TextEncoder().encode(endpoint).length > MAX_ENDPOINT_BYTES ||
    !endpoint.startsWith("https://") ||
    Array.from(endpoint).some((c) => /[\p{Cc}\s%@?#\\]/u.test(c))
  ) {
    return false;
  }
  let url: URL;
  try {
    url = new URL(endpoint);
  } catch {
    return false;
  }
  const written = url.href;
  return (
    url.protocol === "https:" &&
    url.hostname !== "" &&
    // Port 0 reaches nothing; core refuses it as the loopback rule does.
    url.port !== "0" &&
    // A server on this computer uses a local kind, as core requires.
    !namesThisComputer(url.hostname) &&
    (written === endpoint || written === `${endpoint}/`) &&
    !url.pathname.includes("//")
  );
}

// Mirrors core's `is_this_computer`: `localhost` names, and loopback or unspecified addresses,
// including IPv4-mapped IPv6. `URL` writes IPv4 in dotted decimal and IPv6 compressed.
function namesThisComputer(hostname: string): boolean {
  // A name with trailing root dots (`localhost.`) resolves the same, so they are dropped first.
  let name = hostname;
  while (name.endsWith(".")) {
    name = name.slice(0, -1);
  }
  if (name === "localhost" || name.endsWith(".localhost")) {
    return true;
  }
  const octets = hostname.split(".");
  if (
    octets.length === 4 &&
    octets.every((octet) => octet !== "" && !Number.isNaN(Number(octet)))
  ) {
    return octets[0] === "127" || hostname === "0.0.0.0";
  }
  if (hostname === "[::1]" || hostname === "[::]" || hostname === "[::ffff:0:0]") {
    return true;
  }
  const mapped = "[::ffff:";
  const group = hostname.startsWith(mapped) ? hostname.slice(mapped.length).split(":")[0] : "";
  return group !== undefined && group.length === 4 && group.startsWith("7f");
}

function isLocalEndpointText(endpoint: string): boolean {
  if (new TextEncoder().encode(endpoint).length > MAX_ENDPOINT_BYTES) {
    return false;
  }
  if (Array.from(endpoint).some((c) => /\p{Cc}/u.test(c))) {
    return false;
  }
  const match = /^http:\/\/(?:\[([0-9A-Fa-f:]+)\]|([0-9.]+)):(\d+)\/v1\/?$/.exec(endpoint);
  if (match === null) {
    return false;
  }
  const [, v6, v4, port] = match;
  const portNumber = Number(port);
  if (!Number.isInteger(portNumber) || portNumber < 1 || portNumber > 65535) {
    return false;
  }
  return v6 === undefined ? isIpv4Loopback(v4 ?? "") : isIpv6Loopback(v6);
}

/** The bound core's `Secret` applies to a key, in UTF-8 bytes. */
const MAX_API_KEY_BYTES = 16 * 1024;

/**
 * Refuses an API key as Rust's `ApiKeyText::into_secret` does: not text, empty, over the bound,
 * or holding a control character. One message for all, as in Rust.
 */
function checkApiKey(key: unknown): void {
  if (
    typeof key !== "string" ||
    key === "" ||
    new TextEncoder().encode(key).length > MAX_API_KEY_BYTES ||
    /\p{Cc}/u.test(key)
  ) {
    fail(
      "invalid_request",
      "The API key is empty, longer than 16 KiB, or contains a control character.",
    );
  }
}

/** The most review hosts core records. */
const MAX_REVIEW_HOSTS = 16;

/** The largest review host token core accepts, in bytes. */
const MAX_REVIEW_TOKEN_BYTES = 4096;

/**
 * The mock's copy of the review token rules: the window's own check (non-empty, within 16 KiB, no
 * control character), then core's (visible ASCII without spaces, within 4 KiB).
 */
function checkReviewToken(token: unknown): void {
  if (
    typeof token !== "string" ||
    token === "" ||
    new TextEncoder().encode(token).length > MAX_API_KEY_BYTES ||
    /\p{Cc}/u.test(token)
  ) {
    fail(
      "invalid_request",
      "The token is empty, longer than 16 KiB, or contains a control character.",
    );
  }
  if (token.length > MAX_REVIEW_TOKEN_BYTES || !/^[\x21-\x7e]+$/.test(token)) {
    fail(
      "control",
      "review host refused: a review host token must be visible ASCII without spaces or line breaks",
    );
  }
}

/** The REST origin of each kind that has a fixed one. */
const FIXED_REVIEW_ORIGINS: Readonly<Record<string, string>> = {
  github: "https://api.github.com",
  gitlab: "https://gitlab.com",
  azure_devops: "https://dev.azure.com",
  bitbucket_cloud: "https://api.bitbucket.org",
};

const SELF_HOSTED_REVIEW_KINDS: ReadonlySet<string> = new Set([
  "github_enterprise",
  "gitlab_self_managed",
  "azure_devops_server",
  "bitbucket_data_center",
]);

const REVIEW_HOST_LABELS: Readonly<Record<string, string>> = {
  github: "GitHub",
  github_enterprise: "GitHub Enterprise Server",
  gitlab: "GitLab",
  gitlab_self_managed: "GitLab (self-managed)",
  azure_devops: "Azure DevOps Services",
  azure_devops_server: "Azure DevOps Server",
  bitbucket_cloud: "Bitbucket Cloud",
  bitbucket_data_center: "Bitbucket Data Center",
};

/**
 * The mock's copy of core's self-hosted base URL rule. It accepts `https` in any case, a DNS name of
 * two or more labels (each at most 63 bytes, the last not all digits), an optional port of one to
 * five digits, and up to eight path segments of at most 64 plain characters each. It refuses an IP
 * literal, `localhost`, a `.localhost` or `.local` name, a trailing slash, user information, a
 * query, or a fragment. It returns the text core records, with a lower-case scheme and host and the
 * default port 443 dropped, or `null` when core would refuse it.
 */
function reviewBaseUrl(text: string): string | null {
  const scheme = "https://";
  if (
    new TextEncoder().encode(text).length > 256 ||
    text.slice(0, scheme.length).toLowerCase() !== scheme ||
    text.endsWith("/") ||
    /[^\x21-\x7e]|[%@?#\\]/.test(text)
  ) {
    return null;
  }
  const rest = text.slice(scheme.length);
  const slash = rest.indexOf("/");
  const authority = slash === -1 ? rest : rest.slice(0, slash);
  const path = slash === -1 ? "" : rest.slice(slash);
  const segments = path === "" ? [] : path.slice(1).split("/");
  if (
    authority.startsWith("[") ||
    segments.length > 8 ||
    segments.some(
      (segment) =>
        segment.length > 64 || !/^[A-Za-z0-9._-]+$/.test(segment) || /^\.{1,2}$/.test(segment),
    )
  ) {
    return null;
  }
  // The port is the text after the last colon: one to five digits that are a number from 1 to
  // 65535, so `:000443` is refused and `:08080` is recorded as `:8080`. The default 443 is dropped.
  const colon = authority.lastIndexOf(":");
  const hostText = colon === -1 ? authority : authority.slice(0, colon);
  const portText = colon === -1 ? null : authority.slice(colon + 1);
  const port = portText === null ? null : Number(portText);
  if (
    portText !== null &&
    (!/^\d{1,5}$/.test(portText) || port === null || port < 1 || port > 65535)
  ) {
    return null;
  }
  // Core's host rule on the host as typed. A host is at most 253 bytes (which the 256-byte limit
  // on the whole URL never lets through; it is kept so the rule reads as core's does) and each label
  // is 1 to 63 letters, digits and inner hyphens. A last label of only digits is an IPv4 form.
  const host = hostText.toLowerCase();
  const labels = host.split(".");
  if (
    host.length === 0 ||
    host.length > 253 ||
    !labels.every((label) => label.length <= 63 && /^[a-z0-9]([a-z0-9-]*[a-z0-9])?$/.test(label)) ||
    /^\d+$/.test(labels[labels.length - 1] ?? "") ||
    labels.length < 2 ||
    host === "localhost" ||
    host.endsWith(".localhost") ||
    host.endsWith(".local")
  ) {
    return null;
  }
  // The URL parser must read the host as a domain name, not as an IP address, as core checks.
  try {
    if (new URL(`${scheme}${host}`).hostname !== host) {
      return null;
    }
  } catch {
    return null;
  }
  return `${scheme}${host}${port === null || port === 443 ? "" : `:${port}`}${path}`;
}

/** Builds the view of a new review host from an add request, refusing what core would. */
function reviewHostFor(args: Record<string, unknown>): ReviewHostView {
  const name = str(args, "name");
  const kind = str(args, "kind");
  const label = REVIEW_HOST_LABELS[kind];
  if (label === undefined) {
    return fail("invalid_argument", "Bad kind.");
  }
  if (!/^[a-z0-9][a-z0-9-]{0,31}$/.test(name)) {
    fail(
      "control",
      "review host refused: a host name is 1 to 32 characters of a-z, 0-9 and hyphens, starting with a letter or digit",
    );
  }
  const baseUrl = typeof args.base_url === "string" ? args.base_url : null;
  const organization = typeof args.organization === "string" ? args.organization : null;
  const selfHosted = SELF_HOSTED_REVIEW_KINDS.has(kind);
  if (selfHosted !== (baseUrl !== null)) {
    fail(
      "control",
      selfHosted
        ? "review host refused: this kind needs a base URL"
        : "review host refused: this kind takes no base URL",
    );
  }
  if ((kind === "azure_devops") !== (organization !== null)) {
    fail(
      "control",
      kind === "azure_devops"
        ? "review host refused: this kind needs an organization"
        : "review host refused: this kind takes no organization",
    );
  }
  const recordedBase = baseUrl === null ? null : reviewBaseUrl(baseUrl);
  if (baseUrl !== null && recordedBase === null) {
    fail("control", "review host refused: the base URL is not a valid https:// address");
  }
  // Core records an Azure DevOps Server host at its collection, which is the first path segment.
  if (
    kind === "azure_devops_server" &&
    recordedBase !== null &&
    new URL(recordedBase).pathname === "/"
  ) {
    fail(
      "control",
      "review host refused: an Azure DevOps Server base URL must end with the collection",
    );
  }
  // Core wants 1 to 50 letters, digits and hyphens that start and end with a letter or a digit.
  if (organization !== null && !/^[a-z0-9]([a-z0-9-]{0,48}[a-z0-9])?$/i.test(organization)) {
    fail("control", "review host refused: the organization is not valid");
  }
  return {
    name,
    kind: kind as ReviewHostKind,
    kind_label: label,
    base_url: recordedBase,
    organization: organization === null ? null : organization.toLowerCase(),
    rest_origin:
      recordedBase === null ? (FIXED_REVIEW_ORIGINS[kind] ?? "") : new URL(recordedBase).origin,
    token_readable: true,
    credential_manager: null,
    username: mockUsername(args.username) ?? DEFAULT_GIT_USERNAMES[kind as ReviewHostKind],
    sign_in: null,
  };
}

/** The login the mock's Git Credential Manager reports when none is asked for (ADR-0149). */
const MOCK_LOGIN = "octo-cat";

/** The username Git sends with a pasted token when none is typed, as core's table has it. */
const DEFAULT_GIT_USERNAMES: Readonly<Record<ReviewHostKind, string>> = {
  github: "x-access-token",
  github_enterprise: "x-access-token",
  gitlab: "oauth2",
  gitlab_self_managed: "oauth2",
  azure_devops: "",
  azure_devops_server: "",
  bitbucket_cloud: "x-token-auth",
  bitbucket_data_center: "x-token-auth",
};

/**
 * A typed username, or `null` for none. Like core it is 1 to 256 characters with no colon, which
 * Git's Basic header could not carry, and no control character.
 */
function mockUsername(value: unknown): string | null {
  if (value === undefined || value === null) {
    return null;
  }
  const username = String(value).trim();
  if (username === "") {
    return null;
  }
  // biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are refused.
  if (username.length > 256 || /[\x00-\x1f\x7f:]/.test(username)) {
    fail(
      "invalid_request",
      "The username must be 1 to 256 characters, with no colon or control character.",
    );
  }
  return username;
}

/** `127.0.0.0/8` in strict dotted decimal: four parts, no leading zero. */
function isIpv4Loopback(host: string): boolean {
  const parts = host.split(".");
  return (
    parts.length === 4 &&
    parts.every((part) => /^(0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255) &&
    parts[0] === "127"
  );
}

/** Only `::1`, in any spelling of eight groups; no embedded IPv4 form. */
function isIpv6Loopback(host: string): boolean {
  const halves = host.split("::");
  if (halves.length > 2) {
    return false;
  }
  const groups = (half: string | undefined): string[] =>
    half === undefined || half === "" ? [] : half.split(":");
  const head = groups(halves[0]);
  const tail = groups(halves[1]);
  const missing = 8 - head.length - tail.length;
  if (halves.length === 1 ? missing !== 0 : missing < 1) {
    return false;
  }
  const all = [...head, ...Array<string>(halves.length === 1 ? 0 : missing).fill("0"), ...tail];
  if (!all.every((group) => /^[0-9A-Fa-f]{1,4}$/.test(group))) {
    return false;
  }
  const values = all.map((group) => Number.parseInt(group, 16));
  return values.slice(0, 7).every((value) => value === 0) && values[7] === 1;
}

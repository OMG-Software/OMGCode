import type {
  ReviewEvent,
  ReviewFetchPhase,
  ReviewHostRef,
  ReviewInfoView,
  ReviewOperation,
  ReviewOperationState,
  ReviewProgressView,
  ReviewRemoveResult,
  ReviewSkillList,
  SessionSetupChoice,
  SessionSummary,
  SettingsOverview,
  TranscriptEntry,
} from "../ipc/types";
import { type FixtureSession, HOSTILE } from "./fixtures";

/**
 * The mock's pull request reviews (ADR-0144): the six `review_*` commands and the review sessions
 * they make. A fetch advances one step for each `review_progress` call, so a test or a person
 * watching sees every phase. The address text steers a run, because the mock has no host:
 *
 * - `fail`: the fetch fails part-way through the file versions.
 * - `ambiguous`: `review_start` refuses the address as `review_address_ambiguous`.
 * - `partial`: the pull request has 1,500 changed files, of which 3 are kept.
 * - `hostile`: the title, the repository and the context carry markup and a line break.
 * - `fork`: the pull request comes from another repository.
 * - `stubborn`: the first removal leaves the review's folder, so **Retry** is offered.
 */

interface Fail {
  code: string;
  message: string;
}

function fail(code: string, message: string): never {
  const error: Fail = { code, message };
  throw error;
}

function text(args: Record<string, unknown>, key: string): string {
  const value = args[key];
  return typeof value === "string" ? value : fail("invalid_argument", `Missing ${key}.`);
}

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

/** The most fetches that run at once, and the finished ones kept (core's bounds). */
export const MOCK_REVIEW_RUNNING_MAX = 2;
export const MOCK_REVIEW_FINISHED_MAX = 16;
/** The longest address core takes. */
const ADDRESS_MAX_BYTES = 2048;
/** How many changed files a mock review keeps. */
const KEPT_FILES = 3;
const PARTIAL_TOTAL_FILES = 1500;
const MOCK_BASE_COMMIT = "0123456789abcdef0123456789abcdef01234567";
const MOCK_HEAD_COMMIT = "fedcba9876543210fedcba9876543210fedcba98";
const MOCK_SHA256 = "a".repeat(64);

interface Step {
  phase: ReviewFetchPhase;
  done: number;
  total: number;
}

/** What each `review_progress` call shows while the fetch runs; the call after the last finishes it. */
const STEPS: readonly Step[] = [
  { phase: "starting", done: 0, total: 0 },
  { phase: "pull_request", done: 0, total: 0 },
  { phase: "changed_files", done: 0, total: KEPT_FILES },
  { phase: "head_tree", done: 0, total: KEPT_FILES },
  { phase: "file_versions", done: 0, total: KEPT_FILES },
  { phase: "file_versions", done: 1, total: KEPT_FILES },
  { phase: "file_versions", done: 2, total: KEPT_FILES },
  { phase: "file_versions", done: 3, total: KEPT_FILES },
  { phase: "manifest", done: KEPT_FILES, total: KEPT_FILES },
];
/** The step a failing fetch stops at. */
const FAIL_AT_STEP = 6;

interface Address {
  origin: string;
  hostname: string;
  owner: string;
  repository: string;
  number: number;
}

const ADDRESS_PATTERN =
  /^https:\/\/([a-z0-9.-]+)(:\d+)?\/([^/\s?#]+)\/([^/\s?#]+)\/pull\/(\d{1,9})(?:[/?#]\S*)?$/i;

function parseAddress(address: string): Address {
  const trimmed = address.trim();
  const found = ADDRESS_PATTERN.exec(trimmed);
  if (new TextEncoder().encode(trimmed).length > ADDRESS_MAX_BYTES || found === null) {
    return fail("review_address_unrecognised", "The address is not a pull request address.");
  }
  const [, hostname = "", port = "", owner = "", repository = "", number = "0"] = found;
  if (trimmed.toLowerCase().includes("ambiguous")) {
    fail("review_address_ambiguous", "More than one review host matches this address.");
  }
  return {
    origin: `https://${hostname.toLowerCase()}${port}`,
    hostname: hostname.toLowerCase(),
    owner,
    repository,
    number: Number(number),
  };
}

/** One review fetch, as the mock keeps it. */
interface Run<Choice> {
  id: string;
  address: string;
  parsed: Address;
  hostRef: ReviewHostRef;
  choice: Choice | null;
  step: number;
  state: ReviewOperationState;
  phase: ReviewFetchPhase;
  done: number;
  total: number;
  cancelRequested: boolean;
  error: { code: string; message: string } | null;
  session: SessionSummary | null;
}

/** What a review session keeps beside its transcript. */
interface ReviewRecord {
  info: ReviewInfoView;
  stubborn: boolean;
  removals: number;
}

/** What the mock backend gives the review commands, so no session logic is copied here. */
export interface MockReviewDeps<Choice> {
  now: () => number;
  settings: SettingsOverview;
  sessions: FixtureSession[];
  byId: Map<string, FixtureSession>;
  /** Redeems the new-session dialog's setup as `session_create` does, or refuses it. */
  redeem(setup: SessionSetupChoice): Choice;
  /** Records the connection the setup chose for the new session. */
  adopt(sessionId: string, choice: Choice): void;
  /** Stops the session's running turn, if one runs. */
  stopTurn(sessionId: string): void;
}

export interface MockReviews {
  skills(): ReviewSkillList;
  start(args: Record<string, unknown>): ReviewOperation;
  progress(args: Record<string, unknown>): ReviewProgressView;
  cancel(args: Record<string, unknown>): ReviewProgressView;
  info(args: Record<string, unknown>): ReviewInfoView;
  remove(args: Record<string, unknown>): ReviewRemoveResult;
  /** The review sessions, which a group never holds. */
  sessions(): FixtureSession[];
  isReview(sessionId: string): boolean;
  /** Refuses a closed review's message or file listing with `review_closed`. */
  requireOpen(sessionId: string): void;
  /** Records the PR context message at a review's first turn. Core records it at the start; this keeps the empty state testable. */
  noteTurn(sessionId: string): void;
}

/** The description the **New Review** dialog shows for a sample review skill. */
function describeSkill(name: string): string {
  return name === "pr-review"
    ? "Reads a pull request for correctness and risk and drafts comments."
    : name === "security-review"
      ? `Looks for security problems in a pull request. ${HOSTILE.img}`
      : "";
}

export function createMockReviews<Choice>(deps: MockReviewDeps<Choice>): MockReviews {
  const runs = new Map<string, Run<Choice>>();
  const records = new Map<string, ReviewRecord>();
  let runsMade = 0;

  const stamp = (): string => new Date(deps.now()).toISOString();

  function run(args: Record<string, unknown>): Run<Choice> {
    return runs.get(text(args, "operation_id")) ?? fail("not_found", "No such review fetch.");
  }

  function view(item: Run<Choice>): ReviewProgressView {
    return clone({
      operation_id: item.id,
      state: item.state,
      phase: item.phase,
      done: item.done,
      total: item.total,
      cancel_requested: item.cancelRequested,
      error: item.state === "failed" ? item.error : null,
      session: item.state === "done" ? item.session : null,
    });
  }

  function hostFor(parsed: Address): ReviewHostRef {
    const recorded = deps.settings.review_hosts;
    const byBase = recorded.find((host) => {
      try {
        return host.base_url !== null && new URL(host.base_url).hostname === parsed.hostname;
      } catch {
        return false;
      }
    });
    const github =
      parsed.hostname === "github.com"
        ? (recorded.find((host) => host.kind === "github") ?? null)
        : null;
    const found = byBase ?? github;
    if (found !== undefined && found !== null) {
      if (!found.token_readable) {
        fail("review_host_unavailable", "The review host's token cannot be read.");
      }
      return {
        id: `mock-host-${found.name}`,
        name: found.name,
        kind: found.kind,
        rest_origin: found.rest_origin,
      };
    }
    if (parsed.hostname !== "github.com") {
      return fail("review_host_unknown", "No review host is recorded for this address.");
    }
    return {
      id: "mock-host-github",
      name: "github",
      kind: "github",
      rest_origin: "https://api.github.com",
    };
  }

  function skillEnabled(name: string): boolean {
    return deps.settings.skills.some(
      (skill) => skill.name === name && skill.purpose === "review" && skill.application === true,
    );
  }

  function titleOf(address: string, parsed: Address): string {
    return address.toLowerCase().includes("hostile")
      ? `${HOSTILE.img} fix the build\nsecond line ${HOSTILE.rtl}`
      : `Fix the flaky test in ${parsed.repository}`;
  }

  function infoFor(item: Run<Choice>): ReviewInfoView {
    const lower = item.address.toLowerCase();
    const partial = lower.includes("partial");
    const { parsed } = item;
    const repository = lower.includes("hostile")
      ? `${parsed.owner}/${parsed.repository}${HOSTILE.img}`
      : `${parsed.owner}/${parsed.repository}`;
    return {
      review_id: `review-${item.id}`,
      open: true,
      host_name: item.hostRef.name,
      host_kind: item.hostRef.kind,
      rest_origin: item.hostRef.rest_origin,
      target_repository: repository,
      source_repository: lower.includes("fork") ? `contributor/${parsed.repository}` : repository,
      pull_request: parsed.number,
      base_commit: MOCK_BASE_COMMIT,
      head_commit: MOCK_HEAD_COMMIT,
      changed_files: KEPT_FILES,
      total_files: partial ? PARTIAL_TOTAL_FILES : null,
      partial,
      incomplete: partial ? { too_large: 1, binary: 1 } : {},
      title: titleOf(item.address, parsed),
      author: "octocat",
      state: "open",
      context: null,
      context_complete: null,
    };
  }

  function push(item: FixtureSession, event: ReviewEvent): void {
    const last = item.entries[item.entries.length - 1];
    const entry: TranscriptEntry = {
      seq: (last?.seq ?? 0) + 1,
      timestamp: stamp(),
      kind: "review",
      event,
    };
    item.entries.push(entry);
    item.summary.event_count = item.entries.length;
    item.summary.updated_at = stamp();
  }

  function finish(item: Run<Choice>): void {
    const id = `00000000-0000-4000-8000-${String(100 + deps.sessions.length).padStart(12, "0")}`;
    const info = infoFor(item);
    const summary: SessionSummary = {
      session_id: id,
      title: `${info.target_repository}#${info.pull_request}`,
      created_at: stamp(),
      updated_at: stamp(),
      status: "idle",
      archived: false,
      event_count: 0,
      invalid_code: null,
      review: "open",
    };
    const created: FixtureSession = { summary, entries: [], incomplete_tail: false };
    push(created, {
      review_event: "started",
      started: {
        review_id: info.review_id,
        host: item.hostRef,
        target_repository: info.target_repository,
        source_repository: info.source_repository,
        pull_request: info.pull_request,
        base_commit: info.base_commit,
        head_commit: info.head_commit,
        changed_files: info.changed_files,
        ...(info.total_files === null ? {} : { total_files: info.total_files }),
        partial: info.partial,
        ...(Object.keys(info.incomplete).length === 0 ? {} : { incomplete: info.incomplete }),
        manifest_sha256: MOCK_SHA256,
      },
    });
    deps.sessions.push(created);
    deps.byId.set(id, created);
    if (item.choice !== null) {
      deps.adopt(id, item.choice);
    }
    records.set(id, {
      info,
      stubborn: item.address.toLowerCase().includes("stubborn"),
      removals: 0,
    });
    item.session = clone(summary);
    item.state = "done";
    item.phase = "done";
    item.done = item.total;
  }

  function advance(item: Run<Choice>): void {
    if (item.state !== "running") {
      return;
    }
    if (item.cancelRequested) {
      item.state = "cancelled";
      return;
    }
    const step = STEPS[item.step];
    if (step === undefined) {
      finish(item);
      return;
    }
    if (item.step === FAIL_AT_STEP && item.address.toLowerCase().includes("fail")) {
      item.state = "failed";
      item.error = { code: "review_host_unavailable", message: "The review host did not answer." };
      return;
    }
    item.phase = step.phase;
    item.done = step.done;
    item.total = step.total;
    item.step += 1;
  }

  /** Keeps at most the finished fetches core keeps, dropping the oldest. */
  function evict(): void {
    const finished = [...runs.values()].filter((item) => item.state !== "running");
    for (const item of finished.slice(0, Math.max(0, finished.length - MOCK_REVIEW_FINISHED_MAX))) {
      runs.delete(item.id);
    }
  }

  function record(args: Record<string, unknown>): {
    id: string;
    item: FixtureSession;
    kept: ReviewRecord;
  } {
    const id = text(args, "session_id");
    const item = deps.byId.get(id) ?? fail("not_found", "No such session.");
    const kept = records.get(id) ?? fail("not_found", "This session is not a review.");
    return { id, item, kept };
  }

  function contextFor(info: ReviewInfoView): string {
    return [
      `Pull request ${info.target_repository}#${info.pull_request} on ${info.host_name}.`,
      `Title: ${info.title ?? ""}`,
      `Changed files: ${info.changed_files}${info.partial ? ` of ${info.total_files}` : ""}.`,
      "The files are in the review folder; read them with the read tool.",
    ].join("\n");
  }

  return {
    skills() {
      return {
        skills: deps.settings.skills
          .filter((skill) => skill.purpose === "review" && skill.application === true)
          .map((skill) => ({ name: skill.name, description: describeSkill(skill.name) })),
      };
    },
    start(args) {
      const address = text(args, "address");
      const skill = text(args, "skill");
      const parsed = parseAddress(address);
      if (!skillEnabled(skill)) {
        fail("invalid_request", "That review skill is not enabled.");
      }
      const setup = args.setup ?? null;
      if (
        [...runs.values()].filter((item) => item.state === "running").length >=
        MOCK_REVIEW_RUNNING_MAX
      ) {
        fail("busy", "Two reviews are already being fetched. Wait for one to finish.");
      }
      const host = hostFor(parsed);
      const choice = setup === null ? null : deps.redeem(setup as SessionSetupChoice);
      runsMade += 1;
      const item: Run<Choice> = {
        id: `00000000-0000-4000-9000-${String(runsMade).padStart(12, "0")}`,
        address,
        parsed,
        hostRef: host,
        choice,
        step: 0,
        state: "running",
        phase: "starting",
        done: 0,
        total: 0,
        cancelRequested: false,
        error: null,
        session: null,
      };
      runs.set(item.id, item);
      evict();
      return { operation_id: item.id };
    },
    progress(args) {
      const item = run(args);
      advance(item);
      return view(item);
    },
    cancel(args) {
      const item = run(args);
      if (item.state === "running") {
        item.cancelRequested = true;
      }
      return view(item);
    },
    info(args) {
      return clone(record(args).kept.info);
    },
    remove(args) {
      const { id, item, kept } = record(args);
      // Rust asks in a native dialog first; the mock accepts it, as for every confirmation.
      deps.stopTurn(id);
      kept.removals += 1;
      const left = kept.stubborn && kept.removals === 1;
      item.summary.review = "closed";
      item.summary.status = "idle";
      kept.info = { ...kept.info, open: false, title: null, author: null, state: null };
      push(item, {
        review_event: "closed",
        closed: { reason: "removed", folder_deleted: !left },
      });
      return {
        closed: true,
        folder_deleted: !left,
        code: left ? "review_removal_incomplete" : null,
      };
    },
    sessions() {
      return [...records.keys()].flatMap((id) => {
        const item = deps.byId.get(id);
        return item === undefined ? [] : [item];
      });
    },
    isReview(sessionId) {
      return records.has(sessionId);
    },
    requireOpen(sessionId) {
      if (records.get(sessionId)?.info.open === false) {
        fail("review_closed", "The review is closed.");
      }
    },
    noteTurn(sessionId) {
      const kept = records.get(sessionId);
      const item = deps.byId.get(sessionId);
      if (kept === undefined || item === undefined || kept.info.context !== null) {
        return;
      }
      const body = contextFor(kept.info);
      kept.info = { ...kept.info, context: body, context_complete: true };
      push(item, { review_event: "context", text: body, sha256: MOCK_SHA256, complete: true });
    },
  };
}

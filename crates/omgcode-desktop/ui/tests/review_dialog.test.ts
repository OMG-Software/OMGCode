import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type {
  ReviewProgressView,
  ReviewSkillView,
  SessionSetup,
  SessionSummary,
} from "../src/ipc/types";
import {
  addressProblem,
  CANCELLED_NOTE,
  createNewReviewDialog,
  MAX_BUSY_PROGRESS_READS,
  MAY_EXIST_NOTE,
  type NewReviewDialog,
  NO_SESSION_NOTE,
  NO_SKILLS_NOTE,
  progressText,
  REVIEW_POLL_MS,
} from "../src/main/new_review";
import {
  buttonByText,
  connectionStatus,
  type FakeIpc,
  type Handler,
  HOSTILE_IMG,
  installFakeIpc,
  rejection,
  session,
  settle,
} from "./helpers";

const SKILLS: ReviewSkillView[] = [
  { name: "pr-review", description: "Reads a pull request." },
  { name: "security-review", description: `Looks for problems ${HOSTILE_IMG}` },
];

const ADDRESS = "https://github.com/owner/repo/pull/12";

function prepared(overrides: Partial<SessionSetup> = {}): SessionSetup {
  return {
    setup_id: "setup-1",
    connection: connectionStatus().connection,
    model: "qwen",
    models: [{ id: "qwen", cloud_tag: false }],
    reasoning_efforts: ["low", "high"],
    list_error: null,
    ...overrides,
  };
}

function progress(overrides: Partial<ReviewProgressView> = {}): ReviewProgressView {
  return {
    operation_id: "op-1",
    state: "running",
    phase: "file_versions",
    done: 1,
    total: 3,
    cancel_requested: false,
    error: null,
    session: null,
    ...overrides,
  };
}

let ipc: FakeIpc;
let dialog: NewReviewDialog;
let created: SessionSummary[];

function mount(handlers: Record<string, Handler> = {}): void {
  ipc = installFakeIpc({
    review_skills: () => ({ skills: SKILLS }),
    connection_status: () => connectionStatus(),
    session_setup: () => prepared(),
    review_start: () => ({ operation_id: "op-1" }),
    review_progress: () => progress(),
    review_cancel: () => progress({ cancel_requested: true }),
    settings_show_window: () => null,
    ...handlers,
  });
  created = [];
  dialog = createNewReviewDialog((made) => created.push(made));
  document.body.replaceChildren(dialog.element);
}

async function show(handlers: Record<string, Handler> = {}): Promise<void> {
  mount(handlers);
  void dialog.show();
  await settle();
}

function field<T extends HTMLElement>(selector: string): T {
  const found = dialog.element.querySelector<T>(selector);
  if (found === null) {
    throw new Error(`No ${selector} in the dialog`);
  }
  return found;
}

const addressInput = (): HTMLInputElement => field('input[aria-label="Pull request URL"]');
const skillSelect = (): HTMLSelectElement => field('select[aria-label="Review skill"]');
const errorLine = (): HTMLElement => field(".error");
const noteLine = (): HTMLElement => field(".review-outcome");
const startButton = (): HTMLButtonElement => buttonByText(dialog.element, "Start review");
const phaseLine = (): HTMLElement => field(".review-phase");
const bar = (): HTMLProgressElement => field("progress");

function type(value: string): void {
  const input = addressInput();
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

async function begin(address = ADDRESS): Promise<void> {
  type(address);
  startButton().click();
  await settle();
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  dialog.dispose();
  document.body.replaceChildren();
  setInvoker(null);
  vi.useRealTimers();
});

describe("new review dialog: the form", () => {
  it("offers Provider, Model and Effort first, then the URL and the skill", async () => {
    await show();
    const labels = Array.from(dialog.element.querySelectorAll("label.field > span")).map(
      (label) => label.textContent,
    );
    expect(labels).toEqual(["Provider", "Model", "Effort", "Pull request URL", "Review skill"]);
    expect(dialog.element.querySelector("h2")?.textContent).toBe("New Review");
    expect(Array.from(skillSelect().options).map((option) => option.value)).toEqual([
      "pr-review",
      "security-review",
    ]);
    expect(startButton().disabled).toBe(false);
    expect(ipc.callsTo("session_setup")).toHaveLength(1);
  });

  it("says no skill is enabled, names where to enable one, and offers the settings window", async () => {
    await show({ review_skills: () => ({ skills: [] }) });
    expect(dialog.element.textContent).toContain(NO_SKILLS_NOTE);
    expect(NO_SKILLS_NOTE).toContain("Settings → Reviews → Review skills");
    expect(dialog.element.querySelector('select[aria-label="Review skill"]')).toBeNull();
    expect(startButton().disabled).toBe(true);
    buttonByText(dialog.element, "Open settings").click();
    await settle();
    expect(ipc.callsTo("settings_show_window")).toHaveLength(1);
    expect(dialog.element.open).toBe(false);
  });

  it("shows the skill's description as text only", async () => {
    await show();
    const choices = skillSelect();
    choices.value = "security-review";
    choices.dispatchEvent(new Event("change", { bubbles: true }));
    expect(dialog.element.textContent).toContain(`Looks for problems ${HOSTILE_IMG}`);
    expect(dialog.element.querySelector("img")).toBeNull();
  });

  it("says why the form could not load", async () => {
    await show({ review_skills: () => rejection("internal", "The skill list could not be read.") });
    expect(dialog.element.textContent).toContain("The skill list could not be read. (internal)");
    expect(dialog.element.querySelector('input[aria-label="Pull request URL"]')).toBeNull();
  });
});

describe("new review dialog: validation", () => {
  it("refuses an empty URL without calling core", async () => {
    await show();
    startButton().click();
    await settle();
    expect(errorLine().textContent).toBe("Enter the pull request URL.");
    expect(errorLine().hidden).toBe(false);
    expect(ipc.callsTo("review_start")).toHaveLength(0);
    type("   ");
    startButton().click();
    await settle();
    expect(ipc.callsTo("review_start")).toHaveLength(0);
  });

  it("refuses a URL over 2,048 bytes", async () => {
    await show();
    type(`https://example.test/${"a".repeat(2048)}`);
    startButton().click();
    await settle();
    expect(errorLine().textContent).toBe("The URL is longer than 2,048 bytes.");
    expect(ipc.callsTo("review_start")).toHaveLength(0);
    expect(addressProblem(`https://x.test/${"é".repeat(1100)}`)).not.toBeNull();
    expect(addressProblem(ADDRESS)).toBeNull();
  });

  it("asks for a model when the connection lists some and none is chosen", async () => {
    await show({ session_setup: () => prepared({ model: "" }) });
    type(ADDRESS);
    startButton().click();
    await settle();
    expect(errorLine().textContent).toBe("Choose a model for this session.");
    expect(ipc.callsTo("review_start")).toHaveLength(0);
  });

  it("sends the trimmed URL, the skill and the setup choice", async () => {
    await show();
    skillSelect().value = "security-review";
    skillSelect().dispatchEvent(new Event("change", { bubbles: true }));
    await begin(`  ${ADDRESS}  `);
    expect(ipc.callsTo("review_start").map((call) => call.args)).toEqual([
      {
        address: ADDRESS,
        skill: "security-review",
        setup: { setup_id: "setup-1", model: "qwen", reasoning_effort: null },
      },
    ]);
  });
});

describe("new review dialog: progress", () => {
  it("shows the phase and done / total, locks the form, and polls on the interval", async () => {
    let calls = 0;
    await show({
      review_progress: () => {
        calls += 1;
        return progress({ phase: "file_versions", done: calls, total: 3 });
      },
    });
    await begin();
    expect(phaseLine().textContent).toBe("Fetching the file versions: 1 / 3");
    expect(bar().max).toBe(3);
    expect(bar().value).toBe(1);
    expect(addressInput().disabled).toBe(true);
    expect(skillSelect().disabled).toBe(true);
    expect(startButton().disabled).toBe(true);
    expect(buttonByText(dialog.element, "Close").disabled).toBe(true);
    await settle(REVIEW_POLL_MS);
    expect(phaseLine().textContent).toBe("Fetching the file versions: 2 / 3");
    expect(ipc.callsTo("review_progress").every((call) => call.args.operation_id === "op-1")).toBe(
      true,
    );
  });

  it("does not close on Escape while a fetch runs", async () => {
    await show();
    await begin();
    const dismissal = new Event("cancel", { cancelable: true });
    dialog.element.dispatchEvent(dismissal);
    expect(dismissal.defaultPrevented).toBe(true);
    expect(dialog.element.open).toBe(true);
  });

  it("names an unknown phase by its own code", () => {
    expect(progressText({ phase: "head_tree", done: 0, total: 0 })).toBe("Reading the head tree");
    expect(progressText({ phase: "later_phase" as never, done: 2, total: 5 })).toBe(
      "later_phase: 2 / 5",
    );
  });

  it("closes and hands over the new session when the fetch is done", async () => {
    const made = session({ session_id: "r-new", title: "owner/repo#12", review: "open" });
    let calls = 0;
    await show({
      review_progress: () => {
        calls += 1;
        return calls < 2 ? progress() : progress({ state: "done", phase: "done", session: made });
      },
    });
    await begin();
    expect(created).toEqual([]);
    await settle(REVIEW_POLL_MS);
    expect(created).toEqual([made]);
    expect(dialog.element.open).toBe(false);
    const polled = ipc.callsTo("review_progress").length;
    await settle(REVIEW_POLL_MS * 4);
    expect(ipc.callsTo("review_progress")).toHaveLength(polled);
  });

  it("says so when a finished fetch has no session", async () => {
    await show({
      review_progress: () => progress({ state: "done", phase: "done", session: null }),
    });
    await begin();
    expect(created).toEqual([]);
    expect(errorLine().textContent).toBe(NO_SESSION_NOTE);
  });
});

describe("new review dialog: failure", () => {
  it("shows the failure's message and code as text, and needs the models read again", async () => {
    const message = `The host said no ${HOSTILE_IMG}`;
    await show({
      review_progress: () =>
        progress({ state: "failed", error: { code: "review_host_unavailable", message } }),
    });
    await begin();
    expect(errorLine().textContent).toBe(`${message} (review_host_unavailable)`);
    expect(dialog.element.querySelector("img")).toBeNull();
    expect(created).toEqual([]);
    expect(dialog.element.open).toBe(true);
    // The setup was spent: the form is open again, but a new one has to be read first.
    expect(addressInput().disabled).toBe(false);
    expect(startButton().disabled).toBe(true);
    expect(dialog.element.querySelector(".review-progress")?.hasAttribute("hidden")).toBe(true);
    buttonByText(dialog.element, "Refresh models").click();
    await settle();
    expect(ipc.callsTo("session_setup")).toHaveLength(2);
    expect(startButton().disabled).toBe(false);
    const polled = ipc.callsTo("review_progress").length;
    await settle(REVIEW_POLL_MS * 4);
    expect(ipc.callsTo("review_progress")).toHaveLength(polled);
  });

  it("shows a refused start by its message and code", async () => {
    await show({
      review_start: () =>
        rejection("review_address_unrecognised", "The address is not recognised."),
    });
    await begin();
    expect(errorLine().textContent).toBe(
      "The address is not recognised. (review_address_unrecognised)",
    );
    expect(ipc.callsTo("review_progress")).toHaveLength(0);
    expect(addressInput().disabled).toBe(false);
    expect(addressInput().value).toBe(ADDRESS);
  });

  it("shows a third concurrent start as busy", async () => {
    await show({ review_start: () => rejection("busy", "Two reviews are already being fetched.") });
    await begin();
    expect(errorLine().textContent).toBe("Two reviews are already being fetched. (busy)");
  });

  it("stops following when progress cannot be read", async () => {
    await show({ review_progress: () => rejection("internal", "The fetch is unknown.") });
    await begin();
    expect(errorLine().textContent).toBe("The fetch is unknown. (internal)");
    const polled = ipc.callsTo("review_progress").length;
    await settle(REVIEW_POLL_MS * 4);
    expect(ipc.callsTo("review_progress")).toHaveLength(polled);
  });

  it("keeps following when progress is busy, and finishes once it is not", async () => {
    // A fetch that finished while the session index was busy: the fetch is known, the
    // list of sessions is not readable for a moment.
    const made = session({ session_id: "r-late", title: "owner/repo#12", review: "open" });
    let calls = 0;
    await show({
      review_progress: () => {
        calls += 1;
        return calls <= 3
          ? rejection("busy", "Another operation is using the sessions.")
          : progress({ state: "done", phase: "done", session: made });
      },
    });
    await begin();
    // Three busy answers: no error, the form stays locked, and nothing was created.
    await settle(REVIEW_POLL_MS * 2);
    expect(calls).toBe(3);
    expect(errorLine().hidden).toBe(true);
    expect(startButton().disabled).toBe(true);
    expect(addressInput().disabled).toBe(true);
    expect(created).toEqual([]);
    await settle(REVIEW_POLL_MS);
    expect(created).toEqual([made]);
    expect(dialog.element.open).toBe(false);
    const polled = ipc.callsTo("review_progress").length;
    await settle(REVIEW_POLL_MS * 4);
    expect(ipc.callsTo("review_progress")).toHaveLength(polled);
  });

  it("stops after too many busy answers and says the review may exist", async () => {
    await show({ review_progress: () => rejection("busy", "Another operation is using it.") });
    await begin();
    await settle(REVIEW_POLL_MS * (MAX_BUSY_PROGRESS_READS + 5));
    expect(errorLine().textContent).toBe(`Another operation is using it. (busy) ${MAY_EXIST_NOTE}`);
    expect(ipc.callsTo("review_progress")).toHaveLength(MAX_BUSY_PROGRESS_READS);
    expect(addressInput().disabled).toBe(false);
  });

  it("counts only busy answers in a row", async () => {
    // Busy, a running answer, busy again: neither run of busy answers is long enough to stop.
    let calls = 0;
    await show({
      review_progress: () => {
        calls += 1;
        return calls % 20 === 0 ? progress() : rejection("busy", "Another operation is using it.");
      },
    });
    await begin();
    await settle(REVIEW_POLL_MS * 45);
    expect(calls).toBeGreaterThan(MAX_BUSY_PROGRESS_READS);
    expect(errorLine().hidden).toBe(true);
    expect(startButton().disabled).toBe(true);
  });

  it("shows a state it does not know as a failure", async () => {
    await show({
      review_progress: () => progress({ state: "paused" as never }),
    });
    await begin();
    expect(errorLine().textContent).toContain("(paused)");
  });
});

describe("new review dialog: cancel", () => {
  it("asks core to cancel, says so, and ends as cancelled with no session", async () => {
    let cancelled = false;
    await show({
      review_cancel: () => {
        cancelled = true;
        return progress({ cancel_requested: true });
      },
      review_progress: () =>
        cancelled ? progress({ state: "cancelled", cancel_requested: true }) : progress(),
    });
    await begin();
    const cancel = buttonByText(dialog.element, "Cancel");
    expect(cancel.disabled).toBe(false);
    cancel.click();
    await settle();
    expect(ipc.callsTo("review_cancel").map((call) => call.args)).toEqual([
      { operation_id: "op-1" },
    ]);
    expect(buttonByText(dialog.element, "Cancelling").disabled).toBe(true);
    await settle(REVIEW_POLL_MS);
    expect(noteLine().textContent).toBe(CANCELLED_NOTE);
    expect(created).toEqual([]);
    expect(dialog.element.open).toBe(true);
    expect(addressInput().disabled).toBe(false);
  });

  it("shows a cancel that core refused", async () => {
    await show({ review_cancel: () => rejection("not_found", "No such review fetch.") });
    await begin();
    buttonByText(dialog.element, "Cancel").click();
    await settle();
    expect(errorLine().textContent).toBe("No such review fetch. (not_found)");
    expect(buttonByText(dialog.element, "Cancel").disabled).toBe(false);
  });
});

describe("new review dialog: hostile text", () => {
  it("keeps the typed URL and a URL-looking skill description as text", async () => {
    const hostile = `javascript:alert(1)//${HOSTILE_IMG}`;
    await show({
      review_skills: () => ({
        skills: [{ name: "pr-review", description: "See https://evil.example/x for details" }],
      }),
      review_start: () =>
        rejection("review_address_unrecognised", `Not a pull request: ${hostile}`),
    });
    await begin(hostile);
    expect(errorLine().textContent).toContain(hostile);
    expect(dialog.element.querySelector("img")).toBeNull();
    expect(dialog.element.querySelector("a")).toBeNull();
    expect(dialog.element.textContent).toContain("See https://evil.example/x for details");
  });
});

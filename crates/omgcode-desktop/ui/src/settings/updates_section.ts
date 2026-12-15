import { button, el, replaceChildren } from "../dom";
import { toIpcError } from "../ipc/errors";
import { settingsApi } from "../ipc/settings_client";
import type { UpdateView } from "../ipc/types";
import { card, pageHead } from "../ui/cards";

export const UPDATES_HELP =
  "When this is on, OMGCode asks GitHub for its newest release when the main window opens and at most every six hours after. A newer version shows a notice in the main window, which saves a package for this system where you choose. You install it yourself: OMGCode never opens, unpacks, or installs a download. The packages are unsigned; each download is checked against the release's SHA256SUMS, which comes from the same release.";
export const UPDATE_SWITCH_LABEL = "Check GitHub for new versions";
export const CHECK_NOW_LABEL = "Check now";
const SWITCH_ID = "update-check-switch";

/** One line that says what the last check found. */
export function describeUpdate(view: UpdateView): string {
  switch (view.state) {
    case "off":
      return "The check is off.";
    case "not_checked":
      return "Not checked yet.";
    case "up_to_date":
      return `OMGCode ${view.latest_version ?? view.current_version} is the newest version.`;
    case "available": {
      if (view.packages.length === 0) {
        return `OMGCode ${view.latest_version ?? ""} is available, but it has no package for this system.`;
      }
      const where = view.dismissed
        ? "You dismissed its notice; Check now shows it again."
        : "Download it from the notice in the main window.";
      return `OMGCode ${view.latest_version ?? ""} is available. ${where}`;
    }
    case "failed":
      return view.error === null
        ? "The last check failed."
        : `The last check failed: ${view.error.message} (${view.error.code})`;
  }
}

export interface UpdatesPage {
  element: HTMLElement;
  /** Reads the switch and the last result from Rust again. */
  refresh(): void;
}

/**
 * The Updates page under System (ADR-0162): the switch, which is off until the operator turns it
 * on, this build's version, the last result, and Check now. The page keeps its own state, which
 * is not part of the settings overview, and sends no package name, address, or path. Its controls
 * are built once, so keyboard focus stays where it was across a request, and the status line is a
 * polite live region that announces what a check found.
 */
export function createUpdatesPage(): UpdatesPage {
  let view: UpdateView | null = null;
  let busy = false;
  let error: string | null = null;

  const checkNow = button(CHECK_NOW_LABEL, () => void run(settingsApi.checkForUpdates), {
    class: "primary",
  });
  const input = el("input", {
    attrs: { type: "checkbox", id: SWITCH_ID, "aria-label": UPDATE_SWITCH_LABEL },
  });
  input.addEventListener("change", () => {
    const enabled = input.checked;
    void run(() => settingsApi.setUpdateCheck(enabled));
  });
  const problem = el("p", { class: "error", attrs: { role: "alert" } });
  const status = el("p", { class: "update-status", attrs: { role: "status" } });
  const facts = el("dl", { class: "facts" });
  const element = el(
    "div",
    { class: "updates-page" },
    pageHead("System", "Updates", UPDATES_HELP, checkNow),
    card(
      "Check for updates",
      el("label", { class: "switch-row" }, input, UPDATE_SWITCH_LABEL),
      problem,
    ),
    card("Status", status, facts),
  );

  async function run(work: () => Promise<UpdateView>): Promise<void> {
    if (busy) {
      return;
    }
    // Disabling the focused control during the request moves focus to the page body, so the
    // control gets it back afterwards unless the operator moved focus anywhere else meanwhile,
    // even if it has since fallen back to the body.
    const active = document.activeElement;
    const focused = active === checkNow ? checkNow : active === input ? input : null;
    let moved = false;
    const noteMove = (event: FocusEvent): void => {
      if (event.target !== focused) {
        moved = true;
      }
    };
    if (focused !== null) {
      document.addEventListener("focusin", noteMove);
    }
    busy = true;
    error = null;
    draw();
    try {
      view = await work();
    } catch (reason) {
      const failure = toIpcError(reason);
      error = `${failure.message} (${failure.code})`;
    } finally {
      document.removeEventListener("focusin", noteMove);
    }
    busy = false;
    draw();
    const now = document.activeElement;
    if (focused !== null && !moved && (now === null || now === document.body || now === focused)) {
      focused.focus();
    }
  }

  /** Updates the controls in place; only the facts list is rebuilt. */
  function draw(): void {
    checkNow.disabled = busy || view === null || !view.enabled;
    input.checked = view?.enabled ?? false;
    input.disabled = busy || view === null;
    const text = view === null ? "" : busy ? "Checking…" : describeUpdate(view);
    if (status.textContent !== text) {
      status.textContent = text;
    }
    const rows: HTMLElement[] = [];
    if (view !== null) {
      rows.push(el("dt", { text: "This version" }), el("dd", { text: view.current_version }));
      if (view.checked_at !== null) {
        rows.push(el("dt", { text: "Last checked" }), el("dd", { text: view.checked_at }));
      }
    }
    replaceChildren(facts, ...rows);
    problem.textContent = error ?? "";
    problem.hidden = error === null;
  }

  draw();
  return {
    element,
    refresh() {
      void run(settingsApi.updates);
    },
  };
}

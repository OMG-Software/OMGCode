import { button, el, replaceChildren } from "../dom";
import { utf8Length } from "../format";
import { api } from "../ipc/client";
import { BUSY_CODE, toIpcError } from "../ipc/errors";
import type {
  ConnectionStatus,
  ReviewProgressView,
  ReviewSkillView,
  SessionSummary,
} from "../ipc/types";
import { createPoller, type Poller } from "../poll";
import { pageHead } from "../ui/cards";
import { closeDialog, openDialog } from "../ui/dialog";
import { createSetupFields } from "./setup_fields";

/** How often the dialog asks how far the fetch is. */
export const REVIEW_POLL_MS = 500;
/**
 * How many progress reads in a row may answer `busy` before the dialog stops waiting. The
 * service answers `busy` while it cannot read its own session index, which a fetch that has
 * just finished can cause; the fetch is still known, so the next read succeeds.
 */
export const MAX_BUSY_PROGRESS_READS = 30;
/** Core's bound on an address: 2,048 bytes. Only a usability limit here; core checks it again. */
export const ADDRESS_MAX_BYTES = 2048;

export const NO_SKILLS_NOTE =
  "No review skill is enabled. Import one and enable it under Settings → Reviews → Review skills.";
export const CANCELLED_NOTE = "The review was cancelled. No session was created.";
export const FETCH_FAILED_NOTE = "The review could not be fetched.";
export const NO_SESSION_NOTE = "The review finished without a session.";
/** Said when progress could not be read for long: the fetch may have finished all the same. */
export const MAY_EXIST_NOTE =
  "The review may have been created. Look in the sessions list before starting it again.";

/** What each phase of a fetch is called. A phase core adds later is shown by its own code. */
const PHASE_LABELS: Readonly<Record<string, string>> = {
  starting: "Starting",
  pull_request: "Reading the pull request",
  changed_files: "Listing the changed files",
  head_tree: "Reading the head tree",
  file_versions: "Fetching the file versions",
  manifest: "Writing the manifest",
  done: "Finishing",
};

/** Returns a problem with the typed address, or `null` when it can be sent. */
export function addressProblem(address: string): string | null {
  const text = address.trim();
  if (text === "") {
    return "Enter the pull request URL.";
  }
  if (utf8Length(text) > ADDRESS_MAX_BYTES) {
    return "The URL is longer than 2,048 bytes.";
  }
  return null;
}

/** The progress line: the phase, and how many files are done of the changed files. */
export function progressText(view: Pick<ReviewProgressView, "phase" | "done" | "total">): string {
  const phase = PHASE_LABELS[view.phase] ?? view.phase;
  return view.total > 0 ? `${phase}: ${view.done} / ${view.total}` : phase;
}

export interface NewReviewDialog {
  element: HTMLDialogElement;
  /** Loads the review skills and the connection, and opens the dialog. */
  show(): Promise<void>;
  /** Stops following a fetch. A fetch that already started keeps running in core. */
  dispose(): void;
}

/**
 * Builds the **New Review** dialog (ADR-0144): **Provider**, **Model** and **Effort** as in New
 * session (`createSetupFields`), then **Pull request URL** and **Review skill**. **Start review**
 * starts the fetch, which runs in core on its own thread; the dialog polls its progress, offers
 * **Cancel**, shows a failure's message and code as text, and on success closes and hands the new
 * session to `onCreated`. The URL, the skill's name and its description are text the operator
 * typed or imported, and are shown as text only.
 */
export function createNewReviewDialog(
  onCreated: (session: SessionSummary) => void,
): NewReviewDialog {
  const dialog = el("dialog", {
    class: "dialog",
    attrs: { "aria-labelledby": "new-review-title" },
  });
  let opening = 0;
  /** Whether a fetch runs: the form is locked and Escape does nothing. */
  let running = false;
  let poller: Poller | null = null;
  dialog.addEventListener("cancel", (event) => {
    if (running) {
      event.preventDefault();
    }
  });
  const open = (): void => openDialog(dialog);
  const close = (): void => closeDialog(dialog);

  function stopPolling(): void {
    poller?.stop();
    poller = null;
  }

  const heading = pageHead(
    "Reviews",
    el("h2", { class: "page-title", text: "New Review", attrs: { id: "new-review-title" } }),
    null,
  );

  function showMessage(message: string, ...actions: HTMLButtonElement[]): void {
    replaceChildren(
      dialog,
      heading,
      el("p", { text: message }),
      el("div", { class: "dialog-actions" }, ...actions, button("Close", close)),
    );
  }

  /** Shows the settings window, where review skills are imported and enabled, and closes this dialog. */
  function openSettings(): void {
    close();
    api.settingsShowWindow().catch(() => {
      // The settings window is optional here; a failure leaves the main window as it was.
    });
  }

  function showForm(skills: ReviewSkillView[], status: ConnectionStatus): void {
    const opened = opening;
    const isCurrent = (): boolean => opened === opening && dialog.open;
    const address = el("input", {
      attrs: {
        type: "text",
        "aria-label": "Pull request URL",
        autocomplete: "off",
        spellcheck: "false",
        placeholder: "https://github.com/owner/repo/pull/123",
      },
    });
    const skill = el("select", { attrs: { "aria-label": "Review skill" } });
    for (const choice of skills) {
      const option = el("option", { text: choice.name });
      option.value = choice.name;
      skill.appendChild(option);
    }
    const skillNote = el("p", { class: "muted", attrs: { role: "status" } });
    const error = el("p", { class: "error", attrs: { role: "alert" } });
    error.hidden = true;
    const note = el("p", { class: "muted review-outcome", attrs: { role: "status" } });
    note.hidden = true;
    const progressLine = el("p", { class: "review-phase" });
    const progressBar = el("progress", { class: "review-progress-bar" });
    const cancel = el("button", { text: "Cancel" });
    cancel.type = "button";
    const progress = el(
      "div",
      { class: "review-progress", attrs: { role: "status", "aria-live": "polite" } },
      progressLine,
      progressBar,
      el("div", { class: "dialog-actions" }, cancel),
    );
    progress.hidden = true;
    /** The fetch the dialog follows, once core has named it. */
    let currentOperation: string | null = null;
    const start = el("button", { class: "primary", text: "Start review" });
    start.type = "button";
    const closeButton = button("Close", close);

    function showError(message: string): void {
      replaceChildren(error, message);
      error.hidden = message === "";
      if (message !== "") {
        note.hidden = true;
      }
    }

    function showNote(message: string): void {
      replaceChildren(note, message);
      note.hidden = message === "";
    }

    function syncSkill(): void {
      const chosen = skills.find((candidate) => candidate.name === skill.value);
      replaceChildren(skillNote, chosen?.description ?? "");
      skillNote.hidden = chosen === undefined || chosen.description === "";
    }

    function syncControls(): void {
      start.disabled = running || fields.loading() || !fields.ready() || skills.length === 0;
      closeButton.disabled = running;
      address.disabled = running;
      skill.disabled = running;
    }

    const fields = createSetupFields(status, { isCurrent, showError, onChange: syncControls });

    /** Back to the form after the fetch ended without a session; its setup is spent. */
    function endRun(): void {
      stopPolling();
      currentOperation = null;
      running = false;
      progress.hidden = true;
      fields.discard();
      fields.setBusy(false);
      syncControls();
    }

    function showProgress(view: ReviewProgressView): void {
      progress.hidden = false;
      replaceChildren(progressLine, progressText(view));
      if (view.total > 0) {
        progressBar.max = view.total;
        progressBar.value = Math.min(view.done, view.total);
      } else {
        progressBar.removeAttribute("value");
      }
      cancel.disabled = view.cancel_requested;
      replaceChildren(cancel, view.cancel_requested ? "Cancelling…" : "Cancel");
    }

    function apply(view: ReviewProgressView, operationId: string): void {
      if (!isCurrent() || !running || view.operation_id !== operationId) {
        return;
      }
      switch (view.state) {
        case "running":
          showProgress(view);
          return;
        case "done":
          stopPolling();
          running = false;
          if (view.session === null) {
            endRun();
            showError(NO_SESSION_NOTE);
            return;
          }
          close();
          onCreated(view.session);
          return;
        case "cancelled":
          endRun();
          showNote(CANCELLED_NOTE);
          return;
        case "failed":
          endRun();
          showError(
            view.error === null ? FETCH_FAILED_NOTE : `${view.error.message} (${view.error.code})`,
          );
          return;
        default:
          // A state this window does not know ends the wait rather than polling for ever.
          endRun();
          showError(`${FETCH_FAILED_NOTE} (${String(view.state)})`);
      }
    }

    function follow(operationId: string): void {
      stopPolling();
      /** Reads in a row that were `busy`. A busy read says nothing about the fetch. */
      let busyReads = 0;
      const watcher = createPoller(
        async () => {
          const view = await api.reviewProgress(operationId);
          busyReads = 0;
          apply(view, operationId);
        },
        REVIEW_POLL_MS,
        (reason) => {
          if (poller !== watcher || !running) {
            return;
          }
          const failure = toIpcError(reason);
          if (failure.code === BUSY_CODE) {
            // Ending the run here would open the form again for a fetch that may have
            // finished, and a second start would fetch the same review twice.
            busyReads += 1;
            if (busyReads < MAX_BUSY_PROGRESS_READS) {
              return;
            }
          }
          // The fetch may still run in core; the review appears in the list if it finishes.
          endRun();
          showError(
            failure.code === BUSY_CODE
              ? `${failure.message} (${failure.code}) ${MAY_EXIST_NOTE}`
              : `${failure.message} (${failure.code})`,
          );
        },
      );
      poller = watcher;
      watcher.start();
      void watcher.tick();
    }

    cancel.addEventListener("click", () => {
      // The answer is the fetch's progress; it ends as `cancelled` once core has stopped.
      const operationId = currentOperation;
      if (operationId === null) {
        return;
      }
      cancel.disabled = true;
      api.reviewCancel(operationId).then(
        (view) => apply(view, operationId),
        (reason: unknown) => {
          const failure = toIpcError(reason);
          cancel.disabled = false;
          showError(`${failure.message} (${failure.code})`);
        },
      );
    });

    start.addEventListener("click", () => {
      const problem = addressProblem(address.value);
      if (problem !== null) {
        showError(problem);
        return;
      }
      const chosen = skills.find((candidate) => candidate.name === skill.value);
      const setup = fields.choice();
      if (chosen === undefined || setup === null || fields.loading() || running) {
        return;
      }
      const modelProblem = fields.problem();
      if (modelProblem !== null) {
        showError(modelProblem);
        return;
      }
      running = true;
      fields.setBusy(true);
      syncControls();
      showError("");
      showNote("");
      showProgress({
        operation_id: "",
        state: "running",
        phase: "starting",
        done: 0,
        total: 0,
        cancel_requested: false,
        error: null,
        session: null,
      });
      cancel.disabled = true;
      api.reviewStart(address.value.trim(), chosen.name, setup).then(
        (operation) => {
          if (!isCurrent()) {
            return;
          }
          currentOperation = operation.operation_id;
          cancel.disabled = false;
          follow(operation.operation_id);
        },
        (reason: unknown) => {
          if (!isCurrent()) {
            return;
          }
          const failure = toIpcError(reason);
          endRun();
          showError(`${failure.message} (${failure.code})`);
        },
      );
    });

    skill.addEventListener("change", syncSkill);
    syncSkill();

    replaceChildren(
      dialog,
      heading,
      ...fields.nodes,
      el("label", { class: "field" }, el("span", { text: "Pull request URL" }), address),
      skills.length === 0
        ? el("p", { class: "muted", attrs: { role: "status" }, text: NO_SKILLS_NOTE })
        : el("label", { class: "field" }, el("span", { text: "Review skill" }), skill),
      skills.length === 0 ? null : skillNote,
      error,
      note,
      progress,
      el(
        "div",
        { class: "dialog-actions" },
        skills.length === 0 ? button("Open settings", openSettings) : null,
        fields.reload,
        closeButton,
        start,
      ),
    );
    address.focus();
    fields.start();
  }

  return {
    element: dialog,
    dispose() {
      opening += 1;
      stopPolling();
    },
    async show() {
      if (dialog.open) {
        return;
      }
      opening += 1;
      const opened = opening;
      stopPolling();
      running = false;
      replaceChildren(dialog, heading, el("p", { class: "muted", text: "Loading…" }));
      open();
      try {
        const [skills, status] = await Promise.all([
          api.reviewSkills(),
          api.connectionStatus(null),
        ]);
        if (opened === opening && dialog.open) {
          showForm(skills.skills, status);
        }
      } catch (reason) {
        if (opened === opening && dialog.open) {
          const failure = toIpcError(reason);
          showMessage(`${failure.message} (${failure.code})`);
        }
      }
    },
  };
}

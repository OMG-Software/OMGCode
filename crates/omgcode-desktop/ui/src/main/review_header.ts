import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { CANCELLED_CODE, toIpcError } from "../ipc/errors";
import type { ReviewInfoView, ReviewRemoveResult, SessionSummary } from "../ipc/types";
import { incompleteNote, partialNote } from "./review_entries";
import { createReviewInfoReader } from "./review_info_reader";

/** `review_remove` leaves the folder and keeps the review closed; the operator can retry. */
export const REMOVAL_INCOMPLETE_CODE = "review_removal_incomplete";

export const REVIEW_LOADING = "Reading the pull request…";
export const REVIEW_TITLE_GONE = "The pull request's title is not kept once the review is closed.";
export const REMOVAL_INCOMPLETE_NOTE =
  "The review is closed, but its folder could not be fully deleted. Retry deletes what is left.";
export const REMOVAL_DECLINED_NOTE = "No change was made.";
export const REMOVE_LABEL = "Remove review…";
export const RETRY_LABEL = "Retry";

export interface ReviewHeaderHandlers {
  /**
   * Called when `review_remove` answered, for the session it was asked about, which may no longer
   * be the open one. The caller shows the closed state and reloads the session list.
   */
  onRemoved(sessionId: string, result: ReviewRemoveResult): void;
}

export interface ReviewHeader {
  element: HTMLElement;
  /** Shows the header of a review session, or hides it for any other session or `null`. */
  setSession(session: SessionSummary | null): void;
  /** Reads the pull request again, for example after a turn ended or the review closed. */
  refresh(): void;
  /**
   * Tells the header what the open session's journal recorded last: whether the review's folder
   * was left when it closed. A removal answered in this window overrides it.
   */
  setFolderLeft(left: boolean): void;
  dispose(): void;
}

interface Notice {
  text: string;
  error: boolean;
}

/**
 * The header of a review session (ADR-0144): the pull request's own title, its host, repository
 * and number, and the **Remove review…** button. An open review whose changed-file list was cut or
 * whose files lack stored content also gets a "Partial" and an "Incomplete" line. The title and
 * every other field come from the host and are untrusted, so they are shown as text nodes only.
 * The native confirmation of a removal is Rust's; a declined one changes nothing. When the removal
 * left the folder, a note and **Retry** offer the removal again. While a turn of the review runs,
 * core refuses the read as `busy`; the header then shows its loading text and asks again.
 */
export function createReviewHeader(handlers: ReviewHeaderHandlers): ReviewHeader {
  let session: SessionSummary | null = null;
  let info: ReviewInfoView | null = null;
  let infoError: string | null = null;
  let removing = false;
  /** Whether the review's folder was left, as the journal or this window's last removal says. */
  let folderLeft = false;
  let removedHere = false;
  let notice: Notice | null = null;
  let disposed = false;

  const element = el("section", {
    class: "review-bar",
    attrs: { "aria-label": "Pull request review" },
  });
  element.hidden = true;

  function closed(): boolean {
    return session?.review === "closed";
  }

  function remove(): void {
    const target = session;
    if (target === null || removing) {
      return;
    }
    removing = true;
    notice = null;
    render();
    api.reviewRemove(target.session_id).then(
      (result) => {
        removing = false;
        const left =
          result.closed && (result.code === REMOVAL_INCOMPLETE_CODE || !result.folder_deleted);
        if (!disposed && session?.session_id === target.session_id) {
          removedHere = true;
          folderLeft = left;
          notice = !result.closed
            ? { text: "The review is still open.", error: true }
            : left
              ? { text: REMOVAL_INCOMPLETE_NOTE, error: false }
              : null;
          render();
        }
        handlers.onRemoved(target.session_id, result);
      },
      (reason: unknown) => {
        removing = false;
        if (disposed || session?.session_id !== target.session_id) {
          return;
        }
        const failure = toIpcError(reason);
        notice =
          failure.code === CANCELLED_CODE
            ? { text: REMOVAL_DECLINED_NOTE, error: false }
            : { text: `${failure.message} (${failure.code})`, error: true };
        render();
      },
    );
  }

  function headline(): string {
    // A review shown as closed keeps no title, not even the one an earlier read of it
    // showed while it was open, which a late or failed read of the closed review would leave.
    if (info !== null && closed()) {
      return REVIEW_TITLE_GONE;
    }
    if (info !== null) {
      return info.title ?? REVIEW_TITLE_GONE;
    }
    return infoError ?? REVIEW_LOADING;
  }

  /**
   * The "Partial" and "Incomplete" lines of an open review whose pull request was read. A closed
   * review shows neither: its pull request details are gone, and the transcript keeps the counts
   * its `review.started` entry recorded.
   */
  function countLines(): HTMLElement[] {
    if (info === null || !info.open || closed()) {
      return [];
    }
    return [partialNote(info), incompleteNote(info)].flatMap((line) =>
      line === null ? [] : [el("p", { class: "note review-counts", text: line })],
    );
  }

  function render(): void {
    const current = session;
    element.hidden = current === null || current.review === null;
    if (current === null || current.review === null) {
      replaceChildren(element);
      return;
    }
    const shown = headline();
    const sub = el("div", { class: "pane-sub" });
    if (info !== null) {
      sub.append(
        el("span", { text: info.host_name }),
        el("span", { text: `${info.target_repository}#${info.pull_request}` }),
      );
      if (info.source_repository !== info.target_repository) {
        sub.append(el("span", { text: `from ${info.source_repository}` }));
      }
    }
    if (closed()) {
      sub.append(el("span", { class: "chip chip-closed", text: "closed" }));
    }
    const actions = el("div", { class: "actions" });
    if (!closed()) {
      const removeButton = button(REMOVE_LABEL, remove, { class: "danger" });
      removeButton.disabled = removing;
      actions.append(removeButton);
    } else if (folderLeft) {
      const retry = button(RETRY_LABEL, remove);
      retry.disabled = removing;
      actions.append(retry);
    }
    const note: Notice | null =
      notice ??
      (closed()
        ? {
            text: folderLeft
              ? REMOVAL_INCOMPLETE_NOTE
              : "This review is closed. Its session stays as a record.",
            error: false,
          }
        : null);
    replaceChildren(
      element,
      el(
        "div",
        { class: "review-bar-row" },
        el(
          "div",
          { class: "pane-heading" },
          el("p", { class: "eyebrow", text: closed() ? "Pull request, closed" : "Pull request" }),
          el("h3", {
            class: `review-title clamp-2${info === null && infoError !== null ? " error" : ""}`,
            text: shown,
            attrs: { title: shown },
          }),
          sub,
        ),
        actions,
      ),
      ...countLines(),
      note === null
        ? null
        : el("p", {
            class: note.error ? "error review-note" : "note review-note",
            attrs: { role: note.error ? "alert" : "status" },
            text: note.text,
          }),
    );
  }

  /**
   * While a turn runs, core answers `busy` and the reader asks again every second. A header with
   * no pull request yet then shows the loading text, not an error; one that already has it keeps
   * what it shows.
   */
  const reader = createReviewInfoReader({
    busy() {
      // Draw only a change: a header redrawn every second would replace the button under the cursor.
      if (infoError !== null) {
        infoError = null;
        render();
      }
    },
    loaded(view) {
      info = view;
      infoError = null;
      render();
    },
    failed(failure) {
      infoError = `The pull request could not be read: ${failure.message} (${failure.code})`;
      render();
    },
  });

  function load(): void {
    const current = session;
    if (current === null || current.review === null) {
      reader.cancel();
      info = null;
      infoError = null;
      render();
      return;
    }
    reader.read(current.session_id);
  }

  return {
    element,
    setSession(next) {
      if (disposed) {
        return;
      }
      const sameSession = session?.session_id === next?.session_id;
      const sameReview = sameSession && session?.review === next?.review;
      session = next;
      if (!sameSession) {
        info = null;
        infoError = null;
        notice = null;
        removing = false;
        folderLeft = false;
        removedHere = false;
      }
      render();
      if (!sameReview) {
        load();
      }
    },
    refresh() {
      if (!disposed && session !== null && session.review !== null) {
        load();
      }
    },
    setFolderLeft(left) {
      if (removedHere || left === folderLeft) {
        return;
      }
      folderLeft = left;
      render();
    },
    dispose() {
      disposed = true;
      reader.cancel();
    },
  };
}

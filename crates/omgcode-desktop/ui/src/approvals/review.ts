import { append, el, replaceChildren } from "../dom";
import { approvalsApi } from "../ipc/approvals_client";
import { toIpcError } from "../ipc/errors";
import type { ApprovalDecision, ApprovalDetail, ApprovalView } from "../ipc/types";
import { card, pageHead, tile } from "../ui/cards";
import { changeViews, splitChanges } from "./changes";
import {
  ALLOW_HOST_LABEL,
  allowHostOffer,
  approvalEffect,
  approveGate,
  decisionArgs,
  networkNotes,
  operationLabel,
  REVIEW_DELAY_MS,
  type ReviewInput,
  reviewAgainNotice,
  WRITERS_STOPPED_TEXT,
} from "./model";

export interface ShowOptions {
  /** Shown as an error line under the decision row. */
  notice?: string;
  /** Moves focus to the review heading. Never to Approve. */
  focus?: boolean;
}

export interface ReviewPanel {
  /** The review pane: an empty state and the review itself. */
  element: HTMLElement;
  /** Shows the detail, unticks the acknowledgement and restarts the approve delay. */
  show(detail: ApprovalDetail, options?: ShowOptions): void;
  clear(): void;
  dispose(): void;
}

export interface ReviewHandlers {
  /** Reloads the detail for an id and shows `notice` with it. */
  reload(id: string, notice: string): Promise<void>;
  /**
   * Called after a decision so the list can refresh. `message` is the result the review shows,
   * which the window repeats when it moves on to the next request.
   */
  onDecided(view: ApprovalView, message: string): void;
}

/** Shown above a decided record's request, which comes from the records (ADR-0167). */
export const RECORDED_TEXT =
  "This request is shown from the session's records. Values the review read from the workspace or settings at the time, such as a file's size and digests, are not repeated.";
/** Shown when the records tie a decided record to more than one different request. */
export const AMBIGUOUS_TEXT =
  "The records tie this approval to more than one different request, so none is shown.";
/** Shown when the records no longer hold a decided record's request. */
export const NOT_RECORDED_TEXT =
  "The request this approval was bound to is not in the records. A turn cancelled while it waited records none, and old records are rotated out.";

function explanation(detail: ApprovalDetail): string | null {
  if (detail.approval.state !== "pending") {
    if (detail.binding === "recorded") {
      return RECORDED_TEXT;
    }
    if (detail.binding === "ambiguous") {
      return AMBIGUOUS_TEXT;
    }
    if (detail.binding !== "exact") {
      return NOT_RECORDED_TEXT;
    }
    return null;
  }
  if (detail.binding === "stale") {
    return detail.approval.operation === "file_write"
      ? "The request no longer matches what was recorded: the file changed since the request. Approving would have no effect."
      : "The request no longer matches what was recorded. Approving would have no effect.";
  }
  if (detail.binding === "not_found") {
    return "The recorded request could not be found. Approving would have no effect.";
  }
  return null;
}

const BINDING_LABELS: Record<ApprovalDetail["binding"], string> = {
  exact: "Exact match",
  stale: "Stale",
  not_found: "Not found",
  recorded: "Recorded request",
  ambiguous: "Ambiguous",
};

function bindingLabel(detail: ApprovalDetail): string {
  return BINDING_LABELS[detail.binding];
}

/** Whether the detail carries a request to show: a live exact match, or a decided record's. */
export function showsRequest(detail: ApprovalDetail): boolean {
  return detail.binding === "exact" || detail.binding === "recorded";
}

const STATE_LABELS: Record<ApprovalView["state"], string> = {
  pending: "Pending",
  approved: "Approved",
  denied: "Denied",
  consumed: "Approved and used",
  expired: "Expired",
};

/** A decided record's chip, coloured as its History row's chip is. */
const STATE_CHIPS: Record<ApprovalView["state"], string> = {
  pending: "chip",
  approved: "chip chip-approved",
  denied: "chip chip-denied",
  consumed: "chip",
  expired: "chip",
};

/**
 * The chip beside the title: a decided record's state, or for a pending one whether a turn waits
 * or why the request cannot be approved.
 */
function statusChip(detail: ApprovalDetail): HTMLElement {
  const state = detail.approval.state;
  if (state !== "pending") {
    return el("span", { class: STATE_CHIPS[state], text: STATE_LABELS[state] });
  }
  if (detail.binding !== "exact") {
    return el("span", {
      class: "chip chip-invalid",
      text: detail.binding === "stale" ? "Out of date" : "Not found",
    });
  }
  return detail.waiting
    ? el("span", { class: "chip chip-waiting", text: "Turn waiting" })
    : el("span", { class: "chip", text: "No turn waiting" });
}

/**
 * The review's page header (ADR-0137): the "Review" eyebrow, or "History" for a decided record
 * (ADR-0167), the operation as the title, the tool on the line under it, and the status chip on
 * the right.
 */
function reviewHead(
  eyebrow: string,
  heading: HTMLElement,
  tool: string | null,
  chip: HTMLElement,
): HTMLElement {
  const head = pageHead(
    eyebrow,
    heading,
    tool === null ? null : el("p", { class: "tool muted", text: tool }),
    chip,
  );
  head.classList.add("review-head");
  return head;
}

/** Builds the review panel. It renders approval fields as text and gates Approve. */
export function createReviewPanel(handlers: ReviewHandlers): ReviewPanel {
  const element = el("section", { class: "review", attrs: { "aria-label": "Review" } });
  element.hidden = true;
  const empty = el(
    "div",
    { class: "empty-state review-empty" },
    tile("approvals", "large"),
    el("p", { text: "Select a request to review it." }),
  );
  const pane = el("div", { class: "review-pane" }, empty, element);
  let timer: ReturnType<typeof setTimeout> | null = null;
  // Counts shown reviews. The timer belongs to the newest one, so a decision that finishes
  // after another review was shown must leave that review's timer alone.
  let shownCount = 0;

  function cancelTimer(): void {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  }

  function show(detail: ApprovalDetail, options: ShowOptions = {}): void {
    cancelTimer();
    shownCount += 1;
    const shown = shownCount;
    const input: ReviewInput = { writersStopped: false, armed: false, busy: false };
    const isFile = detail.approval.operation === "file_write";
    const pending = detail.approval.state === "pending";
    const exact = detail.binding === "exact";
    // A decided record's request is shown for reading, never with a decision (ADR-0167).
    const showRequest = showsRequest(detail);

    const result = el("p", { class: "result", attrs: { role: "status" } });
    if (options.notice !== undefined) {
      replaceChildren(result, options.notice);
      result.classList.add("error");
    }
    const hint = el("p", { class: "muted hint" });
    const approve = el("button", { class: "primary", text: "Approve" });
    approve.type = "button";
    const deny = el("button", { class: "danger", text: "Deny" });
    deny.type = "button";
    // Offered only for a pending, exact web fetch review under Allow (ADR-0110).
    const offeredHost = allowHostOffer(detail);
    const allowHost = el("button", {
      text: ALLOW_HOST_LABEL,
      attrs: { title: `Approve, and add ${offeredHost ?? ""} to the allowed web hosts` },
    });
    allowHost.type = "button";
    const checkbox = el("input", { attrs: { type: "checkbox", id: "writers-stopped" } });
    const checkLabel = el(
      "label",
      { class: "field-check", attrs: { for: "writers-stopped" } },
      checkbox,
      el("span", { text: WRITERS_STOPPED_TEXT }),
    );

    function sync(): void {
      const gate = approveGate(detail, input);
      approve.disabled = !gate.enabled;
      // Allow host approves too, so it waits for the same gate.
      allowHost.disabled = !gate.enabled;
      deny.disabled = input.busy;
      replaceChildren(hint, gate.reason ?? "");
      hint.hidden = gate.reason === null || !exact;
    }

    async function decide(decision: ApprovalDecision): Promise<void> {
      const args = decisionArgs(decision, detail, input);
      input.busy = true;
      sync();
      try {
        const view = await approvalsApi.decide(
          detail.approval.id,
          args.decision,
          args.writersStopped,
          args.reviewToken,
        );
        if (shown === shownCount) {
          cancelTimer();
        }
        const listed =
          decision === "allow_host" && offeredHost !== null
            ? ` ${offeredHost} is now an allowed web host.`
            : "";
        const message = `Decision recorded: ${view.state}.${listed}`;
        replaceChildren(result, message);
        result.classList.remove("error");
        approve.disabled = true;
        allowHost.disabled = true;
        deny.disabled = true;
        checkbox.disabled = true;
        handlers.onDecided(view, message);
      } catch (reason) {
        const error = toIpcError(reason);
        input.busy = false;
        const notice = reviewAgainNotice(decision, error);
        if (notice !== null) {
          await handlers.reload(detail.approval.id, notice);
          return;
        }
        replaceChildren(result, `${error.message} (${error.code})`);
        result.classList.add("error");
        sync();
      }
    }

    approve.addEventListener("click", () => void decide("approve"));
    allowHost.addEventListener("click", () => void decide("allow_host"));
    deny.addEventListener("click", () => void decide("deny"));
    checkbox.addEventListener("change", () => {
      input.writersStopped = checkbox.checked;
      sync();
    });

    const split = splitChanges(detail.tool, showRequest ? detail.fields : []);
    const fields = el("dl", { class: "fields" });
    for (const field of split.rest) {
      append(
        fields,
        el("dt", { text: field.label }),
        el("dd", {}, field.multiline ? el("pre", { text: field.value }) : field.value),
      );
    }
    const explain = explanation(detail);
    const effect = approvalEffect(detail);
    const heading = el("h2", {
      class: "page-title review-title",
      text: operationLabel(detail.approval.operation),
      attrs: { tabindex: "-1" },
    });
    const technical = el(
      "details",
      { class: "technical" },
      el("summary", { class: "card-title", text: "Technical details" }),
      el(
        "dl",
        { class: "tech-list" },
        el("dt", { text: "Binding" }),
        el("dd", { text: bindingLabel(detail) }),
        ...(showRequest
          ? [
              detail.tool === null ? null : el("dt", { text: "Tool" }),
              detail.tool === null ? null : el("dd", { text: detail.tool }),
              el("dt", { text: "Request SHA-256" }),
              el("dd", {}, el("code", { text: detail.approval.request_sha256 })),
            ]
          : []),
      ),
    );
    // A decided record has nothing to decide, so it has no decision bar (ADR-0167).
    const actions =
      pending || options.notice !== undefined
        ? el(
            "div",
            { class: "review-actions" },
            effect === null ? null : el("p", { class: "effect", text: effect }),
            pending && isFile && exact ? checkLabel : null,
            el(
              "div",
              { class: "decision" },
              ...(pending
                ? [deny, exact && offeredHost !== null ? allowHost : null, exact ? approve : null]
                : []),
            ),
            hint,
            result,
          )
        : null;
    replaceChildren(
      element,
      el(
        "div",
        { class: "review-body" },
        reviewHead(
          pending ? "Review" : "History",
          heading,
          showRequest ? detail.tool : null,
          statusChip(detail),
        ),
        explain === null ? null : el("p", { class: "banner", text: explain }),
        ...networkNotes(detail).map((note) =>
          el("p", { class: "banner network-note", text: note }),
        ),
        showRequest && fields.childElementCount > 0 ? card("Request", fields) : null,
        ...(showRequest ? changeViews(split) : []),
        technical,
      ),
      actions,
    );
    empty.hidden = true;
    element.hidden = false;
    sync();
    if (options.focus === true) {
      heading.focus();
    }
    timer = setTimeout(() => {
      timer = null;
      input.armed = true;
      sync();
    }, REVIEW_DELAY_MS);
  }

  return {
    element: pane,
    show,
    clear() {
      cancelTimer();
      element.hidden = true;
      element.replaceChildren();
      empty.hidden = false;
    },
    dispose: cancelTimer,
  };
}

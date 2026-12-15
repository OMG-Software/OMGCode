import { append, button, el, neutralise, replaceChildren } from "../dom";
import { formatUpdated } from "../format";
import { api } from "../ipc/client";
import {
  CANCELLED_CODE,
  CONNECTION_CHANGED_CODE,
  SESSION_CONNECTION_STALE_CODE,
  toIpcError,
} from "../ipc/errors";
import type {
  ChatSettings,
  ChatStatus,
  ReviewRemoveResult,
  SessionSummary,
  TranscriptEntry,
  TranscriptPage,
} from "../ipc/types";
import { tile } from "../ui/cards";
import { iconButton } from "../ui/icons";
import { createSplitter, type SplitAxis } from "../ui/splitter";
import { type ChatPreview, createChatRunner } from "./chat_runner";
import { createComposer, type TurnActivity } from "./composer";
import type { ConnectionModel } from "./connection_state";
import {
  composerState,
  type LoadFailure,
  outcomeLine,
  sessionActions,
  statusLabel,
  TRANSCRIPT_PAGE_SIZE,
} from "./model";
import type { ModelBox } from "./model_box";
import { folderLeftAfterClosing } from "./review_entries";
import { createReviewHeader } from "./review_header";
import {
  createLiveEntry,
  endsInReplyPart,
  entryContexts,
  joinReplyParts,
  type LiveEntry,
  renderEntries,
  replyStartSeq,
} from "./transcript";
import { createWorktreeOffer } from "./worktree_offer";

const MAX_PAGES_PER_LOAD = 50;
/**
 * Extra pages a load may read to finish a stored reply it would otherwise cut in two. A reply is at
 * most 129 parts of 16 KiB, which a few pages hold even at the service's per-page text bound.
 */
const REPLY_TAIL_PAGES = 4;
const SCROLL_END_SLACK_PX = 8;
/** Sessions whose last shown transcript is kept for a return while their turn runs. */
const MAX_HELD_TRANSCRIPTS = 4;
/** Shown when a running session is opened and its transcript is the one from before the turn. */
export const RUNNING_TRANSCRIPT_NOTICE =
  "A turn is running. This is the transcript from before it began; the saved messages appear when it ends.";

/**
 * The message box's height (ADR-0101). It starts at its three rows; the splitter on the composer's
 * top edge makes it taller, down to the transcript's least height, or shorter.
 */
export const MESSAGE_HEIGHT: SplitAxis = {
  property: "--message-height",
  min: 64,
  max: 1200,
  initial: null,
  neighbourMin: 120,
};

export interface ConversationDeps {
  /** Called when the session list should be reloaded (status, title or archive changes). */
  onTreeChanged(): void;
  /** The open session's provider and model, shared with the composer (ADR-0071). */
  connection: ConnectionModel;
  /** The provider and model choice in the side panel footer, which the composer reads (ADR-0089). */
  modelBox: ModelBox;
  /**
   * Called with the summary the pane shows whenever it is drawn again, so the side panel can offer
   * the tabs of a review session or of any other session. Calling it again with the same kind of
   * session must change nothing.
   */
  onSessionShown?: (session: SessionSummary) => void;
}

export interface Conversation {
  element: HTMLElement;
  /** Opens a session and, when `seq` is on a loaded page, scrolls to that entry. It reads pages until `seq` is loaded, within the page bound. */
  open(session: SessionSummary, folder: string, seq: number | null): Promise<void>;
  currentId(): string | null;
  dispose(): void;
}

interface Notice {
  text: string;
  error: boolean;
}

/** Builds the conversation pane: header, transcript, paging, and composer. */
export function createConversation(deps: ConversationDeps): Conversation {
  let session: SessionSummary | null = null;
  let folder = "";
  let entries: TranscriptEntry[] = [];
  let nextAfter: number | null = null;
  let incompleteTail = false;
  let failure: LoadFailure = null;
  let failureMessage = "";
  let confirmInterrupt = false;
  let chatState: ChatStatus["state"] = "idle";
  let loadToken = 0;
  // Increases each time a different session is opened. A send or skill
  // response from an earlier opening must not touch the current composer.
  let opening = 0;
  let highlightSeq: number | null = null;
  let live: LiveEntry | null = null;
  // The model of the loaded transcript's last turn, and the model each send from this window
  // asked for, by session. The live entry is labelled with the send's model when known.
  let lastTurnModel: string | null = null;
  const sentModels = new Map<string, string>();
  // The transcript each session last showed in this window. A running turn keeps its journal
  // locked (the lock is mandatory on Windows) and core answers `busy` until the turn ends, so
  // returning to a running session shows this, followed by the live preview. Never a source of
  // truth: it is used only for that answer, and a read that succeeds replaces it.
  const held = new Map<string, TranscriptPage>();
  let frame: number | null = null;
  // Whether the transcript follows its end. Sending sets it; scrolling up clears it; scrolling
  // back to the end sets it again. Content that grows while it is set keeps the end in view.
  let pinned = false;
  // The scroll offset at the last scroll event, so a scroll up can be told from content growth.
  let lastScrollTop = 0;

  const runner = createChatRunner({ onStatus: handleChatStatus, onPreview: handlePreview });
  const composer = createComposer(
    {
      onSend: (message, settings, skills) => void send(message, settings, skills),
      onCancel: () => void cancelChat(),
    },
    deps.connection,
    deps.modelBox,
  );

  const header = el("header", { class: "pane-header" });
  // A review session's pull request, host, and Remove review… (ADR-0144); hidden for any other.
  const reviewHeader = createReviewHeader({
    onRemoved: (id, result) => handleRemoved(id, result),
  });
  const transcript = el("div", { class: "transcript", attrs: { tabindex: "-1" } });
  // The composer's top edge moves: it sets the message box's height, which the transcript gives
  // up (ADR-0101). It sits inside the composer, so it hides with it.
  const messageSplitter = createSplitter({
    label: "message box",
    section: composer.messageBox,
    neighbour: transcript,
    placement: "before",
    horizontal: MESSAGE_HEIGHT,
  });
  composer.element.prepend(messageSplitter.element);
  const noticeLine = el("p", { class: "notice", attrs: { role: "status" } });
  // After an archive, the offer to remove the session's worktree (ADR-0164).
  const worktreeOffer = createWorktreeOffer({ onRemoved: () => deps.onTreeChanged() });
  // Moves on Restore, on opening another session, and on dispose, so an archive whose transcript
  // reload was still pending then asks for no offer when it finishes.
  let offerToken = 0;
  const empty = el(
    "div",
    { class: "pane-empty" },
    tile("sessions", "large"),
    el("p", { text: "Select a session, or create a new one." }),
  );
  const content = el(
    "div",
    { class: "pane-content" },
    header,
    reviewHeader.element,
    transcript,
    noticeLine,
    worktreeOffer.element,
    composer.element,
  );
  content.hidden = true;
  transcript.addEventListener("scroll", () => {
    const top = transcript.scrollTop;
    if (atEnd()) {
      pinned = true;
    } else if (top < lastScrollTop) {
      pinned = false;
    }
    lastScrollTop = top;
  });
  // A narrower window or panel rewraps the transcript; a pinned transcript keeps its end in view.
  const resizeObserver =
    typeof ResizeObserver === "function" ? new ResizeObserver(() => followEnd()) : null;
  resizeObserver?.observe(transcript);
  const element = el(
    "main",
    { class: "pane", attrs: { "aria-label": "Conversation" } },
    empty,
    content,
  );

  function chatActive(): boolean {
    return chatState === "running" || chatState === "cancelling";
  }

  /** The open session's turn as the composer's activity indicator shows it. */
  function turnActivity(): TurnActivity {
    if (chatState === "running" || chatState === "cancelling") {
      return chatState;
    }
    return "idle";
  }

  function setNotice(next: Notice | null): void {
    replaceChildren(noticeLine, next?.text ?? "");
    noticeLine.hidden = next === null;
    noticeLine.classList.toggle("error", next?.error === true);
  }

  function renderHeader(): void {
    if (session === null) {
      return;
    }
    const current = session;
    if (!current.archived) {
      // The offer is for an archived session only. A summary or transcript that says the open
      // session is not archived, restored here or elsewhere such as the CLI, removes it.
      worktreeOffer.clear();
    }
    const actions = sessionActions(current, chatActive());
    const label = statusLabel(current.status);
    const buttons = el("div", { class: "actions" });
    if (actions.archive) {
      append(
        buttons,
        iconButton("archive", "Archive", () => void archive(current.session_id)),
      );
    }
    if (actions.restore) {
      append(
        buttons,
        iconButton("restore", "Restore", () => {
          clearOffer();
          void runAction(() => api.sessionRestore(current.session_id));
        }),
      );
    }
    if (actions.interrupt && !confirmInterrupt) {
      append(
        buttons,
        button("Interrupt", () => {
          confirmInterrupt = true;
          renderHeader();
        }),
      );
    }
    if (actions.interrupt && confirmInterrupt) {
      append(
        buttons,
        el("span", { class: "confirm-text", text: "Interrupt the unfinished turn?" }),
        button(
          "Confirm interrupt",
          () => void runAction(() => api.sessionInterrupt(current.session_id)),
          {
            class: "danger",
          },
        ),
        button("Keep", () => {
          confirmInterrupt = false;
          renderHeader();
        }),
      );
    }
    if (actions.cancel) {
      append(
        buttons,
        button("Cancel", () => void cancelChat()),
      );
    }
    replaceChildren(
      header,
      el(
        "div",
        { class: "pane-heading" },
        el("p", { class: "eyebrow", text: current.review === null ? "Session" : "Review session" }),
        el("h2", {
          class: "clamp-2",
          text: current.title,
          attrs: { title: neutralise(current.title) },
        }),
        el(
          "div",
          { class: "pane-sub" },
          // A review session has no workspace folder; the review bar below names its pull request.
          current.review === null
            ? el("span", {
                class: "pane-folder clamp-1",
                text: folder,
                attrs: { title: neutralise(folder) },
              })
            : null,
          label === null ? null : el("span", { class: `chip chip-${current.status}`, text: label }),
          current.archived ? el("span", { class: "chip chip-archived", text: "Archived" }) : null,
          el("span", { text: `Updated ${formatUpdated(current.updated_at)}` }),
        ),
      ),
      buttons,
    );
    reviewHeader.setSession(current.review === null ? null : current);
    deps.onSessionShown?.(current);
  }

  /**
   * `review_remove` answered for a session: a closed review shows as closed at once, the list and
   * the side panel read again, and the transcript is read to its end for the `review.closed`
   * entry. A refusal or a declined confirmation changes nothing.
   */
  function handleRemoved(id: string, result: ReviewRemoveResult): void {
    if (!result.closed) {
      return;
    }
    if (session?.session_id === id) {
      session = { ...session, review: "closed" };
      renderHeader();
      renderComposer();
    }
    deps.onTreeChanged();
    if (session?.session_id === id) {
      void reload(true);
    }
  }

  function renderBody(): void {
    const nodes: Node[] = [];
    if (failure !== null && session !== null) {
      const explain =
        failure === "busy"
          ? "Another process is writing this session, so it cannot be shown now."
          : "This session journal failed validation. It is read-only and cannot be shown.";
      const panel = el(
        "div",
        { class: "panel" },
        el("p", { text: explain }),
        el("p", { class: "muted", text: failureMessage }),
      );
      if (failure === "invalid" && session.invalid_code !== null) {
        append(panel, el("p", { class: "muted", text: `Code: ${session.invalid_code}` }));
      }
      nodes.push(panel);
    } else if (failureMessage !== "") {
      nodes.push(el("p", { class: "error", text: failureMessage }));
    } else {
      if (incompleteTail) {
        nodes.push(
          el("p", { class: "banner", text: "The end of this journal is still being written." }),
        );
      }
      if (entries.length === 0) {
        nodes.push(el("p", { class: "muted", text: "This session has no entries yet." }));
      }
      // A long reply is stored as several consecutive messages; show it as one (ADR-0131).
      const shown = joinReplyParts(entries);
      const contexts = entryContexts(shown);
      nodes.push(...renderEntries(shown, contexts));
      lastTurnModel = contexts[contexts.length - 1]?.model ?? null;
      if (session?.review !== null && session !== null) {
        reviewHeader.setFolderLeft(folderLeftAfterClosing(entries));
      }
      if (nextAfter !== null) {
        nodes.push(button("Load more", () => void loadMore(), { class: "load-more" }));
      }
    }
    replaceChildren(transcript, ...nodes);
    live = null;
    syncLive();
    renderComposer();
    if (highlightSeq !== null) {
      scrollToSeq(highlightSeq);
      highlightSeq = null;
    } else {
      followEnd();
    }
  }

  function atEnd(): boolean {
    return (
      transcript.scrollHeight - transcript.scrollTop - transcript.clientHeight <=
      SCROLL_END_SLACK_PX
    );
  }

  function scrollToEnd(): void {
    transcript.scrollTop = transcript.scrollHeight;
    lastScrollTop = transcript.scrollTop;
  }

  /**
   * Keeps the end in view while the transcript is pinned. Every render calls it in the same task
   * that changed the content, so the next scroll event still finds the transcript at its end.
   */
  function followEnd(): void {
    if (pinned) {
      scrollToEnd();
    }
  }

  /** Shows, updates, or removes the live entry so it matches the runner's preview. */
  function syncLive(): void {
    const preview =
      session === null || failure !== null || content.hidden
        ? null
        : runner.preview(session.session_id);
    if (preview === null) {
      live?.element.remove();
      live = null;
      return;
    }
    if (live === null) {
      live = createLiveEntry(sentModels.get(session?.session_id ?? "") ?? lastTurnModel);
    }
    live.update(preview);
    if (live.element.parentNode !== transcript) {
      transcript.appendChild(live.element);
    }
    followEnd();
  }

  /** Coalesces preview updates to one per animation frame. */
  function handlePreview(id: string, _preview: ChatPreview | null): void {
    if (session === null || id !== session.session_id) {
      return;
    }
    if (typeof requestAnimationFrame !== "function") {
      syncLive();
      return;
    }
    if (frame === null) {
      frame = requestAnimationFrame(() => {
        frame = null;
        syncLive();
      });
    }
  }

  function renderComposer(): void {
    composer.setSession(session?.session_id ?? null);
    composer.update(composerState(session, chatActive(), failure), turnActivity());
  }

  function scrollToSeq(seq: number): void {
    const marked = Array.from(transcript.querySelectorAll<HTMLElement>("[data-seq]"));
    // A hit on a later part of a long reply has no card of its own: the joined reply carries its
    // first part's `seq`. Only a loaded part of a reply finds it, so a hit that is not loaded
    // highlights nothing instead of an unrelated earlier reply.
    const start = replyStartSeq(entries, seq);
    const target =
      marked.find((node) => node.dataset.seq === String(seq)) ??
      (start === null
        ? undefined
        : marked.find(
            (node) =>
              node.classList.contains("bubble-assistant") && node.dataset.seq === String(start),
          ));
    if (target !== undefined) {
      // A hit inside a collapsed tool card would scroll to nothing, so open the cards around it,
      // and the hit itself when it is a call's card.
      if (target instanceof HTMLDetailsElement) {
        target.open = true;
      }
      for (let up = target.parentElement; up !== null; up = up.parentElement) {
        if (up instanceof HTMLDetailsElement) {
          up.open = true;
        }
      }
      target.classList.add("highlight");
      if (typeof target.scrollIntoView === "function") {
        target.scrollIntoView({ block: "center" });
      }
    }
  }

  async function fetchPages(
    minEntries: number,
    toEnd: boolean,
    untilSeq: number | null = null,
  ): Promise<TranscriptPage | null> {
    const token = ++loadToken;
    const id = session?.session_id;
    if (id === undefined) {
      return null;
    }
    const collected: TranscriptEntry[] = [];
    let after: number | null = null;
    let page: TranscriptPage;
    let pages = 0;
    let tailPages = 0;
    try {
      let more: boolean;
      do {
        page = await api.sessionTranscript(id, after, TRANSCRIPT_PAGE_SIZE);
        if (token !== loadToken) {
          return null;
        }
        collected.push(...page.entries);
        after = page.next_after_seq;
        pages += 1;
        if (after === null) {
          more = false;
        } else if (
          (toEnd ||
            collected.length < minEntries ||
            (untilSeq !== null && (collected[collected.length - 1]?.seq ?? 0) < untilSeq)) &&
          pages < MAX_PAGES_PER_LOAD
        ) {
          more = true;
        } else if (tailPages < REPLY_TAIL_PAGES && endsInReplyPart(collected)) {
          // The load reached its normal stopping point inside a stored reply, which would show it
          // as two cards, so it reads on to the end of the reply. The extra pages are counted from
          // here, whatever stopped the load, and never exceed `REPLY_TAIL_PAGES`.
          tailPages += 1;
          more = true;
        } else {
          more = false;
        }
      } while (more);
    } catch (reason) {
      if (token !== loadToken) {
        return null;
      }
      const earlier = heldWhileRunning(id, reason);
      if (earlier === null) {
        applyFailure(reason);
        return null;
      }
      failure = null;
      failureMessage = "";
      if (session !== null) {
        session = { ...session, status: "running" };
      }
      folder = earlier.folder_display;
      entries = earlier.entries;
      nextAfter = earlier.next_after_seq;
      incompleteTail = earlier.incomplete_tail;
      setNotice({ text: RUNNING_TRANSCRIPT_NOTICE, error: false });
      return earlier;
    }
    failure = null;
    failureMessage = "";
    session = page.session;
    folder = page.folder_display;
    entries = collected;
    nextAfter = after;
    incompleteTail = page.incomplete_tail;
    remember();
    return page;
  }

  /** Keeps what the pane shows, for a return to the session while its turn runs. */
  function remember(): void {
    if (session === null) {
      return;
    }
    held.delete(session.session_id);
    held.set(session.session_id, {
      session,
      folder_display: folder,
      entries,
      next_after_seq: nextAfter,
      incomplete_tail: incompleteTail,
    });
    const surplus = Math.max(0, held.size - MAX_HELD_TRANSCRIPTS);
    for (const oldest of Array.from(held.keys()).slice(0, surplus)) {
      held.delete(oldest);
    }
  }

  /**
   * The transcript this window last showed for `id`, when core refused the read as `busy` and
   * this window tracks the session's running turn. Any other failure, or a session this window
   * never loaded, is not covered and shows the failure.
   */
  function heldWhileRunning(id: string, reason: unknown): TranscriptPage | null {
    if (toIpcError(reason).code !== "busy" || !runner.isActive(id)) {
      return null;
    }
    return held.get(id) ?? null;
  }

  function applyFailure(reason: unknown): void {
    const error = toIpcError(reason);
    entries = [];
    nextAfter = null;
    incompleteTail = false;
    failureMessage = `${error.message} (${error.code})`;
    failure = error.code === "busy" ? "busy" : error.code === "invalid_journal" ? "invalid" : null;
    renderHeader();
    renderBody();
  }

  /** Reads the transcript again; `toEnd` reads every page. A pinned transcript stays at its end. */
  async function reload(toEnd: boolean): Promise<void> {
    const page = await fetchPages(entries.length, toEnd);
    if (page !== null) {
      renderHeader();
      renderBody();
    }
  }

  async function loadMore(): Promise<void> {
    if (session === null || nextAfter === null) {
      return;
    }
    const token = ++loadToken;
    // The operator asked to read the next page from where they are, not to jump past it. This is
    // decided now, not when the page arrives, so a send made meanwhile keeps following the end.
    pinned = false;
    try {
      let page = await api.sessionTranscript(session.session_id, nextAfter, TRANSCRIPT_PAGE_SIZE);
      if (token !== loadToken) {
        return;
      }
      // The pages are gathered apart and committed with the paging state in one step, so a fetch
      // that fails part-way changes nothing and the next Load more reads from the same place.
      let gathered = entries.concat(page.entries);
      // Do not stop inside a stored reply: read on to its end, within a few extra pages.
      for (
        let extra = 0;
        extra < REPLY_TAIL_PAGES && page.next_after_seq !== null && endsInReplyPart(gathered);
        extra += 1
      ) {
        page = await api.sessionTranscript(
          page.session.session_id,
          page.next_after_seq,
          TRANSCRIPT_PAGE_SIZE,
        );
        if (token !== loadToken) {
          return;
        }
        gathered = gathered.concat(page.entries);
      }
      entries = gathered;
      nextAfter = page.next_after_seq;
      incompleteTail = page.incomplete_tail;
      session = page.session;
      remember();
      renderHeader();
      renderBody();
    } catch (reason) {
      if (token === loadToken) {
        setNotice({ text: toIpcError(reason).message, error: true });
      }
    }
  }

  /**
   * Whether the pane still shows the session an operation started on. Opening another session
   * moves `opening`, so a slow answer for the earlier one must not draw over the pane.
   */
  function stillOn(id: string, token: number): boolean {
    return opening === token && session?.session_id === id;
  }

  /** Runs one header action; answers with the summary it returned, or `null` when it failed. */
  async function runAction(action: () => Promise<SessionSummary>): Promise<SessionSummary | null> {
    if (session === null) {
      return null;
    }
    confirmInterrupt = false;
    const id = session.session_id;
    const token = opening;
    try {
      const updated = await action();
      if (!stillOn(id, token)) {
        // The operator opened another session meanwhile; the action still happened, so the tree
        // is refreshed.
        deps.onTreeChanged();
        if (session?.session_id === id) {
          // The operator came back to this session before the action finished, so the reopen may
          // have read it before the change. Read it again as the reopen did, keeping any search
          // hit it has not shown yet; another session's pane is left alone.
          await open(updated, folder, highlightSeq);
        }
        return updated;
      }
      session = updated;
      setNotice(null);
      renderHeader();
      deps.onTreeChanged();
      await reload(false);
      return updated;
    } catch (reason) {
      if (stillOn(id, token)) {
        const error = toIpcError(reason);
        setNotice({ text: `${error.message} (${error.code})`, error: true });
        renderHeader();
      }
      return null;
    }
  }

  /** Hides the worktree offer and stops an archive still on its way from asking for one. */
  function clearOffer(): void {
    offerToken += 1;
    worktreeOffer.clear();
  }

  /**
   * Archives the session and, when that succeeded and the session is still shown as archived,
   * offers to remove its worktree if it has one that no other active session uses (ADR-0164).
   * A Restore, another session opened, or dispose while the archive or its reload is pending
   * moves `offerToken`, so no offer is asked for.
   */
  async function archive(id: string): Promise<void> {
    const token = offerToken;
    const archived = await runAction(() => api.sessionArchive(id));
    if (archived?.archived === true) {
      await offerIfArchived(id, token);
    }
  }

  /**
   * Asks for the worktree offer of the open session `id` while it is archived and `token` is
   * still current: after an archive, and when an archived session is opened again.
   */
  async function offerIfArchived(id: string, token: number): Promise<void> {
    if (token === offerToken && session?.session_id === id && session.archived) {
      await worktreeOffer.check(id);
    }
  }

  async function send(message: string, settings: ChatSettings, skills: string[]): Promise<void> {
    if (session === null) {
      return;
    }
    setNotice(null);
    // Sending shows the end and follows it until the operator scrolls up.
    pinned = true;
    scrollToEnd();
    const id = session.session_id;
    const submitted = opening;
    sentModels.set(id, settings.model);
    try {
      await runner.send(id, message, settings, skills);
      if (opening === submitted) {
        composer.clearSent(message, skills);
      }
    } catch (reason) {
      if (!stillOn(id, submitted)) {
        return;
      }
      const error = toIpcError(reason);
      setNotice({ text: `${error.message} (${error.code})`, error: true });
      if (error.code === CONNECTION_CHANGED_CODE || error.code === SESSION_CONNECTION_STALE_CODE) {
        // The settings window chose another connection, or the profile this session chose was
        // removed or changed. Read the session's connection again, so the model box shows the
        // truth and the model list is loaded for it; the draft is kept.
        await deps.connection.refresh().catch(() => undefined);
      }
    }
  }

  async function cancelChat(): Promise<void> {
    if (session === null) {
      return;
    }
    const id = session.session_id;
    const token = opening;
    try {
      await runner.cancel(id);
    } catch (reason) {
      if (!stillOn(id, token)) {
        return;
      }
      const error = toIpcError(reason);
      setNotice({ text: `${error.message} (${error.code})`, error: true });
    }
  }

  function handleChatStatus(status: ChatStatus): void {
    const settled = status.state !== "running" && status.state !== "cancelling";
    if (settled) {
      sentModels.delete(status.session_id);
    }
    if (session === null || status.session_id !== session.session_id) {
      if (settled) {
        deps.onTreeChanged();
      }
      return;
    }
    chatState = status.state;
    if (!settled) {
      session = { ...session, status: "running" };
      renderHeader();
      renderComposer();
      return;
    }
    if (status.state === "failed" && status.error?.code === CANCELLED_CODE) {
      setNotice({ text: "Turn cancelled.", error: false });
    } else if (status.state === "failed" && status.error !== null) {
      setNotice({ text: `${status.error.message} (${status.error.code})`, error: true });
    } else if (status.outcome !== null) {
      setNotice({ text: outcomeLine(status.outcome), error: false });
    } else {
      // The turn ended with nothing to report; the running-turn notice must not stay.
      setNotice(null);
    }
    deps.onTreeChanged();
    void reload(true);
  }

  /** Offers the skills enabled for this session's workspace. A failure offers none. */
  async function loadSkills(sessionId: string, requested: number): Promise<void> {
    try {
      const { skills } = await api.sessionSkills(sessionId);
      if (opening === requested && session?.session_id === sessionId) {
        composer.setSkills(skills);
      }
    } catch {
      // No choice is offered; a turn without skills is still possible.
    }
  }

  async function open(next: SessionSummary, nextFolder: string, seq: number | null): Promise<void> {
    const same = session?.session_id === next.session_id;
    session = next;
    folder = nextFolder;
    confirmInterrupt = false;
    highlightSeq = seq;
    if (seq !== null) {
      // A search hit is shown where it is, so the view does not follow the end.
      pinned = false;
    } else if (!same) {
      // Another session is joined at its most recent message and follows its end until the
      // operator scrolls up.
      pinned = true;
    }
    if (!same) {
      opening += 1;
      entries = [];
      setNotice(null);
      clearOffer();
      // An archived session opened again offers its worktree's removal, as the archive did.
      void offerIfArchived(next.session_id, offerToken);
      chatState = runner.isActive(next.session_id) ? "running" : "idle";
      composer.setSkills([]);
      void loadSkills(next.session_id, opening);
    }
    empty.hidden = true;
    content.hidden = false;
    renderHeader();
    // The Workspace settings button follows the header at once, not after the transcript loads.
    composer.setSession(next.session_id);
    // Without a hit to show, read to the end (bounded by `MAX_PAGES_PER_LOAD`) so the view can
    // join the session at its most recent message.
    // A search hit's page is read too, within the same bound.
    const page = await fetchPages(1, seq === null, seq);
    if (page !== null) {
      renderHeader();
      renderBody();
      // A transcript that fits, or one already scrolled to its end, follows new content.
      pinned = pinned || (seq === null && atEnd());
      lastScrollTop = transcript.scrollTop;
      if (session?.status === "running" && !runner.isActive(session.session_id)) {
        runner.watch(session.session_id);
      }
    }
  }

  return {
    element,
    open,
    currentId: () => session?.session_id ?? null,
    dispose: () => {
      if (frame !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(frame);
      }
      frame = null;
      resizeObserver?.disconnect();
      messageSplitter.dispose();
      reviewHeader.dispose();
      clearOffer();
      runner.dispose();
      composer.dispose();
    },
  };
}

import { api } from "../ipc/client";
import { BUSY_CODE, toIpcError } from "../ipc/errors";
import type { IpcError, ReviewInfoView } from "../ipc/types";

/** How long to wait after a `busy` answer before asking again. */
export const REVIEW_INFO_RETRY_MS = 1000;
/** The most reads one request makes, the first included, before `busy` is shown as an error. */
export const REVIEW_INFO_MAX_ATTEMPTS = 30;

export interface ReviewInfoSink {
  /** Core answered `busy` and another read is scheduled: show or keep the loading state. */
  busy(): void;
  loaded(info: ReviewInfoView): void;
  /** Any other refusal, or `busy` after the last attempt. */
  failed(failure: IpcError): void;
}

export interface ReviewInfoReader {
  /**
   * Reads `review_info` for `sessionId` and replaces any earlier request, whose answer is then
   * ignored. A `busy` answer (a turn of the review runs) is asked again every second.
   */
  read(sessionId: string): void;
  /** Stops the retries and ignores any answer still on its way. */
  cancel(): void;
}

/**
 * One component's reads of `review_info` (ADR-0144). Core refuses the read as `busy` while a turn
 * of the review runs, which is a wait and not a failure, so this asks again on a timer: at most
 * `REVIEW_INFO_MAX_ATTEMPTS` reads for one request, one `REVIEW_INFO_RETRY_MS` apart, and never a
 * second read while one is out. A new `read` made while one is out starts when that one answers.
 * `cancel` clears the timer, so a component calls it when its session changes, when it is hidden,
 * and when it is disposed.
 */
export function createReviewInfoReader(sink: ReviewInfoSink): ReviewInfoReader {
  /** Changes with every `read` and `cancel`, so an answer to an earlier request is dropped. */
  let generation = 0;
  /** The session to read, or `null` once the request is answered, given up, or cancelled. */
  let target: string | null = null;
  let attempts = 0;
  let inFlight = false;
  let timer: ReturnType<typeof setTimeout> | null = null;

  function stopTimer(): void {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  }

  /** Runs `handle` for the current request; an older one only lets the next one start. */
  function answered(mine: number, handle: () => void): void {
    inFlight = false;
    if (mine !== generation) {
      attempt();
      return;
    }
    handle();
  }

  function attempt(): void {
    if (inFlight || target === null) {
      return;
    }
    const mine = generation;
    inFlight = true;
    attempts += 1;
    api.reviewInfo(target).then(
      (info) =>
        answered(mine, () => {
          target = null;
          sink.loaded(info);
        }),
      (reason: unknown) =>
        answered(mine, () => {
          const failure = toIpcError(reason);
          if (failure.code === BUSY_CODE && attempts < REVIEW_INFO_MAX_ATTEMPTS) {
            sink.busy();
            timer = setTimeout(() => {
              timer = null;
              attempt();
            }, REVIEW_INFO_RETRY_MS);
            return;
          }
          target = null;
          sink.failed(failure);
        }),
    );
  }

  return {
    read(sessionId) {
      generation += 1;
      stopTimer();
      target = sessionId;
      attempts = 0;
      attempt();
    },
    cancel() {
      generation += 1;
      stopTimer();
      target = null;
    },
  };
}

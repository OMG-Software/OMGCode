import { el } from "../dom";
import type { ConnectionStatus } from "../ipc/types";
import {
  connectionLabel,
  DEFAULT_ENDPOINTS,
  providerName,
  providerOptionGroups,
} from "../providers";
import type { ConnectionModel } from "./connection_state";

/** The value of the provider entry that chooses the default endpoint. */
export const DEFAULT_CONNECTION = "";
/** The value of the entry shown while the session's recorded choice no longer holds. */
export const STALE_CONNECTION = "?stale";

/** The same recorded connections are available in a new session and in the model box. */
export function sessionProviderOptions(status: ConnectionStatus): HTMLOptGroupElement[] {
  return providerOptionGroups([
    {
      value: DEFAULT_CONNECTION,
      label: `LM Studio: default (${DEFAULT_ENDPOINTS.lm_studio})`,
      kind: null,
    },
    ...status.choices.map((choice) => ({
      value: choice.name,
      label: connectionLabel(choice.kind, choice.name, choice.endpoint, choice.subscription),
      kind: choice.kind,
      subscription: choice.subscription === true,
    })),
  ]);
}

export function launchProviderLabel(status: ConnectionStatus): string {
  const current = status.connection;
  return `Set at launch: ${providerName(current.kind, current.subscription)} (${current.endpoint})`;
}

export interface ProviderSelect {
  element: HTMLSelectElement;
  /** Draws the options from the connection state. Called on every change. */
  render(): void;
  /** Keeps the dropdown disabled while `locked`, for example while a turn runs. */
  setLocked(locked: boolean): void;
}

/**
 * A provider dropdown over the shared connection state (ADR-0071 decision 11). The model box in the
 * side panel footer builds it (ADR-0089; the status bar has none, ADR-0084). Choosing
 * an entry only names a profile: Rust asks for a native Yes/No confirmation before anything is
 * recorded, so this window cannot switch on its own.
 */
export function createProviderSelect(connection: ConnectionModel, label: string): ProviderSelect {
  const element = el("select", { class: "status-provider", attrs: { "aria-label": label } });
  element.disabled = true;
  let baseDisabled = true;
  let locked = false;

  function apply(): void {
    element.disabled = baseDisabled || locked;
  }

  function render(): void {
    const status = connection.status();
    element.replaceChildren();
    if (status === null) {
      element.append(el("option", { text: "Reading the provider…", attrs: { value: "" } }));
      baseDisabled = true;
      apply();
      return;
    }
    const current = status.connection;
    if (!current.selectable) {
      element.append(el("option", { text: launchProviderLabel(status), attrs: { value: "" } }));
      baseDisabled = true;
      apply();
      return;
    }
    if (status.stale) {
      const name = current.profile ?? "default";
      element.append(
        el("option", {
          text: `Choose again: ${name} changed (${current.endpoint})`,
          attrs: { value: STALE_CONNECTION },
        }),
      );
    }
    element.append(...sessionProviderOptions(status));
    element.value = status.stale
      ? STALE_CONNECTION
      : (status.choices.find((choice) => choice.active)?.name ?? DEFAULT_CONNECTION);
    baseDisabled = connection.busy() || connection.sessionId() === null;
    apply();
  }

  element.addEventListener("change", () => {
    if (element.value === STALE_CONNECTION) {
      return;
    }
    void connection.select(element.value === DEFAULT_CONNECTION ? null : element.value);
  });

  return {
    element,
    render,
    setLocked(next) {
      locked = next;
      apply();
    },
  };
}

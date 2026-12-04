import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { toIpcError } from "../ipc/errors";
import type {
  ConnectionStatus,
  SessionSetup,
  SessionSetupChoice,
  SessionSetupProvider,
} from "../ipc/types";
import { connectionLabel, isHostedKind } from "../providers";
import { EFFORT_LABELS, EFFORT_NOT_TAKEN } from "./effort_select";
import {
  CLOUD_SUFFIX,
  CLOUD_WARNING,
  EMPTY_NOTE,
  HOSTED_WARNING,
  hasCloudTag,
  LISTING_NOTE,
  UNLISTED_SUFFIX,
} from "./model_picker";
import { DEFAULT_CONNECTION, launchProviderLabel, sessionProviderOptions } from "./provider_select";

const FOLLOW_CONNECTION = "?follow";

/** Shown when a setup lists models and none is chosen. */
export const MODEL_REQUIRED = "Choose a model for this session.";

/** What the dialog that owns the fields gives them. */
export interface SetupFieldsHooks {
  /** Whether the form that built the fields is still the one the dialog shows. */
  isCurrent(): boolean;
  /** Shows a failure in the dialog's error line; an empty text clears it. */
  showError(message: string): void;
  /** Called after the fields changed their own state, so the dialog can update its other controls. */
  onChange(): void;
}

export interface SetupFields {
  /**
   * The labelled **Provider**, **Model** and **Effort** fields with their notes and the warning, in
   * display order. The owner appends them to its form.
   */
  nodes: HTMLElement[];
  /** The **Refresh models** button, which the owner places among its actions. */
  reload: HTMLButtonElement;
  /** Whether a setup is being read. */
  loading(): boolean;
  /** Whether a setup is loaded, so a model and an effort can be chosen and sent. */
  ready(): boolean;
  /** Why the choice cannot be sent yet, or `null`. */
  problem(): string | null;
  /** The choice to send with the owner's create call, or `null` while no setup is loaded. */
  choice(): SessionSetupChoice | null;
  /** Tells the fields that the owner is running its own call, which locks them. */
  setBusy(busy: boolean): void;
  /** Forgets the loaded setup. A setup is redeemed once, so a failed create needs a new one. */
  discard(): void;
  /** Reads the setup of the provider chosen: the first read, and again after `discard`. */
  start(): void;
}

/**
 * The **Provider**, **Model** and **Effort** choice of the New session and New Review dialogs
 * (ADR-0120, ADR-0089, ADR-0102). An explicit provider choice needs a native confirmation, which
 * `session_setup` asks for; the model list comes from that connection's server. The fields hold the
 * loaded setup, and the owner sends `choice()` with its own create call.
 */
export function createSetupFields(status: ConnectionStatus, hooks: SetupFieldsHooks): SetupFields {
  const provider = el("select", { attrs: { "aria-label": "Provider" } });
  const model = el("select", { attrs: { "aria-label": "Model" } });
  const effort = el("select", { attrs: { "aria-label": "Effort" } });
  const modelNote = el("p", { class: "muted", attrs: { role: "status" } });
  const effortNote = el("p", { class: "muted", text: EFFORT_NOT_TAKEN });
  const warning = el("p", { class: "model-warning", attrs: { role: "status" } });
  let loaded: SessionSetup | null = null;
  let target: SessionSetupProvider = { kind: "follow" };
  let selectedProvider = FOLLOW_CONNECTION;
  let loading = false;
  let busy = false;
  const reload = button("Refresh models", () => {
    if (loaded === null) {
      void load(target, selectedProvider);
    } else {
      void load({ kind: "refresh", setup_id: loaded.setup_id }, selectedProvider);
    }
  });
  const follow = el("option", { attrs: { value: FOLLOW_CONNECTION } });
  if (status.connection.selectable) {
    showFollowLabel(status.connection);
    provider.append(follow, ...sessionProviderOptions(status));
    provider.value = selectedProvider;
  } else {
    provider.append(el("option", { text: launchProviderLabel(status) }));
  }
  effortNote.hidden = true;
  warning.hidden = true;

  function showFollowLabel(connection: SessionSetup["connection"]): void {
    const current = connectionLabel(
      connection.kind,
      connection.profile ?? "default",
      connection.endpoint,
      connection.subscription,
    );
    replaceChildren(follow, `Follow Settings default · ${current}`);
  }

  function syncWarning(): void {
    const id = model.value;
    const cloud = loaded?.models.some((choice) => choice.id === id && choice.cloud_tag);
    const hosted = loaded !== null && isHostedKind(loaded.connection.kind);
    const notice = hosted ? HOSTED_WARNING : cloud || hasCloudTag(id) ? CLOUD_WARNING : "";
    replaceChildren(warning, notice);
    warning.hidden = notice === "";
  }

  function sync(): void {
    provider.disabled = !status.connection.selectable || loading || busy;
    model.disabled = loading || busy || loaded === null || model.options.length <= 1;
    effort.disabled = loading || busy || loaded === null || effort.options.length <= 1;
    reload.hidden =
      loading ||
      busy ||
      (loaded !== null && loaded.models.length > 0 && loaded.list_error === null);
  }

  function changed(): void {
    sync();
    hooks.onChange();
  }

  function showOptions(setup: SessionSetup, preferredModel: string, preferredEffort: string): void {
    const known = setup.models.some((choice) => choice.id === setup.model);
    replaceChildren(
      model,
      el("option", { text: "Choose a model", attrs: { value: "" } }),
      setup.model !== "" && !known
        ? el("option", {
            text: `${setup.model}${UNLISTED_SUFFIX}`,
            attrs: { value: setup.model },
          })
        : null,
    );
    for (const choice of setup.models) {
      const suffix = choice.cloud_tag ? CLOUD_SUFFIX : "";
      model.append(el("option", { text: `${choice.id}${suffix}`, attrs: { value: choice.id } }));
    }
    model.value = setup.models.some((choice) => choice.id === preferredModel)
      ? preferredModel
      : setup.model;
    effort.replaceChildren(
      el("option", { text: "Default", attrs: { value: "" } }),
      ...setup.reasoning_efforts.map((value) =>
        el("option", { text: EFFORT_LABELS[value], attrs: { value } }),
      ),
    );
    effort.value = setup.reasoning_efforts.find((value) => value === preferredEffort) ?? "";
    effortNote.hidden = setup.reasoning_efforts.length > 0;
    syncWarning();
  }

  async function load(next: SessionSetupProvider, value: string): Promise<void> {
    if (loading || busy) {
      return;
    }
    const preferredModel = value === selectedProvider ? model.value : "";
    const preferredEffort = value === selectedProvider ? effort.value : "";
    loading = true;
    hooks.showError("");
    replaceChildren(modelNote, LISTING_NOTE);
    modelNote.hidden = false;
    changed();
    try {
      const setup = await api.sessionSetup(next);
      if (!hooks.isCurrent()) {
        return;
      }
      loaded = setup;
      if (next.kind !== "refresh") {
        target = next;
      }
      selectedProvider = value;
      if (selectedProvider === FOLLOW_CONNECTION) {
        showFollowLabel(setup.connection);
      }
      showOptions(setup, preferredModel, preferredEffort);
    } catch (reason) {
      if (!hooks.isCurrent()) {
        return;
      }
      if (status.connection.selectable) {
        provider.value = selectedProvider;
      }
      const failure = toIpcError(reason);
      if (next.kind === "refresh" && ["stale_revision", "invalid_request"].includes(failure.code)) {
        loaded = null;
      }
      if (failure.code !== "cancelled") {
        hooks.showError(`${failure.message} (${failure.code})`);
      }
    } finally {
      if (hooks.isCurrent()) {
        loading = false;
        const note = loaded?.list_error ?? (loaded?.models.length === 0 ? EMPTY_NOTE : "");
        replaceChildren(modelNote, note);
        modelNote.hidden = note === "";
        changed();
      }
    }
  }

  provider.addEventListener("change", () => {
    const value = provider.value;
    const next: SessionSetupProvider =
      value === FOLLOW_CONNECTION
        ? { kind: "follow" }
        : value === DEFAULT_CONNECTION
          ? { kind: "default" }
          : { kind: "profile", name: value };
    void load(next, value);
  });
  model.addEventListener("change", syncWarning);

  return {
    nodes: [
      el("label", { class: "field" }, el("span", { text: "Provider" }), provider),
      el("label", { class: "field" }, el("span", { text: "Model" }), model),
      modelNote,
      el("label", { class: "field" }, el("span", { text: "Effort" }), effort),
      effortNote,
      warning,
    ],
    reload,
    loading: () => loading,
    ready: () => loaded !== null,
    problem: () =>
      loaded !== null && loaded.models.length > 0 && model.value === "" ? MODEL_REQUIRED : null,
    choice: () =>
      loaded === null
        ? null
        : {
            setup_id: loaded.setup_id,
            model: model.value,
            reasoning_effort:
              loaded.reasoning_efforts.find((value) => value === effort.value) ?? null,
          },
    setBusy(next) {
      busy = next;
      sync();
    },
    discard() {
      loaded = null;
      sync();
    },
    start() {
      void load(target, selectedProvider);
    },
  };
}

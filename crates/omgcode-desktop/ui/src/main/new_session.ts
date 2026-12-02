import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { toIpcError } from "../ipc/errors";
import type {
  ConnectionStatus,
  SessionSetup,
  SessionSetupProvider,
  SessionSummary,
  WorkspaceChoice,
} from "../ipc/types";
import { connectionLabel, isHostedKind } from "../providers";
import { pageHead } from "../ui/cards";
import { EFFORT_LABELS, EFFORT_NOT_TAKEN } from "./effort_select";
import { TITLE_MAX_BYTES, titleProblem } from "./model";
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

export interface NewSessionDialog {
  element: HTMLDialogElement;
  /**
   * Loads the workspace list and opens the dialog. With `folder`, the workspace that shows that
   * folder is selected; when none does, the dialog says so and offers Settings instead of a form.
   */
  show(folder?: string): Promise<void>;
}

/** The workspace's preferences, using the same labels as Settings. */
function permissionText(choice: WorkspaceChoice): string {
  const labels = { allow: "Allow", prompt: "Ask", deny: "Deny" };
  const tools = choice.model_tools ? "Model tools on." : "Model tools off.";
  return `${tools} Read ${labels[choice.read]}, write ${labels[choice.write]}, execute ${labels[choice.execute]}.`;
}

/**
 * Builds the new-session dialog. `onCreated` receives the new summary and the folder
 * label of the chosen workspace.
 */
export function createNewSessionDialog(
  onCreated: (session: SessionSummary, folder: string) => void,
): NewSessionDialog {
  const dialog = el("dialog", {
    class: "dialog",
    attrs: { "aria-labelledby": "new-session-title" },
  });
  let opening = 0;
  let creating = false;
  dialog.addEventListener("cancel", (event) => {
    if (creating) {
      event.preventDefault();
    }
  });

  function open(): void {
    if (typeof dialog.showModal === "function") {
      dialog.showModal();
    } else {
      dialog.setAttribute("open", "");
    }
  }

  function close(): void {
    if (typeof dialog.close === "function") {
      dialog.close();
    } else {
      dialog.removeAttribute("open");
    }
  }

  // A page header like the other windows' (ADR-0137): an eyebrow, then the dialog's title.
  const heading = pageHead(
    "Sessions",
    el("h2", { class: "page-title", text: "New session", attrs: { id: "new-session-title" } }),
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

  /** Shows the settings window, where workspaces are registered, and closes this dialog. */
  function openSettings(): void {
    close();
    api.settingsShowWindow().catch(() => {
      // The settings window is optional here; a failure leaves the main window as it was.
    });
  }

  function showForm(
    workspaces: WorkspaceChoice[],
    status: ConnectionStatus,
    folder?: string,
  ): void {
    const opened = opening;
    const isCurrent = (): boolean => opened === opening && dialog.open;
    const select = el("select", { attrs: { "aria-label": "Workspace" } });
    for (const choice of workspaces) {
      const option = el("option", { text: choice.folder_display });
      option.value = choice.workspace_id;
      select.appendChild(option);
    }
    const detail = el("p", { class: "muted" });
    const title = el("input", {
      attrs: { type: "text", "aria-label": "Title", autocomplete: "off" },
    });
    const provider = el("select", { attrs: { "aria-label": "Provider" } });
    const model = el("select", { attrs: { "aria-label": "Model" } });
    const effort = el("select", { attrs: { "aria-label": "Effort" } });
    const modelNote = el("p", { class: "muted", attrs: { role: "status" } });
    const effortNote = el("p", { class: "muted", text: EFFORT_NOT_TAKEN });
    const warning = el("p", { class: "model-warning", attrs: { role: "status" } });
    const error = el("p", { class: "error", attrs: { role: "alert" } });
    error.hidden = true;
    const create = el("button", { class: "primary", text: "Create" });
    create.type = "button";
    const closeButton = button("Close", close);
    let loaded: SessionSetup | null = null;
    let target: SessionSetupProvider = { kind: "follow" };
    let selectedProvider = FOLLOW_CONNECTION;
    let loading = false;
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

    function showFollowLabel(connection: SessionSetup["connection"]): void {
      const current = connectionLabel(
        connection.kind,
        connection.profile ?? "default",
        connection.endpoint,
        connection.subscription,
      );
      replaceChildren(follow, `Follow Settings default · ${current}`);
    }

    function showError(message: string): void {
      replaceChildren(error, message);
      error.hidden = message === "";
    }

    function syncWarning(): void {
      const id = model.value;
      const cloud = loaded?.models.some((choice) => choice.id === id && choice.cloud_tag);
      const hosted = loaded !== null && isHostedKind(loaded.connection.kind);
      const notice = hosted ? HOSTED_WARNING : cloud || hasCloudTag(id) ? CLOUD_WARNING : "";
      replaceChildren(warning, notice);
      warning.hidden = notice === "";
    }

    function syncControls(): void {
      provider.disabled = !status.connection.selectable || loading || creating;
      model.disabled = loading || creating || loaded === null || model.options.length <= 1;
      effort.disabled = loading || creating || loaded === null || effort.options.length <= 1;
      create.disabled = loading || creating || loaded === null;
      closeButton.disabled = creating;
      reload.hidden =
        loading ||
        creating ||
        (loaded !== null && loaded.models.length > 0 && loaded.list_error === null);
      select.disabled = creating;
      title.disabled = creating;
    }

    function showOptions(
      setup: SessionSetup,
      preferredModel: string,
      preferredEffort: string,
    ): void {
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
      if (loading || creating) {
        return;
      }
      const preferredModel = value === selectedProvider ? model.value : "";
      const preferredEffort = value === selectedProvider ? effort.value : "";
      loading = true;
      showError("");
      replaceChildren(modelNote, LISTING_NOTE);
      modelNote.hidden = false;
      syncControls();
      try {
        const setup = await api.sessionSetup(next);
        if (!isCurrent()) {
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
        if (!isCurrent()) {
          return;
        }
        if (status.connection.selectable) {
          provider.value = selectedProvider;
        }
        const failure = toIpcError(reason);
        if (
          next.kind === "refresh" &&
          ["stale_revision", "invalid_request"].includes(failure.code)
        ) {
          loaded = null;
        }
        if (failure.code !== "cancelled") {
          showError(`${failure.message} (${failure.code})`);
        }
      } finally {
        if (isCurrent()) {
          loading = false;
          const note = loaded?.list_error ?? (loaded?.models.length === 0 ? EMPTY_NOTE : "");
          replaceChildren(modelNote, note);
          modelNote.hidden = note === "";
          syncControls();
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

    function syncDetail(): void {
      const choice = workspaces.find((w) => w.workspace_id === select.value);
      replaceChildren(detail, choice === undefined ? "" : permissionText(choice));
    }
    // The setup load below (`load`) lists the connection's providers, models, and efforts and
    // takes no workspace, so a preselected workspace needs no reload: it reaches the new session
    // only through this select, which `syncDetail` and `create` both read.
    const preselected = workspaces.find((w) => w.folder_display === folder);
    if (preselected !== undefined) {
      select.value = preselected.workspace_id;
    }
    select.addEventListener("change", syncDetail);
    syncDetail();

    create.addEventListener("click", () => {
      const problem = titleProblem(title.value);
      if (problem !== null) {
        showError(problem);
        return;
      }
      const choice = workspaces.find((w) => w.workspace_id === select.value);
      if (choice === undefined || loaded === null || loading || creating) {
        return;
      }
      if (loaded.models.length > 0 && model.value === "") {
        showError("Choose a model for this session.");
        return;
      }
      creating = true;
      syncControls();
      showError("");
      api
        .sessionCreate(choice.workspace_id, title.value.trim(), {
          setup_id: loaded.setup_id,
          model: model.value,
          reasoning_effort:
            loaded.reasoning_efforts.find((value) => value === effort.value) ?? null,
        })
        .then((session) => {
          creating = false;
          close();
          onCreated(session, choice.folder_display);
        })
        .catch((reason: unknown) => {
          const failure = toIpcError(reason);
          creating = false;
          loaded = null;
          syncControls();
          showError(`${failure.message} (${failure.code})`);
        });
    });

    replaceChildren(
      dialog,
      heading,
      el("label", { class: "field" }, el("span", { text: "Workspace" }), select),
      detail,
      el(
        "label",
        { class: "field" },
        el("span", { text: `Title (up to ${TITLE_MAX_BYTES} bytes)` }),
        title,
      ),
      el("label", { class: "field" }, el("span", { text: "Provider" }), provider),
      el("label", { class: "field" }, el("span", { text: "Model" }), model),
      modelNote,
      el("label", { class: "field" }, el("span", { text: "Effort" }), effort),
      effortNote,
      warning,
      error,
      el("div", { class: "dialog-actions" }, reload, closeButton, create),
    );
    effortNote.hidden = true;
    warning.hidden = true;
    title.focus();
    void load(target, selectedProvider);
  }

  return {
    element: dialog,
    async show(folder?: string) {
      if (dialog.open) {
        return;
      }
      opening += 1;
      const opened = opening;
      replaceChildren(dialog, heading, el("p", { class: "muted", text: "Loading workspaces…" }));
      open();
      try {
        const list = await api.workspaceList();
        if (opened !== opening || !dialog.open) {
          return;
        }
        if (!list.development_root_set || list.workspaces.length === 0) {
          showMessage(
            "No workspaces are available. Choose a development root and register a workspace in Settings.",
            button("Open settings", openSettings),
          );
          return;
        }
        // A row names its folder by display text, which is lossy and not an identifier, so it
        // selects a workspace only when exactly one registered workspace shows that text.
        const matching =
          folder === undefined ? [] : list.workspaces.filter((w) => w.folder_display === folder);
        if (folder !== undefined && matching.length === 0) {
          showMessage(
            `${folder} is not a registered workspace, so a session cannot start there. Register it in Settings.`,
            button("Open settings", openSettings),
          );
          return;
        }
        if (matching.length > 1) {
          showMessage(
            `${matching.length} registered workspaces show the folder text ${folder}, so this row cannot tell which one to use. Start the session with New session at the top, and choose the workspace there.`,
          );
          return;
        }
        const status = await api.connectionStatus(null);
        if (opened === opening && dialog.open) {
          showForm(list.workspaces, status, folder);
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

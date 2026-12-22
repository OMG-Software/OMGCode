import { button, el, replaceChildren } from "../dom";
import {
  CANCELLED_CODE,
  DATA_FOLDER_CHANGED_CODE,
  DATA_FOLDER_REPAIRED_CODE,
  DATA_FOLDER_UNREADABLE_CODE,
  isStorageNotPrivate,
  SETTINGS_CHANGE_RUNNING_CODE,
  toIpcError,
} from "../ipc/errors";
import { settingsApi } from "../ipc/settings_client";
import type { SettingsOverview } from "../ipc/types";
import { copyText, feedbackButton } from "../ui/clipboard";
import { createSplitter, type SplitAxis } from "../ui/splitter";
import { renderChat } from "./chat_section";
import {
  type Actions,
  type Change,
  newAccountDraft,
  newExecutionForms,
  type SectionContext,
  type SectionId,
  scopedWorkspace,
  type ViewState,
} from "./context";
import { createMemoriesPage } from "./memories_section";
import { newConnectionDraft, renderConnections } from "./model_section";
import { createNav } from "./nav";
import { renderReviewSkills } from "./review_section";
import { renderSetup, type SetupHandlers, type SetupStep } from "./setup_guide";
import { renderSourceControl } from "./source_control_section";
import { createStorageBanner } from "./storage_banner";
import { renderGrants, renderSkills, renderToolchains } from "./system_section";
import { createUpdatesPage } from "./updates_section";
import { webHostMessage } from "./web_hosts";
import { renderWorkspaces, SCOPED_HELP } from "./workspaces_section";

export { DEFAULT_ENDPOINTS, PROVIDER_NAMES } from "../providers";
export type { Change } from "./context";
export { choiceLabel, DEFAULT_CHOICE, MODEL_HELP } from "./model_section";
export { GRANTS_PAGE_HELP, SYSTEM_HELP, TOOLCHAINS_PAGE_HELP } from "./system_section";
export {
  ACCESS_HELP,
  ACCESS_LABELS,
  PERMISSION_LABELS,
  WORKSPACES_HELP,
  WRITE_TOOL_LABELS,
} from "./workspaces_section";

export interface SettingsApp {
  /** Reads the configuration again. */
  refresh(): Promise<void>;
  dispose(): void;
}

/** Shown when the operator closed a dialog or declined. */
export const NOTHING_CHANGED = "No change was made.";

/** The section list beside the content, resized by its splitter (ADR-0101, ADR-0136). */
export const NAV_WIDTH: SplitAxis = {
  property: "--nav-width",
  min: 150,
  max: 420,
  initial: 220,
  neighbourMin: 320,
};

/**
 * Offered with `credential_storage_not_private` in a red banner; Rust explains and confirms
 * natively (ADR-0073, ADR-0128).
 */
export {
  MANUAL_REPAIR_LABEL,
  REPAIR_FOLDER_HELP,
  REPAIR_FOLDER_LABEL,
} from "./storage_banner";
/**
 * Shown after the repair command succeeds. Rust also succeeds, without a dialog, when the folder
 * already granted no other account, so the text states what is true in both cases.
 */
export const FOLDER_REPAIRED =
  "OMGCode's data folder now gives access only to your account, SYSTEM, and Administrators.";
/** The next step after a repair whose settings were read again; `data_folder_repaired` has its own. */
export const RETRY_AFTER_REPAIR = "Try the change again.";
/**
 * Repair outcomes that leave the folder as it was, so the repair stays on offer. Rust takes the
 * one-change-at-a-time guard before it reads the folder, so `settings_change_running` changes
 * nothing either.
 */
const REPAIR_RETRY_CODES: ReadonlySet<string> = new Set([
  CANCELLED_CODE,
  DATA_FOLDER_CHANGED_CODE,
  DATA_FOLDER_UNREADABLE_CODE,
  SETTINGS_CHANGE_RUNNING_CODE,
]);

/**
 * Shown for the whole ChatGPT sign-in (ADR-0093): first the native confirmation, then the browser
 * step. Its Cancel works in both, because Rust registers the cancel before the confirmation.
 */
export const SIGN_IN_WAITING =
  "Confirm the sign-in, then finish it in your browser. It ends after five minutes.";

/**
 * What the sign-in bar says beside the address of the running sign-in (ADR-0127), and the
 * address field's accessible name. The address is shown only so it can be pasted into a browser.
 */
export const SIGN_IN_ADDRESS_LEAD =
  "If your browser did not open, copy this address and paste it into one:";
export const SIGN_IN_ADDRESS_LABEL = "Sign-in address";
/** How often the window asks Rust for the sign-in address until it has it. */
export const SIGN_IN_ADDRESS_POLL_MS = 500;

/**
 * Shown for the whole GitHub sign-in (ADR-0148): first the native confirmation, then the wait on
 * GitHub, which ends when GitHub's code expires.
 */
export const GITHUB_SIGN_IN_WAITING =
  "Confirm the sign-in, then enter the code on GitHub and approve the app. It ends when GitHub's code expires.";
/** What the bar says before GitHub's page and code (ADR-0148). The code is not a secret alone. */
export const GITHUB_CODE_LEAD = "Enter this code at";
/**
 * Shown for the whole Git Credential Manager login (ADR-0149): the native confirmation, then GCM's
 * own sign-in window, usually the browser.
 */
export const SOURCE_CONTROL_LOG_IN_WAITING =
  "Confirm the login, then sign in in the window Git Credential Manager opens, usually your browser.";
export const GITHUB_CODE_LABEL = "GitHub sign-in code";

/**
 * Shown while a ChatGPT sign-out runs. Its Cancel ends the wait for the session lock, or, once
 * OpenAI has been asked, the wait for OpenAI; the sign-out is then still recorded here.
 */
export const SIGN_OUT_WAITING =
  "Confirm the sign-out. OMGCode then asks OpenAI to end the session, which can take a minute.";

/** Shown when OpenAI did not confirm a sign-out's revocation. */
export const SIGN_OUT_UNCONFIRMED =
  "Signed out here, but OpenAI did not confirm the revocation. You can also disconnect OMGCode in your ChatGPT settings.";

/**
 * What each control asks the core to do. Folders are chosen in a system dialog Rust opens. The
 * ChatGPT sign-in and sign-out drive the window's wait bar and notice, so `startSettings` defines
 * them beside those elements and they have no entry here.
 */
const ACTIONS: Omit<
  Actions,
  | "signInChatGpt"
  | "signOutChatGpt"
  | "signInGitHub"
  | "logInSourceControl"
  | "logInSourceControlAgain"
> = {
  chooseRoot: () => (revision) => settingsApi.chooseRoot(revision),
  chooseWorktreeRoot: () => (revision) => settingsApi.chooseWorktreeRoot(revision),
  resetWorktreeRoot: () => (revision) => settingsApi.resetWorktreeRoot(revision),
  registerWorkspace: () => (revision) => settingsApi.registerWorkspace(revision),
  setPermissions: (workspaceId, permissions) => (revision) =>
    settingsApi.setPermissions(workspaceId, revision, permissions),
  choosePackageCache: (workspaceId) => (revision) =>
    settingsApi.choosePackageCache(workspaceId, revision),
  clearPackageCache: (workspaceId) => (revision) =>
    settingsApi.clearPackageCache(workspaceId, revision),
  unregisterWorkspace: (workspaceId) => (revision) =>
    settingsApi.unregisterWorkspace(workspaceId, revision),
  selectConnection: (profile) => (revision) => settingsApi.selectConnection(revision, profile),
  addConnection: (name, kind, endpoint, apiKey) => (revision) =>
    settingsApi.addConnection(revision, name, kind, endpoint, apiKey),
  setApiKey: (name, apiKey) => (revision) => settingsApi.setApiKey(revision, name, apiKey),
  removeConnection: (name) => (revision) => settingsApi.removeConnection(revision, name),
  addClaudeCode: (name) => (revision) => settingsApi.addClaudeCode(revision, name),
  grantClaudeCode: (name) => (revision) => settingsApi.grantClaudeCode(revision, name),
  revokeClaudeCode: (name) => (revision) => settingsApi.revokeClaudeCode(revision, name),
  // Neither is a permission, so neither names the settings revision.
  saveChatDefaults: (defaults) => () => settingsApi.saveChatDefaults(defaults),
  setGitIdentity: (name, email) => (revision) => settingsApi.setGitIdentity(revision, name, email),
  clearGitIdentity: () => (revision) => settingsApi.clearGitIdentity(revision),
  setWorkspaceInstructions: (workspaceId, instructions) => () =>
    settingsApi.setWorkspaceInstructions(workspaceId, instructions),
  importSkill: () => (revision) => settingsApi.importSkill(revision),
  importReviewSkill: () => (revision) => settingsApi.importReviewSkill(revision),
  setSkillState: (name, workspaceId, state) => (revision) =>
    settingsApi.setSkillState(revision, name, workspaceId, state),
  removeSkill: (name) => (revision) => settingsApi.removeSkill(revision, name),
  updateSkill: (name) => (revision) => settingsApi.updateSkill(revision, name),
  addReviewHost: (name, kind, baseUrl, organization, token, username) => (revision) =>
    settingsApi.addReviewHost(revision, name, kind, baseUrl, organization, token, username),
  setReviewHostToken: (name, token, username) => (revision) =>
    settingsApi.setReviewHostToken(revision, name, token, username),
  removeReviewHost: (name) => (revision) => settingsApi.removeReviewHost(revision, name),
  addToolchainProfile: (name, environment, rootCount, pathEntryCount) => (revision) =>
    settingsApi.addToolchainProfile(revision, name, environment, rootCount, pathEntryCount),
  removeToolchainProfile: (name) => (revision) =>
    settingsApi.removeToolchainProfile(revision, name),
  addPackageProfile: (name, origins) => (revision) =>
    settingsApi.addPackageProfile(revision, name, origins),
  removePackageProfile: (name) => (revision) => settingsApi.removePackageProfile(revision, name),
  addWebFetchHost: (workspaceId, pattern) => (revision) =>
    settingsApi.addWebFetchHost(revision, workspaceId, pattern),
  removeWebFetchHost: (workspaceId, pattern) => (revision) =>
    settingsApi.removeWebFetchHost(revision, workspaceId, pattern),
  addGrantedFolder: (workspaceId, flags) => (revision) =>
    settingsApi.addGrantedFolder(revision, workspaceId, flags),
  setGrantedFolderAccess: (grantId, flags) => (revision) =>
    settingsApi.setGrantedFolderAccess(revision, grantId, flags),
  removeGrantedFolder: (grantId) => (revision) =>
    settingsApi.removeGrantedFolder(revision, grantId),
  grantContainerFolder: (workspaceId, access) => (revision) =>
    settingsApi.grantContainerFolder(revision, workspaceId, access),
  grantGitWorkerFolder: (workspaceId) => (revision) =>
    settingsApi.grantGitWorkerFolder(revision, workspaceId),
  repairAccess: () => (revision) => settingsApi.repairAccess(revision),
  revokeContainerGrant: (grantId) => (revision) =>
    settingsApi.revokeContainerGrant(revision, grantId),
  // A read: it records nothing, so it names no revision.
  discoverToolchains: (workspaceId) => () => settingsApi.discoverToolchains(workspaceId),
  addDiscoveredProfiles: (digests, workspaceId) => (revision) =>
    settingsApi.addDiscoveredProfiles(revision, digests, workspaceId),
  assignToolchainProfile: (workspaceId, name) => (revision) =>
    settingsApi.assignToolchainProfile(revision, workspaceId, name),
  unassignToolchainProfile: (workspaceId, name) => (revision) =>
    settingsApi.unassignToolchainProfile(revision, workspaceId, name),
  selectSourceControlAccount: (workspaceId, account) => (revision) =>
    settingsApi.selectSourceControlAccount(revision, workspaceId, account),
  deselectSourceControlAccount: (workspaceId, account) => (revision) =>
    settingsApi.deselectSourceControlAccount(revision, workspaceId, account),
};

/**
 * Builds the settings window. It renders only operator-recorded configuration that the core
 * has made display-safe; never transcript, tool, or skill text. One change runs at a time; while
 * it waits for the operator's answer in a system dialog, every control is disabled.
 */
export function startSettings(root: HTMLElement): SettingsApp {
  const view: ViewState = {
    section: "workspaces",
    setupStep: null,
    workspaceId: null,
    workspacePage: false,
    workspacesExpanded: true,
    toolLimitsOpen: false,
    addConnectionOpen: false,
    connectionDraft: newConnectionDraft(),
    chatDraft: null,
    gitIdentityDraft: null,
    instructionDrafts: new Map(),
    webHostDrafts: new Map(),
    folderDrafts: new Map(),
    executionForms: newExecutionForms(),
    addAccountOpen: false,
    accountDraft: newAccountDraft(),
  };
  // A change's error stays until the next change starts; a read's failure until a read succeeds.
  // Two elements, so neither outcome can overwrite or clear the other.
  const problem = el("p", { class: "error change-error", attrs: { role: "alert" } });
  problem.hidden = true;
  const readProblem = el("p", { class: "error read-error", attrs: { role: "alert" } });
  readProblem.hidden = true;
  const notice = el("p", { class: "notice", attrs: { role: "status" } });
  notice.hidden = true;
  // The red banner for a data folder that grants another account access (ADR-0128). It leads the
  // content and stays at its top while the window scrolls. Like the sign-in bar below, it sits
  // outside the disabled body, so it is never hidden by the body being busy.
  let storageProblem = "";
  const storageBanner = createStorageBanner(() => submit(repairDataFolder(storageProblem)));
  // Shown while Rust runs a ChatGPT sign-in or sign-out (ADR-0093). It sits outside the disabled
  // body, so its Cancel button stays usable while the change runs. One Rust command cancels
  // whichever is running.
  const waitText = el("span");
  // The running sign-in's own cancel: ChatGPT's, GitHub's, or GCM's, set by `whileWaiting`.
  let cancelRunning: () => Promise<unknown> = () => settingsApi.cancelChatGptSignIn();
  const cancelWait = button("", () => {
    void cancelRunning().catch(() => undefined);
  });
  // The sign-in address, for an operator whose browser did not open (ADR-0127). It appears when
  // Rust has the address and goes with the bar. The field is read-only and selects its text when
  // focused, so it can be copied by hand as well as with the button.
  const addressField = el("input", {
    class: "sign-in-address-field",
    attrs: {
      type: "text",
      readonly: "readonly",
      spellcheck: "false",
      "aria-label": SIGN_IN_ADDRESS_LABEL,
    },
  });
  addressField.addEventListener("focus", () => addressField.select());
  const copyAddress = feedbackButton("Copy address", "Copied", () => copyText(addressField.value));
  const addressRow = el(
    "div",
    { class: "sign-in-address" },
    el("span", { class: "sign-in-address-lead", text: SIGN_IN_ADDRESS_LEAD }),
    addressField,
    copyAddress,
  );
  addressRow.hidden = true;
  // GitHub's user code and its fixed page, while a GitHub sign-in waits (ADR-0148).
  const codeField = el("input", {
    class: "sign-in-address-field",
    attrs: {
      type: "text",
      readonly: "readonly",
      spellcheck: "false",
      "aria-label": GITHUB_CODE_LABEL,
    },
  });
  codeField.addEventListener("focus", () => codeField.select());
  const codePage = el("span", { class: "sign-in-address-lead" });
  const copyCode = feedbackButton("Copy code", "Copied", () => copyText(codeField.value));
  const codeRow = el("div", { class: "sign-in-address" }, codePage, codeField, copyCode);
  codeRow.hidden = true;
  const signInBar = el(
    "div",
    { class: "notice sign-in-wait", attrs: { role: "status" } },
    waitText,
    cancelWait,
    addressRow,
    codeRow,
  );
  signInBar.hidden = true;

  /**
   * Asks Rust for the running sign-in's address until it has one, then shows it. Rust has none
   * until the operator has confirmed and its browser step begins, so a `null` answer, or a failed
   * ask, only means ask again.
   */
  async function showAddressWhenKnown(stillWaiting: () => boolean): Promise<void> {
    while (stillWaiting()) {
      try {
        const { address } = await settingsApi.chatGptSignInAddress();
        if (!stillWaiting()) {
          return;
        }
        if (address !== null) {
          addressField.value = address;
          addressRow.hidden = false;
          return;
        }
      } catch {
        // The sign-in has not reached its browser step yet; ask again.
      }
      await new Promise<void>((resolve) => setTimeout(resolve, SIGN_IN_ADDRESS_POLL_MS));
    }
  }

  /**
   * Asks Rust for the running GitHub sign-in's code until it has one, then shows it with GitHub's
   * device page as text (ADR-0148). Rust has none until GitHub issued it.
   */
  async function showCodeWhenKnown(stillWaiting: () => boolean): Promise<void> {
    while (stillWaiting()) {
      try {
        const { code, address } = await settingsApi.gitHubSignInCode();
        if (!stillWaiting()) {
          return;
        }
        if (code !== null && address !== null) {
          replaceChildren(codePage, `${GITHUB_CODE_LEAD} ${address}:`);
          codeField.value = code;
          codeRow.hidden = false;
          return;
        }
      } catch {
        // GitHub has not issued the code yet; ask again.
      }
      await new Promise<void>((resolve) => setTimeout(resolve, SIGN_IN_ADDRESS_POLL_MS));
    }
  }

  async function whileWaiting<T>(
    text: string,
    cancelLabel: string,
    run: () => Promise<T>,
    show: "nothing" | "address" | "github_code" = "nothing",
    cancel?: () => Promise<unknown>,
  ) {
    replaceChildren(waitText, text);
    replaceChildren(cancelWait, cancelLabel);
    cancelRunning =
      cancel ??
      (show === "github_code"
        ? () => settingsApi.cancelGitHubSignIn()
        : () => settingsApi.cancelChatGptSignIn());
    signInBar.hidden = false;
    let waiting = show !== "nothing";
    if (show === "address") {
      void showAddressWhenKnown(() => waiting);
    } else if (show === "github_code") {
      void showCodeWhenKnown(() => waiting);
    }
    try {
      return await run();
    } finally {
      waiting = false;
      addressRow.hidden = true;
      addressField.value = "";
      codeRow.hidden = true;
      codeField.value = "";
      signInBar.hidden = true;
    }
  }
  const actions: Actions = {
    ...ACTIONS,
    signInChatGpt: (name) => (revision) =>
      whileWaiting(
        SIGN_IN_WAITING,
        "Cancel sign-in",
        () => settingsApi.signInChatGpt(revision, name),
        "address",
      ),
    signInGitHub: (name, clientId) => (revision) =>
      whileWaiting(
        GITHUB_SIGN_IN_WAITING,
        "Cancel sign-in",
        () => settingsApi.signInGitHub(revision, name, clientId),
        "github_code",
      ),
    logInSourceControl: (name, kind, baseUrl, organization, username) => (revision) =>
      whileWaiting(
        SOURCE_CONTROL_LOG_IN_WAITING,
        "Cancel login",
        () => settingsApi.logInSourceControl(revision, name, kind, baseUrl, organization, username),
        "nothing",
        () => settingsApi.cancelSourceControlLogIn(),
      ),
    logInSourceControlAgain: (name) => (revision) =>
      whileWaiting(
        SOURCE_CONTROL_LOG_IN_WAITING,
        "Cancel login",
        () => settingsApi.logInSourceControlAgain(revision, name),
        "nothing",
        () => settingsApi.cancelSourceControlLogIn(),
      ),
    signOutChatGpt: (name) => async (revision) => {
      const result = await whileWaiting(SIGN_OUT_WAITING, "Cancel sign-out", () =>
        settingsApi.signOutChatGpt(revision, name),
      );
      if (!result.revoked) {
        replaceChildren(notice, SIGN_OUT_UNCONFIRMED);
        notice.hidden = false;
      }
      return result.overview;
    },
  };
  // A disabled fieldset disables every control inside it without touching their own state.
  const body = el("fieldset", { class: "settings-body" });
  // The one scroll container for every section.
  // Shown only while the window is scoped to one workspace (ADR-0071).
  const allSettings = button("All settings", () => submit(() => settingsApi.clearScope()));
  const scopeBar = el(
    "div",
    { class: "scope-bar" },
    el("span", { text: SCOPED_HELP }),
    allSettings,
  );
  scopeBar.hidden = true;
  const content = el(
    "div",
    { class: "settings-content" },
    storageBanner.element,
    scopeBar,
    problem,
    readProblem,
    notice,
    signInBar,
    body,
  );
  // The Updates page keeps its own state, read when it is shown (ADR-0162).
  const updatesPage = createUpdatesPage();
  // So does the Memories page (ADR-0169).
  const memoriesPage = createMemoriesPage();
  const nav = createNav({
    onSelect: (id) => select(id),
    onSelectWorkspace: (id) => {
      view.workspaceId = id;
      select("workspaces", true);
    },
    onToggleWorkspaces: () => {
      view.workspacesExpanded = !view.workspacesExpanded;
      draw();
    },
    onRefresh: () => void refresh(),
    onSetup: () => showStep("root"),
  });
  const navSplitter = createSplitter({
    label: "settings sections",
    section: nav.element,
    neighbour: content,
    placement: "after",
    vertical: NAV_WIDTH,
  });
  const windowElement = el(
    "main",
    { class: "settings-window" },
    nav.element,
    navSplitter.element,
    content,
  );
  let current: SettingsOverview | null = null;
  let working = false;
  /**
   * A read was asked for while another read or change ran. That one's answer may predate a scope
   * the main window set meanwhile, so one more read follows it.
   */
  let readAgain = false;
  /**
   * Whether the window has read an overview yet. The first one that says setup is not finished
   * opens the setup guide (ADR-0152); later reads never reopen it, so leaving it by the step list
   * or a scope from the main window is not undone by a refresh.
   */
  let setupDecided = false;
  /** While a folder repair runs, the shared-folder problem its button was offered with. */
  let repairing: string | null = null;

  function setWorking(value: boolean): void {
    working = value;
    body.disabled = value;
    nav.setDisabled(value);
    allSettings.disabled = value;
    storageBanner.setDisabled(value);
  }

  /** Ends the current read or change, then makes the read that was asked for meanwhile. */
  function finishWork(): void {
    setWorking(false);
    if (readAgain) {
      readAgain = false;
      void refresh();
    }
  }

  /** Shows a step of the setup guide, at its top, with its title focused for a keyboard user. */
  function showStep(step: SetupStep): void {
    view.setupStep = step;
    content.scrollTop = 0;
    draw();
    body.querySelector<HTMLElement>("h2.page-title")?.focus();
  }

  const setupHandlers: SetupHandlers = {
    go: showStep,
    // Finish and Skip setup record the same thing. The guide closes only once Rust has recorded
    // it, so a failure leaves the operator on the step they were on, with the error above it.
    finish: () =>
      submit(async () => {
        const overview = await settingsApi.finishSetup();
        view.setupStep = null;
        view.section = "workspaces";
        view.workspacePage = false;
        return overview;
      }),
  };

  function renderSection(id: SectionId, context: SectionContext): HTMLElement[] {
    switch (id) {
      case "connections":
        return renderConnections(context);
      case "chat":
        return renderChat(context);
      case "workspaces":
        return renderWorkspaces(context);
      case "toolchains":
        return renderToolchains(context);
      case "skills":
        return renderSkills(context);
      case "grants":
        return renderGrants(context);
      case "source_control":
        return renderSourceControl(context);
      case "updates":
        return [updatesPage.element];
      case "memories":
        return [memoriesPage.element];
      case "review_skills":
        return renderReviewSkills(context);
    }
  }

  function draw(): void {
    if (current === null) {
      return;
    }
    const context: SectionContext = {
      overview: current,
      view,
      submit,
      actions,
      rerender: draw,
      open: (section, workspaceId) => {
        if (workspaceId !== undefined) {
          view.workspaceId = workspaceId;
        }
        // A link inside the page is replaced by the page it opens, which has no control with its
        // id, so the new page's title takes the focus and a keyboard user keeps their place.
        const fromPage = body.contains(document.activeElement);
        select(section, workspaceId !== undefined);
        if (fromPage) {
          body.querySelector<HTMLElement>("h2.page-title")?.focus();
        }
      },
    };
    const scoped = scopedWorkspace(current) !== null;
    // A scope from the main window wins over the setup guide, which returns with All settings.
    const setupStep = scoped ? null : view.setupStep;
    // A scoped window shows one workspace and no section list; All settings restores both. The
    // setup guide has its own step list instead of the section list.
    nav.element.hidden = scoped || setupStep !== null;
    navSplitter.element.hidden = scoped || setupStep !== null;
    scopeBar.hidden = !scoped;
    windowElement.classList.toggle("scoped", scoped);
    windowElement.classList.toggle("setup", setupStep !== null);
    // Drawing replaces every control. A focused control with an id gets focus back on its
    // replacement, so a keyboard user keeps their place.
    const active = document.activeElement;
    const focusedId = active instanceof HTMLElement && body.contains(active) ? active.id : "";
    const unsent = takeUnsentKeys();
    replaceChildren(
      body,
      ...(setupStep !== null
        ? renderSetup(setupStep, context, setupHandlers)
        : renderSection(scoped ? "workspaces" : view.section, context)),
    );
    restoreUnsentKeys(unsent);
    // After the section, which settles the workspace shown when the chosen one is gone.
    nav.update({
      section: view.section,
      workspacePage: view.workspacePage,
      workspaceId: view.workspaceId,
      expanded: view.workspacesExpanded,
      workspaces: current.workspaces
        .filter((w) => !scoped || w.workspace_id === view.workspaceId)
        .map((w) => ({ id: w.workspace_id, label: w.folder_display })),
    });
    const replacement = focusedId === "" ? null : document.getElementById(focusedId);
    if (replacement !== null && body.contains(replacement)) {
      replacement.focus();
    }
  }

  /**
   * Takes every API key typed but not sent out of its field, by the field's id, which names the
   * form and its connection. The keys move from the old fields to the new ones and are never put
   * in view state. A key in a closed form is cleared and not carried.
   */
  function takeUnsentKeys(): Map<string, string> {
    const unsent = new Map<string, string>();
    for (const input of Array.from(
      body.querySelectorAll<HTMLInputElement>('input[type="password"]'),
    )) {
      const value = input.value;
      input.value = "";
      if (input.id !== "" && value !== "" && input.closest("details")?.open !== false) {
        unsent.set(input.id, value);
      }
    }
    return unsent;
  }

  // Closing a form drops the key typed into it, so nothing hidden keeps a key or brings it back.
  body.addEventListener(
    "toggle",
    (event) => {
      const disclosure = event.target;
      if (disclosure instanceof HTMLDetailsElement && !disclosure.open) {
        for (const input of Array.from(
          disclosure.querySelectorAll<HTMLInputElement>('input[type="password"]'),
        )) {
          input.value = "";
        }
      }
    },
    true,
  );

  /**
   * Puts each key back into the new field with the same id, opening its disclosure again. A key
   * whose form is gone (its connection removed or no longer hosted) is dropped.
   */
  function restoreUnsentKeys(unsent: Map<string, string>): void {
    for (const [id, value] of unsent) {
      const input = document.getElementById(id);
      if (
        !(input instanceof HTMLInputElement) ||
        input.type !== "password" ||
        !body.contains(input)
      ) {
        continue;
      }
      input.value = value;
      const disclosure = input.closest("details");
      if (disclosure !== null) {
        disclosure.open = true;
      }
    }
    unsent.clear();
  }

  function select(id: SectionId, workspacePage = false): void {
    if (id === "updates") {
      updatesPage.refresh();
    }
    if (id === "memories") {
      memoriesPage.refresh();
    }
    view.section = id;
    view.workspacePage = id === "workspaces" && workspacePage;
    // A new section starts at its heading, not at the last section's scroll offset.
    content.scrollTop = 0;
    draw();
  }

  /** Whether two overviews hold the same data. Both are plain IPC data in Rust's field order. */
  function sameOverview(next: SettingsOverview, shown: SettingsOverview | null): boolean {
    return shown !== null && JSON.stringify(next) === JSON.stringify(shown);
  }

  function show(overview: SettingsOverview): void {
    current = overview;
    if (!setupDecided) {
      setupDecided = true;
      if (!overview.setup_finished) {
        view.setupStep = "root";
      }
    }
    nav.setRevision(overview.revision);
    draw();
  }

  /**
   * Shows the outcome of a change: its error (perhaps credential cleanup instructions) or
   * "nothing changed". It stays until the operator starts another change, even when a read
   * queued meanwhile follows at once, as one does when a native dialog returns focus here.
   */
  function reportChange(reason: unknown): void {
    const error = toIpcError(reason);
    // Set only while a repair runs, so a failure of any other change never offers it.
    const offered = repairing;
    repairing = null;
    if (isStorageNotPrivate(error)) {
      offerRepair(`${error.message} (${error.code})`);
      return;
    }
    if (error.code === DATA_FOLDER_REPAIRED_CODE) {
      // The repair itself succeeded; only reading the settings again failed.
      replaceChildren(notice, FOLDER_REPAIRED);
      notice.hidden = false;
      replaceChildren(problem, `${error.message} (${error.code})`);
      problem.hidden = false;
      return;
    }
    if (offered !== null && REPAIR_RETRY_CODES.has(error.code)) {
      if (error.code === CANCELLED_CODE) {
        replaceChildren(notice, NOTHING_CHANGED);
        notice.hidden = false;
        offerRepair(offered);
      } else {
        offerRepair(offered, `${error.message} (${error.code})`);
      }
      return;
    }
    if (error.code === CANCELLED_CODE) {
      replaceChildren(notice, NOTHING_CHANGED);
      notice.hidden = false;
      return;
    }
    const readable = webHostMessage(error.code);
    replaceChildren(problem, `${readable ?? error.message} (${error.code})`);
    problem.hidden = false;
    if (readable !== null) {
      // The host list sits low in the workspace page; bring the reason into view.
      content.scrollTop = 0;
    }
  }

  /**
   * Shows the shared-folder problem in the red banner, with its repair button and the manual
   * steps, after `outcome` when a repair left the folder as it was. The button only asks Rust to
   * look; Rust lists the accounts and asks in a native dialog.
   */
  function offerRepair(shown: string, outcome?: string): void {
    storageProblem = shown;
    storageBanner.show(shown, outcome);
    // The banner leads the content; bring it into view even when the operator had scrolled down.
    content.scrollTop = 0;
  }

  /** The repair change. On success it says so, since the overview itself does not change. */
  function repairDataFolder(storageProblem: string): Change {
    return async () => {
      repairing = storageProblem;
      const overview = await settingsApi.repairDataFolder();
      repairing = null;
      replaceChildren(notice, `${FOLDER_REPAIRED} ${RETRY_AFTER_REPAIR}`);
      notice.hidden = false;
      return overview;
    };
  }

  /** Shows why the configuration could not be read. The next successful read hides it. */
  function reportRead(reason: unknown): void {
    const error = toIpcError(reason);
    replaceChildren(readProblem, `${error.message} (${error.code})`);
    readProblem.hidden = false;
  }

  function clearMessages(): void {
    storageBanner.hide();
    problem.hidden = true;
    readProblem.hidden = true;
    notice.hidden = true;
  }

  async function refresh(): Promise<void> {
    // The Updates page keeps its own state, read whenever the window reads again while it is shown,
    // such as on regaining focus, whether or not the overview changed.
    if (view.section === "updates") {
      updatesPage.refresh();
    }
    if (view.section === "memories") {
      memoriesPage.refresh();
    }
    if (working) {
      readAgain = true;
      return;
    }
    setWorking(true);
    try {
      const overview = await settingsApi.overview();
      // An unchanged overview is not drawn again: a redraw would rebuild every form and drop
      // what the operator typed but has not sent, such as an API key pasted from elsewhere
      // just before this window regained focus.
      if (!sameOverview(overview, current)) {
        show(overview);
      }
      readProblem.hidden = true;
    } catch (reason) {
      reportRead(reason);
    } finally {
      finishWork();
    }
  }

  /** Runs one change. After any failure the window reads the configuration again, so every
   *  control shows what is recorded rather than what was asked for. If that read fails too, it
   *  shows the last overview it read, which undoes a checkbox the operator just changed. */
  function submit(change: Change): void {
    if (working || current === null) {
      return;
    }
    const recorded = current;
    const revision = recorded.revision;
    setWorking(true);
    clearMessages();
    void (async () => {
      try {
        show(await change(revision));
      } catch (reason) {
        reportChange(reason);
        try {
          show(await settingsApi.overview());
        } catch (again) {
          show(recorded);
          reportRead(again);
        }
      } finally {
        finishWork();
      }
    })();
  }

  const onVisible = (): void => {
    if (document.visibilityState === "visible") {
      void refresh();
    }
  };
  document.addEventListener("visibilitychange", onVisible);
  // The window can already be visible when the main window scopes it, which fires no visibility
  // change; it gains focus, so it reads the scope then.
  window.addEventListener("focus", onVisible);

  replaceChildren(root, windowElement);
  void refresh();

  return {
    refresh,
    dispose() {
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("focus", onVisible);
      navSplitter.dispose();
    },
  };
}

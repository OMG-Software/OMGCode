import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { el } from "../src/dom";
import { api, setInvoker } from "../src/ipc/client";
import { settingsApi } from "../src/ipc/settings_client";
import type { UpdateView } from "../src/ipc/types";
import { type MainApp, startMain } from "../src/main/app";
import {
  createUpdateNotice,
  DISMISS_LABEL,
  DOWNLOAD_LABEL,
  INSTALL_YOURSELF,
  UPDATE_POLL_MS,
} from "../src/main/update_notice";
import { createMockBackend } from "../src/mock/backend";
import {
  CHECK_NOW_LABEL,
  createUpdatesPage,
  describeUpdate,
  UPDATE_SWITCH_LABEL,
} from "../src/settings/updates_section";
import {
  buttonByText,
  installFakeIpc,
  mainHandlers,
  mountRoot,
  rejection,
  settle,
  updateView,
} from "./helpers";

const RPM = "omgcode-2.0.0-fedora45-x86_64.rpm";
const ARCHIVE = "omgcode-2.0.0-ubuntu-x86_64.tar.gz";

function available(overrides: Partial<UpdateView> = {}): UpdateView {
  return updateView({
    enabled: true,
    state: "available",
    latest_version: "2.0.0",
    checked_at: "2026-12-15T09:00:00Z",
    packages: [
      { name: RPM, size: 31_457_280, recommended: true },
      { name: ARCHIVE, size: 29_360_128, recommended: false },
    ],
    ...overrides,
  });
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  setInvoker(null);
  vi.useRealTimers();
  document.body.replaceChildren();
});

describe("the update notice (ADR-0162)", () => {
  it("stays hidden unless a newer version is available and not dismissed", () => {
    const notice = createUpdateNotice();
    for (const view of [
      updateView(),
      updateView({ enabled: true, state: "not_checked" }),
      updateView({ enabled: true, state: "up_to_date", latest_version: "1.2.3" }),
      updateView({
        enabled: true,
        state: "failed",
        error: { code: "update_status", message: "GitHub answered with HTTP status 503" },
      }),
      available({ dismissed: true }),
      available({ packages: [] }),
    ]) {
      notice.show(view);
      expect(notice.element.hidden).toBe(true);
    }
  });

  it("names the version and chooses the recommended package", () => {
    const notice = createUpdateNotice();
    notice.show(available());
    expect(notice.element.hidden).toBe(false);
    expect(notice.element.textContent).toContain("OMGCode 2.0.0 is available. You have 1.2.3.");
    const select = notice.element.querySelector("select");
    expect(select?.value).toBe(RPM);
    expect(select?.options[0]?.textContent).toContain("recommended");
  });

  it("downloads the chosen package by name only and says the operator installs it", async () => {
    const ipc = installFakeIpc({
      update_download: (args) => ({
        file_name: args.name,
        sha256: "a".repeat(64),
        bytes: 1,
      }),
    });
    const notice = createUpdateNotice();
    document.body.append(notice.element);
    notice.show(available());
    const select = notice.element.querySelector("select");
    if (select === null) {
      throw new Error("no package list");
    }
    select.value = ARCHIVE;
    buttonByText(notice.element, DOWNLOAD_LABEL).click();
    await settle();
    expect(ipc.callsTo("update_download").map((call) => call.args)).toEqual([{ name: ARCHIVE }]);
    expect(notice.element.textContent).toContain(`Saved ${ARCHIVE}`);
    expect(notice.element.textContent).toContain(INSTALL_YOURSELF);
    // A poll for the same version keeps the message.
    notice.show(available());
    expect(notice.element.textContent).toContain(`Saved ${ARCHIVE}`);
    // The rolling release replaced with the same version and other packages draws them.
    const replaced = "omgcode-2.0.0-fedora45-x86_64.tar.gz";
    notice.show(available({ packages: [{ name: replaced, size: 1_048_576, recommended: true }] }));
    expect(notice.element.textContent).not.toContain(`Saved ${ARCHIVE}`);
    expect(notice.element.textContent).toContain(replaced);
    expect(notice.element.querySelector("select")).toBeNull();
  });

  it("reports a closed dialog and a failed download", async () => {
    let code = "cancelled";
    installFakeIpc({
      update_download: () => rejection(code, "the download does not match its SHA-256"),
    });
    const notice = createUpdateNotice();
    notice.show(available());
    buttonByText(notice.element, DOWNLOAD_LABEL).click();
    await settle();
    expect(notice.element.textContent).toContain("Nothing was saved.");
    code = "update_checksum_mismatch";
    buttonByText(notice.element, DOWNLOAD_LABEL).click();
    await settle();
    expect(notice.element.textContent).toContain(
      "The download failed: the download does not match its SHA-256 (update_checksum_mismatch)",
    );
  });

  it("retries the package the operator chose after a failed download", async () => {
    const ipc = installFakeIpc({
      update_download: () => rejection("update_unreachable", "GitHub could not be reached"),
    });
    const notice = createUpdateNotice();
    notice.show(available());
    const select = notice.element.querySelector("select");
    if (select === null) {
      throw new Error("no package list");
    }
    select.value = ARCHIVE;
    select.dispatchEvent(new Event("change"));
    buttonByText(notice.element, DOWNLOAD_LABEL).click();
    await settle();
    expect(notice.element.textContent).toContain("The download failed");
    expect(notice.element.querySelector("select")?.value).toBe(ARCHIVE);
    buttonByText(notice.element, DOWNLOAD_LABEL).click();
    await settle();
    expect(ipc.callsTo("update_download").map((call) => call.args)).toEqual([
      { name: ARCHIVE },
      { name: ARCHIVE },
    ]);
    // A new release that does not list it chooses the recommended package again.
    notice.show(
      available({
        latest_version: "3.0.0",
        packages: [{ name: "omgcode-3.0.0-fedora45-x86_64.rpm", size: 1, recommended: true }],
      }),
    );
    notice.show(available({ latest_version: "3.0.1" }));
    expect(notice.element.querySelector("select")?.value).toBe(RPM);
  });

  it("drops a poll that overlapped a dismissal", async () => {
    let answer: (view: UpdateView) => void = () => undefined;
    installFakeIpc({
      update_check: () =>
        new Promise<UpdateView>((resolve) => {
          answer = resolve;
        }),
      update_dismiss: () => available({ dismissed: true }),
    });
    const notice = createUpdateNotice();
    notice.show(available());
    const polled = notice.poll();
    buttonByText(notice.element, DISMISS_LABEL).click();
    await settle();
    expect(notice.element.hidden).toBe(true);
    // The poll was answered from before the dismissal; it does not bring the notice back.
    answer(available());
    await polled;
    expect(notice.element.hidden).toBe(true);
  });

  it("drops a poll that started while a dismissal was pending", async () => {
    let answerCheck: (view: UpdateView) => void = () => undefined;
    let answerDismiss: (view: UpdateView) => void = () => undefined;
    installFakeIpc({
      update_check: () =>
        new Promise<UpdateView>((resolve) => {
          answerCheck = resolve;
        }),
      update_dismiss: () =>
        new Promise<UpdateView>((resolve) => {
          answerDismiss = resolve;
        }),
    });
    const notice = createUpdateNotice();
    notice.show(available());
    buttonByText(notice.element, DISMISS_LABEL).click();
    await settle();
    // The poll starts while the dismissal is still pending and reads the state before it.
    const polled = notice.poll();
    answerDismiss(available({ dismissed: true }));
    await settle();
    expect(notice.element.hidden).toBe(true);
    answerCheck(available());
    await polled;
    expect(notice.element.hidden).toBe(true);
  });

  it("shows a poll that started after a dismissal ended", async () => {
    installFakeIpc({
      update_check: () => available({ latest_version: "3.0.0" }),
      update_dismiss: () => available({ dismissed: true }),
    });
    const notice = createUpdateNotice();
    notice.show(available());
    buttonByText(notice.element, DISMISS_LABEL).click();
    await settle();
    expect(notice.element.hidden).toBe(true);
    await notice.poll();
    expect(notice.element.hidden).toBe(false);
    expect(notice.element.textContent).toContain("OMGCode 3.0.0 is available.");
  });

  it("applies a result that arrived during a download when it ends", async () => {
    let finish: () => void = () => undefined;
    installFakeIpc({
      update_download: (args) =>
        new Promise((resolve) => {
          finish = () => resolve({ file_name: args.name, sha256: "a".repeat(64), bytes: 1 });
        }),
    });
    const notice = createUpdateNotice();
    notice.show(available());
    buttonByText(notice.element, DOWNLOAD_LABEL).click();
    await settle();
    // The check was turned off while the download ran.
    notice.show(updateView());
    expect(notice.element.hidden).toBe(false);
    finish();
    await settle();
    expect(notice.element.hidden).toBe(true);
  });

  it("dismisses the version it shows", async () => {
    const ipc = installFakeIpc({
      update_dismiss: () => available({ dismissed: true }),
    });
    const notice = createUpdateNotice();
    notice.show(available());
    buttonByText(notice.element, DISMISS_LABEL).click();
    await settle();
    expect(ipc.callsTo("update_dismiss").map((call) => call.args)).toEqual([{ version: "2.0.0" }]);
    expect(notice.element.hidden).toBe(true);
  });
});

describe("the main window (ADR-0162)", () => {
  let app: MainApp | null = null;

  afterEach(() => {
    app?.dispose();
    app = null;
  });

  it("shows the version after the title and polls the update check", async () => {
    let view = updateView();
    const ipc = installFakeIpc(mainHandlers({ update_check: () => view }));
    const root = mountRoot();
    app = startMain(root);
    await settle();
    const version = root.querySelector(".brand-title .brand-version");
    expect(version?.textContent).toBe("1.2.3");
    expect(root.querySelector(".brand-title")?.textContent).toContain("OMGCode 1.2.3");
    expect(ipc.callsTo("update_check")).toHaveLength(1);
    const notice = root.querySelector<HTMLElement>(".update-notice");
    expect(notice?.hidden).toBe(true);
    view = available();
    await settle(UPDATE_POLL_MS);
    expect(ipc.callsTo("update_check")).toHaveLength(2);
    expect(notice?.hidden).toBe(false);
  });

  it("leaves the version out when app_info fails", async () => {
    installFakeIpc(mainHandlers({ app_info: () => rejection("internal", "no") }));
    const root = mountRoot();
    app = startMain(root);
    await settle();
    const version = root.querySelector<HTMLElement>(".brand-version");
    expect(version?.hidden).toBe(true);
    expect(version?.textContent).toBe("");
  });
});

describe("the Updates settings page (ADR-0162)", () => {
  it("describes each state", () => {
    expect(describeUpdate(updateView())).toBe("The check is off.");
    expect(describeUpdate(updateView({ enabled: true, state: "not_checked" }))).toBe(
      "Not checked yet.",
    );
    expect(
      describeUpdate(updateView({ enabled: true, state: "up_to_date", latest_version: "1.2.3" })),
    ).toBe("OMGCode 1.2.3 is the newest version.");
    expect(describeUpdate(available())).toContain("Download it from the notice");
    expect(describeUpdate(available({ dismissed: true }))).toContain("Check now shows it again");
    expect(describeUpdate(available({ packages: [], dismissed: true }))).toBe(
      "OMGCode 2.0.0 is available, but it has no package for this system.",
    );
    expect(
      describeUpdate(
        updateView({
          enabled: true,
          state: "failed",
          error: { code: "update_unreachable", message: "GitHub could not be reached" },
        }),
      ),
    ).toBe("The last check failed: GitHub could not be reached (update_unreachable)");
  });

  it("is off until the switch is turned on, and Check now asks Rust", async () => {
    let view = updateView();
    const ipc = installFakeIpc({
      settings_updates: () => view,
      settings_set_update_check: (args) => {
        view = updateView({
          enabled: args.enabled === true,
          state: args.enabled === true ? "not_checked" : "off",
        });
        return view;
      },
      settings_check_for_updates: () => available(),
    });
    const page = createUpdatesPage();
    document.body.append(page.element);
    page.refresh();
    await settle();
    const toggle = page.element.querySelector<HTMLInputElement>(
      `input[aria-label="${UPDATE_SWITCH_LABEL}"]`,
    );
    expect(toggle?.checked).toBe(false);
    expect(buttonByText(page.element, CHECK_NOW_LABEL).disabled).toBe(true);
    if (toggle === null) {
      throw new Error("no switch");
    }
    toggle.checked = true;
    toggle.dispatchEvent(new Event("change"));
    await settle();
    expect(ipc.callsTo("settings_set_update_check").map((call) => call.args)).toEqual([
      { enabled: true },
    ]);
    const checkNow = buttonByText(page.element, CHECK_NOW_LABEL);
    expect(checkNow.disabled).toBe(false);
    checkNow.click();
    await settle();
    expect(ipc.callsTo("settings_check_for_updates")).toHaveLength(1);
    expect(page.element.querySelector('[role="status"]')?.textContent).toContain(
      "OMGCode 2.0.0 is available.",
    );
    expect(page.element.textContent).toContain("1.2.3");
    // The controls are kept, so the button the operator pressed keeps the focus.
    expect(buttonByText(page.element, CHECK_NOW_LABEL)).toBe(checkNow);
    checkNow.focus();
    checkNow.click();
    await settle();
    expect(document.activeElement).toBe(checkNow);
  });

  /** An Updates page whose Check now and switch requests wait until `answer` is called. */
  async function pendingPage(): Promise<{
    page: ReturnType<typeof createUpdatesPage>;
    checkNow: HTMLButtonElement;
    toggle: HTMLInputElement;
    answer: () => void;
    answered: () => boolean;
    ipc: ReturnType<typeof installFakeIpc>;
  }> {
    let pending: (() => void) | null = null;
    let done = false;
    const wait = (view: UpdateView): Promise<UpdateView> =>
      new Promise<UpdateView>((resolve) => {
        pending = () => {
          done = true;
          resolve(view);
        };
      });
    const ipc = installFakeIpc({
      settings_updates: () => updateView({ enabled: true, state: "not_checked" }),
      settings_check_for_updates: () => wait(available()),
      settings_set_update_check: (args) =>
        wait(updateView({ enabled: args.enabled === true, state: "not_checked" })),
    });
    const page = createUpdatesPage();
    document.body.append(page.element);
    page.refresh();
    await settle();
    const toggle = page.element.querySelector<HTMLInputElement>(
      `input[aria-label="${UPDATE_SWITCH_LABEL}"]`,
    );
    if (toggle === null) {
      throw new Error("no switch");
    }
    return {
      page,
      checkNow: buttonByText(page.element, CHECK_NOW_LABEL),
      toggle,
      answer: () => {
        if (pending === null) {
          throw new Error("no request is waiting");
        }
        pending();
      },
      answered: () => done,
      ipc,
    };
  }

  it("keeps the switch focused and inert while its change runs", async () => {
    const { checkNow, toggle, answer, answered, ipc } = await pendingPage();
    toggle.focus();
    toggle.click();
    // The request reaches Rust before it is answered.
    await settle();
    expect(answered()).toBe(false);
    // Neither control is disabled, so neither loses focus, but both say they are unavailable
    // and ignore activation until the answer.
    expect(toggle.disabled).toBe(false);
    expect(document.activeElement).toBe(toggle);
    expect(toggle.getAttribute("aria-disabled")).toBe("true");
    expect(checkNow.getAttribute("aria-disabled")).toBe("true");
    const shown = toggle.checked;
    toggle.click();
    expect(toggle.checked).toBe(shown);
    checkNow.click();
    await settle();
    expect(ipc.callsTo("settings_set_update_check")).toHaveLength(1);
    expect(ipc.callsTo("settings_check_for_updates")).toHaveLength(0);
    answer();
    await settle();
    expect(answered()).toBe(true);
    expect(document.activeElement).toBe(toggle);
  });

  it("leaves focus where the operator moved it during a check", async () => {
    const { checkNow, answer, answered } = await pendingPage();
    const elsewhere = el("button", { text: "Elsewhere" });
    document.body.append(elsewhere);
    checkNow.focus();
    checkNow.click();
    elsewhere.focus();
    // The request reaches Rust before it is answered.
    await settle();
    expect(answered()).toBe(false);
    answer();
    await settle();
    expect(answered()).toBe(true);
    expect(document.activeElement).toBe(elsewhere);
  });

  it("leaves the body focused when the operator clicks away during a check", async () => {
    const { checkNow, answer, answered } = await pendingPage();
    checkNow.focus();
    checkNow.click();
    // A click on something that takes no focus leaves the body active.
    checkNow.blur();
    // The request reaches Rust before it is answered.
    await settle();
    expect(answered()).toBe(false);
    answer();
    await settle();
    expect(answered()).toBe(true);
    expect(document.activeElement).toBe(document.body);
  });

  it("shows a refused change", async () => {
    installFakeIpc({
      settings_updates: () => updateView({ enabled: true, state: "not_checked" }),
      settings_check_for_updates: () => rejection("busy", "The data is in use."),
    });
    const page = createUpdatesPage();
    page.refresh();
    await settle();
    buttonByText(page.element, CHECK_NOW_LABEL).click();
    await settle();
    expect(page.element.querySelector('[role="alert"]')?.textContent).toBe(
      "The data is in use. (busy)",
    );
  });
});

describe("the mock backend's update check", () => {
  it("is off until turned on and then offers a newer version", async () => {
    const backend = createMockBackend();
    setInvoker(backend.invoke);
    expect((await api.updateCheck()).state).toBe("off");
    await settingsApi.setUpdateCheck(true);
    const view = await api.updateCheck();
    expect(view.state).toBe("available");
    const saved = await api.updateDownload(view.packages[0]?.name ?? "");
    expect(saved.file_name).toBe(view.packages[0]?.name);
  });
});

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { neutralise } from "../src/dom";
import { setInvoker } from "../src/ipc/client";
import type { ReviewHostView, SettingsOverview } from "../src/ipc/types";
import { createMockBackend } from "../src/mock/backend";
import { HOSTILE } from "../src/mock/fixtures";
import { type SettingsApp, startSettings } from "../src/settings/app";
import {
  ADD_REVIEW_HOST_LABEL,
  kindInfo,
  REVIEW_HOST_KINDS,
  SCOPES_NOTE,
  TOKEN_STEPS_NOTE,
  UNREADABLE_NOTE,
} from "../src/settings/review_hosts_section";
import {
  buttonByLabel,
  buttonByText,
  chatDefaultsView,
  choose,
  type FakeIpc,
  installFakeIpc,
  mountRoot,
  rejection,
  settle,
} from "./helpers";

/** A made-up token. It is never sent anywhere. */
const TOKEN = "rh_tok_0123456789abcdefABCDEF";
const NEXT_TOKEN = "rh_tok_next_9876543210zyxwvu";

function host(overrides: Partial<ReviewHostView> = {}): ReviewHostView {
  return {
    name: "work",
    kind: "github",
    kind_label: "GitHub",
    base_url: null,
    organization: null,
    rest_origin: "https://api.github.com",
    token_readable: true,
    sign_in: null,
    ...overrides,
  };
}

function overview(
  review_hosts: ReviewHostView[],
  overrides: Partial<SettingsOverview> = {},
): SettingsOverview {
  return {
    revision: 5,
    development_root: "/home/dev",
    workspaces: [],
    connection: {
      endpoint: "http://127.0.0.1:1234/v1",
      source: "active",
      profile: null,
      kind: null,
      selectable: true,
    },
    provider_profiles: [],
    toolchain_profiles: [],
    profile_platform: "linux",
    package_profiles: [],
    container_grants: [],
    container_grants_supported: true,
    skills: [],
    review_hosts,
    chat: chatDefaultsView(),
    git_identity: null,
    scope: null,
    ...overrides,
  };
}

let app: SettingsApp | null = null;
let root: HTMLElement;
let ipc: FakeIpc;

async function start(
  reply: () => unknown,
  more: Record<string, (args: Record<string, unknown>) => unknown> = {},
): Promise<void> {
  ipc = installFakeIpc({ settings_overview: reply, ...more });
  root = mountRoot();
  app = startSettings(root);
  await settle();
  goToHosts();
}

function goToHosts(): void {
  const entry = Array.from(root.querySelectorAll<HTMLButtonElement>(".nav-item")).find(
    (item) => item.textContent === "Review hosts",
  );
  if (entry === undefined) {
    throw new Error("No Review hosts entry");
  }
  entry.click();
}

function field(label: string): HTMLInputElement {
  const found = root.querySelector(`input[aria-label="${label}"]`);
  if (!(found instanceof HTMLInputElement)) {
    throw new Error(`No field ${label}`);
  }
  return found;
}

function kindSelect(): HTMLSelectElement {
  const found = root.querySelector("select#new-review-host-kind");
  if (!(found instanceof HTMLSelectElement)) {
    throw new Error("No kind select");
  }
  return found;
}

/** Whether `text` is anywhere in the page: its markup (attributes included) or a field's value. */
function pageHolds(text: string): boolean {
  if (root.innerHTML.includes(text) || (root.textContent ?? "").includes(text)) {
    return true;
  }
  return Array.from(root.querySelectorAll("input, textarea")).some(
    (control) =>
      (control instanceof HTMLInputElement || control instanceof HTMLTextAreaElement) &&
      control.value.includes(text),
  );
}

function openForm(): void {
  buttonByText(root, ADD_REVIEW_HOST_LABEL).click();
}

/** The button whose whole text is `label`: the form's "Add host", not the header's "Add host…". */
function exactButton(scope: ParentNode, label: string): HTMLButtonElement {
  const found = Array.from(scope.querySelectorAll("button")).find(
    (candidate) => candidate.textContent === label,
  );
  if (found === undefined) {
    throw new Error(`No button with the text "${label}"`);
  }
  return found;
}

/** Types as the operator does: the value changes and the field says so. */
function typeInto(input: HTMLInputElement, value: string): void {
  input.value = value;
  input.dispatchEvent(new Event("input"));
}

function cardOf(name: string): HTMLElement {
  const found = Array.from(root.querySelectorAll<HTMLElement>("section.block")).find(
    (section) => section.querySelector("h3")?.textContent === name,
  );
  if (found === undefined) {
    throw new Error(`No card ${name}`);
  }
  return found;
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  app?.dispose();
  app = null;
  setInvoker(null);
  vi.useRealTimers();
});

describe("the Review hosts page (ADR-0143)", () => {
  it("sits in the Reviews group before Review skills and says no host is recorded", async () => {
    await start(() => overview([]));
    const items = Array.from(root.querySelectorAll(".nav-item")).map((item) => item.textContent);
    expect(items.slice(-2)).toEqual(["Review hosts", "Review skills"]);
    expect(root.querySelector("h2")?.textContent).toBe("Review hosts");
    expect(root.textContent).toContain("No review host is recorded.");
    // The form is closed until the header button opens it.
    expect(root.querySelector("#new-review-host-name")).toBeNull();
  });

  it("does not promise that removing a host always deletes its reviews' folders", async () => {
    await start(() => overview([]));
    const help = root.textContent ?? "";
    expect(help).toContain("Removing a host closes its reviews.");
    expect(help).toContain("a folder that is left is reported");
    expect(help).not.toContain("deletes their folders");
  });

  it("shows one card per host: kind, REST address, base URL, organization, and token state", async () => {
    await start(() =>
      overview([
        host(),
        host({
          name: "ghe",
          kind: "github_enterprise",
          kind_label: "GitHub Enterprise Server",
          base_url: "https://ghe.example.com/prefix",
          rest_origin: "https://ghe.example.com",
        }),
        host({
          name: "azure",
          kind: "azure_devops",
          kind_label: "Azure DevOps Services",
          organization: "acme",
          rest_origin: "https://dev.azure.com",
          token_readable: false,
        }),
      ]),
    );
    const facts = (name: string): string[] =>
      Array.from(cardOf(name).querySelectorAll("dt, dd")).map((node) => node.textContent ?? "");
    expect(facts("work")).toEqual([
      "Kind",
      "GitHub",
      "REST address",
      "https://api.github.com",
      "Token",
      "Stored and readable",
    ]);
    expect(facts("ghe")).toContain("https://ghe.example.com/prefix");
    expect(facts("ghe")).toContain("https://ghe.example.com");
    expect(facts("azure")).toContain("acme");
    // A token that cannot be read says so, and only that host does.
    expect(cardOf("azure").textContent).toContain(UNREADABLE_NOTE);
    expect(cardOf("work").textContent).not.toContain(UNREADABLE_NOTE);
    expect(facts("azure")).toContain("Cannot be read");
  });

  it("shows the scopes each kind recommends behind its information button", async () => {
    await start(() =>
      overview([host(), host({ name: "gl", kind: "gitlab", kind_label: "GitLab" })]),
    );
    const info = buttonByLabel(cardOf("work"), "About Recommended token scopes");
    const note = cardOf("work").querySelector<HTMLElement>(".perm-help");
    expect(info.getAttribute("aria-expanded")).toBe("false");
    expect(note?.hidden).toBe(true);
    info.click();
    expect(info.getAttribute("aria-expanded")).toBe("true");
    expect(note?.hidden).toBe(false);
    expect(note?.textContent).toContain("Pull requests: read; Contents: read");
    expect(note?.textContent).toContain("Pull requests: write");
    expect(note?.textContent).toContain(SCOPES_NOTE);
    expect(cardOf("gl").querySelector(".perm-help")?.textContent).toContain("read_api");
  });

  it("renders host text as text, with bidirectional controls made visible", async () => {
    const hostile = host({
      name: HOSTILE.img,
      kind: "gitlab_self_managed",
      kind_label: HOSTILE.script,
      base_url: HOSTILE.rtl,
      rest_origin: HOSTILE.link,
    });
    await start(() => overview([hostile]));
    expect(root.querySelector("img, script, b")).toBeNull();
    expect(root.querySelector("[onerror]")).toBeNull();
    const text = root.textContent ?? "";
    expect(text).toContain(HOSTILE.img);
    expect(text).toContain(HOSTILE.link);
    expect(text).not.toContain(HOSTILE.rtl);
    expect(text).toContain(neutralise(HOSTILE.rtl));
    const remove = Array.from(root.querySelectorAll("button")).find((b) =>
      b.getAttribute("aria-label")?.startsWith("Remove "),
    );
    expect(remove?.getAttribute("aria-label")).toBe(neutralise(`Remove ${HOSTILE.img}`));
  });
});

describe("adding a review host", () => {
  it("opens from the header, lists the eight kinds, and shows the fields the kind takes", async () => {
    await start(() => overview([]));
    openForm();
    expect(Array.from(kindSelect().options).map((option) => option.value)).toEqual([
      ...REVIEW_HOST_KINDS,
    ]);
    expect(REVIEW_HOST_KINDS).toHaveLength(8);
    const hidden = (id: string): boolean =>
      Boolean(root.querySelector<HTMLElement>(`#${id}`)?.closest<HTMLElement>(".field")?.hidden);
    // GitHub takes neither a base URL nor an organization.
    expect(hidden("new-review-host-base-url")).toBe(true);
    expect(hidden("new-review-host-organization")).toBe(true);
    choose(kindSelect(), "github_enterprise");
    expect(hidden("new-review-host-base-url")).toBe(false);
    expect(hidden("new-review-host-organization")).toBe(true);
    expect(field("New review host base URL").placeholder).toBe("https://ghe.example.com");
    choose(kindSelect(), "azure_devops");
    expect(hidden("new-review-host-base-url")).toBe(true);
    expect(hidden("new-review-host-organization")).toBe(false);
    // The token is a write-only password field that never autofills.
    const token = field("Token");
    expect(token.type).toBe("password");
    expect(token.getAttribute("autocomplete")).toBe("off");
  });

  it("sends the kind's own fields and the token once, and empties the field before the answer", async () => {
    let answer: (value: SettingsOverview) => void = () => undefined;
    await start(() => overview([]), {
      settings_add_review_host: () =>
        new Promise<SettingsOverview>((resolve) => {
          answer = resolve;
        }),
    });
    openForm();
    choose(kindSelect(), "github_enterprise");
    typeInto(field("New review host name"), " ghe ");
    typeInto(field("New review host base URL"), " https://ghe.example.com ");
    // A value typed into a field the kind does not take is not sent.
    typeInto(field("New review host organization"), "ignored");
    field("Token").value = TOKEN;
    exactButton(root, "Add host").click();
    // The token is out of the field the moment the button is pressed, before any answer.
    expect(field("Token").value).toBe("");
    expect(pageHolds(TOKEN)).toBe(false);
    await settle();
    expect(ipc.callsTo("settings_add_review_host").map((call) => call.args)).toEqual([
      {
        revision: 5,
        name: "ghe",
        kind: "github_enterprise",
        base_url: "https://ghe.example.com",
        organization: null,
        token: TOKEN,
      },
    ]);
    answer(
      overview(
        [host({ name: "ghe", kind: "github_enterprise", rest_origin: "https://ghe.example.com" })],
        { revision: 6 },
      ),
    );
    await settle();
    expect(root.textContent).toContain("Revision 6");
    expect(pageHolds(TOKEN)).toBe(false);
    // A recorded host closes the form and resets the draft.
    expect(root.querySelector("#new-review-host-name")).toBeNull();
    expect(cardOf("ghe").textContent).toContain("https://ghe.example.com");
    openForm();
    expect(field("New review host name").value).toBe("");
    expect(kindSelect().value).toBe("github");
  });

  it("sends the organization for Azure DevOps Services and nothing else", async () => {
    await start(() => overview([]), { settings_add_review_host: () => overview([]) });
    openForm();
    choose(kindSelect(), "azure_devops");
    typeInto(field("New review host name"), "azure");
    typeInto(field("New review host organization"), "acme");
    typeInto(field("New review host base URL"), "https://ignored.example.com");
    field("Token").value = TOKEN;
    exactButton(root, "Add host").click();
    await settle();
    const [call] = ipc.callsTo("settings_add_review_host");
    expect(call?.args).toMatchObject({
      kind: "azure_devops",
      base_url: null,
      organization: "acme",
    });
  });

  it("keeps the form and what was typed, but never the token, when the core refuses", async () => {
    await start(() => overview([]), {
      settings_add_review_host: () =>
        rejection("control", "review host refused: the base URL must not end with a slash"),
    });
    openForm();
    choose(kindSelect(), "gitlab_self_managed");
    typeInto(field("New review host name"), "lab");
    typeInto(field("New review host base URL"), "https://gitlab.example.com/");
    field("Token").value = TOKEN;
    exactButton(root, "Add host").click();
    await settle();
    expect(root.textContent).toContain("the base URL must not end with a slash");
    expect(pageHolds(TOKEN)).toBe(false);
    expect(field("Token").value).toBe("");
    // The form is still open with the typed name, kind, and address.
    expect(kindSelect().value).toBe("gitlab_self_managed");
    expect(field("New review host name").value).toBe("lab");
    expect(field("New review host base URL").value).toBe("https://gitlab.example.com/");
  });

  it("cancels without sending, and drops a typed token", async () => {
    await start(() => overview([]));
    openForm();
    typeInto(field("New review host name"), "work");
    field("Token").value = TOKEN;
    buttonByText(root, "Cancel").click();
    expect(root.querySelector("#new-review-host-name")).toBeNull();
    expect(ipc.callsTo("settings_add_review_host")).toEqual([]);
    expect(pageHolds(TOKEN)).toBe(false);
    // The name stays for the next open; the token does not.
    openForm();
    expect(field("New review host name").value).toBe("work");
    expect(field("Token").value).toBe("");
  });

  it("explains the scopes of the chosen kind in the form", async () => {
    await start(() => overview([]));
    openForm();
    const form = (): string => root.querySelector("section.block .form")?.textContent ?? "";
    choose(kindSelect(), "bitbucket_cloud");
    buttonByLabel(root, "About Recommended token scopes").click();
    expect(form()).toContain("read:pullrequest:bitbucket");
    choose(kindSelect(), "bitbucket_data_center");
    expect(form()).toContain("HTTP access token");
  });

  it("shows how to create a token on the chosen kind's host, and changes with the kind (ADR-0146)", async () => {
    await start(() => overview([]));
    openForm();
    const steps = (): HTMLElement => {
      const found = root.querySelector("section.block .form .token-steps");
      if (!(found instanceof HTMLElement)) {
        throw new Error("No token steps");
      }
      return found;
    };
    // GitHub is the first kind, so its steps show before any choice.
    expect(steps().textContent).toContain("How to create a GitHub token");
    // The owner may be the operator's own account or an organization.
    expect(steps().textContent).toContain("your own account for a personal repository");
    expect(steps().textContent).toContain("the organization for an organization's repository");
    expect(steps().textContent).toContain("If the owner is an organization that requires approval");
    // An outside collaborator cannot use a fine-grained token for the organization's repository.
    expect(steps().textContent).toContain("An outside collaborator");
    expect(steps().textContent).toContain("Generate new token (classic) with the repo scope");
    expect(steps().textContent).toContain("answers 404, not 401");
    expect(steps().textContent).toContain(TOKEN_STEPS_NOTE);
    // Every step is plain text: nothing in the list is a link.
    expect(steps().querySelector("a")).toBeNull();
    for (const kind of REVIEW_HOST_KINDS) {
      choose(kindSelect(), kind);
      expect(steps().querySelectorAll("li").length).toBe(kindInfo(kind).steps.length);
      expect(kindInfo(kind).steps.length).toBeGreaterThanOrEqual(4);
      expect(steps().textContent).toContain(`How to create a ${kindInfo(kind).label} token`);
    }
    choose(kindSelect(), "gitlab");
    expect(steps().textContent).toContain("gitlab.com/-/user_settings/personal_access_tokens");
    expect(steps().textContent).toContain("read_api");
    choose(kindSelect(), "azure_devops");
    expect(steps().textContent).toContain("not All accessible organizations");
  });
});

describe("a recorded review host", () => {
  it("sets a new token from the card, once, and clears the field either way", async () => {
    let refuse = false;
    await start(() => overview([host()]), {
      settings_set_review_host_token: () =>
        refuse
          ? rejection("control", "review host refused: a review host token must not be empty")
          : overview([host()], { revision: 6 }),
    });
    const input = cardOf("work").querySelector<HTMLInputElement>("input[type=password]");
    if (input === null) {
      throw new Error("No token field");
    }
    expect(input.getAttribute("autocomplete")).toBe("off");
    input.value = TOKEN;
    buttonByText(cardOf("work"), "Save token").click();
    expect(input.value).toBe("");
    await settle();
    expect(ipc.callsTo("settings_set_review_host_token").map((call) => call.args)).toEqual([
      { revision: 5, name: "work", token: TOKEN },
    ]);
    expect(pageHolds(TOKEN)).toBe(false);
    expect(root.textContent).toContain("Revision 6");

    refuse = true;
    const again = cardOf("work").querySelector<HTMLInputElement>("input[type=password]");
    if (again === null) {
      throw new Error("No token field");
    }
    again.value = NEXT_TOKEN;
    buttonByText(cardOf("work"), "Save token").click();
    expect(again.value).toBe("");
    await settle();
    expect(root.textContent).toContain("a review host token must not be empty");
    expect(pageHolds(NEXT_TOKEN)).toBe(false);
    expect(ipc.callsTo("settings_set_review_host_token")).toHaveLength(2);
  });

  it("removes by name and shows the host gone", async () => {
    await start(() => overview([host(), host({ name: "other", kind: "gitlab" })]), {
      settings_remove_review_host: () =>
        overview([host({ name: "other", kind: "gitlab" })], { revision: 6 }),
    });
    buttonByLabel(cardOf("work"), "Remove work").click();
    await settle();
    expect(ipc.callsTo("settings_remove_review_host").map((call) => call.args)).toEqual([
      { revision: 5, name: "work" },
    ]);
    expect(root.textContent).toContain("Revision 6");
    expect(Array.from(root.querySelectorAll("section.block h3")).map((h) => h.textContent)).toEqual(
      ["Sign in with GitHub", "other"],
    );
  });

  /** Types a token into the open "Set token…" field of a card, as the operator does. */
  function typeCardToken(name: string, value: string): void {
    const disclosure = cardOf(name).querySelector<HTMLDetailsElement>("details");
    const input = cardOf(name).querySelector<HTMLInputElement>("input[type=password]");
    if (disclosure === null || input === null) {
      throw new Error(`No token field on ${name}`);
    }
    disclosure.open = true;
    input.value = value;
  }

  function cardTokenValue(name: string): string {
    return cardOf(name).querySelector<HTMLInputElement>("input[type=password]")?.value ?? "<none>";
  }

  it("keeps an unsent token on the same host across a redraw", async () => {
    await start(() => overview([host(), host({ name: "other", kind: "gitlab" })]), {
      settings_remove_review_host: () => overview([host()], { revision: 6 }),
    });
    typeCardToken("work", TOKEN);
    buttonByLabel(cardOf("other"), "Remove other").click();
    await settle();
    expect(root.textContent).toContain("Revision 6");
    expect(cardTokenValue("work")).toBe(TOKEN);
  });

  it("never moves an unsent token to a host of the same name at another address", async () => {
    // The CLI removed `work` and added another `work` that names a different server.
    const replacement = host({
      kind: "gitlab_self_managed",
      kind_label: "GitLab (self-managed)",
      base_url: "https://git.example.org",
      rest_origin: "https://git.example.org",
    });
    await start(() => overview([host(), host({ name: "other", kind: "gitlab" })]), {
      settings_remove_review_host: () => overview([replacement], { revision: 6 }),
    });
    typeCardToken("work", TOKEN);
    buttonByLabel(cardOf("other"), "Remove other").click();
    await settle();
    expect(root.textContent).toContain("Revision 6");
    expect(cardOf("work").textContent).toContain("https://git.example.org");
    expect(cardTokenValue("work")).toBe("");
    expect(pageHolds(TOKEN)).toBe(false);
  });

  it("shows a declined removal as no change and keeps the host", async () => {
    await start(() => overview([host()]), {
      settings_remove_review_host: () => rejection("cancelled", "The change was cancelled."),
    });
    buttonByLabel(cardOf("work"), "Remove work").click();
    await settle();
    expect(cardOf("work")).toBeTruthy();
    expect(root.textContent).not.toContain("Revision 6");
  });

  it("shows an orphaned token's identifier when the host is removed but the item stays", async () => {
    await start(() => overview([host()]), {
      settings_remove_review_host: () =>
        rejection(
          "credential_orphaned",
          "The review host was removed, but its stored token 0123456789ab4def8123456789abcdef could not be deleted.",
        ),
    });
    buttonByLabel(cardOf("work"), "Remove work").click();
    await settle();
    expect(root.textContent).toContain("credential_orphaned");
    expect(root.textContent).toContain("0123456789ab4def8123456789abcdef");
  });
});

describe("the mock backend", () => {
  beforeEach(() => {
    setInvoker(createMockBackend().invoke);
    root = mountRoot();
    app = startSettings(root);
  });

  async function ready(): Promise<void> {
    await settle();
    goToHosts();
  }

  async function add(
    name: string,
    kind: string,
    extra: { base?: string; organization?: string; token?: string } = {},
  ): Promise<void> {
    openForm();
    choose(kindSelect(), kind);
    typeInto(field("New review host name"), name);
    if (extra.base !== undefined) {
      typeInto(field("New review host base URL"), extra.base);
    }
    if (extra.organization !== undefined) {
      typeInto(field("New review host organization"), extra.organization);
    }
    field("Token").value = extra.token ?? TOKEN;
    exactButton(root, "Add host").click();
    await settle();
  }

  it("records, re-tokens, and removes a host with the same rules the page shows", async () => {
    await ready();
    await add("work", "github");
    expect(cardOf("work").textContent).toContain("https://api.github.com");
    expect(pageHolds(TOKEN)).toBe(false);

    await add("ghe", "github_enterprise", { base: "https://ghe.example.com" });
    expect(cardOf("ghe").textContent).toContain("https://ghe.example.com");

    // A path prefix is part of the address core records, so the mock keeps it.
    await add("tfs", "azure_devops_server", {
      base: "https://tfs.example.com/tfs/DefaultCollection",
    });
    expect(cardOf("tfs").textContent).toContain("https://tfs.example.com/tfs/DefaultCollection");
    await add("prefixed", "github_enterprise", { base: "https://ghe.example.com/prefix" });
    expect(cardOf("prefixed").textContent).toContain("https://ghe.example.com/prefix");
    // Core records a lower-case scheme and host and drops the default port, so the mock does too.
    await add("upper", "github_enterprise", { base: "HTTPS://GHE.Example.com:443/Upper" });
    expect(cardOf("upper").textContent).toContain("https://ghe.example.com/Upper");
    expect(cardOf("upper").textContent).not.toContain("GHE.Example");
    // A port is read as a number, so leading zeros that fit in five digits are dropped.
    await add("zeros", "github_enterprise", { base: "https://ghe.example.com:08080/p" });
    expect(cardOf("zeros").textContent).toContain("https://ghe.example.com:8080/p");
    // The limits are inclusive: a 63-byte label and a 64-byte path segment are accepted.
    const label = "a".repeat(63);
    const segment = "b".repeat(64);
    await add("longest-label", "github_enterprise", { base: `https://${label}.example.com` });
    expect(cardOf("longest-label").textContent).toContain(`https://${label}.example.com`);
    await add("longest-segment", "github_enterprise", {
      base: `https://ghe.example.org/${segment}`,
    });
    expect(cardOf("longest-segment").textContent).toContain(`https://ghe.example.org/${segment}`);

    const input = cardOf("work").querySelector<HTMLInputElement>("input[type=password]");
    if (input === null) {
      throw new Error("No token field");
    }
    input.value = NEXT_TOKEN;
    buttonByText(cardOf("work"), "Save token").click();
    await settle();
    expect(pageHolds(NEXT_TOKEN)).toBe(false);

    buttonByLabel(cardOf("work"), "Remove work").click();
    await settle();
    // The GitHub sign-in card leads the page; the first host card follows it.
    expect(root.querySelectorAll("section.block h3")[1]?.textContent).toBe("ghe");
  });

  it("refuses what core would: a duplicate, a bad name, a bad address, a spaced token", async () => {
    await ready();
    await add("work", "github");
    await add("work", "gitlab");
    expect(root.textContent).toContain("a review host with this name is already recorded");
    await add("Bad Name", "gitlab");
    expect(root.textContent).toContain("a host name is 1 to 32 characters");
    await add("lab", "gitlab_self_managed", { base: "http://gitlab.example.com" });
    expect(root.textContent).toContain("the base URL is not a valid https:// address");
    await add("lab", "gitlab_self_managed", { base: "https://gitlab.example.com/" });
    expect(root.textContent).toContain("the base URL is not a valid https:// address");
    await add("lab", "gitlab_self_managed", { base: "https://127.0.0.1" });
    expect(root.textContent).toContain("the base URL is not a valid https:// address");
    for (const base of [
      "https://gitlab.example.com/a/../b",
      "https://gitlab.example.com:0",
      "https://gitlab.example.com:",
      "https://gitlab.example.com/a%2Fb",
      // Core refuses a local name: `localhost`, a `.localhost` name, and a `.local` name.
      "https://localhost",
      "https://git.localhost",
      "https://git.local",
      // A last label of only digits is an IPv4 form, so core reads it as an IP literal.
      "https://ghe.123",
      "https://ghe.example.123",
      // One byte past the limits: a 64-byte label, a 65-byte path segment, a port of six digits.
      `https://${"a".repeat(64)}.example.com`,
      `https://gitlab.example.com/${"b".repeat(65)}`,
      "https://gitlab.example.com:000443",
      "https://gitlab.example.com:65536",
    ]) {
      await add("lab", "gitlab_self_managed", { base });
      expect(root.textContent).toContain("the base URL is not a valid https:// address");
    }
    // An Azure DevOps Server host is recorded at its collection, so a bare host has none.
    await add("tfs", "azure_devops_server", { base: "https://tfs.example.com" });
    expect(root.textContent).toContain(
      "an Azure DevOps Server base URL must end with the collection",
    );
    // An organization starts and ends with a letter or a digit, and has at most 50 characters.
    for (const organization of ["acme-", "-acme", "a".repeat(51)]) {
      await add("ado", "azure_devops", { organization });
      expect(root.textContent).toContain("the organization is not valid");
    }
    await add("lab", "gitlab", { token: "has a space" });
    expect(root.textContent).toContain("visible ASCII without spaces or line breaks");
    await add("same", "github");
    expect(root.textContent).toContain("with this kind and endpoint is already recorded");
    // Every refusal kept the form open; only the first host was recorded.
    expect(Array.from(root.querySelectorAll("section.block h3")).map((h) => h.textContent)).toEqual(
      ["Add a review host", "work"],
    );
    expect(pageHolds(TOKEN)).toBe(false);
  });
});

describe("signing in with GitHub (ADR-0148)", () => {
  const CLIENT = "Ov23liUiTestClient01";
  const signedIn = (): ReviewHostView =>
    host({
      name: "github",
      sign_in: {
        login: "octo-cat",
        scopes: ["repo"],
        client_id: CLIENT,
        revoke_page: `https://github.com/settings/connections/applications/${CLIENT}`,
      },
    });

  it("sends the name and client ID, then shows the signed-in host and its revoke page as text", async () => {
    await start(() => overview([]), {
      settings_sign_in_github: () => overview([signedIn()], { revision: 6 }),
      settings_github_sign_in_code: () => ({ code: null, address: null }),
    });
    const signInCard = cardOf("Sign in with GitHub");
    expect(signInCard.textContent).toContain("repo scope");
    expect(signInCard.textContent).toContain("Tick Enable Device Flow");
    expect(field("Review host name for the GitHub sign-in").value).toBe("github");
    typeInto(field("OAuth app client ID"), ` ${CLIENT} `);
    exactButton(signInCard, "Sign in with GitHub").click();
    await settle();
    expect(ipc.callsTo("settings_sign_in_github").map((call) => call.args)).toEqual([
      { revision: 5, name: "github", client_id: CLIENT },
    ]);
    const hostCard = cardOf("github");
    expect(hostCard.textContent).toContain("@octo-cat");
    expect(hostCard.textContent).toContain(
      `https://github.com/settings/connections/applications/${CLIENT}`,
    );
    // The revoke page is text, never a link the window could follow.
    expect(hostCard.querySelector("a")).toBeNull();
    buttonByLabel(hostCard, "Sign github in with GitHub again").click();
    await settle();
    expect(ipc.callsTo("settings_sign_in_github")[1]?.args).toEqual({
      revision: 6,
      name: "github",
      client_id: CLIENT,
    });
  });

  it("shows GitHub's code while the sign-in waits, and cancels GitHub's sign-in", async () => {
    let finish: (value: SettingsOverview) => void = () => undefined;
    await start(() => overview([]), {
      settings_sign_in_github: () =>
        new Promise<SettingsOverview>((resolve) => {
          finish = resolve;
        }),
      settings_github_sign_in_code: () => ({
        code: "WDJB-MJHT",
        address: "https://github.com/login/device",
      }),
      settings_cancel_github_sign_in: () => null,
    });
    typeInto(field("OAuth app client ID"), CLIENT);
    exactButton(cardOf("Sign in with GitHub"), "Sign in with GitHub").click();
    await settle();
    const code = field("GitHub sign-in code");
    expect(code.value).toBe("WDJB-MJHT");
    expect(code.readOnly).toBe(true);
    const bar = code.closest<HTMLElement>(".sign-in-wait");
    if (bar === null) {
      throw new Error("No sign-in bar");
    }
    expect(bar.textContent).toContain("https://github.com/login/device");
    expect(bar.querySelector("a")).toBeNull();
    buttonByText(bar, "Cancel sign-in").click();
    await settle();
    expect(ipc.callsTo("settings_cancel_github_sign_in")).toHaveLength(1);
    expect(ipc.callsTo("settings_cancel_chatgpt_sign_in")).toHaveLength(0);
    finish(overview([]));
    await settle();
    // The code goes with the bar and is not kept.
    expect(code.value).toBe("");
    expect(bar.hidden).toBe(true);
  });

  it("the mock signs a GitHub host in and refuses another kind's name", async () => {
    setInvoker(createMockBackend().invoke);
    root = mountRoot();
    app = startSettings(root);
    await settle();
    goToHosts();
    typeInto(field("Review host name for the GitHub sign-in"), "gh");
    typeInto(field("OAuth app client ID"), CLIENT);
    exactButton(cardOf("Sign in with GitHub"), "Sign in with GitHub").click();
    await settle();
    expect(cardOf("gh").textContent).toContain("@octo-cat");
    typeInto(field("OAuth app client ID"), "bad id!");
    exactButton(cardOf("Sign in with GitHub"), "Sign in with GitHub").click();
    await settle();
    expect(root.textContent).toContain("a GitHub client ID is 1 to 64");
  });
});

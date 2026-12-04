import { button, el, neutralise, replaceChildren } from "../dom";
import type { ReviewHostKind, ReviewHostView } from "../ipc/types";
import { card, pageHead } from "../ui/cards";
import { newReviewHostDraft, type SectionContext } from "./context";
import { emptyLine, facts, settingInfo } from "./parts";

/** The button in the page header that opens the add form (ADR-0143). */
export const ADD_REVIEW_HOST_LABEL = "Add host…";
export const REVIEW_HOSTS_HELP =
  "A review host is a code host that a review can read from: a name, a kind, an address, and one token. The token is kept in protected storage and sent only to the host’s REST address; it is never shown again. A system dialog names that address before a host is added, and again before one is removed. A review of a pull request on a host starts from New Review in the main window; so far only GitHub and GitHub Enterprise Server hosts can be reviewed, and a review of any other kind is refused. Removing a host closes its reviews. Their folders are deleted once their turns have stopped; a folder that is left is reported, and the review's header offers Retry.";
/** Said on every kind's scopes: OMGCode cannot check them (ADR-0143). */
export const SCOPES_NOTE =
  "These are what each host’s documentation recommended on 2026-12-03. OMGCode cannot check a token’s scopes before it uses them. A token that can read but not post still reviews; posting then fails.";
/** Shown on a host whose token cannot be read, which stops every operation on it. */
export const UNREADABLE_NOTE =
  "The stored token cannot be read, so nothing can use this host. Set a token again, or remove the host.";

/** What a kind asks the operator for besides its name and token. */
type Takes = "nothing" | "base_url" | "organization";

interface KindInfo {
  label: string;
  takes: Takes;
  /** An example address or organization for the field the kind takes. */
  example: string;
  credential: string;
  read: string;
  post: string;
}

const GITHUB_CREDENTIAL =
  "Fine-grained personal access token; a classic repo token where a server does not support fine-grained tokens";
const GITHUB_READ = "Pull requests: read; Contents: read";
const GITHUB_POST = "Pull requests: write";
const GITLAB_CREDENTIAL = "Personal, project, or group access token";
const AZURE_CREDENTIAL = "Organization-scoped personal access token";
const AZURE_READ = "Code (read), vso.code";
const AZURE_POST = "PR threads, vso.threads_full";

/**
 * The eight kinds with the guidance the contract records. Typing the table by kind makes the
 * compiler prove that every kind has an entry.
 */
const KINDS: Readonly<Record<ReviewHostKind, KindInfo>> = {
  github: {
    label: "GitHub",
    takes: "nothing",
    example: "",
    credential: GITHUB_CREDENTIAL,
    read: GITHUB_READ,
    post: GITHUB_POST,
  },
  github_enterprise: {
    label: "GitHub Enterprise Server",
    takes: "base_url",
    example: "https://ghe.example.com",
    credential: GITHUB_CREDENTIAL,
    read: GITHUB_READ,
    post: GITHUB_POST,
  },
  gitlab: {
    label: "GitLab",
    takes: "nothing",
    example: "",
    credential: GITLAB_CREDENTIAL,
    read: "read_api",
    post: "api",
  },
  gitlab_self_managed: {
    label: "GitLab (self-managed)",
    takes: "base_url",
    example: "https://gitlab.example.com",
    credential: GITLAB_CREDENTIAL,
    read: "read_api",
    post: "api",
  },
  azure_devops: {
    label: "Azure DevOps Services",
    takes: "organization",
    example: "my-organization",
    credential: AZURE_CREDENTIAL,
    read: AZURE_READ,
    post: AZURE_POST,
  },
  azure_devops_server: {
    label: "Azure DevOps Server",
    takes: "base_url",
    example: "https://tfs.example.com/tfs/DefaultCollection",
    credential: AZURE_CREDENTIAL,
    read: AZURE_READ,
    post: AZURE_POST,
  },
  bitbucket_cloud: {
    label: "Bitbucket Cloud",
    takes: "nothing",
    example: "",
    credential:
      "API token with scopes; Atlassian announced that app passwords would be permanently disabled on 2026-06-09",
    read: "read:pullrequest:bitbucket, read:repository:bitbucket",
    post: "write:pullrequest:bitbucket (unconfirmed)",
  },
  bitbucket_data_center: {
    label: "Bitbucket Data Center",
    takes: "base_url",
    example: "https://bitbucket.example.com",
    credential: "HTTP access token",
    read: "Repository read",
    post: "Repository read",
  },
};

/** The kinds in the order the form lists them. */
export const REVIEW_HOST_KINDS: ReadonlyArray<ReviewHostKind> = [
  "github",
  "github_enterprise",
  "gitlab",
  "gitlab_self_managed",
  "azure_devops",
  "azure_devops_server",
  "bitbucket_cloud",
  "bitbucket_data_center",
];

/** The guidance for a kind. */
export function kindInfo(kind: ReviewHostKind): KindInfo {
  return KINDS[kind];
}

function labelled(label: string, id: string, control: HTMLElement): HTMLElement {
  return el("div", { class: "field" }, el("label", { text: label, attrs: { for: id } }), control);
}

/**
 * A write-only token field: a password input and the value read once, when the button is pressed.
 * The field is emptied before anything is sent and before the answer returns, so the window keeps
 * the token nowhere (ADR-0143).
 */
function tokenField(id: string, label: string): { field: HTMLElement; take: () => string } {
  const input = el("input", {
    attrs: {
      id,
      type: "password",
      autocomplete: "off",
      spellcheck: "false",
      "aria-label": label,
    },
  });
  return {
    field: labelled(label, id, input),
    take: () => {
      const typed = input.value;
      input.value = "";
      return typed;
    },
  };
}

/** The scopes the host recommends, behind the information button. */
function scopesInfo(kind: ReviewHostKind): HTMLElement {
  const info = kindInfo(kind);
  return settingInfo(
    "Recommended token scopes",
    el(
      "div",
      {},
      el("p", { text: info.credential }),
      el("p", { text: `To read: ${info.read}` }),
      el("p", { text: `To post: ${info.post}` }),
      el("p", { class: "muted", text: SCOPES_NOTE }),
    ),
  );
}

/** The add form, shown after the header button opens it. The token is never kept in view state. */
function addForm({ view, submit, actions, rerender }: SectionContext): HTMLElement {
  const draft = view.reviewHostDraft;
  const kind = el("select", {
    attrs: { id: "new-review-host-kind", "aria-label": "New review host kind" },
  });
  for (const value of REVIEW_HOST_KINDS) {
    kind.append(el("option", { text: kindInfo(value).label, attrs: { value } }));
  }
  const name = el("input", {
    attrs: {
      id: "new-review-host-name",
      type: "text",
      "aria-label": "New review host name",
      placeholder: "name",
      spellcheck: "false",
    },
  });
  const baseUrl = el("input", {
    attrs: {
      id: "new-review-host-base-url",
      type: "text",
      "aria-label": "New review host base URL",
      spellcheck: "false",
    },
  });
  const organization = el("input", {
    attrs: {
      id: "new-review-host-organization",
      type: "text",
      "aria-label": "New review host organization",
      spellcheck: "false",
    },
  });
  const token = tokenField("new-review-host-token", "Token");
  kind.value = draft.kind;
  name.value = draft.name;
  baseUrl.value = draft.baseUrl;
  organization.value = draft.organization;
  const baseUrlField = labelled("Base URL", "new-review-host-base-url", baseUrl);
  const organizationField = labelled("Organization", "new-review-host-organization", organization);
  const scopes = el("div", { class: "field" });
  // Shows the fields the chosen kind takes. They are hidden, not rebuilt, so what was typed stays.
  const arrange = (): void => {
    const chosen = kind.value as ReviewHostKind;
    const info = kindInfo(chosen);
    baseUrlField.hidden = info.takes !== "base_url";
    organizationField.hidden = info.takes !== "organization";
    baseUrl.placeholder = info.takes === "base_url" ? info.example : "";
    organization.placeholder = info.takes === "organization" ? info.example : "";
    replaceChildren(scopes, scopesInfo(chosen));
  };
  const remember = (): void => {
    view.reviewHostDraft = {
      kind: kind.value as ReviewHostKind,
      name: name.value,
      baseUrl: baseUrl.value,
      organization: organization.value,
    };
  };
  for (const input of [name, baseUrl, organization]) {
    input.addEventListener("input", remember);
  }
  kind.addEventListener("change", () => {
    arrange();
    remember();
  });
  const add = button("Add host", () => {
    const chosen = kind.value as ReviewHostKind;
    const info = kindInfo(chosen);
    // Take the token out of the field before anything else can fail, then send it once.
    const typed = token.take();
    const change = actions.addReviewHost(
      name.value.trim(),
      chosen,
      info.takes === "base_url" ? baseUrl.value.trim() : null,
      info.takes === "organization" ? organization.value.trim() : null,
      typed,
    );
    submit(async (revision) => {
      const recorded = await change(revision);
      // Reached only when the core recorded the host; a refusal keeps the draft and the form.
      view.reviewHostDraft = newReviewHostDraft();
      view.addReviewHostOpen = false;
      return recorded;
    });
  });
  const cancel = button("Cancel", () => {
    // The token is dropped with the field; the typed address and name stay for the next open.
    token.take();
    view.addReviewHostOpen = false;
    rerender();
  });
  arrange();
  return card(
    "Add a review host",
    el(
      "div",
      { class: "form" },
      labelled("Kind", "new-review-host-kind", kind),
      labelled("Name", "new-review-host-name", name),
      baseUrlField,
      organizationField,
      token.field,
      scopes,
      el("p", {
        class: "muted",
        text: "The token is sent once, then cleared, and is never shown again. A name is 1 to 32 characters of a to z, 0 to 9, and hyphens.",
      }),
      el("div", { class: "row-actions" }, add, cancel),
    ),
  );
}

/** The "Set token…" disclosure of one host. It shows no dialog: the token goes to the same address. */
function setTokenDisclosure(
  host: ReviewHostView,
  { submit, actions }: SectionContext,
): HTMLElement {
  // A redraw moves an unsent token to the field with the same id (app.ts). The id names the kind and
  // REST address as well as the name, so a host the CLI removed and added again under the same name
  // at another address gets an empty field and never receives a token typed for the old one.
  const token = tokenField(
    `review-host-token-${host.name}-${host.kind}@${host.rest_origin}`,
    `New token for ${host.name}`,
  );
  const save = button("Save token", () =>
    submit(actions.setReviewHostToken(host.name, token.take())),
  );
  return el(
    "details",
    { class: "disclosure" },
    el("summary", { text: "Set token…" }),
    el("p", {
      class: "muted",
      text: "Replaces the stored token. It is sent once, then cleared, and is never shown again. It goes only to this host’s REST address.",
    }),
    el("div", { class: "form" }, token.field, el("div", { class: "row-actions" }, save)),
  );
}

/** One host: its facts, the scopes it recommends, and its two controls. */
function hostCard(host: ReviewHostView, ctx: SectionContext): HTMLElement {
  const pairs: Array<[string, string]> = [
    ["Kind", host.kind_label],
    ["REST address", host.rest_origin],
  ];
  if (host.base_url !== null) {
    pairs.push(["Base URL", host.base_url]);
  }
  if (host.organization !== null) {
    pairs.push(["Organization", host.organization]);
  }
  pairs.push(["Token", host.token_readable ? "Stored and readable" : "Cannot be read"]);
  // Rust names the host, its address, and how many reviews close, in a system Yes/No.
  const remove = button("Remove…", () => ctx.submit(ctx.actions.removeReviewHost(host.name)));
  remove.setAttribute("aria-label", neutralise(`Remove ${host.name}`));
  return card(
    host.name,
    facts(pairs),
    host.token_readable ? null : el("p", { class: "error", text: UNREADABLE_NOTE }),
    scopesInfo(host.kind),
    setTokenDisclosure(host, ctx),
    el("div", { class: "row-actions" }, remove),
  );
}

/**
 * The Review hosts page (ADR-0143): **Add host…** beside the title, the add form when it is open,
 * and one card per recorded host. No card shows a token, an identifier, or a path.
 */
export function renderReviewHosts(ctx: SectionContext): HTMLElement[] {
  const { overview, view, rerender } = ctx;
  const open = button(
    ADD_REVIEW_HOST_LABEL,
    () => {
      view.addReviewHostOpen = true;
      rerender();
    },
    { class: "primary" },
  );
  open.hidden = view.addReviewHostOpen;
  const hosts = overview.review_hosts;
  return [
    pageHead("Reviews", "Review hosts", REVIEW_HOSTS_HELP, open),
    ...(view.addReviewHostOpen ? [addForm(ctx)] : []),
    ...(hosts.length === 0
      ? [card("Recorded review hosts", emptyLine("No review host is recorded."))]
      : hosts.map((host) => hostCard(host, ctx))),
  ];
}

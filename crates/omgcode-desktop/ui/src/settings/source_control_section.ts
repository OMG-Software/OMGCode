import { button, el, neutralise, replaceChildren } from "../dom";
import type { ReviewHostKind, ReviewHostView } from "../ipc/types";
import { card, pageHead } from "../ui/cards";
import { type AccountMethod, newAccountDraft, type SectionContext } from "./context";
import { gitIdentityBlock } from "./git_identity";
import { emptyLine, facts, settingInfo } from "./parts";

/** The button in the page header that opens the add form (ADR-0149). */
export const ADD_ACCOUNT_LABEL = "Add account…";
export const SOURCE_CONTROL_HELP =
  "A source control account lets the model's Git and gh reach a code host from a workspace's sandbox, and lets a review read a pull request from it. Log in with your browser through Git Credential Manager, or paste a token. A workspace uses an account only after you turn it on in that workspace's settings, and each command still needs the workspace's command and task network permissions. Only git push, fetch, pull, clone, and ls-remote, and gh for a GitHub account, get the token, and only when the program sits in folders only an administrator can change (on Windows, also signed by its publisher). The token never reaches the model or this window. Removing an account closes its reviews; a review folder that is left is reported, and the review's header offers Retry.";
/** Said on every kind's scopes: OMGCode cannot check them (ADR-0143). */
export const SCOPES_NOTE =
  "These are what each host’s documentation recommended on 2026-12-03. OMGCode cannot check a token’s scopes before it uses them. Git also needs read and write access to the repository's contents to fetch and push.";
/** Shown on an account whose token cannot be read, which stops every use of it. */
export const UNREADABLE_NOTE =
  "The token cannot be read, so nothing can use this account. Log in again, set a token, or remove the account.";
/** Said beside the browser login (ADR-0149). */
export const BROWSER_LOGIN_HELP =
  "Git Credential Manager opens its own sign-in window, usually your browser, and keeps the login in this computer's credential store, shared with your own Git. OMGCode records only the username and asks GCM for the token just before each use. Git for Windows includes GCM.";
/** Said beside the username field of a browser login. */
export const BROWSER_USERNAME_HELP =
  "Optional. Give the username to add a second account of a host you are already logged in to; GCM then signs that account in.";
/** Said beside the username field of a token account. */
export const TOKEN_USERNAME_HELP =
  "Optional. The username Git sends with the token; leave it empty for the provider's usual one.";

/** What a kind asks the operator for besides its name. */
type Takes = "nothing" | "base_url" | "organization";

interface KindInfo {
  label: string;
  takes: Takes;
  /** An example address or organization for the field the kind takes. */
  example: string;
  credential: string;
  read: string;
  post: string;
  /** How to create the token on the host, in the order the host's own pages take. */
  steps: ReadonlyArray<string>;
}

/** Said under every kind's steps (ADR-0146). */
export const TOKEN_STEPS_NOTE =
  "These steps follow each host’s documentation as read on 2026-12-05; a host can change its pages. OMGCode never opens them for you.";

const GITHUB_STEPS: ReadonlyArray<string> = [
  "Open github.com/settings/personal-access-tokens/new (Settings > Developer settings > Personal access tokens > Fine-grained tokens > Generate new token).",
  "Enter a name and choose an expiration.",
  "Resource owner: choose whoever owns the repository: your own account for a personal repository, or the organization for an organization's repository.",
  "Repository access: choose Only select repositories, then pick the repositories.",
  "Repository permissions: Contents Read and write, and Pull requests Read (Pull requests Write to post).",
  "Select Generate token and copy it. If the owner is an organization that requires approval, the token reads only public repositories until an organization owner approves it.",
  "An outside collaborator on an organization's repository cannot choose that organization: use Tokens (classic) > Generate new token (classic) with the repo scope instead, if the organization allows classic tokens.",
  "A private repository the token cannot see answers 404, not 401: check the owner, the repositories, and the approval.",
];
const GITHUB_ENTERPRISE_STEPS: ReadonlyArray<string> = [
  "Open <base URL>/settings/personal-access-tokens/new (Settings > Developer settings > Personal access tokens > Fine-grained tokens).",
  "Enter a name and an expiration, choose the repository's owner (your own account or its organization) as the resource owner, and Only select repositories.",
  "Grant Contents Read and write and Pull requests Read (Pull requests Write to post), then select Generate token and copy it.",
  "A server without fine-grained tokens, or an outside collaborator on an organization's repository: use Tokens (classic) > Generate new token (classic) with the repo scope, if the organization allows it.",
  "If the owner is an organization that requires approval, the token works only after an organization owner approves it. A private repository it cannot see answers 404.",
];
const gitlabSteps = (origin: string): ReadonlyArray<string> => [
  `Open ${origin}/-/user_settings/personal_access_tokens (your avatar > Edit profile > Access > Personal access tokens).`,
  "Start a new token (where the page offers a choice, Generate token > Legacy token).",
  "Enter a name and an expiration date (at most 365 days unless an administrator changed it).",
  "Select read_repository and write_repository for Git, and read_api (api to post) for reviews, then select Generate token.",
  "Copy the token now: it is shown once. A project or group access token with the same scopes also works.",
];
const azureSteps = (portal: string, scope: string): ReadonlyArray<string> => [
  `Sign in at ${portal}, open User settings (the icon beside your picture) > Personal access tokens.`,
  "Select New Token.",
  `Enter a name, choose ${scope}, and set an expiration date.`,
  "Scopes: Custom defined, then Code: Read & write (to post, also the pull request threads scope).",
  "Select Create and copy the token: it is shown once.",
];

const GITHUB_CREDENTIAL =
  "Fine-grained personal access token; a classic repo token where a server does not support fine-grained tokens";
const GITHUB_READ = "Contents: read and write; Pull requests: read";
const GITHUB_POST = "Pull requests: write";
const GITLAB_CREDENTIAL = "Personal, project, or group access token";
const AZURE_CREDENTIAL = "Organization-scoped personal access token";
const AZURE_READ = "Code (read and write), vso.code_write";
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
    steps: GITHUB_STEPS,
  },
  github_enterprise: {
    label: "GitHub Enterprise Server",
    takes: "base_url",
    example: "https://ghe.example.com",
    credential: GITHUB_CREDENTIAL,
    read: GITHUB_READ,
    post: GITHUB_POST,
    steps: GITHUB_ENTERPRISE_STEPS,
  },
  gitlab: {
    label: "GitLab",
    takes: "nothing",
    example: "",
    credential: GITLAB_CREDENTIAL,
    read: "read_repository, write_repository, read_api",
    post: "api",
    steps: gitlabSteps("gitlab.com"),
  },
  gitlab_self_managed: {
    label: "GitLab (self-managed)",
    takes: "base_url",
    example: "https://gitlab.example.com",
    credential: GITLAB_CREDENTIAL,
    read: "read_repository, write_repository, read_api",
    post: "api",
    steps: gitlabSteps("<base URL>"),
  },
  azure_devops: {
    label: "Azure DevOps Services",
    takes: "organization",
    example: "my-organization",
    credential: AZURE_CREDENTIAL,
    read: AZURE_READ,
    post: AZURE_POST,
    steps: azureSteps(
      "dev.azure.com/<organization>",
      "this one organization (not All accessible organizations)",
    ),
  },
  azure_devops_server: {
    label: "Azure DevOps Server",
    takes: "base_url",
    example: "https://tfs.example.com/tfs/DefaultCollection",
    credential: AZURE_CREDENTIAL,
    read: AZURE_READ,
    post: AZURE_POST,
    steps: [
      ...azureSteps("<base URL>", "the collection"),
      "The server's IIS Basic authentication must stay disabled, or the token is refused.",
    ],
  },
  bitbucket_cloud: {
    label: "Bitbucket Cloud",
    takes: "nothing",
    example: "",
    credential:
      "API token with scopes; Atlassian announced that app passwords would be permanently disabled on 2026-06-09",
    read: "read:repository:bitbucket, write:repository:bitbucket, read:pullrequest:bitbucket",
    post: "write:pullrequest:bitbucket (unconfirmed)",
    steps: [
      "Open id.atlassian.com/manage-profile/security/api-tokens (Atlassian account > Security > Create and manage API tokens).",
      "Select Create API token with scopes, enter a name and an expiry date, then select Next.",
      "Choose Bitbucket as the app, then select Next.",
      "Select read:repository:bitbucket, write:repository:bitbucket, and read:pullrequest:bitbucket (write:pullrequest:bitbucket to post), then Create token.",
      "Copy the token now: it is shown once. An app password is not accepted. If Git refuses the token, enter as the username below the one Atlassian's page on using API tokens with Git names.",
    ],
  },
  bitbucket_data_center: {
    label: "Bitbucket Data Center",
    takes: "base_url",
    example: "https://bitbucket.example.com",
    credential: "HTTP access token",
    read: "Repository write",
    post: "Repository read",
    steps: [
      "In Bitbucket, open your profile picture > Manage account > HTTP access tokens.",
      "Select Create token and enter a name.",
      "Permissions: Repository write (Repository read only fetches). Set an expiry if you want one: it cannot be changed later.",
      "Select Create and copy the token: it is shown once.",
      "A project or repository administrator can instead create one under Project or Repository settings > HTTP access tokens.",
    ],
  },
};

/** The providers in the order the form's dropdown lists them. */
export const SOURCE_CONTROL_KINDS: ReadonlyArray<ReviewHostKind> = [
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

/** The trimmed text of an optional field, or `null` when it is empty. */
function optional(value: string): string | null {
  const trimmed = value.trim();
  return trimmed === "" ? null : trimmed;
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
      el("p", { text: `For Git and reviews: ${info.read}` }),
      el("p", { text: `To post review comments: ${info.post}` }),
      el("p", { class: "muted", text: SCOPES_NOTE }),
    ),
  );
}

/** The steps that create a token on a kind's host, as plain text: nothing here is a link. */
function tokenSteps(kind: ReviewHostKind): HTMLElement {
  const list = el("ol", {});
  for (const step of kindInfo(kind).steps) {
    list.append(el("li", { text: step }));
  }
  return el(
    "div",
    { class: "field token-steps" },
    el("p", { text: `How to create a ${kindInfo(kind).label} token` }),
    list,
    el("p", { class: "muted", text: TOKEN_STEPS_NOTE }),
  );
}

/** The two ways to authenticate, as radio buttons that share one name. */
function methodChoice(chosen: AccountMethod): {
  field: HTMLElement;
  value: () => AccountMethod;
  onChange: (listener: () => void) => void;
} {
  const option = (value: AccountMethod, text: string): [HTMLInputElement, HTMLElement] => {
    const input = el("input", {
      attrs: {
        type: "radio",
        name: "new-account-method",
        id: `new-account-method-${value}`,
        value,
      },
    });
    input.checked = value === chosen;
    return [
      input,
      el("div", { class: "toggle" }, input, el("label", { text, attrs: { for: input.id } })),
    ];
  };
  const [browser, browserRow] = option(
    "browser",
    "Log in with your browser (Git Credential Manager)",
  );
  const [token, tokenRow] = option("token", "Paste a token");
  return {
    field: el(
      "fieldset",
      { class: "field", attrs: { "aria-label": "How to authenticate" } },
      el("legend", { text: "How to authenticate" }),
      browserRow,
      tokenRow,
    ),
    value: () => (token.checked ? "token" : "browser"),
    onChange: (listener) => {
      browser.addEventListener("change", listener);
      token.addEventListener("change", listener);
    },
  };
}

/**
 * The add form, shown after the header button opens it: a provider dropdown, the name and the
 * fields the provider takes, and a choice between a browser login and a pasted token. The token
 * is never kept in view state.
 */
function addForm({ view, submit, actions, rerender }: SectionContext): HTMLElement {
  const draft = view.accountDraft;
  const kind = el("select", {
    attrs: { id: "new-account-kind", "aria-label": "Provider" },
  });
  for (const value of SOURCE_CONTROL_KINDS) {
    kind.append(el("option", { text: kindInfo(value).label, attrs: { value } }));
  }
  const name = el("input", {
    attrs: {
      id: "new-account-name",
      type: "text",
      "aria-label": "New account name",
      placeholder: "name",
      spellcheck: "false",
    },
  });
  const baseUrl = el("input", {
    attrs: {
      id: "new-account-base-url",
      type: "text",
      "aria-label": "New account base URL",
      spellcheck: "false",
    },
  });
  const organization = el("input", {
    attrs: {
      id: "new-account-organization",
      type: "text",
      "aria-label": "New account organization",
      spellcheck: "false",
    },
  });
  const username = el("input", {
    attrs: {
      id: "new-account-username",
      type: "text",
      "aria-label": "New account username",
      spellcheck: "false",
      autocomplete: "off",
    },
  });
  const method = methodChoice(draft.method);
  const token = tokenField("new-account-token", "Token");
  kind.value = draft.kind;
  name.value = draft.name;
  baseUrl.value = draft.baseUrl;
  organization.value = draft.organization;
  username.value = draft.username;
  const baseUrlField = labelled("Base URL", "new-account-base-url", baseUrl);
  const organizationField = labelled("Organization", "new-account-organization", organization);
  const usernameHelp = el("p", { class: "muted" });
  const usernameField = el(
    "div",
    {},
    labelled("Username", "new-account-username", username),
    usernameHelp,
  );
  const browserHelp = el("p", { class: "muted", text: BROWSER_LOGIN_HELP });
  const scopes = el("div", { class: "field" });
  const steps = el("div", {});
  const tokenPart = el(
    "div",
    {},
    steps,
    token.field,
    scopes,
    el("p", {
      class: "muted",
      text: "The token is sent once, then cleared, and is never shown again.",
    }),
  );
  const add = button(
    "",
    () => {
      const chosen = kind.value as ReviewHostKind;
      const info = kindInfo(chosen);
      const fields = [
        name.value.trim(),
        chosen,
        info.takes === "base_url" ? baseUrl.value.trim() : null,
        info.takes === "organization" ? organization.value.trim() : null,
      ] as const;
      // Take the token out of the field before anything else can fail, then send it once. A
      // browser login sends no token, and the field is emptied all the same.
      const typed = token.take();
      const change =
        method.value() === "token"
          ? actions.addReviewHost(...fields, typed, optional(username.value))
          : actions.logInSourceControl(...fields, optional(username.value));
      submit(async (revision) => {
        const recorded = await change(revision);
        // Reached only when the core recorded the account; a refusal keeps the draft and the form.
        view.accountDraft = newAccountDraft();
        view.addAccountOpen = false;
        return recorded;
      });
    },
    { class: "primary" },
  );
  // Shows the fields the chosen provider and method take. They are hidden, not rebuilt, so what
  // was typed stays.
  const arrange = (): void => {
    const chosen = kind.value as ReviewHostKind;
    const info = kindInfo(chosen);
    const byToken = method.value() === "token";
    baseUrlField.hidden = info.takes !== "base_url";
    organizationField.hidden = info.takes !== "organization";
    baseUrl.placeholder = info.takes === "base_url" ? info.example : "";
    organization.placeholder = info.takes === "organization" ? info.example : "";
    browserHelp.hidden = byToken;
    tokenPart.hidden = !byToken;
    replaceChildren(usernameHelp, byToken ? TOKEN_USERNAME_HELP : BROWSER_USERNAME_HELP);
    replaceChildren(scopes, scopesInfo(chosen));
    replaceChildren(steps, tokenSteps(chosen));
    replaceChildren(add, byToken ? "Add account" : "Log in");
  };
  const remember = (): void => {
    view.accountDraft = {
      kind: kind.value as ReviewHostKind,
      method: method.value(),
      name: name.value,
      baseUrl: baseUrl.value,
      organization: organization.value,
      username: username.value,
    };
  };
  for (const input of [name, baseUrl, organization, username]) {
    input.addEventListener("input", remember);
  }
  kind.addEventListener("change", () => {
    arrange();
    remember();
  });
  method.onChange(() => {
    arrange();
    remember();
  });
  const cancel = button("Cancel", () => {
    // The token is dropped with the field; the rest stays for the next open.
    token.take();
    view.addAccountOpen = false;
    rerender();
  });
  arrange();
  return card(
    "Add a source control account",
    el(
      "div",
      { class: "form" },
      labelled("Provider", "new-account-kind", kind),
      labelled("Name", "new-account-name", name),
      baseUrlField,
      organizationField,
      method.field,
      browserHelp,
      usernameField,
      tokenPart,
      el("p", {
        class: "muted",
        text: "A name is 1 to 32 characters of a to z, 0 to 9, and hyphens. Rust names where the token goes in a system dialog before the account is added.",
      }),
      el("div", { class: "row-actions" }, add, cancel),
    ),
  );
}

/**
 * The "Set token…" disclosure of one account. It shows no dialog: the token goes where the
 * account already sends it. A Git Credential Manager account changes to the pasted token.
 */
function setTokenDisclosure(
  account: ReviewHostView,
  { submit, actions }: SectionContext,
): HTMLElement {
  // A redraw moves an unsent token to the field with the same id (app.ts). The id names the kind and
  // REST address as well as the name, so an account the CLI removed and added again under the same
  // name at another address gets an empty field and never receives a token typed for the old one.
  const token = tokenField(
    `review-host-token-${account.name}-${account.kind}@${account.rest_origin}`,
    `New token for ${account.name}`,
  );
  const save = button("Save token", () =>
    submit(actions.setReviewHostToken(account.name, token.take(), null)),
  );
  return el(
    "details",
    { class: "disclosure" },
    el("summary", { text: "Set token…" }),
    el("p", {
      class: "muted",
      text:
        account.credential_manager === null
          ? "Replaces the stored token. It is sent once, then cleared, and is never shown again."
          : "Stores a token for this account in place of its Git Credential Manager login. It is sent once, then cleared, and is never shown again.",
    }),
    tokenSteps(account.kind),
    el("div", { class: "form" }, token.field, el("div", { class: "row-actions" }, save)),
  );
}

/** The folders of the workspaces that use an account, or "No workspace". */
function usedBy(account: ReviewHostView, { overview }: SectionContext): string {
  const folders = overview.workspaces
    .filter((workspace) => workspace.source_control_accounts.includes(account.name))
    .map((workspace) => workspace.folder_display);
  return folders.length === 0
    ? "No workspace yet: turn it on in a workspace's settings"
    : folders.join("\n");
}

/** One account: its facts, where it is used, and its controls. */
function accountCard(account: ReviewHostView, ctx: SectionContext): HTMLElement {
  const pairs: Array<[string, string]> = [
    ["Provider", account.kind_label],
    ["REST address", account.rest_origin],
  ];
  if (account.base_url !== null) {
    pairs.push(["Base URL", account.base_url]);
  }
  if (account.organization !== null) {
    pairs.push(["Organization", account.organization]);
  }
  pairs.push(["Username", account.username === "" ? "None needed" : account.username]);
  const signedIn = account.sign_in;
  if (account.credential_manager !== null) {
    // Rust never starts Git Credential Manager to draw this page; it asks it when the account is used.
    pairs.push([
      "Logged in",
      `Through Git Credential Manager as ${account.credential_manager}, which is asked for the token each time the account is used`,
    ]);
  } else if (signedIn !== null) {
    pairs.push(["Signed in with GitHub as", `@${signedIn.login}`]);
    pairs.push(["Scopes", signedIn.scopes.length === 0 ? "none" : signedIn.scopes.join(", ")]);
    pairs.push(["OAuth app", signedIn.client_id]);
    pairs.push(["End its access on GitHub at", signedIn.revoke_page]);
  } else {
    pairs.push(["Token", account.token_readable ? "Stored and readable" : "Cannot be read"]);
  }
  pairs.push(["Used by", usedBy(account, ctx)]);
  // Rust names the account, where its token goes, and how many reviews close, in a system Yes/No.
  const remove = button("Remove…", () => ctx.submit(ctx.actions.removeReviewHost(account.name)));
  remove.setAttribute("aria-label", neutralise(`Remove ${account.name}`));
  // A token account can change to a browser login; Rust says so in its confirmation.
  const again = button(
    account.credential_manager === null ? "Log in with your browser" : "Log in again",
    () => ctx.submit(ctx.actions.logInSourceControlAgain(account.name)),
    account.credential_manager === null ? {} : { class: "primary" },
  );
  again.setAttribute("aria-label", neutralise(`Log ${account.name} in with your browser`));
  // An account that signed in with GitHub's device flow (ADR-0148) can still renew that sign-in.
  const signInAgain =
    signedIn === null
      ? null
      : button("Sign in with GitHub again", () =>
          ctx.submit(ctx.actions.signInGitHub(account.name, signedIn.client_id)),
        );
  if (signInAgain !== null) {
    signInAgain.setAttribute("aria-label", neutralise(`Sign ${account.name} in with GitHub again`));
  }
  return card(
    account.name,
    facts(pairs),
    account.token_readable ? null : el("p", { class: "error", text: UNREADABLE_NOTE }),
    account.credential_manager === null && signedIn === null ? scopesInfo(account.kind) : null,
    setTokenDisclosure(account, ctx),
    el("div", { class: "row-actions" }, again, signInAgain, remove),
  );
}

/**
 * The Source control page (ADR-0149): **Add account…** beside the title, the add form when it is
 * open, one card per account, then the Git commit identity (ADR-0134), which grants nothing. No
 * card shows a token, an identifier, or a path.
 */
export function renderSourceControl(ctx: SectionContext): HTMLElement[] {
  const { view, rerender } = ctx;
  const open = button(
    ADD_ACCOUNT_LABEL,
    () => {
      view.addAccountOpen = true;
      rerender();
    },
    { class: "primary" },
  );
  open.hidden = view.addAccountOpen;
  return [
    pageHead("System", "Source control", SOURCE_CONTROL_HELP, open),
    ...accountCards(ctx),
    gitIdentityBlock(ctx),
  ];
}

/**
 * The Source control page's add form, when it is open, and one card per account, without the
 * page header. The setup guide shows them under its own header with its own **Add account…**.
 */
export function accountCards(ctx: SectionContext): HTMLElement[] {
  const { overview, view } = ctx;
  const accounts = overview.review_hosts;
  return [
    ...(view.addAccountOpen ? [addForm(ctx)] : []),
    ...(accounts.length === 0
      ? [
          card(
            "Accounts",
            emptyLine("No account is recorded. Add one to let Git, gh, and reviews reach a host."),
          ),
        ]
      : accounts.map((account) => accountCard(account, ctx))),
  ];
}

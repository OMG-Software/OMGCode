# 0146: Say why a review could not reach its pull request, and show how to create a token

- Status: Accepted
- Date: 2026-12-05

## Context

The first real use of **New Review** (0.93.0) was a pull request in a private
GitHub repository. No review host was recorded, so the start stopped before
any request with "the address is not a pull request address of a recorded
review host". The operator read that as a failure to reach GitHub and could
not tell that the cause was configuration, not authentication. A chat session
that tried the same address with `web_fetch` got a plain 404, which said more.

Even with a host recorded, the texts did not help:

- GitHub, GitLab, and Bitbucket answer a private repository that a token
  cannot see with 404, as if it did not exist. Core reported "the review host
  answered with status 404", with nothing about the token.
- A 401 on a file during the fetch ended the start with "the host keeps
  refusing or failing requests" (`review_host_failing`), which hid that the
  token was refused.
- `review_fetch_file` told the model "the host did not return the file" for a
  401, 403, or 404, so the model could not tell the operator that the token was
  the problem.
- The **Add host** form named the scopes behind an information button but not
  how to create a token. A GitHub fine-grained token for an organization's
  repository needs that organization as its resource owner and may need an
  owner's approval; until then the token reads public repositories only, and
  the review sees a 404.

## Decision

1. **Status texts say what an access status usually means.**
   `ReviewError::Status` keeps its codes. Its text for 401 says the token was
   refused and names **Settings > Reviews > Review hosts**; for 403 that the
   token lacks a scope or the organization has not approved or authorized it;
   for 404 that the pull request does not exist or the token cannot see its
   repository. Other statuses keep "the review host answered with status N".
2. **An unowned address says nothing was sent.** `review_address_unrecognised`
   keeps its code. With no host recorded its text says so and tells the
   operator to add the host and a token; with hosts recorded it says to check
   the address or add its host. `UrlRefusal`'s own reason is unchanged.
3. **`review_host_failing` keeps its cause.** The code is unchanged, and the
   text names a refused token (401), a rate limit, or ten failed requests in a
   row.
4. **The model gets the same meaning.** `review_fetch_file` answers 401, 403,
   and 404 with texts that say the token may be the cause.
5. **The form shows how to create a token.** Each review host kind carries 4
   to 7 numbered steps, shown under the **Kind** select of the add form and
   changed with the kind, and in each host's **Set token…**. They are plain text
   with no link, dated 2026-12-05, and drawn from the hosts' documentation:
   GitHub (fine-grained token, the repository's owner as resource owner,
   which is the operator's own account for a personal repository and the
   organization otherwise, selected repositories, Pull requests and Contents
   read, approval only where an organization requires it, and a classic `repo`
   token for an outside collaborator, who cannot choose the organization as a
   fine-grained token's owner), GitHub Enterprise Server (the same, or a
   classic `repo` token on an older server), GitLab and
   self-managed GitLab (`read_api`), Azure DevOps Services (one organization,
   Code read) and Server (the collection, IIS Basic authentication off),
   Bitbucket Cloud (API token with scopes), and Bitbucket Data Center (HTTP
   access token, Repository read).

No text carries a host's words, the address, a path, or the token, as
ADR-0144 requires.

The GitHub and Bitbucket Cloud token addresses in the steps were not on the
documentation pages read and are unverified. The GitLab address pattern is
documented. Azure DevOps and Bitbucket Data Center are given by menu path
only. Azure DevOps scope labels on the token page were not confirmed.

## Alternatives considered

- **New codes for each case.** A new code for "no host recorded" or for the
  cause of `review_host_failing` would let the interface react to it, but it
  changes a stable code that tests, the mock, and the contract name. The text
  carries the meaning; a code can follow if the dialog grows a button for it.
- **Pass the host's error body through.** It would be the most specific, but
  it is host-chosen text in the operator's dialog and the model's context,
  which ADR-0144 rules out.
- **Links to each host's token page.** The settings webview opens nothing,
  and a link would be the first control there that leaves the application.
  The steps name the page as text.
- **A built-in `github.com` host that uses the operator's `gh` sign-in.** It
  would remove the setup step, but core would read a credential it did not
  store. That is a separate decision.

## Consequences

- An operator who has not recorded a host is told what to do, and a 404 on a
  private repository points at the token and the organization's approval.
- The texts are longer. The dialog shows them in full.
- The steps go stale when a host changes its pages. Each kind's steps carry
  the date they were read, and nothing checks them.
- No host was contacted for this change. The status mapping is tested with
  loopback fixtures only.

## References

- [Pull request reviews](../reviews.md)
- ADR-0141, ADR-0143, ADR-0144, ADR-0145

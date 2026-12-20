# A Host's GitHub account is only a fallback for PRs

The **Pull Requests** section left out every Workspace on a **Host**, because PRs are fetched with this computer's `gh` and a Host may be signed in to another account. Now those repositories are tracked too. This computer's account is used first, for all of them. Only for a repository on a Host that this account cannot see does the app ask that Host to use the account signed in there, by itself and with no setting. PRs found that way are **Host-account PRs**, marked with the Host's name.

With one GitHub account, the usual case, a Host therefore still needs no `gh`. This reverses "a server never runs `gh`" (docs/plans/remote-hosts.md phase 14) for PRs only: New task's issues still use this computer's account alone.

## Considered Options

- **This computer's account only.** Simplest, and it covers most users, but work in a repository only the Host's account can see stays missing.
- **Always the Host's account for a Host's repositories.** Every Host would need `gh` installed and signed in, and the user's own review requests there would disappear whenever the accounts differ.
- **Both accounts for every repository.** It would also show PRs that Agents open with the Host's account in repositories the user can see, but public and shared repositories would bring in another account's PRs nobody asked for.
- **A switch per Host.** Safer on a shared Host, but easy to miss, and anyone connected to a Host can already run `gh` in a terminal there.

## Consequences

- "Cannot see" needs a definite answer from GitHub. Being offline or rate limited counts as unknown, or a network error would switch accounts. GitHub answers "not found" for a private repository, so the app cannot tell a hidden one from a deleted one.
- There is no longer a single dataset (ADR-0019): each account is a source with its own errors, notification baseline and unread threads. The poller is still the only one that asks, and a Host never polls by itself.
- A Host may be less trusted (ADR-0065), so the app accepts from it only PRs of the repositories it asked about.
- PRs opened with the Host's account in a repository the user's own account can see do not appear under My Open PRs.

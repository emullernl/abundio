# Shared sign-in copies only login files, and the newer one wins

**Superseded by ADR-0076**: no login crosses between a Host and a container any more.

Agents in a container use the login of the Host they run on, so nobody signs in again per container. For each built-in Agent a table names where its login lives on the Host (a file, or for Claude Code on macOS the Keychain entry `Claude Code-credentials`) and where it lives in the container home. Only those logins are copied, never whole Agent config folders, so the container cannot change the Host's Agent settings or hooks. Both sides are compared when a container pane starts and about once a minute; the newer one is copied across, judged by the expiry inside the login where it has one, else by its change time. On a remote Host the Host's own logins are used; the desktop's tokens never leave the desktop.

## Considered Options

- **Mount the Agent's whole config folder.** Rejected: the container could rewrite the Host's hooks and settings.
- **A go-between that adds the login to requests**, so the container never holds a token. Better isolation, but Agent-specific and fragile; left for later.
- **Copy once, never sync.** Rejected: login services rotate refresh tokens, and the side that did not refresh would be signed out.

## Consequences

- The container holds a working login token for each Agent it runs.
- Two renewals within the same comparison window can leave one side signed out.
- Each Agent's login storage is undocumented and changes; the table is checked per release.

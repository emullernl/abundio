# A pane has at most one running PTY, and the spawn decides

> **Update: amended by ADR-0101.** On an Abundio server, the server now relaunches the Agents itself, with or without a Client. A Client that spawns a pane the server is about to bring back attaches to the server's PTY.

When an Abundio server restarts, every PTY on it ends, and every Client showing the Profile starts its panes again by itself. Nothing stopped two Clients from each starting a PTY for the same pane, and so two copies of one Agent resuming one conversation. Now `pty_spawn` decides, under a lock per pane: if the pane already has a running PTY, it starts nothing and returns that PTY's id, and the Client attaches to it without typing the Agent's launch line. A deliberate restart names the PTY it replaces (`replacesPtyId`), and only that one is replaced.

The rule holds for local Profiles too, since they share the handler (ADR-0063).

## Considered Options

- **Refuse the second spawn with an error.** The same lock, but two Clients coming back together is normal, not a failure, and each caller would have to turn the error back into an attach.
- **Clients claim a pane before they spawn.** It needs a second command, and an expiry for a Client that claims a pane and then goes away.
- **The server relaunches the Agents itself.** It would also bring them back with no Client attached, but the launch line, the resume setting and the pane's size are the Client's today. That is a larger change, left for later.

## Consequences

- The id `pty_spawn` returns may not be the one the caller asked for. Every caller must use the returned id.
- A spawn meant to replace a running PTY must say so, or it attaches to the old one. That includes reopening a pane right after closing it, because a kill is not waited for.
- When two Clients restart one pane at the same time, the first replaces the PTY and the second attaches to the new one.
- With no Client attached, nothing comes back after a server restart until someone opens the Profile.

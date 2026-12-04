# MCP servers are copied into a container with their secrets

A **Container workspace** gets the MCP servers its Agents have on the Host (each Agent's user-level servers, plus Claude Code's servers and `.mcp.json` answers kept for this Workspace's folder), merged into the Agents' config files in the container home each time it starts, while the Workspace's **Copy my MCP servers** switch is on (on by default). The copy goes one way: the Host's version wins for the servers it has, servers added inside the container are kept, and a server removed on the Host is removed inside only if Abundio copied it (a record in the container home). A server is skipped, and named with the reason, when its command is not found inside the container (checked there with `command -v`, after unwrapping a Windows `cmd /c` and dropping `.exe`, `.cmd` and `.bat`, with paths inside the Workspace folder translated to where it is mounted), or when its URL points at the Host's own localhost. This holds for every Host: macOS, Linux and Windows. Their OAuth logins, where their storage is known (Claude Code, Gemini CLI, Qwen Code), are copied in one way too, about once a minute, **without their refresh tokens**: only the Host ever refreshes a login, and the Host's copy replaces any the container has for that server. Nothing is copied back. Turning the switch off removes what was copied.

The settings are merged key by key, never copied as files: most Agents keep MCP servers in a file that also holds their settings, state or identity.

## Considered Options

- **Both ways for the server settings.** Rejected: code in the container could add a server, which is a command your Host's Agents then run: a container escape.
- **Skip servers that hold secrets, or copy them without values.** Rejected: most remote servers need a key, so the feature would do little; ADR-0073 already accepts that a container holds working tokens.
- **Copy every project's servers.** Rejected: it would put unrelated projects' servers and keys into this container.

- **MCP logins kept the same both ways, newer wins** (as Shared sign-in does). Rejected: code in the container could write a login for a copied server, for example one of another account, and the Host's Agents would then use it; or a broken one that signs the Host out. One way, without refresh tokens, also means the container never holds a long-lived login, and the two sides never fight over a rotated refresh token.

## Consequences

- Keys in server settings (env values, headers) and MCP access tokens are readable by code in the container while the switch is on; refresh tokens never are.
- A copied login works inside only while the Host keeps it fresh: an Agent refreshes it on the Host when that server is used there. Abundio refreshing on the Host itself is being looked into.
- Grok reads Claude Code's config too, so it sees the copied Claude servers.
- Login storage for Copilot, Codex, OpenCode, Kimi, Grok, Vibe and Antigravity is checked per CLI before their logins are copied; until then those servers are copied without their login.

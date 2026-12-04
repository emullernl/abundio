# MCP servers are copied into a container with their secrets

A **Container workspace** gets the MCP servers its Agents have on the Host (each Agent's user-level servers, plus Claude Code's servers and `.mcp.json` answers kept for this Workspace's folder), merged into the Agents' config files in the container home each time it starts, while the Workspace's **Copy my MCP servers** switch is on (on by default). The copy goes one way: the Host's version wins for the servers it has, servers added inside the container are kept, and a server removed on the Host is removed inside only if Abundio copied it (a record in the container home). Servers whose command is a Host-only path or whose URL points at the Host's localhost are skipped and named. Their OAuth tokens, where their storage is known (Claude Code first; Gemini, Qwen, Grok token files), are kept the same both ways, newer wins per server, as **Shared sign-in** does (ADR-0073). Turning the switch off removes what was copied.

The settings are merged key by key, never copied as files: most Agents keep MCP servers in a file that also holds their settings, state or identity.

## Considered Options

- **Both ways for the server settings.** Rejected: code in the container could add a server, which is a command your Host's Agents then run: a container escape.
- **Skip servers that hold secrets, or copy them without values.** Rejected: most remote servers need a key, so the feature would do little; ADR-0073 already accepts that a container holds working tokens.
- **Copy every project's servers.** Rejected: it would put unrelated projects' servers and keys into this container.

## Consequences

- Keys in server settings (env values, headers) and MCP logins are readable by code in the container while the switch is on.
- Grok reads Claude Code's config too, so it sees the copied Claude servers.
- Token storage for Copilot, Codex, OpenCode, Kimi, Vibe and Antigravity is checked per CLI before their tokens are shared; until then those servers are copied without their login.

# Agents sign in again inside a container

Supersedes ADR-0073. No login of any kind crosses between a Host and a **Container workspace**'s container: not an Agent's own login (Claude Code's Keychain item, Codex's `auth.json`, …), not its account record, and not the OAuth logins of its MCP servers (ADR-0075). The user signs in to each Agent once inside the container; the login lives in the container's home volume, so it survives restarts and is lost only with **Reset container**. Abundio never reads a login on the Host for a container, and nothing a container writes ever reaches the Host's logins.

## Considered Options

- **Shared sign-in: keep both sides the same, newer wins** (ADR-0073). Rejected: code in the container, a malicious package or an Agent misled by a file, could write a login the Host's Agents would then use (another account's, so the Host's work lands in that account), or a broken one that signs the Host out. The container also held a long-lived refresh token for every Agent.
- **Copy the Host's login in one way, renewed only on the Host.** Rejected: without a refresh token the container's login dies within about an hour unless Abundio drives each Agent's refresh on the Host, which for Claude Code means its CLI, since its Keychain item cannot be written safely from outside.

## Consequences

- Each Agent is signed in once per container, and again after Reset container.
- A login's browser callback reaches the container through Port forwards.
- The container holds only logins made inside it; the Host's logins are never read or changed for it.

# Container workspaces (ABIO-16)

Decisions: ADR-0071 … ADR-0076 and the card's Decisions comment. Glossary: Container workspace, Docker context, Default image, Agent layer, Reset container, Container sign-in, Shared MCP servers, Network fence, Port forward.

Verified on Colima (macOS, x86_64): `host.docker.internal` (192.168.5.2) reaches the Mac's loopback; a privileged `--network host` helper adding `DOCKER-USER` rules for a per-Workspace network's subnet lets one port through, blocks the Mac's other ports, and leaves the internet reachable.

## Shape

Everything that runs Docker lives in the core crate (no Tauri), so the desktop app and `abundio-server` run the same code on their own Host.

| Module (core) | What |
| --- | --- |
| `shared_mcp.rs` | **Shared MCP servers** (ADR-0075): each Agent's MCP config (table `MCP_TABLE`), merged into the container home on ready and Copy now (Host wins, servers added inside stay, removals only of what the record `~/.abundio/mcp-copied.json` says Abundio copied); servers skipped with a reason when the container lacks their command or a path (`Probe`, `command -v` in the login shell) or their URL is the Host's localhost, after unwrapping `cmd /c` and translating Workspace paths (`PathMap`). OAuth logins of MCP servers are never copied (the user signs in inside); `Containers::home_files` serialises edits of the container home. |
| `container_store.rs` + migrations `027_workspace_containers.sql`, `028_container_copy_skills.sql`, `029_container_copy_mcp.sql` | Table `workspace_containers` (one row per Container workspace, cascade on Workspace delete): `enabled`, `source` (`project` / `default`), `container` name, `image` ref it was built from, `copy_skills` (copy the user's skills in on each start, on by default; replaces the unused `skills_offered`), `copy_mcp` (**Shared MCP servers**, on by default), `made_by` (the Workspace whose Agent made it with `worktree new`). |
| `docker.rs` | `Docker` trait: every Docker CLI call (`DockerCli` runs `docker --context <ctx> …`; tests use `FakeDocker`). Context listing and the local-only rule. |
| `container_image.rs` | Pure: the embedded Default image Dockerfile, the Agent layer Dockerfile (per built-in install line, per CPU), the helper image Dockerfile, image tags. |
| `devcontainer.rs` | Pure: read `.devcontainer/devcontainer.json` / `.devcontainer.json` (JSONC): `image`, `build.dockerfile` / `context` / `args`, `forwardPorts`, `containerEnv`, `postCreateCommand`, `remoteUser`; flags compose and features. |
| `container_paths.rs` | Pure: Host path ↔ container path (same path on macOS/Linux, `/workspace/<name>` on Windows). |
| `container_fence.rs` | Pure: the iptables script the helper runs (per-Workspace chain from `DOCKER-USER` and `INPUT`). |
| `container.rs` | `Containers`: the per-Workspace state machine (off → preparing → ready / failed / docker-unavailable / stopped), build log, prepare / stop / reset / remove, the exec target a pane spawns with, provisioning inside (hooks, Abundio skill, skills copy), per-container hook tokens. |
| `container_files.rs` | `HostPath` / `HostHome` (an Agent's config file on the Host, with its folder variables) and the `ContainerFiles` trait (`ExecFiles`). No logins are copied either way (ADR-0076: Agents sign in again inside). |
| `port_forward.rs` | Port forwards: the `ports` watcher protocol, the local listeners, the stream opener (local: `docker exec -i … abundio-server forward <port>`; remote: a Host-link stream). |

`abundio-server` gains `ports` (prints the container's listening TCP ports as JSON lines whenever they change) and `forward <port>` (pipes stdin/stdout to `127.0.0.1:<port>`). The matching static Linux binary is mounted read-only at `/opt/abundio/bin/abundio-server`.

## In the container

- One container per Workspace, named `abundio-` plus the Workspace name as a hostname (`abundio-project1`; `abundio-project1-2`, … when another container has that name), chosen when it is made and kept (recorded in its row) until Reset, even if the Workspace is renamed. Containers made before this keep `abundio-<first 12 of workspace id>`. Removal finds it by its `dev.abundio.workspace` and `dev.abundio.install` labels. Labels `dev.abundio.workspace`, `dev.abundio.profile`, `dev.abundio.version`. Network `abundio-<…>` (its own subnet). Home volume `abundio-home-<…>` at `/home/abundio` (or the dev container's `remoteUser` home).
- Images: on the Default image the Agent layer is `abundio-agents:<first 12 hex of its Dockerfile's SHA-256>`, one image every such Workspace with the same Agents shares (the hash changes with the Agents, the user ids, the CPU and the Default image). On a project's own dev container it is `abundio-workspace-<Workspace name as a hostname>:<hash>`, so `docker image ls` shows whose it is. The Default image is `abundio-default:<version>-<hash of its Dockerfile>`. Removing a Workspace or Reset untags its layer with a plain `docker image rm`, which Docker refuses while another container uses it, so the shared one goes with its last Workspace. Layers made before were `abundio-ws-<…>:latest` (removed the same way) or `abundio-layer:<…>` / `abundio-workspace-<…>` (the row's recorded image). A project's own Dockerfile still builds `abundio-proj-<first 12 of workspace id>:latest`. In the Fenced builder its Agent layer names it `abundio-project-base-<first 12 of workspace id>` (a bake's named context): per Workspace, so the layer's `FROM` line, and so its tag, never stands for two different bases.
- Fenced builder (ADR-0078): every build from a project's image (its Dockerfile, or the Agent layer on the image it names) runs in `abundio-build-<first 12 of workspace id>`, a `moby/buildkit:buildx-stable-1` container on the Workspace network (`--dns` its gateway), registered as the buildx builder of the same name (`--driver remote docker-container://…`). The network and its fence are made first. Kept for its cache and stopped after each build; removed (`buildx rm`, `rm -f`) with the Workspace and on Reset; made again when it is on another network. Without buildx, or when it cannot be made, `DOCKER_BUILDKIT=0 docker build --network <Workspace network>`.
- Build folder: `<data>/v3/containers/<first 12 of workspace id>/` holds the Dockerfiles built, `dockerfiles.json` (what the Container tab shows) and the home staging; removed with the Workspace and on Reset.
- Folder change: a container carries the label `dev.abundio.folder` (the Workspace folder it mounts). When the Workspace's folder changes, a running container is stopped and prepared again; a container whose label names another folder is removed and made again (its home volume stays). One with no label, made before, is kept.
- Deleting: a Workspace's or Profile's container record goes with its row, so the delete reads the records first and removes the containers only once the delete is done (a refused delete leaves them).
- Agent versions: nothing is pinned; each Agent is installed at its newest release when its install step runs. The Agent layer's Dockerfile has a `RUN echo "abundio: Agents of <stamp>"` line before the installs: the stamp is the ISO week (`2026-W49`), or the moment of the last Update Agents in this week (`<data>/v3/containers/agents-updated`, shared by the Host's Workspaces), so a changed stamp misses Docker's build cache and the first build of each week installs the newest releases. **Update Agents** (Workspace settings ▸ Container, while the container runs) runs the same install steps inside the running container (npm as root, install scripts as the user in its home, then the links), because the home volume hides what a new image puts there; it also moves the stamp, so the next build skips the cache. Script Agents also update themselves in the home volume; npm Agents only through Update Agents or a new container.
- PID 1 is `sleep infinity`; panes are `docker exec`.
- Mounts: the Workspace folder (same path; Windows: `/workspace/<name>`); for a linked worktree the main repository's `.git`; `/opt/abundio` read-only (shell integration, `abundio`, `abundio-env`, hook relay, `bin/abundio-server`).
- Prompt: Starship, in Omarchy's style (its `config/starship.toml`, MIT, credited in `container_image.rs`), installed by the Agent layer and set up by the wrapper rc files only when `ABUNDIO_CONTAINER` is set and the user has no `starship.toml` of their own. In bash, Starship's prompt hook is wrapped so our `command_end` still gets the command's status.
- User: `abundio` with the Host user's UID/GID and passwordless sudo, made by the Agent layer; a dev container's `remoteUser` wins.
- Env for a pane: everything the PTY gets today, with `ABUNDIO_HOOK_HOST` (`host.docker.internal`), `ABUNDIO_HOOK_PORT` (the loopback port on VM engines; the bridge listener's port on native Linux), `ABUNDIO_HOOK_TOKEN` (the container's own), `ABUNDIO_INTEGRATION_DIR=/opt/abundio/shell-integration`. Values travel in the `docker` CLI's own environment (`-e NAME` only), never on its argv.

## Host commands (all host-scoped, through `host_api`)

| Command | Args | Returns |
| --- | --- | --- |
| `container_get` | `workspaceId` | `ContainerInfo` |
| `container_set_enabled` | `workspaceId, enabled` | `ContainerInfo` |
| `container_prepare` | `workspaceId` | `ContainerInfo` (work continues in the background) |
| `container_stop` | `workspaceId` | `()` |
| `container_reset` | `workspaceId` | `ContainerInfo` |
| `container_copy_now` | `workspaceId` | `()` (skills, and MCP servers while `copy_mcp`) |
| `container_set_copy_skills` | `workspaceId, copy` | `ContainerInfo` |
| `container_set_copy_mcp` | `workspaceId, copy` | `ContainerInfo` (off removes what Abundio copied) |
| `container_log` | `workspaceId` | `string[]` |
| `container_dockerfiles` | `workspaceId` | `UsedDockerfile[]`: the Dockerfiles it was built from, in build order (Workspace settings ▸ Container and the build panel show them) |
| `container_agent_versions` | `workspaceId` | `AgentVersion[]`: each Agent turned on, with the first line of its `--version` in the running container (`null`: not installed) |
| `container_update_agents` | `workspaceId` | `ContainerInfo` with `agentsUpdating`: **Update Agents**, in the background; `container-changed` says when it ends (`agentsMessage` on failure) |
| `container_inherit` | `workspaceId, fromWorkspaceId, madeBy` | `boolean` (a new worktree Workspace of a Container workspace is one too; an existing record is kept) |
| `docker_contexts` | – | `DockerContext[]` |
| `docker_check` | `profileId` (routing only) | `{ installed, running, message }`: the note beside the Run in container switch |

```ts
type ContainerPhase = "off" | "stopped" | "preparing" | "ready" | "failed" | "dockerUnavailable" | "dockerMissing";
interface ContainerInfo {
  workspaceId: string;
  enabled: boolean;
  phase: ContainerPhase;
  container: string | null;      // name
  source: "project" | "default" | null;
  image: string | null;          // what it runs
  newerImage: boolean;           // a newer Default image exists
  message: string | null;        // the failure / unavailability reason
  copySkills: boolean;
  forwards: { containerPort: number; localPort: number }[];
}
interface DockerContext { name: string; endpoint: string; local: boolean; current: boolean }
```

Events (to the Profile's Clients): `container-changed` (`ContainerInfo`), `container-log` (`{ workspaceId, line }`).

Host setting: `dockerContext: string | null` (`None`: the current context, if local).

A pane spawn in a Container workspace that is not ready fails with `AbundioError::ContainerUnavailable`, whose message starts `Container not ready: ` (`CONTAINER_UNAVAILABLE_PREFIX` in ipc.ts). Nothing falls back to the Host.

## Boundaries the code keeps

- The fence is set before every `docker start`, and `postCreateCommand` runs only after it holds. The Host's address for the fence is resolved by Abundio's helper image, never by the project's image.
- A dev container `build.context` / `dockerfile` must resolve inside the Workspace folder.
- A linked worktree's main `.git` is mounted only when it is a real repository whose `worktrees/<name>/gitdir` points back at the Workspace folder.
- Containers see a copy of the shell integration scripts only (`containers/shell-integration`), never the Host panes' `ZDOTDIR`, where zsh may keep history.
- The Host never runs the `git` command line (fetch, pull) in a folder a container has had mounted: the container could have written its config and hooks. libgit2 reads stay. Those folders are recorded in the database when they are mounted (`container_writable_dirs`, kept after the Workspace is gone) and never worked out again from the worktree's `.git` file, which the container can rewrite.
- Containers carry `dev.abundio.install=<data folder>`; orphan cleanup touches only this install's.
- Reset removes and marks Stopped; the Window prepares again when the Workspace is open.

## Container firewall and Port forward choices (ADR-0077)

- `container_firewall.rs`: the rules (modes, domains, ranges, presets, Agents' sites, Host exceptions) and their check. `fence_resolver.rs`: the resolver (`abundio-server dns`), one `abundio-dns-<hash of its folder>` container per install and engine, on its own port (labelled `dev.abundio.dns-port`), reading `<data>/containers/dns/rules/<chain>.json` and writing `applied/` and `blocked/`.
- Every container is made with `--dns <gateway>`; the fence DNATs port 53 from its subnet to the resolver. Allow list mode accepts only addresses in `ABUNDIOOK-<id>`, which the resolver fills from its answers; `ABUNDIOAC-<id>` marks accepted connections with the fence's generation, so a rules change cuts what the new rules refuse.
- Rules live in `settings.container_firewall_default` (the Host default) and `workspace_containers.firewall` (NULL: the default). Port choices and policy in `workspace_containers.ports` (migration 031).
- Commands: `container_set_firewall`, `container_default_firewall`, `container_set_default_firewall`, `container_blocked_sites`, `container_set_port` (`null`: Not now), `container_set_port_policy`. Events: `container-port-ask`, `container-port-answered`, `container-default-firewall-changed`.
- A Port forward switched off closes its listener and its open connections.
- Tests on a real engine: `real_docker_firewall` and `real_docker_end_to_end` (opt-in, `ABUNDIO_DOCKER_TEST`, `ABUNDIO_SERVER_LINUX`).

## Frontend

- `stores/containerStore.ts`: `ContainerInfo` per Workspace, log lines, from the events.
- `NewWorkspaceDialog`: a "Run in container" switch.
- `WorkspaceSettingsDialog`: a Container section (switch, state, source, image, Reset container, the Copy my skills and Copy my MCP servers switches (applied on Done), Copy now, the last MCP copy's list, newer image note); switching with running panes confirms, then `restartWorkspacePtys`.
- Settings ▸ Containers: the Docker context picker (Host setting).
- Container icon on the Workspace row and the pane title bar, tooltip: name, state, forwards.
- `ContainerPanel` in place of the panes while preparing (log), failed (log + Retry) or Docker unavailable (Retry), like `MissingFolderPanel`.
- A small notice when a Port forward appears.
- Security review: the home volume is mounted at the Agent layer's own home (`ENV HOME` is set in the layer), never at the `$HOME` the project's image reports, and every `--mount` value is refused with a comma, quote or control character. A worktree made by a Container workspace's Agent is always a Container workspace, whatever its main worktree is; one the user switched off is refused, and the Window then starts nothing.

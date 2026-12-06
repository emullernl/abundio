# Abundio

A GPU-accelerated terminal multiplexer desktop app built with [Tauri v2](https://v2.tauri.app). Abundio is a home base for project-centric, AI-assisted development — a place to run your shells, your editor, your git workflow, and your AI coding agents side by side, all scoped to the project you're working on.

![Abundio screenshot](.github/assets/abundio-screenshot.png)

*The name comes from the Latin _abundō_ ("to overflow, abound") — Abundio is built for an **abundance of productivity**, giving you room to run an abundance of terminals, agents, and parallel work without leaving your project.*

Each **workspace** is bound to a project folder. Inside it you get a fast WebGL-rendered terminal that you can split into as many horizontal and vertical panes as you like and organize across multiple tabs — run a dev server in one pane, tail logs in another, and drive an AI agent in a third. Abundio has **first-class support for AI coding CLI agents** — Claude Code, GitHub Copilot CLI, Gemini CLI, Codex, OpenCode, Qwen Code, Kimi Code, Grok Build, Mistral Vibe, and Antigravity (see [Supported coding agents](#supported-coding-agents)): it auto-detects the ones installed on your `$PATH`, lets you define your own, and surfaces live activity status so you can see at a glance which agents are working.

Around the terminal sits a full development surface: a **file explorer** and Monaco-powered **code editor** for viewing and editing files, **git integration** with a changed-files panel and inline diffs, first-class **git worktree support** (worktrees of a repo are grouped together in the sidebar and you can create or remove them in-app), a **GitHub PR panel**, **full-text workspace search**, live **Markdown preview**, and a **notes** panel — plus the ability to hand the current workspace off to VS Code, Cursor, or a JetBrains IDE when you want a heavier editor. Terminal output is clickable (file paths printed by compilers, test runners, and agents open straight in the editor), scrollback is persisted across sessions, and an overview bar keeps a running count of your workspaces, agents, terminals, and open PRs. Abundio runs natively on macOS, Windows, and Linux.

![macOS](https://img.shields.io/badge/macOS-000000?logo=apple\&logoColor=white)
![Windows](https://img.shields.io/badge/Windows-0078D6?logo=windows\&logoColor=white)
![Linux](https://img.shields.io/badge/Linux-FCC624?logo=linux\&logoColor=black)

## Install

Download a pre-built binary for your platform from the [**latest release**](https://github.com/emullernl/abundio/releases/latest):

* **macOS** — grab the `.dmg`, open it, and drag Abundio into your Applications folder.
* **Windows** — run the `.msi` installer (or the `.exe` from the NSIS bundle).
* **Linux** — install the `.deb` (`sudo dpkg -i abundio_*.deb`) or run the `.AppImage` directly (`chmod +x` first).

See [all releases](https://github.com/emullernl/abundio/releases) for previous versions and changelogs. Prefer to build from source? See [Getting Started](#getting-started) below.

> **Note:** On macOS, Abundio is ad-hoc signed but not notarised, so the first time you open it macOS blocks it: open **System Settings → Privacy & Security** and click **Open Anyway** (on older macOS, right-click the app and choose **Open**). If you use environment variables, the Keychain asks for your password once to unlock Abundio's key; choose **Always Allow** and it stays quiet until the next update, which asks once more. On Windows, Abundio is not code-signed: click **More info → Run anyway** if SmartScreen warns you.

## Features

* **GPU-accelerated rendering** — WebGL-powered terminal via xterm.js with canvas fallback
* **Split panes** — Horizontal and vertical splits with recursive nesting
* **Tabs** — Multiple tabs per workspace, each with its own pane layout
* **Workspace management** — Persistent workspaces tied to project directories, stored in SQLite
* **AI agent support** — Auto-detects installed agents on your `$PATH` (see [Supported coding agents](#supported-coding-agents)), supports user-defined custom agents, and shows live activity status as agents work
* **Overview bar** — At-a-glance counts of workspaces, agents, terminals, and open PRs
* **Built-in code editor** — Monaco-powered editor for viewing and editing files
* **Live Markdown preview** — Side-by-side preview pane with Mermaid diagram rendering
* **File explorer** — Tree view with Nerd Font icons, image preview, and file operations
* **Notes** — Per-workspace notes editor in the side panel
* **Clickable file links in terminal** — Open file paths printed by tools (compilers, test runners, agents) directly in the editor
* **Git integration** — Changed files panel, branch selector, inline diff viewer
* **Git worktree support** — Worktrees of a repo appear as a grouped, primary-first set in the sidebar; create a new worktree (new or existing branch) or remove one without leaving the app, with optional per-repo setup commands run automatically in each new worktree
* **GitHub PR panel** — Review requests and your PRs via GitHub CLI
* **Workspace search** — Full-text search across project files with cancellation
* **External editor integration** — Detects and launches VS Code, Cursor, JetBrains IDEs, and others for the current workspace
* **Theming** — Multiple built-in themes (dark and light) with live switching
* **Scrollback persistence** — Terminal scrollback is saved and restored across sessions
* **Native macOS integration** — Overlay titlebar with traffic light controls
* **Cross-platform** — macOS, Windows, and Linux support
* **Command palette** — Quick access to actions via `Cmd+K` / `Ctrl+K`
* **Fleet Console** — Every running agent in the window as a grid of live, interactive terminals, labelled with its workspace, branch and status; spotlight one, zoom the rest, open or close workspaces, start new agents or relaunch the ones a closed workspace had, and jump back to an agent's workspace
* **Orchestrator** — One agent per profile you can simply ask what every other agent is doing, who needs you, or to pass a message along; it asks before it changes anything. Its view shows every open workspace's agents as a live organisation chart, with calls between agents flowing along it; click an agent to peek at its terminal, or open any workspace's files in its tabs. Agents can show you a file with `abundio file open`

### Fleet Console

![Fleet Console with 19 agents across 18 workspaces](.github/assets/fleet-console-screenshot.png)

*The Fleet Console (`Cmd+Shift+A` / `Ctrl+Shift+A`): every agent in the window at a glance. Each tile is the agent's live terminal — type into it, answer a waiting prompt, or fire a prompt action — with a coloured edge for its status, so the ones that need you stand out.*

### Orchestrator

![Orchestrator view with the agent graph, a Peek at one agent and the Orchestrator's answer](.github/assets/orchestrator-screenshot.png)

*The Orchestrator view (`Cmd+Shift+O` / `Ctrl+Shift+O`): every open workspace's agents as a live organisation chart. Click an agent to peek at its terminal and browse its files; ask the Orchestrator below what everyone is doing or who needs you.*

## Supported coding agents

Abundio ships built-in support for these AI coding CLI agents. Any that are installed on your `$PATH` are auto-detected — no configuration needed — and can be launched straight into a pane.

For all of them Abundio also registers **status hooks** in the agent's own configuration (opt-out via **Settings → Agent status hooks**), so the pane's status icon is driven by the agent's real lifecycle: working, waiting for your permission/input, finished, or failed — including holding "working" while background subagents are still running.

| Agent | CLI command | Live status via hooks |
| ----- | ----------- | :-------------------: |
| [Claude Code](https://docs.claude.com/en/docs/claude-code) | `claude` | ✅ |
| [GitHub Copilot CLI](https://github.com/github/gh-copilot) | `copilot` | ✅ |
| [Gemini CLI](https://github.com/google-gemini/gemini-cli) | `gemini` | ✅ |
| [Codex](https://github.com/openai/codex) | `codex` | ✅ |
| [OpenCode](https://opencode.ai/) | `opencode` | ✅ |
| [Qwen Code](https://github.com/QwenLM/qwen-code) | `qwen` | ✅ |
| [Kimi Code](https://github.com/MoonshotAI/kimi-code) | `kimi` | ✅ |
| [Grok Build](https://docs.x.ai/build/overview) | `grok` | ✅ |
| [Mistral Vibe](https://docs.mistral.ai/vibe/code/cli) | `vibe` | ✅ ¹ |
| [Antigravity](https://antigravity.google/docs/cli/reference/) | `agy` | ✅ ² |

¹ Vibe has no hook for "prompt submitted" or "waiting for approval", so Abundio reads those from the status prefix Vibe puts in its terminal title (`>> ` working, `? ` waiting); its one hook, `post_agent`, marks a finished turn. This needs Vibe's tab status setting (`experimental_enable_tab_status`, on by default).

² Antigravity fires no hook while an approval prompt ("Run this command?") waits, so Abundio reads that prompt from the pane's screen. Its hooks go in `~/.gemini/config/hooks.json`, under one entry named `abundio`.

Anything not on this list can still be added as a **custom agent** in Settings (name + command); custom agents get PATH detection and heuristic activity status, just not hook-driven status.

## Keyboard Shortcuts

Most shortcuts use `Cmd` on macOS where Windows/Linux use `Ctrl`. Some differ by more than that, to avoid keys the terminal, the code editor or the operating system already use — so check both columns.

| Action                           | macOS              | Windows/Linux                    |
| -------------------------------- | ------------------ | :------------------------------- |
| Split horizontal                 | `Cmd+Shift+H`      | `Ctrl+Alt+H`                     |
| Split vertical                   | `Cmd+Shift+V`      | `Ctrl+Alt+V`                     |
| Close pane                       | `Cmd+Shift+W`      | `Ctrl+Shift+W`                   |
| Copy (terminal)                  | `Cmd+C` (native)   | `Ctrl+Shift+C`                   |
| Paste (terminal)                 | `Cmd+V` (native)   | `Ctrl+Shift+V`                   |
| Focus pane on that side          | `Cmd+Shift+Arrow`  | `Ctrl+Shift+Arrow`               |
| Next / previous pane             | `Ctrl+Cmd+]` / `[` | `Ctrl+Tab` / `Ctrl+Shift+Tab`    |
| Command palette                  | `Cmd+K`            | `Ctrl+K`                         |
| File quickopen                   | `Cmd+P`            | `Ctrl+P`                         |
| Find in terminal                 | `Cmd+F`            | `Ctrl+F`                         |
| Search workspace                 | `Cmd+Shift+F`      | `Ctrl+Shift+F`                   |
| Toggle git panel                 | `Cmd+Shift+G`      | `Ctrl+Shift+G`                   |
| Toggle explorer panel            | `Cmd+Shift+E`      | `Ctrl+Shift+E`                   |
| Toggle notes panel               | `Cmd+Shift+K`      | `Ctrl+Shift+K`                   |
| Toggle markdown preview          | `Cmd+Shift+M`      | `Ctrl+Shift+M`                   |
| New workspace                    | `Cmd+Shift+N`      | `Ctrl+Shift+N`                   |
| Next / previous opened workspace | `Ctrl+Cmd+↓` / `↑` | `Ctrl+Shift+PageDown` / `PageUp` |
| Add worktree                     | `Cmd+Shift+B`      | `Ctrl+Shift+B`                   |
| New tab                          | `Cmd+T`            | `Ctrl+T`                         |
| Close tab                        | `Cmd+W`            | `Ctrl+W`                         |
| Next tab                         | `Cmd+Shift+]`      | `Ctrl+PageDown`                  |
| Previous tab                     | `Cmd+Shift+[`      | `Ctrl+PageUp`                    |
| Increase font size               | `Cmd+=`            | `Ctrl+=`                         |
| Decrease font size               | `Cmd+-`            | `Ctrl+-`                         |
| Save file                        | `Cmd+S`            | `Ctrl+S`                         |
| Open settings                    | `Cmd+,`            | `Ctrl+,`                         |
| Toggle Fleet Console             | `Cmd+Shift+A`      | `Ctrl+Shift+A`                   |
| Toggle Orchestrator view         | `Cmd+Shift+O`      | `Ctrl+Shift+O`                   |

> **Note:** The `Ctrl+Alt` split shortcuts can clash on some setups — a few
> Linux window managers reserve `Ctrl+Alt`+key, and on international keyboard
> layouts (e.g. Brazilian, Czech) `Ctrl+Alt` acts as `AltGr` and may type a
> character instead. If a split shortcut doesn't fire, that's usually why.

### In the Fleet Console

These apply only while the Fleet Console is on screen. Outside it, `Cmd+=` / `Cmd+-` change the font size as usual, and the spotlight and zoom-reset keys are left to the terminal.

| Action                                                   | macOS              | Windows/Linux                 |
| -------------------------------------------------------- | ------------------ | :---------------------------- |
| Spotlight the focused agent / back to grid               | `Cmd+Shift+Enter`  | `Ctrl+Shift+Enter`            |
| Zoom tiles in / out                                      | `Cmd+=` / `Cmd+-`  | `Ctrl+=` / `Ctrl+-`           |
| Reset tile zoom (75%)                                    | `Cmd+0`            | `Ctrl+0`                      |
| Focus the agent on that side                             | `Cmd+Shift+Arrow`  | `Ctrl+Shift+Arrow`            |
| Next / previous agent (moves the spotlight in Spotlight) | `Ctrl+Cmd+]` / `[` | `Ctrl+Tab` / `Ctrl+Shift+Tab` |

Layout shortcuts (split, new or close tab, panel toggles, switching workspaces) do nothing while the console is open; pane shortcuts such as close pane, copy, paste, find and the prompt-action digits act on the focused agent.

## Runtime requirements

Abundio shells out to a few external command-line tools at runtime. Only a shell is strictly required — the rest light up individual features and the app runs fine without them (those panels simply stay empty).

* **A login shell** (required) — the terminal spawns your `$SHELL` (defaults to `/bin/zsh`). This is the only hard requirement.
* **[`gh`](https://cli.github.com/) (GitHub CLI)** (optional) — powers the GitHub PR panel (review requests and your open PRs). Must be authenticated (`gh auth login`).

> **Note:** Abundio does **not** require the `git` CLI. All git functionality — the changes panel, branch selector, inline diffs, sidebar git chips, GitHub-remote detection, and worktree create/remove — runs in-process via a bundled libgit2.
* **AI coding agent CLIs** (optional) — any of the [supported coding agents](#supported-coding-agents). Abundio auto-detects whichever are on your `$PATH`; you can also define custom agents in Settings.

## Prerequisites

These are the tools needed to **build and run Abundio from source** (in addition to the runtime requirements above):

* **Node.js** >\= 20.19 (required by Vite 8)
* **pnpm** — `npm install -g pnpm`
* **Rust** — Install via [rustup](https://rustup.rs/)
* **Tauri v2 system dependencies** — See [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform (Xcode Command Line Tools on macOS, `webkit2gtk` + `libappindicator` on Linux)

## Getting Started

```bash
# Clone the repo
git clone <repo-url> && cd abundio

# Install frontend dependencies
pnpm install

# Run in development mode (starts Vite dev server + Tauri app)
pnpm tauri dev
```

The app's SQLite database is created automatically at `~/Library/Application Support/abundio/abundio.db` on first launch.

## Building

To build a production binary:

```bash
pnpm tauri build
```

This compiles the Rust backend in release mode and bundles the frontend into a native application. Build artifacts are output to `src-tauri/target/release/bundle/`:

* **macOS**: `.dmg` and `.app` in `bundle/dmg/` and `bundle/macos/`
* **Windows**: `.msi` installer in `bundle/msi/` and `.exe` in `bundle/nsis/`
* **Linux**: `.deb` in `bundle/deb/` and `.AppImage` in `bundle/appimage/`

The first build takes several minutes while Cargo compiles all Rust dependencies in release mode. Subsequent builds are incremental.

## Development

### Commands

```bash
pnpm tauri dev              # Run dev server (Vite + Tauri)
pnpm tauri build            # Build production binary
pnpm build                  # TypeScript check + Vite build
pnpm test                   # Run all Vitest tests
pnpm test -- path/to/file   # Run a single test file
pnpm check                  # Biome lint/format check
pnpm check:fix              # Biome auto-fix
```

```bash
cd src-tauri && cargo check           # Rust type check
cd src-tauri && cargo test            # Run all Rust tests
cd src-tauri && cargo test test_name  # Run a single Rust test
```

### Demo mode

Demo mode runs the app against in-memory mock fixtures instead of touching real
PTYs, git, GitHub, or the filesystem — useful for screenshots, screen
recordings, or contributor onboarding. It serves a curated set of workspaces,
agents, transcripts, and git state so the UI looks "alive" without any setup.

```bash
pnpm demo       # Tauri app with mock fixtures
pnpm demo:web   # Browser-only (Vite, no Tauri backend)
```

Both set `VITE_ABUNDIO_DEMO=true`. The mock layer lives in `src/lib/demo/`
(`mockInvoke`, `mockListen`, and the `fixtures`/`transcripts` it serves).

### Project Structure

```
abundio/
├── src/                # Frontend — React 19 + TypeScript
│   ├── components/     # UI: Terminal, Sidebar, Explorer, FileViewer, GitChanges, Search, OverviewBar, …
│   ├── hooks/          # React hooks (split pane, PTY lifecycle, workspace, drag-and-drop)
│   ├── lib/            # IPC, themes, terminal manager, keybindings, agent registry, file links
│   └── stores/         # Zustand stores (workspace, settings, git, search, explorer, agents, PRs)
├── src-tauri/          # Backend — Rust + Tauri v2
│   └── src/            # PTY manager, workspace store, agent registry + hooks, git/GitHub/search/file commands, dev-env detection
├── docs/               # Architecture decision records (ADRs) and design plans
├── scripts/            # Release helper (`pnpm run release`)
├── .github/workflows/  # CI: build, test, PR review, security scan
├── CLAUDE.md           # Reference for AI coding agents working in the repo
├── GLOSSARY.md          # Canonical domain-language definitions
├── package.json
└── biome.json
```

For a full module-by-module map, see [`CLAUDE.md`](CLAUDE.md).

### Tech Stack

| Layer     | Technology                                                        |
| --------- | ----------------------------------------------------------------- |
| Framework | Tauri v2                                                          |
| Backend   | Rust — portable-pty, rusqlite, crossbeam-channel, dashmap, notify, ignore |
| Frontend  | React 19, TypeScript 6, Vite 8                                    |
| Terminal  | xterm.js 6.x with WebGL addon                                     |
| Editor    | Monaco Editor                                                     |
| State     | Zustand 5                                                         |
| Styling   | Tailwind CSS v4, Framer Motion                                    |
| Linting   | Biome (tab indentation)                                           |
| Package   | pnpm                                                              |

### Architecture Overview

**Data flow:**

```
Terminal input → pty.write() IPC → crossbeam channel → OS thread → PTY stdin
PTY stdout → OS thread reads → base64 encode → Tauri event → xterm.write()
```

PTY management runs on dedicated OS threads (not async) using crossbeam channels. PTY output is base64-encoded before crossing the IPC boundary. The frontend receives events and writes raw bytes to xterm.js.

**Pane layout** is a recursive tree stored as JSON in SQLite:

```
PaneNode = Terminal { id, ptyId }
         | Split { id, direction, ratio, first: PaneNode, second: PaneNode }
```

Each workspace supports multiple tabs, with each tab maintaining its own pane layout tree.

### Key Conventions

* Rust errors use the `AbundioError` enum (thiserror + Serialize) — never `Result<T, String>`
* PTY data is binary: base64 over IPC, `Uint8Array` in the frontend — never treat as UTF-8 strings
* Resize events are debounced (100ms); layout persists to DB only on mouseup
* Empty `ptyId` in a layout node means "spawn PTY on first render"
* Shell is spawned with `-l -i` flags (login + interactive) with `TERM_PROGRAM=Abundio`
* Keybindings use capture phase to intercept before xterm.js
* Cross-platform keybindings: `Cmd` on macOS, `Ctrl` on Windows/Linux
* Biome enforces tab indentation — run `pnpm check:fix` before committing

## Onboarding Guide for New Developers

### 1. Environment Setup

```bash
# Install Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Install pnpm (if you don't have it)
npm install -g pnpm

# Install Xcode Command Line Tools (macOS)
xcode-select --install
```

### 2. Clone and Run

```bash
git clone <repo-url> && cd abundio
pnpm install
pnpm tauri dev
```

The first build will take a few minutes while Cargo compiles all Rust dependencies. Subsequent builds are incremental and much faster.

### 3. Where to Start Reading

1. **`GLOSSARY.md`** — Canonical domain language (Workspace, Pane, PTY, Tab, Agent, …). Read this first so terms aren't ambiguous later.
2. **`CLAUDE.md`** — Full architecture reference and module map.
3. **`src-tauri/src/lib.rs`** — App bootstrap: DB init, PTY manager, agent registry, file watcher.
4. **`src-tauri/src/commands.rs`** — All IPC commands the frontend can call.
5. **`src/lib/ipc.ts`** — Frontend-side typed wrappers for those commands.
6. **`src/components/Terminal/TerminalInstance.tsx`** — The core terminal component.
7. **`src/stores/workspaceStore.ts`** — Central state for workspaces, tabs, and pane layout.

### 4. Common Tasks

**Adding a new Tauri command:**

1. Add the handler in `src-tauri/src/commands.rs` returning `Result<T, AbundioError>`
2. Register it in the `.invoke_handler()` call in `src-tauri/src/lib.rs`
3. Add a typed wrapper in `src/lib/ipc.ts`

**Adding a new theme:**

1. Define the theme object in `src/lib/themes.ts`
2. It will automatically appear in the settings UI

**Adding a DB migration:**

1. Add a new SQL statement to `src-tauri/src/migrations.rs`
2. Migrations auto-apply on app startup

### 5. Development Tips

* Use `pnpm check` before pushing to catch lint/format issues early
* The Tauri dev server supports hot reload for frontend changes; Rust changes require a recompile
* The SQLite database can be inspected directly at `~/Library/Application Support/abundio/abundio.db`
* If Cargo isn't on your PATH, it's at `~/.rustup/toolchains/stable-x86_64-apple-darwin/bin/cargo`

## Releasing

Releases are triggered by git tags. A helper script bumps the version in all config files, commits, and tags:

```bash
pnpm run release 0.2.0        # bumps version, commits, creates v0.2.0 tag
git push --follow-tags         # triggers CI build for all platforms
```

This creates a draft [GitHub Release](../../releases) with macOS, Linux, and Windows artifacts. Review the draft on GitHub and publish when ready.

### Auto-updates

Abundio has a built-in updater (see [`docs/adr/0014-in-app-updater.md`](docs/adr/0014-in-app-updater.md)). Installed copies check `releases/latest/download/latest.json`, download in the background, and **install the update the next time the app quits** — so running terminals and agents are never interrupted (an opt-in "Restart now" is offered too). Because the updater only sees **published, non-prerelease** releases, **clicking _Publish_ on the GitHub draft is the act that ships the update to all users.** Updates can be turned off per-install under **Settings → Updates**.

The build signs each artifact with a dedicated Tauri updater key. This is separate from OS code-signing and is required for the updater to work — without it, signed-artifact verification fails.

#### One-time signing-key setup

1. **Generate the key pair** (do this once, locally):

   ```bash
   pnpm tauri signer generate -w ~/.tauri/abundio_updater.key
   ```

   Choose a password when prompted. This writes the private key to `~/.tauri/abundio_updater.key` and the public key to `~/.tauri/abundio_updater.key.pub`.

   > ⚠️ **Back up the private key somewhere safe (e.g. a password manager).** If it is lost, existing installs will reject every future update — there is no recovery short of shipping a manual reinstall.

2. **Add the public key to config.** Copy the contents of `~/.tauri/abundio_updater.key.pub` into `src-tauri/tauri.conf.json` → `plugins.updater.pubkey` (replacing the `REPLACE_WITH_TAURI_UPDATER_PUBLIC_KEY` placeholder). This is public — it's committed to the repo.

3. **Add the private key + password as GitHub Actions secrets.** The release workflow (`.github/workflows/build.yml`) reads these to sign artifacts. In the repo: **Settings → Secrets and variables → Actions → New repository secret** (direct link: `https://github.com/emullernl/abundio/settings/secrets/actions`), or via the `gh` CLI:

   ```bash
   gh secret set TAURI_SIGNING_PRIVATE_KEY < ~/.tauri/abundio_updater.key
   gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD   # prompts for the password (set empty if you chose no password)
   ```

   | Secret | Value |
   | --- | --- |
   | `TAURI_SIGNING_PRIVATE_KEY` | full contents of `~/.tauri/abundio_updater.key` |
   | `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | the password chosen in step 1 |

After this, every tagged release is signed automatically, and publishing the draft delivers it to users.

> **`TAURI_SIGNING_PRIVATE_KEY` vs `TAURI_SIGNING_PRIVATE_KEY_PATH`:** `signer generate` mentions both — they are two ways to point Tauri at the *same* private key, so set only one. `TAURI_SIGNING_PRIVATE_KEY` takes either the key's **contents** or a file path; `TAURI_SIGNING_PRIVATE_KEY_PATH` takes a file path. **In CI use `TAURI_SIGNING_PRIVATE_KEY` with the contents** (the file doesn't exist on the runner — that's why the `gh secret set … < …key` command pipes the contents in). The `_PATH` form is only convenient for signing a local build.

> **Note:** `bundle.createUpdaterArtifacts` is enabled, so a local `pnpm tauri build` will fail to sign unless the signing variables are set in your environment — for local builds, `export TAURI_SIGNING_PRIVATE_KEY_PATH=~/.tauri/abundio_updater.key` (plus `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`) is the easiest. Bundle signing is normally a CI-only concern.

## Privacy

Abundio does not collect your data. It has no analytics, no crash reporting and no tracking, and it has no account to sign in to.

**What stays on your computer.** Your Workspaces, layouts, notes, terminal history, settings and the activity numbers shown in the Statistics screen are kept in a local database on your machine. Environment variable values are encrypted, and the key is kept in your system's password store (the Keychain on macOS). None of this is sent anywhere.

**What goes over the network.** Abundio contacts only GitHub on its own:

- **Update check.** Every 6 hours, Abundio asks GitHub whether a newer version exists. You can turn this off in **Settings ▸ Updates** ("Automatically check for updates").
- **Release notes.** After an update, and when you open the release notes in **Settings ▸ Updates**, Abundio reads them from GitHub's API.

Like any web request, these show GitHub your IP address and the app's version (in the `User-Agent` header, for example `Abundio/4.2.2`). GitHub's own [privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement) covers what GitHub does with that.

**What happens only when you ask for it.** The pull request panel and GitHub issues use your own `gh` command-line tool and its login. Git fetch and pull talk to the remotes of your own repositories. Abundio sends nothing extra along with these.

**Remote Hosts (the app and `abundio-server`).** When you add a Remote Host, the Abundio app talks to the `abundio-server` program on that machine. All of it goes through your own `ssh` command, so it is encrypted and uses your SSH keys and `~/.ssh/config`. Abundio opens no network port of its own for this and has no relay or cloud service in between: the traffic goes straight from your computer to your machine.

- **Installing the server.** The server comes inside the app. Abundio copies it to the Host over `ssh`; neither the app nor the Host downloads it from the internet.
- **Passwords.** If `ssh` asks for a password or a key's passphrase, Abundio shows you the prompt and passes your answer to `ssh`. It does not save it.
- **What the server keeps.** Your Workspaces, layouts, terminal history and so on for that Host live on the Host, in `~/.abundio-server/data`. Its environment variable key is a file there that only your user can read.
- **On the Host itself.** The server listens only on a socket file that only your user can open, plus a port on `127.0.0.1` (reachable from that machine only) for agent hooks. It does not contact any outside service.

**Coding agents are separate programs.** Claude Code, Codex, Gemini CLI and the other agents you run inside Abundio are made by other companies. They send your prompts and code to their own services under their own privacy policies. Abundio does not see or change what they send.

## License

Abundio is dual-licensed under either of:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

at your option. See [LICENSE.md](LICENSE.md) for details.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Abundio shall be dual-licensed as above, without any additional terms or conditions.
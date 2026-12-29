# Abundio

**Run your own software factory.** Hand Abundio your issues and repeating chores. Coding agents build them on your own server, in sealed-off worktrees, while you sleep. You wake up to pull requests.

Abundio is a free and open source desktop app for macOS, Windows and Linux. It works with Claude Code, GitHub Copilot CLI, Gemini CLI, Codex, OpenCode, Qwen Code, Kimi Code, Grok Build, Mistral Vibe, Antigravity and Lumo Code, or an agent you add yourself.

![Abundio screenshot](.github/assets/abundio-screenshot.png)

## How the factory works

1. **Work goes in.** A [repeating task](https://emullernl.github.io/abundio/docs/features/repeating-tasks/) picks the next GitHub issue you labelled as ready, again and again. Or hand over a single issue yourself with [New task](https://emullernl.github.io/abundio/docs/features/new-task/).
2. **Agents build it.** Each issue gets its own git worktree. Run the agents on a [remote host](https://emullernl.github.io/abundio/docs/features/remote-hosts/) and they keep working while your computer sleeps. Run them in a [container](https://emullernl.github.io/abundio/docs/features/containers/) and they can work without asking, while your other files, SSH keys and logins stay out of reach.
3. **Pull requests come out.** Your task tells the agent to run the tests and review its own diff before it opens a pull request. An agent that gets stuck leaves its question on the issue, and the next run takes the next one.

**[Set up your software factory](https://emullernl.github.io/abundio/docs/get-started/software-factory/)** walks you through it, with an example task to copy.

## Also your daily workplace

You can work alongside your agents in the same app:

* **Workspaces** — each project folder gets its own fast, GPU-accelerated terminals in split panes and tabs, with a code editor, search and notes around them.
* **Every agent in view** — see live which agents are working, which are done and which are waiting for you. The [Fleet Console](https://emullernl.github.io/abundio/docs/features/fleet-console/) shows them all as live terminals, and the [Orchestrator](https://emullernl.github.io/abundio/docs/features/orchestrator/) is one agent you can ask about all the others.
* **Git and GitHub** — read diffs, manage [branches and worktrees](https://emullernl.github.io/abundio/docs/features/git-changes-and-worktrees/), and follow your [pull requests](https://emullernl.github.io/abundio/docs/features/pull-requests/).

*The name comes from the Latin _abundō_ ("to overflow, abound"): Abundio gives you room for an abundance of terminals, agents and parallel work.*

**📖 Read the [Abundio documentation](https://emullernl.github.io/abundio/docs/)** to get started and to look up any feature.

![macOS](https://img.shields.io/badge/macOS-000000?logo=apple\&logoColor=white)
![Windows](https://img.shields.io/badge/Windows-0078D6?logo=windows\&logoColor=white)
![Linux](https://img.shields.io/badge/Linux-FCC624?logo=linux\&logoColor=black)

## Install

Download a pre-built binary for your platform from the [**latest release**](https://github.com/emullernl/abundio/releases/latest):

* **macOS** — grab the `.dmg`, open it, and drag Abundio into your Applications folder.
* **Windows** — run the `.msi` installer (or the `.exe` from the NSIS bundle).
* **Linux** — install the `.deb` (`sudo dpkg -i abundio_*.deb`) or run the `.AppImage` directly (`chmod +x` first).

See [all releases](https://github.com/emullernl/abundio/releases) for previous versions and changelogs. The [install guide](https://emullernl.github.io/abundio/docs/get-started/install/) covers first-open steps and what else you need. Prefer to build from source? See [Getting Started](#getting-started) below.

> **Note:** On macOS, Abundio is ad-hoc signed but not notarised, so the first time you open it macOS blocks it: open **System Settings → Privacy & Security** and click **Open Anyway** (on older macOS, right-click the app and choose **Open**). If you use environment variables, the Keychain asks for your password once to unlock Abundio's key; choose **Always Allow** and it stays quiet until the next update, which asks once more. On Windows, Abundio is not code-signed: click **More info → Run anyway** if SmartScreen warns you.

## Documentation

The user documentation lives in [`docs/guide/`](docs/guide/) and is published at **[emullernl.github.io/abundio/docs](https://emullernl.github.io/abundio/docs/)**, always for the latest release:

* [Get started](https://emullernl.github.io/abundio/docs/get-started/install/) — install, your first Workspace, your first Agent, and [your software factory](https://emullernl.github.io/abundio/docs/get-started/software-factory/)
* [Basics](https://emullernl.github.io/abundio/docs/basics/workspaces-and-profiles/) — Workspaces and Profiles, panes and tabs, Agents and status icons
* Features — [Fleet Console](https://emullernl.github.io/abundio/docs/features/fleet-console/), [Orchestrator](https://emullernl.github.io/abundio/docs/features/orchestrator/), [New task](https://emullernl.github.io/abundio/docs/features/new-task/), [repeating tasks](https://emullernl.github.io/abundio/docs/features/repeating-tasks/), [git and worktrees](https://emullernl.github.io/abundio/docs/features/git-changes-and-worktrees/), [remote hosts](https://emullernl.github.io/abundio/docs/features/remote-hosts/), [containers](https://emullernl.github.io/abundio/docs/features/containers/) and more
* Reference — [keyboard shortcuts](https://emullernl.github.io/abundio/docs/reference/keyboard-shortcuts/), [supported agents](https://emullernl.github.io/abundio/docs/reference/supported-agents/), [settings](https://emullernl.github.io/abundio/docs/reference/settings/)

In the app: **Help ▸ Abundio Documentation**, or *Open Abundio Documentation* in the command palette.

## Prerequisites

These are the tools needed to **build and run Abundio from source** (in addition to [what the app itself needs](https://emullernl.github.io/abundio/docs/get-started/install/)):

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

For a beta, use a version like `0.3.0-beta.1`. Its release is marked as a pre-release, so only users who turned on **Get beta versions** are offered it. When the beta is good, release the same code as `0.3.0`. See [ADR-0092](docs/adr/0092-beta-channel-through-github-prereleases-chosen-in-the-app.md).

This creates a draft [GitHub Release](../../releases) with macOS, Linux, and Windows artifacts. Review the draft on GitHub and publish when ready.

### Auto-updates

Abundio has a built-in updater (see [`docs/adr/0014-in-app-updater.md`](docs/adr/0014-in-app-updater.md)). Installed copies check `releases/latest/download/latest.json`, download in the background, and **install the update the next time the app quits** — so running terminals and agents are never interrupted (an opt-in "Restart now" is offered too). Because the updater only sees **published, non-prerelease** releases, **clicking _Publish_ on the GitHub draft is the act that ships the update to all users** (a beta: to the users who asked for betas). Updates can be turned off per-install under **Settings → Updates**.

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
/**
 * Demo-mode replacement for Tauri's `invoke`. Returns in-memory fixtures for
 * every command the command table (`commands.ts`) marks `answer`, does
 * nothing for those it marks `inert` (so the real DB / git / GitHub /
 * filesystem / PTYs are never touched), and on `pty_spawn` schedules the
 * pane's canned transcript and seeds its activity (status icon) state.
 *
 * Keyed off the stable **paneId** (`pty_spawn`'s `logId` arg), because
 * `workspaceStore.loadWorkspaces` clears layout ptyIds on load.
 */
import { commandEntry } from "../commands";
import type { MarkdownView, OrchestratorFileTab } from "../ipc";
import { RESYNC_MARK } from "../ptyResync";
import type { RepeatingAction, RepeatingTaskInput } from "../repeatingTasks";
import { inOrder } from "../tabOrder";
import type { PromptActionRow } from "../types";
import * as fixtures from "./fixtures";
import { publish } from "./mockBus";
import * as repeating from "./repeating";
import { seedPaneActivity } from "./seed";
import * as telemetry from "./telemetry";
import { DEMO_FALLBACK, encodeBase64, TRANSCRIPTS } from "./transcripts";

type Args = Record<string, unknown> | undefined;

/** A telemetry command's Statistics filter arguments. */
function demoFilter(args: Record<string, unknown>): {
	agentIds?: string[];
	workspaceIds?: string[];
} {
	const list = (v: unknown) =>
		Array.isArray(v) ? v.map((x) => String(x)) : undefined;
	return {
		agentIds: list(args.agentIds),
		workspaceIds: list(args.workspaceIds),
	};
}

const warned = new Set<string>();
/** Log a dev-facing warning at most once per key, so a contributor poking at a
 *  demo-disabled command isn't spammed (or left wondering why nothing happens). */
function warnOnce(key: string, message: string): void {
	if (warned.has(key)) return;
	warned.add(key);
	console.warn(message);
}

/**
 * Prompt actions for the demo, mutable for the session.
 *
 * Deliberately a small, plausible set rather than an empty list: a real install
 * seeds none (a stock "/review" would assume a slash command only some installs
 * have), but a demo whose headline feature renders nothing shows nothing.
 */
const demoPromptActions: PromptActionRow[] = [
	{
		id: "demo-action-review",
		name: "Review changes",
		body: "/review",
		scopeKind: "set",
		scopeAgentIds: ["claude"],
		paramsJson: "{}",
		showInBar: true,
		position: 0,
		createdAt: 0,
		updatedAt: 0,
	},
	{
		id: "demo-action-explain",
		name: "Explain",
		body: "Explain what {{symbol}} does and where it is used.",
		scopeKind: "all",
		scopeAgentIds: [],
		paramsJson: JSON.stringify({ symbol: { type: "text" } }),
		showInBar: true,
		position: 1,
		createdAt: 0,
		updatedAt: 0,
	},
	{
		id: "demo-action-test",
		name: "Write a test",
		body: "Write a unit test for {{target}}.\n\n{{thorough}}",
		scopeKind: "all",
		scopeAgentIds: [],
		paramsJson: JSON.stringify({
			target: { type: "text" },
			thorough: {
				type: "toggle",
				onText: "Cover the edge cases exhaustively.",
				offText: "Keep it to the happy path.",
			},
		}),
		showInBar: true,
		position: 2,
		createdAt: 0,
		updatedAt: 0,
	},
	// The Orchestrator's suggested questions, as a real install seeds them
	// (prompt_actions::ORCHESTRATOR_ACTIONS, ADR-0057).
	...(
		[
			[
				"What is everyone doing?",
				"Give me a short overview of every agent in this profile: what each one is working on and how far along it is.",
			],
			[
				"Who needs me?",
				"Which agents are waiting for me or have finished and need a look? List them, most urgent first, and say what each one needs.",
			],
			[
				"Summarise today",
				"Summarise what the agents in this profile got done today, by workspace, in plain words.",
			],
		] as const
	).map(
		([name, body], i): PromptActionRow => ({
			id: `demo-action-orchestrator-${i}`,
			name,
			body,
			scopeKind: "orchestrator",
			scopeAgentIds: [],
			paramsJson: "{}",
			showInBar: true,
			position: 3 + i,
			createdAt: 0,
			updatedAt: 0,
		}),
	),
];

/** paneId → the PTY the demo last "spawned" for it: what a close asks
 *  about (`workspace_close_check`). */
const demoPtyByPane = new Map<string, string>();

const DEMO_HOST_STATE = {
	active: "working",
	ready: "ready",
	waiting: "waiting",
	error: "error",
	idle: "idle",
} as const;

/** The demo has one Window and no Host: nothing is open elsewhere, and its
 *  terminals' statuses are the fixtures' (ADR-0097). */
function demoCloseCheck(workspaceId: string) {
	return {
		openElsewhere: false,
		ptys: (fixtures.panesByWorkspace[workspaceId] ?? []).flatMap((paneId) => {
			const ptyId = demoPtyByPane.get(paneId);
			const spec = fixtures.agentPanes[paneId];
			if (!ptyId || !spec) return [];
			return [
				{
					ptyId,
					state: DEMO_HOST_STATE[spec.state],
					mode: spec.mode,
					shellCommandRunning: spec.mode === "shell" && spec.state === "active",
				},
			];
		}),
	};
}

function seedPane(paneId: string, ptyId: string): void {
	demoPtyByPane.set(paneId, ptyId);
	publish(`pty-status-${ptyId}`, { type: "running" });

	// Panes the user creates at runtime (new tab, split, launch picker) aren't
	// in the fixtures — show a "demo mode" banner instead of a blank terminal
	// that reports `running` forever.
	const spec = fixtures.agentPanes[paneId];
	if (!spec) {
		publish(`pty-output-${ptyId}`, { data: encodeBase64(DEMO_FALLBACK) });
		return;
	}

	const transcript = TRANSCRIPTS[spec.transcript];
	if (transcript) {
		publish(`pty-output-${ptyId}`, { data: encodeBase64(transcript) });
	}

	seedPaneActivity(ptyId, paneId, spec);
}

const demoOrchestratorTabs: OrchestratorFileTab[] = [];

/** The Orchestrator Agent picked in this demo session (ADR-0057). */
let demoOrchestratorAgent: string | null = null;

/** A 1x1 PNG, base64: the demo image hand-off preview. */
const DEMO_PASTED_PNG =
	"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

export function mockInvoke<T>(cmd: string, args?: Args): Promise<T> {
	try {
		return Promise.resolve(dispatch(cmd, args ?? {}) as T);
	} catch (e) {
		// A refusal, as Rust answers one.
		return Promise.reject(e);
	}
}

function dispatch(cmd: string, args: Record<string, unknown>): unknown {
	if (commandEntry(cmd)?.demo === "inert") return undefined;
	switch (cmd) {
		// ── Profiles ──
		case "profile_list":
			return fixtures.profiles;
		case "get_active_profile_for_window":
			return fixtures.ACTIVE_PROFILE_ID;
		case "get_profile_ownership_map":
			return {};
		case "profile_create":
			return fixtures.profiles[0];

		// ── Workspaces / tabs / notes ──
		case "workspace_list":
			return fixtures.workspaces;
		// A new Workspace of its own, so New Workspace and Agent control's
		// `workspace add` show what they made.
		case "workspace_create": {
			const id = `demo-ws-${crypto.randomUUID()}`;
			return {
				...fixtures.workspaces[0],
				id,
				name: String(args.name ?? "Workspace"),
				rootFolder: String(args.rootFolder ?? "/Users/demo"),
				baseBranch: null,
				lastBranch: null,
				position: 1000,
				tabs: [
					{
						id: `${id}-tab-0`,
						workspaceId: id,
						name: "Main",
						layoutJson: JSON.stringify({
							type: "terminal",
							id: `${id}-pane-0`,
							ptyId: "",
						}),
						position: 0,
						createdAt: 0,
						updatedAt: 0,
					},
				],
			};
		}
		// The demo picks its own Workspaces (useDemoBootstrap).
		case "workspace_restore_set":
			return { opened: [], active: null };
		case "workspace_missing_folders":
			return [];
		case "workspace_close_check":
			return demoCloseCheck(String(args.id ?? ""));
		case "workspace_close": {
			// The demo has no other Window: one counted on has gone.
			if (args.onlyIfKept) return "wouldEnd";
			for (const paneId of fixtures.panesByWorkspace[String(args.id ?? "")] ??
				[]) {
				demoPtyByPane.delete(paneId);
			}
			return "ended";
		}
		// A demo folder clashes only with a demo Workspace already there.
		case "workspace_folder_check": {
			const path = String(args.rootFolder ?? "").replace(/\/+$/, "");
			const taken = fixtures.workspaces.find(
				(w) => w.rootFolder === path && w.profileId === args.profileId,
			);
			return {
				takenBy: taken ? { id: taken.id, name: taken.name } : null,
				orchestrator: false,
				otherProfiles: [],
			};
		}
		// The demo has no Orchestrator Agent until the user picks one.
		case "orchestrator_ensure":
			return fixtures.orchestratorWorkspace;
		case "orchestrator_agent_get":
			return demoOrchestratorAgent;
		// The Orchestrator folder stays put in the demo.
		case "orchestrator_folder_get":
		case "orchestrator_folder_set":
			return {
				path: fixtures.orchestratorWorkspace.rootFolder,
				isDefault: true,
				defaultPath: fixtures.orchestratorWorkspace.rootFolder,
			};
		// Orchestrator file tabs live for the demo session only.
		case "orchestrator_tabs_list":
			return { tabs: demoOrchestratorTabs, selected: null };
		case "orchestrator_tab_add": {
			const tab = args?.tab as Record<string, unknown>;
			const same = demoOrchestratorTabs.find(
				(t) =>
					t.workspaceId === tab.workspaceId &&
					t.kind === tab.kind &&
					t.path === tab.path,
			);
			if (same) {
				if (tab.view) same.view = tab.view as MarkdownView;
				return same;
			}
			const made = {
				id: `demo-tab-${demoOrchestratorTabs.length + 1}`,
				workspaceId: String(tab.workspaceId),
				kind: tab.kind as "file" | "diff" | "commit",
				path: String(tab.path),
				commitOid: (tab.commitOid as string | null) ?? null,
				view: (tab.view as MarkdownView | null) ?? null,
			};
			demoOrchestratorTabs.push(made);
			return made;
		}
		case "orchestrator_tab_remove": {
			const i = demoOrchestratorTabs.findIndex((t) => t.id === args?.id);
			if (i >= 0) demoOrchestratorTabs.splice(i, 1);
			return undefined;
		}
		case "orchestrator_tab_reorder": {
			const ids = args?.ids as string[];
			demoOrchestratorTabs.splice(
				0,
				demoOrchestratorTabs.length,
				...inOrder(demoOrchestratorTabs, ids),
			);
			return demoOrchestratorTabs.map((t) => t.id);
		}
		case "orchestrator_tab_set_view": {
			const t = demoOrchestratorTabs.find((x) => x.id === args?.id);
			if (t) t.view = args?.view as MarkdownView;
			return undefined;
		}
		case "orchestrator_agent_set":
			demoOrchestratorAgent = (args?.agentId as string | null) ?? null;
			return undefined;
		case "tab_list": {
			const ws = fixtures.workspaces.find((w) => w.id === args.workspaceId);
			return ws?.tabs ?? [];
		}
		// The store keeps the Tabs of a demo session; the order stands as sent.
		case "tab_reorder":
			return args.ids;
		case "tab_create": {
			// A fresh Tab with one fresh terminal pane. Returning an existing Tab
			// here would duplicate its pane ids across two layouts.
			const id = crypto.randomUUID();
			return {
				id,
				workspaceId: String(args.workspaceId ?? ""),
				name: String(args.name ?? "Terminal"),
				layoutJson: JSON.stringify({
					type: "terminal",
					id: crypto.randomUUID(),
					ptyId: "",
				}),
				position: 0,
				createdAt: Date.now(),
				updatedAt: Date.now(),
			};
		}
		case "note_get":
			return { content: "", revision: 0 };
		// ── Repeating tasks (ADR-0103) ──
		case "repeating_tasks_list":
			return repeating.list();
		case "repeating_task_runs":
			return repeating.runs(String(args.taskId));
		case "repeating_task_create":
			return repeating.create(
				String(args.workspaceId),
				args.task as RepeatingTaskInput,
			);
		case "repeating_task_update":
			return repeating.update(
				String(args.taskId),
				args.task as RepeatingTaskInput,
			);
		case "repeating_task_act":
			return repeating.act(String(args.taskId), args.action as RepeatingAction);
		case "repeating_notices_claim":
			return [];
		case "agent_signals_list":
			return [];

		// ── Git ──
		case "git_fetch_bundle":
			return fixtures.gitBundleForCwd(String(args.cwd ?? ""));
		case "git_fetch_upstream":
			return { kind: "noUpstream" };
		case "git_pull_ff":
			return {
				kind: "refused",
				reason: "noUpstream",
				files: [],
				upstream: null,
				outgoing: 0,
				incoming: 0,
			};
		case "git_changed_files":
			return fixtures.gitBundleForCwd(String(args.cwd ?? "")).changedFiles;
		case "git_branch_info":
			return fixtures.gitBundleForCwd(String(args.cwd ?? "")).branchInfo;
		case "git_list_branches":
			return fixtures.branchesForCwd[String(args.cwd ?? "")] ?? ["main"];
		case "git_status_fingerprint":
			return fixtures.gitBundleForCwd(String(args.cwd ?? "")).statusFingerprint;
		case "git_file_diff": {
			const filePath = String(args.filePath ?? "");
			return (
				fixtures.fileDiffs[filePath] ?? {
					filePath,
					original: "",
					modified: fixtures.fileContents[filePath] ?? "",
				}
			);
		}
		case "git_commit_files":
			return fixtures.commitFilesByOid[String(args.oid ?? "")] ?? [];
		case "git_commit_file_diff": {
			const filePath = String(args.filePath ?? "");
			return (
				fixtures.fileDiffs[filePath] ?? {
					filePath,
					original: "",
					modified: fixtures.fileContents[filePath] ?? "",
				}
			);
		}
		case "git_conflict_file":
			return fixtures.conflictFile(
				String(args.cwd ?? ""),
				String(args.filePath ?? ""),
			);
		case "git_stage_path":
			warnOnce("git_stage_path", "[demo] staging is disabled");
			return undefined;
		case "git_workspaces_summary": {
			const requests =
				(args.requests as { workspaceId: string; cwd: string }[]) ?? [];
			return requests.map((r) =>
				fixtures.workspaceSummary(r.workspaceId, r.cwd),
			);
		}

		// ── Worktrees (demo treats every repo as a lone main worktree) ──
		case "list_repo_worktrees":
			return [];
		case "worktree_add":
			return {
				path: String(args.path ?? ""),
				branch: String(args.branch ?? ""),
				isPrimary: false,
				exists: true,
			};
		case "worktree_dirty":
			return false;
		case "worktree_removals_list":
			return [];

		// ── GitHub (app-global PR poller, ADR-0019) ──
		case "pr_poller_snapshot":
			// One account-wide payload; the panel filters All-vs-Repo client-side
			// using the repo slug below. Demo mode has no Hosts, so nothing is
			// hidden and no Host-account PRs exist.
			return {
				...fixtures.ghStatus,
				reviewRequested: fixtures.allReviewPrs,
				mine: fixtures.allMyPrs,
				error: null,
				unreadError: null,
				notVisible: [],
				hosts: [],
				complete: true,
			};
		case "gh_list_issues":
			return [
				{
					number: 214,
					title: "Split view loses scroll position on resize",
					url: "https://github.com/acme/app/issues/214",
					updatedAt: "2026-09-20T10:00:00Z",
					labels: ["bug"],
					assignedToMe: true,
				},
				{
					number: 209,
					title: "Add CSV export to the reports page",
					url: "https://github.com/acme/app/issues/209",
					updatedAt: "2026-09-18T10:00:00Z",
					labels: ["enhancement"],
					assignedToMe: false,
				},
			];
		case "git_repo_slug":
			return fixtures.repoForCwd(String(args.cwd ?? ""));
		case "git_snapshot_worktree":
			return null;
		case "git_diff_trees":
			return { additions: 0, deletions: 0, files: 0 };

		// ── Filesystem (reads) ──
		case "fs_list_dir":
			return fixtures.listDir(String(args.path ?? ""));
		case "fs_home_dir":
			return fixtures.DEMO_HOME;
		case "fs_roots":
			return ["/"];
		case "fs_list_files":
			return fixtures.fileEntries(String(args.rootPath ?? ""));
		case "fs_index_workspace_files":
			return fixtures.fileIndex(String(args.rootPath ?? ""));
		case "fs_read_file":
			return fixtures.readFile(String(args.path ?? ""));
		case "fs_file_exists":
			return true;
		case "fs_search":
			warnOnce("fs_search", "[demo] workspace search is disabled");
			return { files: [], totalMatches: 0, truncated: false };

		// ── Filesystem (mutations / side effects) — inert ──
		case "fs_create_folder":
			fixtures.addDemoFolder(String(args.path ?? ""));
			return undefined;

		// ── PTY ──
		case "pty_spawn": {
			const ptyId = String(args.ptyId ?? "");
			const paneId = String(args.logId ?? "");
			seedPane(paneId, ptyId);
			return ptyId;
		}
		case "pty_read_log":
		case "pty_read_snapshot":
			return null;
		// Echo what was written back onto the pane's output channel, so a Prompt
		// action fired in the demo visibly types into the fake agent instead of
		// doing nothing at all. Not a raw echo: the bracketed-paste wrappers
		// would render as stray text, and a bare `\r` would return the cursor to
		// column zero so the next output overwrote what was just "typed".
		//
		// This changes demo typing generally — today typing into a demo pane does
		// nothing — which is an improvement, but is broader than Prompt actions.
		case "pty_write": {
			const ptyId = String(args.ptyId ?? "");
			const raw = String(args.data ?? "");
			if (!ptyId || !raw) return undefined;
			const echo = raw
				// biome-ignore lint/suspicious/noControlCharactersInRegex: terminal escapes
				.replace(/\u001b\[20[01]~/g, "")
				.replace(/\r\n?/g, "\r\n");
			if (echo) publish(`pty-output-${ptyId}`, { data: encodeBase64(echo) });
			return undefined;
		}
		case "pty_redraw":
			return undefined;
		// As a Host does it (ADR-0099): the cleared screen in the pane's output.
		case "pty_clear": {
			const ptyId = demoPtyByPane.get(String(args.paneId ?? ""));
			if (!ptyId) return null;
			publish(`pty-output-${ptyId}`, {
				data: encodeBase64(new TextDecoder().decode(RESYNC_MARK)),
			});
			return ptyId;
		}
		case "pty_read_screen":
			return [];

		// ── Agents / system ──
		case "list_installed_agent_commands": {
			const requested = (args.commands as string[]) ?? [];
			return requested.filter((c) => fixtures.installedAgentCommands.has(c));
		}
		// The demo's agent set is curated, so seeding must never run against it
		// — and the demo has no install to seed anyway. See ADR-0037.
		case "agents_claim_seeding":
			return false;
		case "agents_path_is_resolved":
			return true;
		case "ensure_agent_hooks":
			// Demo never touches the filesystem; pretend nothing needed provisioning.
			return false;
		case "agent_hook_status":
			return fixtures.agentHookStatuses ?? [];

		// ── Agent control (ADR-0054) — no `abundio` calls arrive in the demo ──
		case "agent_control_enabled":
			return true;
		// No other Window in the demo: the local check is the whole answer.
		case "agent_handle_check":
			return { ok: true };
		case "agent_handle_default":
			return `${(args?.prefix as string | undefined) ?? "Agent"} 1`;
		case "agent_skill_status":
			// Demo never touches the filesystem: show where the skill would go.
			return [
				{
					location: "shared",
					path: "~/.agents/skills/abundio",
					state: "installed",
				},
				{
					location: "claude",
					path: "~/.claude/skills/abundio",
					state: "linked",
				},
				{
					location: "lumo",
					path: "~/.lumo/skills/abundio",
					state: "linked",
				},
			];

		// ── Agent Turn telemetry — synthesised demo dataset ──
		case "telemetry_buckets":
			return telemetry.telemetryBuckets(
				String(args.profileId ?? ""),
				Number(args.fromMs ?? 0),
				Number(args.toMs ?? 0),
				String(args.bucket ?? "day"),
				String(args.groupBy ?? "none"),
				demoFilter(args),
			);
		case "telemetry_totals":
			return telemetry.telemetryTotals(
				String(args.profileId ?? ""),
				Number(args.fromMs ?? 0),
				Number(args.toMs ?? 0),
				demoFilter(args),
			);
		case "telemetry_models":
			return telemetry.telemetryModels(
				String(args.profileId ?? ""),
				Number(args.fromMs ?? 0),
				Number(args.toMs ?? 0),
				demoFilter(args),
			);
		case "telemetry_list_turns":
			return telemetry.telemetryListTurns(
				String(args.profileId ?? ""),
				Number(args.fromMs ?? 0),
				Number(args.toMs ?? 0),
				demoFilter(args),
			);
		case "telemetry_dimensions":
			return telemetry.telemetryDimensions(
				String(args.profileId ?? ""),
				Number(args.fromMs ?? 0),
				Number(args.toMs ?? 0),
			);

		// ── Updater — inert in demo (never touches the network) ──
		case "updater_check":
			return null;
		case "updater_status":
			return { staged: null, available: null };
		case "updater_release_notes":
			return { releases: [fixtures.appReleaseNote], hasMore: false };
		case "plugin:app|version":
			return fixtures.appVersion;

		case "list_system_fonts":
			return fixtures.systemFonts;
		case "list_available_shells":
			return fixtures.availableShells;
		case "default_shell":
			return "/bin/zsh";
		case "list_dev_environments":
			return fixtures.devEnvironments;

		// ── Prompt actions ──
		// Served from an in-memory list so the Action bar, the parameter dialog
		// and the Settings section all render. Writes are accepted and kept for
		// the session; nothing is persisted.
		case "prompt_actions_list":
			return demoPromptActions;
		case "prompt_action_create": {
			const input = (args.action ?? {}) as Record<string, unknown>;
			const row = {
				id: `demo-action-${demoPromptActions.length + 1}`,
				name: String(input.name ?? "Untitled"),
				body: String(input.body ?? ""),
				scopeKind: (input.scopeKind as "all" | "set" | "orchestrator") ?? "all",
				scopeAgentIds: (input.scopeAgentIds as string[]) ?? [],
				paramsJson: String(input.paramsJson ?? "{}"),
				showInBar: input.showInBar !== false,
				position: demoPromptActions.length,
				createdAt: 0,
				updatedAt: 0,
			};
			demoPromptActions.push(row);
			publish("prompt-actions-changed", undefined);
			return row;
		}
		case "prompt_action_update": {
			const id = String(args.id ?? "");
			const patch = (args.updates ?? {}) as Record<string, unknown>;
			const row = demoPromptActions.find((a) => a.id === id);
			if (!row) throw new Error(`Not found: prompt action ${id}`);
			Object.assign(row, patch);
			publish("prompt-actions-changed", undefined);
			return row;
		}
		case "prompt_action_delete": {
			const id = String(args.id ?? "");
			const at = demoPromptActions.findIndex((a) => a.id === id);
			if (at >= 0) demoPromptActions.splice(at, 1);
			publish("prompt-actions-changed", undefined);
			return undefined;
		}
		case "prompt_actions_reorder": {
			const ids = (args.ids as string[]) ?? [];
			for (const [i, id] of ids.entries()) {
				const row = demoPromptActions.find((a) => a.id === id);
				if (row) row.position = i;
			}
			demoPromptActions.sort((a, b) => a.position - b.position);
			publish("prompt-actions-changed", undefined);
			return undefined;
		}
		// An attachment cannot really be saved in `demo:web` — a browser File has
		// no filesystem path, and paths are the whole mechanism (ADR-0038). Hand
		// back a canned path so the dialog looks complete in a screenshot while
		// being honest that nothing was written.
		case "prompt_attachment_from_clipboard":
			return ["/Users/demo/Screenshots/login-error.png"];

		// ── Environment variables — inert in demo ──
		// Demo mode never touches the OS credential store, so every Workspace
		// reports one empty injected Bundle and no key error. Enough for the
		// settings dialog to render without throwing.
		case "env_list":
			return {
				bundles: [
					{
						id: "demo-bundle",
						workspaceId: String(args.workspaceId ?? ""),
						name: "default",
						injected: true,
						position: 0,
						varCount: 0,
						inherited: false,
					},
				],
				selectedBundle: "default",
				vars: [],
				keyError: null,
				bytesUsed: 0,
				bytesBudget: 65536,
			};
		case "env_injected_summary":
			// Matches the `env_list` mock above: the demo bundle IS injected, it
			// is just empty — so the status pill correctly stays hidden.
			return { bundle: "default", varCount: 0, inherited: false };

		case "env_retry_key":
			return true;
		case "env_vars_reveal":
			return "";
		// The demo has no keychain and writes no files, so an export is refused
		// the same way a locked one would be — never a silent success that
		// promises a file on disk.
		case "env_export_to_path":
		case "env_export_to_local_path":
			throw "Export is unavailable in the demo.";

		// File windows are real OS windows (ADR-0046); the browser demo has
		// none, so opening one does nothing and nothing is ever unsaved.
		case "file_windows_dirty":
		case "file_windows_list":
			return [];

		// No clipboard in the demo: the Paste tray never fills.
		case "clipboard_image_peek":
			return null;
		case "clipboard_is_image_paste":
			return false;
		// The remote and container image hand-off: a canned path in the
		// container's Pasted image cache and a tiny preview, for any source.
		case "pasted_image_handoff":
			return {
				path: "/home/abundio/.abundio/pasted-images/0demo.png",
				preview: {
					thumb: DEMO_PASTED_PNG,
					full: DEMO_PASTED_PNG,
					width: 1,
					height: 1,
				},
			};
		// ── Container workspaces (ABIO-16): one demo Workspace runs in a
		// container. Nothing is built; turning one on makes it ready at once.
		case "container_get":
			return fixtures.containerInfo(String(args?.workspaceId));
		case "container_set_enabled": {
			const id = String(args?.workspaceId);
			const on = !!args?.enabled;
			return {
				...fixtures.containerInfo(id),
				enabled: on,
				phase: on ? "stopped" : "off",
				container: on ? `abundio-${id.slice(0, 12)}` : null,
				source: on ? "default" : null,
			};
		}
		case "container_prepare": {
			const id = String(args?.workspaceId);
			return {
				...fixtures.containerInfo(id),
				enabled: true,
				phase: "ready",
				container: `abundio-${id.slice(0, 12)}`,
				source: "default",
				image: "abundio/default:demo",
			};
		}
		case "profile_container_get":
			return {
				profileId: String(args?.profileId),
				profileName: "Demo",
				enabled: false,
				members: [],
				phase: null,
				dockerContext: null,
			};
		case "profile_container_list":
			return [];
		case "profile_container_plan":
			return {
				moves: [
					{
						workspaceId: "demo-plan-1",
						name: "payments-api",
						oldContainer: false,
						reason: null,
						terminals: 2,
						agents: ["Copilot 1"],
					},
					{
						workspaceId: "demo-plan-2",
						name: "ml-pipeline",
						oldContainer: true,
						reason: null,
						terminals: 1,
						agents: [],
					},
				],
				leftOut: [
					{
						workspaceId: "demo-plan-3",
						name: "legacy-monolith",
						oldContainer: false,
						reason: "its folder is missing",
						terminals: 0,
						agents: [],
					},
				],
			};
		case "profile_container_enable":
			return { moves: [], leftOut: [] };
		case "profile_container_disable":
			return [];
		case "container_restart":
		case "container_set_shared_with":
		case "container_join_profile":
			return {
				...fixtures.containerInfo(String(args?.workspaceId)),
				enabled: true,
			};
		case "container_reset":
			return {
				...fixtures.containerInfo(String(args?.workspaceId)),
				enabled: true,
				phase: "off",
				forwards: [],
			};
		case "container_log":
		case "container_dockerfiles":
			return [];
		case "container_agent_versions":
			return [
				{ agent: "claude", version: "2.1.0 (Claude Code)" },
				{ agent: "codex", version: "codex-cli 0.9.1" },
			];
		case "container_update_agents":
			return fixtures.containerInfo(String(args?.workspaceId));
		case "container_inherit":
			return false;
		case "container_set_copy_skills":
		case "container_set_copy_mcp":
		case "container_set_firewall":
		case "container_set_port":
		case "container_set_port_policy":
			return fixtures.containerInfo(String(args?.workspaceId));
		case "container_default_firewall":
			return {
				mode: "open",
				allow: [],
				block: [],
				presets: [],
				exceptions: [],
			};
		case "container_set_default_firewall":
			return args?.firewall;
		case "container_blocked_sites":
			return [];
		case "docker_contexts":
			return fixtures.dockerContexts;
		case "container_context_usage":
			return { inUse: null, containers: [] };
		case "docker_check":
			return { installed: true, running: true, message: null };

		// No remote Hosts in the demo. Unmocked, it answered undefined and
		// Settings ▸ Agents crashed on `hosts.length`.
		case "hosts_list":
		case "joined_profiles_list":
			return [];

		// The demo's computer never asks to reduce transparency.
		case "system_reduce_transparency":
			return false;

		default:
			console.warn(`[demo] unmocked command: ${cmd}`);
			return undefined;
	}
}

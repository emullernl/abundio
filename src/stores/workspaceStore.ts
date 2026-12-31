import { create } from "zustand";
import {
	checkHandle,
	type HandleCheck,
	normalizeHandle,
} from "../lib/agentHandle";
import { raiseFileWindows } from "../lib/fileWindowRaise";
import {
	FALLBACK_PREFIX,
	handlePrefixFor,
	isFallbackDefault,
} from "../lib/handlePrefix";
import { setJoinedWorkspace, setRoutingLookups } from "../lib/hostRouting";
import {
	agentControl as agentControlApi,
	containersApi,
	fileWindows,
	git,
	profileContainersApi,
	pty,
	tabs as tabsApi,
	type WorkspaceCloseAnswer,
	workspaces as workspacesApi,
	worktrees as worktreesApi,
} from "../lib/ipc";
import { noteKept } from "../lib/keptWorkspaces";
import {
	commitLayout,
	forgetLayout,
	heardLayoutVersion,
	isRustLayoutAuthority,
	onLayoutFromRust,
	onSharedFromRust,
	onTabsFromRust,
	resumeLayout,
	type TabsChanged,
} from "../lib/layoutSync";
import { isOrchestratorPane } from "../lib/orchestrator";
import {
	clearAgentSessions,
	collectPaneIds,
	collectTerminalIds,
	containsPane,
	extractNode,
	findFilePaneInTree,
	findNode,
	insertBesideNode,
	parseTabLayout,
	pruneOrphanDerived,
	replacedPtys,
	setAgentHandle,
	setAgentId,
	setAgentSessionId,
	setCwd,
	takeAgents,
} from "../lib/paneTree";
import { workspaceForPath } from "../lib/pathOwner";
import { setPendingAgent, setPendingTask } from "../lib/pendingAgentRegistry";
import { perfMark } from "../lib/perfMarks";
import { folderKey } from "../lib/remoteFolders";
import { dropRemovedWorktrees } from "../lib/removedWorktrees";
import { relaunchCommandForPane, terminalNodes } from "../lib/sessionResume";
import { PROFILE_CONTAINER } from "../lib/sharedContainer";
import { FIRST_TAB_NAME, nextTabName } from "../lib/tabName";
import { inOrder } from "../lib/tabOrder";
import { createTabOrderSaver } from "../lib/tabOrderSaver";
import {
	detachTerminal,
	followReplacedPty,
	teardownTerminal,
} from "../lib/terminalManager";
import type {
	CodingAgent,
	PaneNode,
	PtyStatusType,
	Tab,
	WorkspaceWithTabs,
	WorktreeEntry,
	WorktreeRemoval,
} from "../lib/types";
import { keepUnsavedText } from "../lib/unsavedText";
import { isOrchestrator, workWorkspaces } from "../lib/workspaceKind";
import {
	assertWorkspaceReachable,
	tabUnreachable,
	UnreachableError,
	workspaceUnreachable,
} from "../lib/workspaceReach";
import {
	closeOnHost,
	pickActive,
	rememberActive,
} from "../lib/workspaceRestore";
import {
	isConnectionLost,
	type RemovalEnded,
	removalErrorText,
} from "../lib/worktreeRemoval";
import { useCloseNoticeStore } from "./closeNoticeStore";
import { useContainerStore } from "./containerStore";
import { useExplorerStore } from "./explorerStore";
import { agentsForHost, resumeForHost } from "./hostAgentsStore";
import { useNotesStore } from "./notesStore";
import { useOrchestratorStore } from "./orchestratorStore";
import { fallbackProfileId, useProfileStore } from "./profileStore";
import { usePtyActivityStore } from "./ptyActivityStore";
import { useSettingsStore } from "./settingsStore";
import { useWorkspaceGitStore } from "./workspaceGitStore";
import {
	isRemovingWorkspace,
	useWorktreeRemovalStore,
} from "./worktreeRemovalStore";

/** The one Missing folder refresh in flight, if any. */
let refreshInFlight: Promise<void> | null = null;

/** The body of `refreshMissingFolders`. */
async function runMissingFolderRefresh(): Promise<void> {
	const get = useWorkspaceStore.getState;
	const set = useWorkspaceStore.setState;
	const profileId = fallbackProfileId();
	const next = await fetchMissingFolders(profileId);
	if (!next || fallbackProfileId() !== profileId) return;
	const prev = get().missingFolderIds;
	const back = [...prev].filter((id) => !next.has(id));
	const changed = back.length > 0 || [...next].some((id) => !prev.has(id));
	if (changed) set({ missingFolderIds: next });
	if (back.length === 0) return;
	const opened = () => usePtyActivityStore.getState().openedWorkspaceIds;
	// Shown in the panel: it opens in place.
	const active = get().activeWorkspaceId;
	if (active && back.includes(active) && !opened().has(active)) {
		get().setActiveWorkspace(active);
	}
	// On the restore list: finish the restore the missing folder
	// interrupted, in the background.
	if (!useSettingsStore.getState().reopenWorkspacesOnOpen) return;
	let restore: Awaited<ReturnType<typeof workspacesApi.restoreSet>>;
	try {
		restore = await workspacesApi.restoreSet(profileId);
	} catch (err) {
		console.warn("[abundio] workspace restore: read failed", err);
		return;
	}
	if (fallbackProfileId() !== profileId) return;
	for (const id of restore.opened) {
		if (back.includes(id) && !opened().has(id)) {
			usePtyActivityStore.getState().markWorkspaceOpened(id);
		}
	}
}

/** The Profile's Missing-folder ids, or `null` when the check failed (a
 *  failure must leave the current marks alone, not clear them). */
async function fetchMissingFolders(
	profileId: string,
): Promise<Set<string> | null> {
	try {
		return new Set(await workspacesApi.missingFolders(profileId));
	} catch (err) {
		console.warn("[abundio] missing folder check failed", err);
		return null;
	}
}

/**
 * **Workspace restore** (ADR-0052): reopen the Workspaces the Profile had
 * Opened and make its Active one Active again. Runs at the end of every
 * `loadWorkspaces` — Window start and Switch Profile alike. Does nothing when
 * the setting is off, or when the Window already has an Active workspace.
 *
 * The Active one goes first: `TerminalPool` spawns its terminals at once and
 * the others' a moment later, so the one you look at is ready first.
 */
function orchestratorIsActive(): boolean {
	const s = useWorkspaceStore.getState();
	return isOrchestrator(s.workspaces.find((w) => w.id === s.activeWorkspaceId));
}

/** An Active workspace the user chose, which restore must not override. The
 *  Orchestrator workspace being Active is not a choice of that kind. */
function userPickedActive(): boolean {
	return (
		!!useWorkspaceStore.getState().activeWorkspaceId && !orchestratorIsActive()
	);
}

/** Counts restores, so that only the last one ends `restoringOpened`. */
let restores = 0;

/** The Opened workspaces are about to come back (see `restoringOpened`). A
 *  Profile switch calls this before it closes the old Profile's, so an older
 *  load still finishing cannot end it. Returns what ends it. */
export function beginOpenedRestore(): () => void {
	const restore = ++restores;
	useWorkspaceStore.setState({ restoringOpened: true });
	return () => {
		if (restore === restores) {
			useWorkspaceStore.setState({ restoringOpened: false });
		}
	};
}

async function restoreOpenedWorkspaces(profileId: string): Promise<void> {
	if (!useSettingsStore.getState().reopenWorkspacesOnOpen) return;
	if (userPickedActive()) return;
	let set: Awaited<ReturnType<typeof workspacesApi.restoreSet>>;
	try {
		set = await workspacesApi.restoreSet(profileId);
	} catch (err) {
		console.warn("[abundio] workspace restore: read failed", err);
		return;
	}
	const store = useWorkspaceStore.getState();
	// The Profile may have changed, or the user picked a Workspace, while the
	// read was in flight.
	if (fallbackProfileId() !== profileId || userPickedActive()) return;
	const known = new Set(store.workspaces.map((w) => w.id));
	const opened = set.opened.filter((id) => known.has(id));
	const active = pickActive({ opened, active: set.active });
	if (active) {
		// The Orchestrator, its view restored at launch or its row clicked, may
		// already hold the Active slot (ADR-0057): the restored one is where
		// its view hands back to.
		if (orchestratorIsActive()) {
			useOrchestratorStore.getState().set({ returnWorkspaceId: active });
		} else {
			store.setActiveWorkspace(active);
		}
	}
	const activity = usePtyActivityStore.getState();
	for (const id of opened) activity.markWorkspaceOpened(id);
}

/** What a **New task** hands the store to start its Agent: the argv with the
 *  prompt as one element (`agentTaskArgvFor`), and the Tab's name. */
export interface TaskSeed {
	argv: string[];
	agentId: string;
	tabName: string;
	/** Told which pane the task was seeded into, so the caller can follow it
	 *  (the Fleet Console expects its tile). */
	onSeeded?: (paneId: string) => void;
}

/** `ws` with one Tab renamed, without touching the original objects. */
function withTabName(
	ws: WorkspaceWithTabs,
	tabId: string,
	name: string,
): WorkspaceWithTabs {
	return {
		...ws,
		tabs: ws.tabs.map((t) => (t.id === tabId ? { ...t, name } : t)),
	};
}

interface WorkspaceState {
	workspaces: WorkspaceWithTabs[];
	activeWorkspaceId: string | null;
	switchingWorkspaceId: string | null;
	/** Workspaces whose folder is missing right now (**Missing folder**,
	 *  ADR-0053). Refreshed when the list loads and when the Window gets
	 *  focus. Such a Workspace can be Active without being Opened. */
	missingFolderIds: Set<string>;
	/** Re-check which folders are missing. A Workspace whose folder came
	 *  back reopens: in place if it is Active, in the background if it is on
	 *  its Profile's restore list. */
	refreshMissingFolders: () => Promise<void>;
	activeTabByWorkspace: Record<string, string>; // workspaceId → active tabId
	focusedPaneId: string | null;
	focusedPaneByTab: Record<string, string>; // tabId → last focused paneId
	ptyStatuses: Record<string, PtyStatusType>; // ptyId → status
	searchPaneId: string | null; // pane currently showing search bar
	workspacesInitialized: boolean; // true after initial loadWorkspaces() completes
	/** The Profile's Opened workspaces are still to come back (Workspace
	 *  restore, or the start of a Profile switch): "none is Opened" is no news
	 *  yet. */
	restoringOpened: boolean;

	// Workspace actions
	/** `agents`: the Agent list relaunch lines come from (by default this
	 *  Window's backend's, as the store has it). */
	loadWorkspaces: (opts?: { agents?: CodingAgent[] }) => Promise<void>;
	createWorkspace: (
		name: string,
		rootFolder: string,
		agent?: CodingAgent,
		/** In a Joined profile, on its Host (phase 10e). */
		joined?: { hostId: string; profileId: string },
		/** `container`: a **Container workspace** from the start (ABIO-16).
		 *  `background`: opened, but the Active workspace stays (Agent
		 *  control's `workspace add`, ADR-0079). `nameFor`: the name, from the
		 *  folder the Workspace gets after worktree expansion; it may throw to
		 *  refuse before anything is made. */
		opts?: {
			container?: boolean;
			/** Run in this Workspace's **Shared container** (ADR-0084), or
			 *  (`PROFILE_CONTAINER`) in the **Profile container** (ADR-0086). */
			containerOwner?: string | null;
			/** With no `container` choice: go into the Profile container when
			 *  the Profile's switch is on (Agent control's `workspace add`).
			 *  A folder it refuses stays on the Host, as switching on leaves
			 *  it out, and `onLeftOut` hears why. */
			followProfileContainer?: boolean;
			onLeftOut?: (reason: string) => void;
			background?: boolean;
			nameFor?: (folder: string) => string;
		},
	) => Promise<WorkspaceWithTabs>;
	/** Create + activate a Workspace for a freshly created worktree, seeding its
	 *  focal terminal with the primary's setup commands then the chosen agent. */
	addWorktreeWorkspace: (
		entry: WorktreeEntry,
		setupCommands: string,
		agent?: CodingAgent,
		opts?: {
			background?: boolean;
			task?: TaskSeed;
			/** The primary is a Joined profile's: the new one goes there too. */
			joined?: { hostId: string; profileId: string };
		} & WorktreeContainerOpts,
	) => Promise<WorkspaceWithTabs>;
	/** Create the worktree on disk (worktrees.add) then create + activate its
	 *  Workspace — one awaitable op so the sidebar can show a single waiting
	 *  indicator over the whole (potentially slow) operation. */
	createWorktreeWorkspace: (
		primaryCwd: string,
		branch: string,
		absolutePath: string,
		setupCommands: string,
		agent?: CodingAgent,
		/** `background`: open the new Workspace without making it Active — the
		 *  Fleet Console starts Agents without rearranging the Workspace view.
		 *  `task`: start `agent` on a **New task** (setup commands then run
		 *  inside the task's shell, ahead of the Agent — ADR-0042).
		 *  `inheritFrom` defaults to the primary's Workspace. `primaryId`: that
		 *  Workspace, when known; a Joined profile's primary gets its worktree
		 *  on its own Host, in its own Profile. */
		opts?: {
			background?: boolean;
			task?: TaskSeed;
			primaryId?: string;
		} & WorktreeContainerOpts,
	) => Promise<WorkspaceWithTabs>;
	/** Add a discovered worktree as an unopened Workspace (no PTY, no agent),
	 *  deduped by folder. Used by sibling expansion and live reconcile. */
	addDiscoveredWorktree: (
		name: string,
		rootFolder: string,
		/** The repository's Workspace it takes its container setting from:
		 *  a Container workspace's worktree is one too (ABIO-16). */
		inheritFrom?: string,
		/** The Workspace it copies its **Base branch** from: `inheritFrom` when
		 *  left out, `null` for none (Auto-detect). */
		baseBranchFrom?: string | null,
	) => Promise<WorkspaceWithTabs | null>;
	/** Remove a Linked worktree in the background (ADR-0068): it becomes a
	 *  **Removing worktree** at once and this Window leaves it for the set's
	 *  primary; the Host deletes the folder (keeping the branch), then the
	 *  Workspace and its PTYs. Resolves when it has ended: `ok: false` with
	 *  the reason when it failed (the Workspace and its session are as they
	 *  were), `null` when it was already being removed or the connection to
	 *  its remote Host dropped (the Host's next set says how it went). */
	removeWorktreeWorkspace: (
		workspaceId: string,
		primaryCwd: string,
		worktreePath: string,
	) => Promise<{ ok: boolean; error?: string } | null>;
	/** `afterRemoval`: the follow-up to a worktree removal, whose backend
	 *  already deleted it: no reach check, and a failed delete there is only
	 *  logged, so this Window drops it either way. */
	deleteWorkspace: (
		id: string,
		opts?: { afterRemoval?: boolean },
	) => Promise<void>;
	/** **Close workspace** (ADR-0097): its backend ends every PTY of it,
	 *  also those in Tabs this Window never showed, then this Window tears
	 *  its panes down and closes its File windows. By default it is also
	 *  taken off its Profile's **Workspace restore** list, because the user
	 *  closed it. Profile switch passes `{ forget: false }`: the Workspace
	 *  must come back when the Profile is opened again (ADR-0052).
	 *
	 *  On a Host another connected Window may have it open: then nothing
	 *  stops (`kept`), this Window only stops showing it, and a notice says
	 *  so. Refused while the backend is not connected; a failed close leaves
	 *  the Workspace open and throws. `null`: no such Workspace here.
	 *
	 *  `onlyIfKept`: the caller skipped its busy warning because the check
	 *  said another Window has it open. If that is no longer so the backend
	 *  changes nothing and the answer is `wouldEnd`: the caller warns again
	 *  (or refuses). `afterRemoval`: the follow-up to a worktree removal,
	 *  whose backend already deleted the Workspace and ended its PTYs, so
	 *  this Window only drops what it holds of it, reachable or not. */
	closeWorkspace: (
		id: string,
		opts?: { forget?: boolean; onlyIfKept?: boolean; afterRemoval?: boolean },
	) => Promise<WorkspaceCloseAnswer | null>;
	renameWorkspace: (id: string, name: string) => Promise<void>;
	setWorktreeSetupCommands: (id: string, commands: string) => Promise<void>;
	setActiveWorkspace: (id: string | null) => void;
	beginWorkspaceSwitch: (id: string | null) => void;

	reorderWorkspaces: (ids: string[]) => void;

	// Tab actions
	createTab: (
		workspaceId: string,
		agent?: CodingAgent,
		seedLayout?: PaneNode,
		/** `activate: false` appends the Tab without making it the Workspace's
		 *  active Tab or moving focus — the Fleet Console's New agent, which must
		 *  not rearrange the Workspace view (ADR-0040). Defaults to true.
		 *  `task`: start `agent` on a **New task**, in a Tab named after it.
		 *  `name`: the Tab's name, over every default. */
		opts?: {
			activate?: boolean;
			task?: TaskSeed;
			name?: string;
		},
	) => Promise<Tab>;
	closeTab: (tabId: string) => Promise<void>;
	/** Put a Workspace's Tabs in this order. The active Tab, the focused pane
	 *  and the layouts stay as they are. */
	reorderTabs: (workspaceId: string, tabIds: string[]) => void;
	setActiveTab: (workspaceId: string, tabId: string) => void;
	renameTab: (tabId: string, name: string) => Promise<void>;

	// Pane/layout actions
	setFocusedPane: (paneId: string | null) => void;
	stampAgentOnPane: (paneId: string, agentId: string | undefined) => void;
	/** Remember an **Agent session id** on a pane running `agentId`. No write
	 *  when it is already the pane's id, or the pane runs no such Agent. */
	/** Forget every pane's **Agent session id** in a Workspace: its Agents
	 *  start fresh on their next launch (a move into or out of a container,
	 *  where the sessions are not; ABIO-16). */
	forgetAgentSessions: (workspaceId: string) => void;
	stampAgentSessionOnPane: (
		paneId: string,
		agentId: string,
		sessionId: string,
	) => void;
	stampCwdOnPane: (paneId: string, cwd: string) => void;
	/** Name the Agent in `paneId`: its **Agent handle**, checked for grammar
	 *  and (by Rust) for uniqueness in its Profile (ADR-0055). `null` clears
	 *  it, and an Agent pane then gets a **Default handle** back. */
	setAgentHandle: (
		paneId: string,
		handle: string | null,
	) => Promise<HandleCheck>;
	/** Give an Agent pane with no handle the lowest free **Default handle**.
	 *  Does nothing for a pane that has one, or that runs no Agent. */
	ensureDefaultHandle: (paneId: string) => Promise<void>;
	updateLayout: (tabId: string, layout: PaneNode) => Promise<void>;
	updateLayoutLocal: (tabId: string, layout: PaneNode) => void;
	persistLayout: (tabId: string) => Promise<void>;
	setPtyStatus: (ptyId: string, status: PtyStatusType) => void;
	/** Toggle the terminal find bar on `paneId`, or on the Focused pane. */
	toggleSearch: (paneId?: string | null) => void;
	setWorkspaceBaseBranch: (
		workspaceId: string,
		baseBranch: string | null,
	) => void;

	movePaneToTarget: (
		sourceTabId: string,
		sourcePaneId: string,
		target:
			| {
					kind: "pane-edge";
					tabId: string;
					paneId: string;
					edge: "top" | "right" | "bottom" | "left";
			  }
			| { kind: "new-tab" },
	) => Promise<void>;

	// Derived
	getActiveWorkspace: () => WorkspaceWithTabs | undefined;
	/** The Workspace owning `paneId`, searched across every opened workspace —
	 *  not just the active one. */
	findWorkspaceForPane: (paneId: string) => WorkspaceWithTabs | null;
	getActiveTab: () => Tab | undefined;
	getActiveLayout: () => PaneNode | null;
	getTabsForWorkspace: (workspaceId: string) => Tab[];
}

function defaultLayout(): PaneNode {
	return { type: "terminal", id: crypto.randomUUID(), ptyId: "" };
}

function basename(path: string): string {
	return path.split(/[\\/]/).filter(Boolean).pop() || path;
}

/** Find the worktree whose root contains the picked folder (longest prefix). */
function findFocalWorktree(
	entries: WorktreeEntry[],
	picked: string,
): WorktreeEntry | null {
	let best: WorktreeEntry | null = null;
	for (const e of entries) {
		const root = e.path;
		const prefix = root.endsWith("/") ? root : `${root}/`;
		if (picked === root || picked.startsWith(prefix)) {
			if (!best || e.path.length > best.path.length) best = e;
		}
	}
	return best;
}

/**
 * Seed the focal terminal pane's pending commands: the primary's setup commands
 * (one per line) followed by the chosen agent's launch command. The shell
 * serializes them, so setup runs first and the agent starts after. Also stamps
 * the agent id into the layout so it survives restarts. Returns the focal tab
 * and pane ids. See ADR-0017.
 */
function seedFocalPane(
	ws: WorkspaceWithTabs,
	opts: { setupCommands?: string; agent?: CodingAgent; task?: TaskSeed },
): {
	firstTabId: string | undefined;
	firstPaneId: string | null;
	/** The name the focal Tab must take (a task's), for the caller to apply
	 *  through `set` — never by mutating a Tab the store may already hold. */
	tabName?: string;
} {
	const firstTab = ws.tabs[0];
	const firstTabId = firstTab?.id;
	let firstPaneId: string | null = null;
	let tabName: string | undefined;
	if (!firstTab) return { firstTabId, firstPaneId };
	try {
		const layout = parseTabLayout(firstTab.layoutJson);
		if (!layout) return { firstTabId, firstPaneId };
		firstPaneId = collectTerminalIds(layout)[0] ?? null;
		const setupLines = (opts.setupCommands ?? "")
			.split("\n")
			.map((l) => l.trim())
			.filter(Boolean);
		const agentCmd = opts.agent
			? [opts.agent.command, ...(opts.agent.args ?? [])].join(" ")
			: null;
		const commands = [...setupLines, ...(agentCmd ? [agentCmd] : [])];
		if (firstPaneId && opts.task) {
			setPendingTask(firstPaneId, {
				argv: opts.task.argv,
				agentId: opts.task.agentId,
				setup: setupLines.length ? setupLines.join("\n") : undefined,
			});
			tabsApi
				.update(firstTab.id, { name: opts.task.tabName })
				.catch((err) => console.error("[newTask] tab rename failed:", err));
			opts.task.onSeeded?.(firstPaneId);
			tabName = opts.task.tabName;
		} else if (firstPaneId && commands.length > 0) {
			setPendingAgent(
				firstPaneId,
				agentCmd ? { commands } : { commands, noAgent: true },
			);
		}
		if (opts.agent && firstPaneId) {
			const stamped = setAgentId(layout, firstPaneId, opts.agent.id);
			const stampedJson = JSON.stringify(stamped);
			firstTab.layoutJson = stampedJson;
			saveLayout(firstTab.id, stampedJson).catch(() => {});
		}
	} catch {
		/* malformed layout — skip seeding */
	}
	return { firstTabId, firstPaneId, tabName };
}

/** Clear the ptyIds in a layout tree that no longer run, so fresh PTYs get
 *  spawned on render; a pane whose PTY still runs (`alive`: on a Host,
 *  where PTYs outlive the app) keeps it and reattaches. */
export function clearPtyIds(
	node: PaneNode,
	alive: ReadonlySet<string> = new Set(),
): PaneNode {
	if (node.type === "terminal") {
		return alive.has(node.ptyId) ? node : { ...node, ptyId: "" };
	}
	if (node.type !== "split") return node;
	return {
		...node,
		first: clearPtyIds(node.first, alive),
		second: clearPtyIds(node.second, alive),
	};
}

/**
 * Workspaces as a backend listed them, ready for the Window: orphaned
 * preview panes pruned, PTY ids no longer running cleared (`alive` keeps the
 * rest, to reattach), and each pane that starts afresh seeded with its
 * Agent's relaunch line (by session id only, ADR-0060). `agents` is the
 * Agent list of the backend the Workspaces come from (ADR-0064), passed in:
 * they are not in the store yet, so nothing can look it up through them.
 * `paneIds` collects every pane id. Used for the Window's own Profile and
 * each Joined one.
 */
export function prepareLoadedWorkspaces(
	list: WorkspaceWithTabs[],
	alive: ReadonlySet<string>,
	agents: CodingAgent[],
	paneIds: string[] = [],
	/** That backend's **Session resume** setting. */
	resume = true,
): WorkspaceWithTabs[] {
	const cleaned = list.map((s) => ({
		...s,
		tabs: s.tabs.map((t) => {
			const layout = parseTabLayout(t.layoutJson);
			if (!layout) return t;
			// Prune preview panes orphaned across sessions (their source pane
			// no longer exists) before clearing stale ptyIds.
			const pruned = pruneOrphanDerived(layout) ?? layout;
			paneIds.push(...collectPaneIds(pruned));
			const cleared = clearPtyIds(pruned, alive);
			return { ...t, layoutJson: JSON.stringify(cleared) };
		}),
	}));
	for (const ws of cleaned) {
		// The Orchestrator starts when its view opens or its Agent row is
		// clicked, through the spawn
		// (lib/orchestratorLaunch.ts), never by a typed relaunch line.
		if (isOrchestrator(ws)) continue;
		for (const t of ws.tabs) {
			const layout = parseTabLayout(t.layoutJson);
			if (layout) seedPendingAgentsForLayout(layout, agents, resume);
		}
	}
	return cleaned;
}

/** Which of the layouts' PTYs still run (none after an app restart on this
 *  computer; on a Host, those the app left running). */
async function alivePtys(
	workspaces: { tabs: { layoutJson: string }[] }[],
): Promise<Set<string>> {
	const ids: string[] = [];
	for (const ws of workspaces) {
		for (const t of ws.tabs) {
			const layout = parseTabLayout(t.layoutJson);
			if (!layout) continue;
			for (const node of terminalNodes(layout)) {
				if (node.ptyId) ids.push(node.ptyId);
			}
		}
	}
	if (ids.length === 0) return new Set();
	try {
		return new Set(await pty.alive(ids));
	} catch {
		return new Set();
	}
}

/** `tabs`, those `takes` holds for with each pane's Agent, session and handle
 *  as `fresh` has them. */
function tabsWithAgentsOf(
	tabs: Tab[],
	fresh: WorkspaceWithTabs,
	takes: (tabId: string) => boolean,
): Tab[] {
	const panes = terminalsOf(fresh);
	return tabs.map((t) => {
		if (!takes(t.id)) return t;
		const layout = parseTabLayout(t.layoutJson);
		const next = layout && takeAgents(layout, panes);
		return next === layout ? t : { ...t, layoutJson: JSON.stringify(next) };
	});
}

/** Every terminal pane of a Workspace, by its id. */
function terminalsOf(
	ws: WorkspaceWithTabs,
): Map<string, Extract<PaneNode, { type: "terminal" }>> {
	return new Map(
		ws.tabs.flatMap((t) => {
			const layout = parseTabLayout(t.layoutJson);
			return (layout ? terminalNodes(layout) : []).map((n) => [n.id, n]);
		}),
	);
}

/** The layout versions this Window has heard of a Host's Tabs. */
export function heardJoinedLayouts(
	hostId: string,
): Map<string, number | undefined> {
	return new Map(
		useWorkspaceStore
			.getState()
			.workspaces.filter((w) => w.joined?.hostId === hostId)
			.flatMap((w) => w.tabs.map((t) => [t.id, heardLayoutVersion(t.id)])),
	);
}

/**
 * The Profile's Workspaces as another Window left them (phase 9,
 * `workspaces-changed`): `fresh` is the list as Rust has it now. A Workspace
 * this Window has keeps its own Tabs (`tabs-changed` and `layout-changed`
 * bring theirs); a new one comes with its Tabs, no PTYs yet; one deleted is
 * dropped, and stops being the Active workspace. Exported for tests.
 */
export function mergeRemoteWorkspaces(
	state: Pick<WorkspaceState, "workspaces" | "activeWorkspaceId">,
	fresh: WorkspaceWithTabs[],
	/** `fresh` is ready as it is (`prepareLoadedWorkspaces`: a Joined
	 *  profile's, whose running panes keep their PTYs). */
	prepared = false,
	/** This Window was away from their Host: the Tabs it keeps for which this
	 *  holds take each pane's Agent, session and handle from `fresh`, which
	 *  may have changed meanwhile, and all of them its order. */
	back: ((tabId: string) => boolean) | null = null,
): Pick<WorkspaceState, "workspaces" | "activeWorkspaceId"> & {
	removedIds: string[];
} {
	const mine = new Map(state.workspaces.map((w) => [w.id, w]));
	const workspaces = fresh.map((w) => {
		const have = mine.get(w.id);
		if (have) {
			return {
				...w,
				tabs: back
					? tabsInOrder(
							tabsWithAgentsOf(have.tabs, w, back),
							w.tabs.map((t) => t.id),
						)
					: have.tabs,
			};
		}
		if (prepared) return w;
		return {
			...w,
			tabs: w.tabs.map((t) => {
				const layout = parseTabLayout(t.layoutJson);
				return layout
					? { ...t, layoutJson: JSON.stringify(clearPtyIds(layout)) }
					: t;
			}),
		};
	});
	const kept = new Set(fresh.map((w) => w.id));
	const removedIds = state.workspaces
		.map((w) => w.id)
		.filter((id) => !kept.has(id));
	const activeWorkspaceId =
		state.activeWorkspaceId && kept.has(state.activeWorkspaceId)
			? state.activeWorkspaceId
			: null;
	return { workspaces, activeWorkspaceId, removedIds };
}

/**
 * For each terminal pane in the layout that has an agentId, seed
 * pendingAgentRegistry so the agent re-runs the next time the pane spawns its
 * PTY — resuming its last session when it can (**Session resume**, ADR-0050).
 * Agents that no longer exist are skipped — the pane comes up as a plain shell.
 */
/** Each terminal pane's ptyId as its layout has it, for a pane this Window
 *  has no live id for (ADR-0020 update). */
function layoutPtyIds(layout: PaneNode): Record<string, string> {
	const out: Record<string, string> = {};
	for (const node of terminalNodes(layout)) {
		if (node.ptyId) out[node.id] = node.ptyId;
	}
	return out;
}

/** Workspaces whose close is on its way to their backend (ADR-0097), with
 *  how many closes of each are: two quick closes of one Workspace must not
 *  clear each other's mark. */
const closingWorkspaces = new Map<string, number>();

function beginClosing(workspaceId: string): void {
	closingWorkspaces.set(
		workspaceId,
		(closingWorkspaces.get(workspaceId) ?? 0) + 1,
	);
}

function endClosing(workspaceId: string): void {
	const left = (closingWorkspaces.get(workspaceId) ?? 1) - 1;
	if (left > 0) closingWorkspaces.set(workspaceId, left);
	else closingWorkspaces.delete(workspaceId);
}

/** Whether `workspaceId`'s close is in flight (tests). */
export function isClosingWorkspace(workspaceId: string): boolean {
	return closingWorkspaces.has(workspaceId);
}

/** The Workspace a PTY belongs to: by the pane running it, else by a
 *  layout naming it. */
function workspaceIdOfPty(ptyId: string): string | undefined {
	const store = useWorkspaceStore.getState();
	for (const [paneId, id] of Object.entries(
		usePtyActivityStore.getState().panePtyMap,
	)) {
		if (id === ptyId) {
			const ws = store.findWorkspaceForPane(paneId);
			if (ws) return ws.id;
		}
	}
	for (const ws of store.workspaces) {
		for (const t of ws.tabs) {
			const layout = parseTabLayout(t.layoutJson);
			if (layout && terminalNodes(layout).some((n) => n.ptyId === ptyId)) {
				return ws.id;
			}
		}
	}
	return undefined;
}

/** The Window's part of a close whose terminals ended: tear every pane down
 *  at once, synchronously (ADR-0020), close its File windows, and blank its
 *  layouts' ptyIds so fresh PTYs start on the next open, with the Agents
 *  they remember queued to relaunch. */
function tearDownClosedWorkspace(id: string): void {
	const get = useWorkspaceStore.getState;
	const state = get();
	const workspace = state.workspaces.find((s) => s.id === id);
	if (!workspace) return;
	for (const tab of workspace.tabs) {
		const layout = parseTabLayout(tab.layoutJson);
		if (!layout) continue;
		const fromLayout = layoutPtyIds(layout);
		for (const paneId of collectPaneIds(layout)) {
			teardownTerminal(paneId, fromLayout[paneId]);
		}
	}
	useExplorerStore.getState().clearWorkspaceFilePanes(id);
	// Reset dot to grey
	usePtyActivityStore.getState().unmarkWorkspaceOpened(id);
	// Its File windows close with it and are remembered, to reopen with
	// it. Unsaved edits were asked about by the caller (ADR-0046).
	fileWindows.close([id]).catch(() => {});
	const isActive = state.activeWorkspaceId === id;
	useWorkspaceStore.setState({
		workspaces: state.workspaces.map((s) =>
			s.id === id
				? {
						...s,
						tabs: s.tabs.map((t) => {
							const layout = parseTabLayout(t.layoutJson);
							if (!layout) return t;
							const cleared = clearPtyIds(layout);
							if (!isOrchestrator(s)) {
								seedPendingAgentsForLayout(cleared);
							}
							return {
								...t,
								layoutJson: JSON.stringify(cleared),
							};
						}),
					}
				: s,
		),
		activeWorkspaceId: isActive ? null : state.activeWorkspaceId,
		focusedPaneId: isActive ? null : state.focusedPaneId,
	});
}

/** The Window's part of a close another connected Window keeps running
 *  (ADR-0097): stop showing its panes, as leaving a Joined profile does,
 *  but keep their ptyIds (reopening reattaches), queue no Agent relaunch
 *  and keep their logs. A notice says why nothing stopped. */
function detachKeptWorkspace(id: string): void {
	const name = detachWorkspaceHere(id);
	if (name !== null) useCloseNoticeStore.getState().addKept(id, name);
}

/**
 * A Workspace closed for every app by an Agent (ADR-0100), or by another
 * Window while this one was away from its Host (ADR-0097): it shows as
 * closed, its panes let go of terminals that ended there, and nothing is
 * started. Opening it again starts them as for any closed Workspace. Nobody
 * was asked about its unsaved text here, so that is kept.
 */
export function detachClosedElsewhere(id: string): void {
	if (!usePtyActivityStore.getState().openedWorkspaceIds.has(id)) return;
	keepUnsavedText([id], { removed: false });
	leaveGoneWorkspaces([id]);
	const panePtys = usePtyActivityStore.getState().panePtyMap;
	const ptyIds = new Set<string>();
	for (const tab of useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.id === id)?.tabs ?? []) {
		const layout = parseTabLayout(tab.layoutJson);
		if (!layout) continue;
		for (const [paneId, ptyId] of Object.entries(layoutPtyIds(layout))) {
			ptyIds.add(ptyId);
			if (panePtys[paneId]) ptyIds.add(panePtys[paneId]);
		}
	}
	detachWorkspaceHere(id, { closeFileWindows: false });
	const activity = usePtyActivityStore.getState();
	for (const ptyId of ptyIds) activity.removePty(ptyId, { local: true });
}

/** Let go of a Workspace in this Window without ending its terminals: its
 *  panes detach, keeping their ptyIds, and it is no longer Opened here.
 *  Reopening it checks which still run (`noteKept`). Its name, or null when
 *  there is no such Workspace. */
function detachWorkspaceHere(
	id: string,
	/** `false`: they close themselves (`keepUnsavedText`). */
	{ closeFileWindows = true } = {},
): string | null {
	const get = useWorkspaceStore.getState;
	const state = get();
	const workspace = state.workspaces.find((s) => s.id === id);
	if (!workspace) return null;
	for (const tab of workspace.tabs) {
		const layout = parseTabLayout(tab.layoutJson);
		if (!layout) continue;
		for (const paneId of collectPaneIds(layout)) detachTerminal(paneId);
	}
	useExplorerStore.getState().clearWorkspaceFilePanes(id);
	usePtyActivityStore.getState().unmarkWorkspaceOpened(id);
	if (closeFileWindows) fileWindows.close([id]).catch(() => {});
	// Its terminals may end elsewhere before it is opened here again.
	noteKept(id);
	const isActive = state.activeWorkspaceId === id;
	useWorkspaceStore.setState({
		activeWorkspaceId: isActive ? null : state.activeWorkspaceId,
		focusedPaneId: isActive ? null : state.focusedPaneId,
	});
	return workspace.name;
}

function seedPendingAgentsForLayout(
	layout: PaneNode,
	agents?: CodingAgent[],
	resume?: boolean,
): void {
	for (const node of terminalNodes(layout)) {
		// Still running (reattached): its Agent is running too.
		if (node.ptyId) continue;
		const command = relaunchCommandForPane(node, agents, resume);
		if (!command) continue;
		setPendingAgent(node.id, { commands: [command] });
	}
}

/**
 * The pane to focus when a Tab comes on screen: the one it last had focused,
 * if that pane is still in its layout, else its first pane. The remembered
 * pane can be gone — closed from a Fleet tile while its Tab was not the
 * active one — and restoring it would leave nothing focused while pane
 * shortcuts acted on a pane that no longer exists. Exported for tests.
 */
export function restoreTabFocus(
	workspaces: WorkspaceWithTabs[],
	workspaceId: string,
	tabId: string,
	focusedPaneByTab: Record<string, string>,
): string | null {
	const tab = workspaces
		.find((w) => w.id === workspaceId)
		?.tabs.find((t) => t.id === tabId);
	const layout = tab ? parseTabLayout(tab.layoutJson) : null;
	if (!layout) return null;
	const remembered = focusedPaneByTab[tabId];
	if (remembered && containsPane(layout, remembered)) return remembered;
	return collectPaneIds(layout)[0] ?? null;
}

/**
 * Save a Tab's layout. In the app Rust owns layouts (ADR-0063): the edit goes
 * there as ops (`lib/layoutSync.ts`). Tests and the browser demo have no
 * Rust and save it whole with `tab_update`.
 */
function saveLayout(tabId: string, layoutJson: string): Promise<void> {
	if (!isRustLayoutAuthority()) return tabsApi.update(tabId, { layoutJson });
	return commitLayout(tabId, layoutJson);
}

/** Update a tab's layoutJson in the workspaces array (immutable). */
function updateTabInWorkspaces(
	workspaces: WorkspaceWithTabs[],
	tabId: string,
	layoutJson: string,
): WorkspaceWithTabs[] {
	return workspaces.map((s) => ({
		...s,
		tabs: s.tabs.map((t) => (t.id === tabId ? { ...t, layoutJson } : t)),
	}));
}

/**
 * Walk every tab across every workspace, applying `mutate` to its parsed layout.
 * Returns the first tab whose layout actually changed (reference inequality —
 * relies on paneTree mutators returning the same node when nothing changed),
 * with its new layoutJson ready to persist. Returns null if none changed.
 */
export function findMutatedTabLayout(
	workspaces: WorkspaceWithTabs[],
	mutate: (layout: PaneNode) => PaneNode,
): { tabId: string; layoutJson: string } | null {
	for (const ws of workspaces) {
		for (const tab of ws.tabs) {
			const layout = parseTabLayout(tab.layoutJson);
			if (!layout) continue;
			const stamped = mutate(layout);
			if (stamped !== layout) {
				return { tabId: tab.id, layoutJson: JSON.stringify(stamped) };
			}
		}
	}
	return null;
}

/**
 * Another Window's Tab change applied to this Window's state: the
 * Workspace's Tabs in their new order and names. Layouts this Window already
 * has are kept (they follow `layout-changed`); a Tab it has not seen comes
 * with its layout. A Tab that is gone stops being the active one. Returns
 * null when the Workspace is not in this Window. Exported for tests.
 */
export function mergeRemoteTabs(
	state: Pick<
		WorkspaceState,
		| "workspaces"
		| "activeTabByWorkspace"
		| "activeWorkspaceId"
		| "focusedPaneId"
		| "focusedPaneByTab"
	>,
	change: TabsChanged,
):
	| (Pick<
			WorkspaceState,
			"workspaces" | "activeTabByWorkspace" | "focusedPaneId"
	  > & { removedTabIds: string[] })
	| null {
	const ws = state.workspaces.find((w) => w.id === change.workspaceId);
	if (!ws || change.tabs.length === 0) return null;
	const mine = new Map(ws.tabs.map((t) => [t.id, t]));
	const tabs = change.tabs.map((t) => {
		const have = mine.get(t.id);
		return have ? { ...t, layoutJson: have.layoutJson } : t;
	});
	const kept = new Set(tabs.map((t) => t.id));
	const removedTabIds = ws.tabs.map((t) => t.id).filter((id) => !kept.has(id));
	const workspaces = state.workspaces.map((w) =>
		w.id === ws.id ? { ...w, tabs } : w,
	);
	let activeTabByWorkspace = state.activeTabByWorkspace;
	let focusedPaneId = state.focusedPaneId;
	const active = state.activeTabByWorkspace[ws.id];
	if (active && !kept.has(active)) {
		const next = tabs[0].id;
		activeTabByWorkspace = { ...activeTabByWorkspace, [ws.id]: next };
		if (state.activeWorkspaceId === ws.id) {
			focusedPaneId = restoreTabFocus(
				workspaces,
				ws.id,
				next,
				state.focusedPaneByTab,
			);
		}
	}
	return { workspaces, activeTabByWorkspace, focusedPaneId, removedTabIds };
}

/** The Tabs in this order. Some code goes by `position`, other code by the
 *  list, so both change; a Tab that keeps its place keeps its identity. */
function tabsInOrder(tabs: Tab[], ids: string[]): Tab[] {
	return inOrder(tabs, ids).map((t, i) =>
		t.position === i ? t : { ...t, position: i },
	);
}

interface PersistedFileTab {
	id: string;
	filePath: string;
	fileName: string;
}
interface PersistedFileTabState {
	tabs: PersistedFileTab[];
	activeFileTabId: string | null;
}

export const useWorkspaceStore = create<WorkspaceState>((set, get) => ({
	workspaces: [],
	activeWorkspaceId: null,
	switchingWorkspaceId: null,
	missingFolderIds: new Set(),
	activeTabByWorkspace: {},
	focusedPaneId: null,
	focusedPaneByTab: {},
	ptyStatuses: {},
	searchPaneId: null,
	workspacesInitialized: false,
	restoringOpened: false,

	loadWorkspaces: async (opts) => {
		const profileId = fallbackProfileId();
		const workspacesWithTabs = await workspacesApi.list(profileId);
		const alive = await alivePtys(workspacesWithTabs);
		// The Agents of this Window's backend: this computer's, or a remote
		// Window's Host's, which `loadWindow` read first (ABUNDIO-53).
		const agents =
			opts?.agents ??
			agentsForHost(useProfileStore.getState().remote?.hostId ?? null);
		// Clear stale ptyIds from all tabs' layouts (keeping those still
		// running, to reattach) and re-seed pending agents for any pane that
		// starts afresh and remembers an agentId from a previous session.
		const allPaneIds: string[] = [];
		const cleaned = prepareLoadedWorkspaces(
			workspacesWithTabs,
			alive,
			agents,
			allPaneIds,
			resumeForHost(useProfileStore.getState().remote?.hostId ?? null),
		);

		// Set default active tab for each workspace
		const activeTabByWorkspace: Record<string, string> = {};
		for (const s of cleaned) {
			if (s.tabs.length > 0) {
				activeTabByWorkspace[s.id] = s.tabs[0].id;
			}
		}

		// Drop any active-workspace state that points at a workspace not in the
		// newly-loaded list. This is what makes profile switching clean: when
		// the new profile has different workspaces, the old active id is stale
		// and would otherwise leave the StatusBar / focused pane referencing a
		// workspace no longer in the store.
		const newIds = new Set(cleaned.map((w) => w.id));
		const endRestore = beginOpenedRestore();
		set((state) => ({
			// Joined profiles' Workspaces are loaded on their own (phase 10).
			workspaces: [...cleaned, ...state.workspaces.filter((w) => w.joined)],
			activeTabByWorkspace,
			workspacesInitialized: true,
			activeWorkspaceId:
				state.activeWorkspaceId && newIds.has(state.activeWorkspaceId)
					? state.activeWorkspaceId
					: null,
			focusedPaneId: null,
		}));
		pty.cleanupStaleLogs(allPaneIds).catch(() => {});

		// Before the restore, so a Missing-folder Workspace is never picked
		// as the Active one. A fresh set: the previous Profile's ids mean
		// nothing here.
		try {
			const missing = await fetchMissingFolders(profileId);
			if (missing) set({ missingFolderIds: missing });

			await restoreOpenedWorkspaces(profileId);
		} finally {
			endRestore();
		}

		// Pre-populate branch chips from the persisted lastBranch so chips appear
		// immediately. The real branch name is fetched the first time each
		// workspace is activated (see setActiveWorkspace).
		const initialGitInfo: Record<
			string,
			import("./workspaceGitStore").WorkspaceGitInfo
		> = {};
		for (const ws of cleaned) {
			if (ws.lastBranch) {
				initialGitInfo[ws.id] = {
					isGitRepo: true,
					currentBranch: ws.lastBranch,
					changedFileCount: 0,
					// null, not []: git has not been asked yet, and an empty array
					// would read as "no conflicts" and tear down a restored Merge
					// view before the first fetch lands.
					conflictedPaths: null,
					additions: 0,
					deletions: 0,
				};
			}
		}
		if (Object.keys(initialGitInfo).length > 0) {
			useWorkspaceGitStore.setState((s) => ({
				byWorkspaceId: { ...s.byWorkspaceId, ...initialGitInfo },
			}));
		}

		// One-time migration: convert old fileTabsJson into file-leaf tabs
		for (const s of workspacesWithTabs) {
			if (!s.fileTabsJson || s.fileTabsJson === "{}") continue;
			try {
				const persisted: PersistedFileTabState = JSON.parse(s.fileTabsJson);
				if (!persisted.tabs?.length) continue;
				// Create a new tab for each previously-open file
				for (const ft of persisted.tabs) {
					const seedLayout: PaneNode = {
						type: "file",
						id: crypto.randomUUID(),
						filePath: ft.filePath,
					};
					await get().createTab(s.id, undefined, seedLayout);
				}
				// Clear fileTabsJson so migration doesn't re-run
				workspacesApi.update(s.id, { fileTabsJson: "" }).catch(() => {});
			} catch {
				// Malformed JSON — skip
			}
		}

		// A Window that opens or reloads while a worktree is being removed
		// shows it as removing too, and does not stay in it (ADR-0068).
		Promise.resolve()
			.then(() => worktreesApi.removals(profileId))
			.then((list) => takeHostRemovals(list ?? []))
			.catch(() => {});

		// Worktrees removed while nothing was watching.
		void dropRemovedWorktrees();
	},

	createWorkspace: async (name, rootFolder, agent, joined, opts) => {
		const profileId = joined?.profileId ?? fallbackProfileId();

		// Worktree expansion: if the picked folder is part of a repo with ≥2
		// worktrees, snap the focal Workspace to its worktree root and add every
		// other worktree as an unopened sibling. See ADR-0017.
		let focalFolder = rootFolder;
		let siblings: WorktreeEntry[] = [];
		let baseBranchFrom: string | undefined;
		// Worktree expansion stays this computer's for now (phase 10e).
		if (!joined)
			try {
				// Only real (existing) worktrees participate in expansion.
				const list = (await worktreesApi.list(rootFolder)).filter(
					(e) => e.exists,
				);
				if (list.length >= 2) {
					const focal = findFocalWorktree(list, rootFolder);
					if (focal) {
						focalFolder = focal.path;
						siblings = list.filter((e) => e.path !== focal.path);
						const main = list.find((e) => e.isPrimary);
						if (main && main.path !== focal.path) {
							baseBranchFrom = workspaceIdAtRoot(
								get().workspaces,
								profileId,
								main.path,
							);
						}
					}
				}
			} catch {
				// Not a git repo / discovery failed — plain single create.
			}

		const created = await workspacesApi.create(
			opts?.nameFor ? opts.nameFor(focalFolder) : name,
			focalFolder,
			profileId,
			joined?.hostId ?? null,
		);
		// A joined one is marked, and routed to its Host before anything else
		// is asked about it.
		let workspaceWithTabs = joined
			? { ...created, joined: { hostId: joined.hostId } }
			: created;
		if (joined) setJoinedWorkspace(workspaceWithTabs.id, joined.hostId);
		// A Container workspace is one before its first pane spawns, which
		// opening it below starts: that pane waits for the container.
		// If it cannot be turned on, the Workspace is not made: opening it would
		// start its panes (and its Agent) on the Host instead.
		// The Profile's switch decides when nothing else did (ADR-0086). A
		// Host that cannot say leaves it on the Host, as before.
		let intoProfile = opts?.containerOwner === PROFILE_CONTAINER;
		const followed =
			opts?.container === undefined && !!opts?.followProfileContainer;
		if (followed) {
			intoProfile = await profileContainersApi
				.get(profileId, joined?.hostId ?? null)
				.then((s) => s.enabled)
				.catch(() => false);
		}
		if (opts?.container || intoProfile) {
			try {
				// Into the Profile container without a restart: a running one
				// waits for the user's Restart the shared container.
				let info = intoProfile
					? await containersApi.joinProfile(workspaceWithTabs.id, false)
					: await containersApi.setEnabled(workspaceWithTabs.id, true);
				if (opts?.containerOwner && !intoProfile) {
					info = await containersApi.setSharedWith(
						workspaceWithTabs.id,
						opts.containerOwner,
					);
				}
				useContainerStore.getState().apply(info);
			} catch (e) {
				if (followed) {
					// Only the Profile's default asked for it: it stays on the
					// Host, like a Workspace the switch left out.
					opts?.onLeftOut?.(String(e));
				} else {
					await discardNewWorkspace(workspaceWithTabs.id);
					throw new Error(
						`The workspace was not created: its container could not be turned on (${String(e)}).`,
					);
				}
			}
		}
		workspaceWithTabs = await inheritBaseBranch(
			workspaceWithTabs,
			baseBranchFrom,
		);
		usePtyActivityStore.getState().markWorkspaceOpened(workspaceWithTabs.id);
		const { firstTabId, firstPaneId } = seedFocalPane(workspaceWithTabs, {
			agent,
		});
		const background = opts?.background ?? false;
		set((state) => ({
			workspaces: withWorkspace(state.workspaces, workspaceWithTabs),
			activeWorkspaceId: background
				? state.activeWorkspaceId
				: workspaceWithTabs.id,
			activeTabByWorkspace: firstTabId
				? {
						...state.activeTabByWorkspace,
						[workspaceWithTabs.id]: firstTabId,
					}
				: state.activeTabByWorkspace,
			focusedPaneId: background
				? state.focusedPaneId
				: (firstPaneId ?? state.focusedPaneId),
		}));
		useWorkspaceGitStore
			.getState()
			.fetch(workspaceWithTabs.id, focalFolder, workspaceWithTabs.baseBranch)
			.catch(() => {});

		// Add sibling worktrees as unopened Workspaces (deduped against existing).
		// They take the base branch the focal one just got.
		for (const e of siblings) {
			await get().addDiscoveredWorktree(
				basename(e.path),
				e.path,
				workspaceWithTabs.id,
			);
		}

		return workspaceWithTabs;
	},

	createWorktreeWorkspace: async (
		primaryCwd,
		branch,
		absolutePath,
		setupCommands,
		agent,
		opts,
	) => {
		// Disk-level git worktree add (slow on large repos), then the in-app
		// Workspace.
		const primary =
			(opts?.primaryId &&
				get().workspaces.find((w) => w.id === opts.primaryId)) ||
			get().workspaces.find((w) => w.rootFolder === primaryCwd && !w.joined);
		const joined = primary?.joined
			? { hostId: primary.joined.hostId, profileId: primary.profileId }
			: undefined;
		const hostId = joined?.hostId ?? null;
		const entry = await worktreesApi.add(
			primaryCwd,
			branch,
			absolutePath,
			hostId,
		);
		const inheritFrom = opts?.inheritFrom ?? primary?.id;
		try {
			return await get().addWorktreeWorkspace(entry, setupCommands, agent, {
				...opts,
				inheritFrom,
				joined,
			});
		} catch (e) {
			// The worktree exists on disk but registering its Workspace failed
			// (rare — local DB insert). Best-effort rollback so the user isn't left
			// with an orphan folder + stale `.git/worktrees` entry that would also
			// make a same-path "Edit & retry" fail with "target folder already
			// exists". If the rollback itself fails, they're no worse off than
			// before it; surface the original error either way.
			await worktreesApi
				.remove(primaryCwd, entry.path, undefined, hostId)
				.catch(() => {});
			throw e;
		}
	},

	addWorktreeWorkspace: async (entry, setupCommands, agent, opts) => {
		const background = opts?.background ?? false;
		// The watcher commonly races this in during the slow `git worktree add`:
		// it fires `worktrees-changed`, and addDiscoveredWorktree creates a bare,
		// unopened Workspace for the new folder before we get here. That entry has
		// no agent or setup commands seeded, so just switching to it would silently
		// drop the user's "Launch with" choice and their configured setup commands.
		// This bites macOS hardest: many-small-file checkouts are slower on APFS,
		// so the checkout outruns the worktrees-changed debounce far more often.
		// Seed the focal pane first (unless it's somehow already open, where a
		// pending command would never be consumed), then activate.
		const hostId = opts?.joined?.hostId ?? null;
		// It may still be adding it: then that one is used, not a second made.
		if (!hostId) await discovering.get(entry.path)?.catch(() => {});
		const existing = get().workspaces.find(
			(w) =>
				w.rootFolder === entry.path && (w.joined?.hostId ?? null) === hostId,
		);
		if (existing) {
			const alreadyOpen = usePtyActivityStore
				.getState()
				.openedWorkspaceIds.has(existing.id);
			// Asked when already open too if an Agent made it: a task it
			// starts there must not run on the Host. An open Workspace running
			// on the Host is refused instead of turned into a container under
			// its live terminals; an open Container workspace is started.
			if (alreadyOpen && opts?.madeBy)
				await refuseOpenHostWorkspace(existing.id, opts);
			if (!alreadyOpen || opts?.madeBy)
				await inheritContainer(existing.id, opts);
			if (alreadyOpen && opts?.madeBy) void startOpenContainer(existing.id);
			const based = await inheritBaseBranch(existing, opts?.inheritFrom);
			if (based !== existing) {
				get().setWorkspaceBaseBranch(existing.id, based.baseBranch);
				useWorkspaceGitStore
					.getState()
					.fetch(existing.id, entry.path, based.baseBranch)
					.catch(() => {});
				// A scheduler keeps the base branch it was started with; one not
				// started yet reads the new one when the Workspace opens.
				if (alreadyOpen) {
					await git
						.schedulerStop(existing.id)
						.then(() =>
							git.schedulerStart(existing.id, entry.path, based.baseBranch),
						)
						.catch((e) => console.warn("[git] cannot restart", e));
				}
			}
			if (alreadyOpen && opts?.task && agent) {
				// Its focal pane already has a PTY, so a seed would never be
				// consumed and the task would vanish without a word. Start the
				// task in a new Tab of that Workspace instead.
				await get().createTab(existing.id, agent, undefined, {
					activate: !background,
					task: opts.task,
				});
			} else if (!alreadyOpen && (agent || setupCommands)) {
				const { firstTabId, tabName } = seedFocalPane(existing, {
					setupCommands,
					agent,
					task: opts?.task,
				});
				if (firstTabId && tabName) {
					set((state) => ({
						workspaces: state.workspaces.map((w) =>
							w.id === existing.id ? withTabName(w, firstTabId, tabName) : w,
						),
					}));
				}
			}
			if (background) {
				usePtyActivityStore.getState().markWorkspaceOpened(existing.id);
			} else {
				get().beginWorkspaceSwitch(existing.id);
			}
			return based;
		}
		const profileId = opts?.joined?.profileId ?? fallbackProfileId();
		const made = await workspacesApi.create(
			basename(entry.path),
			entry.path,
			profileId,
			hostId,
		);
		// A Joined profile's is marked and routed to its Host first.
		let created = hostId ? { ...made, joined: { hostId } } : made;
		if (hostId) setJoinedWorkspace(created.id, hostId);
		// Before its first pane spawns, which opening it starts. A worktree that
		// should be a container and cannot become one is not kept.
		try {
			await inheritContainer(created.id, opts);
		} catch (e) {
			await discardNewWorkspace(created.id);
			throw e;
		}
		created = await inheritBaseBranch(created, opts?.inheritFrom);
		usePtyActivityStore.getState().markWorkspaceOpened(created.id);
		const { firstTabId, firstPaneId, tabName } = seedFocalPane(created, {
			setupCommands,
			agent,
			task: opts?.task,
		});
		const ws =
			firstTabId && tabName
				? withTabName(created, firstTabId, tabName)
				: created;
		set((state) => ({
			workspaces: withWorkspace(state.workspaces, ws),
			activeWorkspaceId: background ? state.activeWorkspaceId : ws.id,
			activeTabByWorkspace: firstTabId
				? { ...state.activeTabByWorkspace, [ws.id]: firstTabId }
				: state.activeTabByWorkspace,
			focusedPaneId: background
				? state.focusedPaneId
				: (firstPaneId ?? state.focusedPaneId),
		}));
		useWorkspaceGitStore
			.getState()
			.fetch(ws.id, entry.path, ws.baseBranch)
			.catch(() => {});
		return ws;
	},

	addDiscoveredWorktree: async (
		name,
		rootFolder,
		inheritFrom,
		baseBranchFrom = inheritFrom,
	) => {
		// Dedup by folder — never create a second entry for the same worktree.
		if (
			discovering.has(rootFolder) ||
			get().workspaces.some((w) => w.rootFolder === rootFolder)
		) {
			return null;
		}
		const adding = addDiscovered(name, rootFolder, inheritFrom, baseBranchFrom);
		discovering.set(rootFolder, adding);
		try {
			return await adding;
		} finally {
			discovering.delete(rootFolder);
		}
	},

	removeWorktreeWorkspace: async (workspaceId, primaryCwd, worktreePath) => {
		if (isRemovingWorkspace(workspaceId)) return null;
		const removals = useWorktreeRemovalStore.getState();
		removals.startPending(workspaceId);
		leaveRemovingWorkspace(workspaceId, primaryCwd);
		// Its files are on their way out. The windows are remembered, so a
		// failed removal brings them back with the Workspace's next open.
		fileWindows.close([workspaceId]).catch(() => {});
		// The folder goes FIRST, while the Workspace is intact (PTYs alive,
		// layout untouched): a failure (locked worktree, EBUSY, permission)
		// leaves the live session as it was (ADR-0017). The Host runs it off
		// the UI thread and, on success, deletes the Workspace and kills its
		// PTYs itself (ADR-0068), so this only waits.
		const hostId =
			get().workspaces.find((w) => w.id === workspaceId)?.joined?.hostId ??
			null;
		try {
			await worktreesApi.remove(primaryCwd, worktreePath, workspaceId, hostId);
		} catch (e) {
			const error = removalErrorText(e);
			if (isConnectionLost(error)) {
				// It may still be running on the Host: its next set decides,
				// and no failure is shown for what may not have failed.
				removals.awaitHost(workspaceId);
				worktreesApi
					.removals(fallbackProfileId())
					.then((list) => takeHostRemovals(list ?? []))
					.catch(() => {});
				return null;
			}
			removals.endPending(workspaceId, false);
			return { ok: false, error };
		}
		removals.endPending(workspaceId, true);
		// Drop what this Window holds of it. The record is gone already, so
		// the delete is a no-op there; without Rust (tests, the demo) these do
		// the whole teardown. Nothing is left to ask the backend, so a link
		// that dropped since never keeps it in this Window's list.
		await get()
			.closeWorkspace(workspaceId, { afterRemoval: true })
			.catch((e) => console.warn("[worktree] close after removal", e));
		await get()
			.deleteWorkspace(workspaceId, { afterRemoval: true })
			.catch((e) => console.warn("[worktree] delete after removal", e));
		return { ok: true };
	},

	deleteWorkspace: async (id, opts) => {
		const workspace = get().workspaces.find((s) => s.id === id);
		// Its backend ends its PTYs with the delete (ADR-0097): never while it
		// cannot be reached. After a worktree removal the backend deleted it
		// already, so nothing waits on it.
		if (workspace && !opts?.afterRemoval) assertWorkspaceReachable(id);
		if (workspace) {
			// Permanently tear down every pane across all tabs — kills PTYs, stops
			// background trackers, and purges activity entries so the Overview bar
			// counts drop even for a direct delete that skipped closeWorkspace
			// (e.g. sidebar bulk-delete, worktree sync). Idempotent if
			// closeWorkspace already ran. See ADR-0020.
			for (const tab of workspace.tabs) {
				const layout = parseTabLayout(tab.layoutJson);
				if (!layout) continue;
				const fromLayout = layoutPtyIds(layout);
				for (const paneId of collectPaneIds(layout)) {
					teardownTerminal(paneId, fromLayout[paneId]);
				}
			}
		}
		// Drop any pending debounced note save — the note row is cascade-deleted
		// with the workspace, so letting the timer fire would error on a missing FK.
		useNotesStore.getState().cancelPendingSave(id);
		// Close its File windows while their rows still name them; the
		// delete then cascades the rows away (ADR-0046).
		await fileWindows.close([id]).catch(() => {});
		if (opts?.afterRemoval) {
			await workspacesApi
				.delete(id)
				.catch((e) => console.warn("[worktree] delete after removal", e));
		} else {
			await workspacesApi.delete(id);
		}
		usePtyActivityStore.getState().unmarkWorkspaceOpened(id);
		useWorkspaceGitStore.getState().remove(id);
		set((state) => ({
			workspaces: state.workspaces.filter((s) => s.id !== id),
			activeWorkspaceId:
				state.activeWorkspaceId === id ? null : state.activeWorkspaceId,
		}));
	},

	closeWorkspace: async (id, opts) => {
		if (!get().workspaces.some((s) => s.id === id)) return null;
		// After a worktree removal its backend deleted it and ended its PTYs
		// already: only this Window's share is left to drop.
		if (opts?.afterRemoval) {
			tearDownClosedWorkspace(id);
			return "ended";
		}
		// Closing changes what runs on its backend: never while it cannot be
		// reached, so nothing is said to stop that did not (ADR-0097).
		assertWorkspaceReachable(id);
		// The backend decides and ends its PTYs, every Tab's, shown or not.
		// Meanwhile their exits are no news here (`setPtyStatus`).
		beginClosing(id);
		let answer: WorkspaceCloseAnswer;
		try {
			answer = await closeOnHost(
				id,
				opts?.forget ?? true,
				opts?.onlyIfKept ?? false,
			);
		} catch (e) {
			endClosing(id);
			throw e;
		}
		try {
			if (answer === "kept") detachKeptWorkspace(id);
			else if (answer === "ended") tearDownClosedWorkspace(id);
			// `wouldEnd`: nothing changed, the caller decides again.
		} finally {
			endClosing(id);
		}
		return answer;
	},

	renameWorkspace: async (id, name) => {
		await workspacesApi.update(id, { name });
		set((state) => ({
			workspaces: state.workspaces.map((s) =>
				s.id === id ? { ...s, name } : s,
			),
		}));
	},

	setWorktreeSetupCommands: async (id, commands) => {
		await workspacesApi.update(id, { worktreeSetupCommands: commands });
		set((state) => ({
			workspaces: state.workspaces.map((s) =>
				s.id === id ? { ...s, worktreeSetupCommands: commands } : s,
			),
		}));
	},

	setActiveWorkspace: (id) => {
		if (id && isRemovingWorkspace(id)) return;
		perfMark("abundio:switch-workspace");
		// Order matters: marking Opened first starts the File window
		// restore, which the raise (heard on the `activeWorkspaceId` change
		// below) waits on. Swapped, the raise finds no windows on a Workspace's
		// first activation. Covered by useFileWindowRaise.test.tsx.
		// A Missing folder is Active but not Opened (ADR-0053): it shows the
		// "Folder not found" panel and starts nothing, so it is neither marked
		// Opened nor remembered as the Profile's Active workspace. One that was
		// already Opened when its folder vanished still has its panes on
		// screen, so it is remembered like any other — the same test App.tsx
		// uses for the panel.
		const missing =
			!!id &&
			get().missingFolderIds.has(id) &&
			!usePtyActivityStore.getState().openedWorkspaceIds.has(id);
		// The Orchestrator workspace is never the Workspace a Profile reopens
		// on (ADR-0057), whichever view shows it (ADR-0106).
		const orchestrator = isOrchestrator(
			id ? get().workspaces.find((w) => w.id === id) : null,
		);
		// The user's own Workspace to go back to from the Orchestrator view.
		const before = get().activeWorkspaceId;
		if (orchestrator && before !== id) {
			useOrchestratorStore.getState().set({ returnWorkspaceId: before });
		}
		if (id && !missing) {
			usePtyActivityStore.getState().markWorkspaceOpened(id);
			// A Joined profile's Workspace is never the local Profile's
			// Active one to reopen on (phase 10).
			const joined = get().workspaces.find((w) => w.id === id)?.joined;
			if (!orchestrator && !joined) rememberActive(fallbackProfileId(), id);
		}
		set((state) => {
			const focusedPaneByTab = { ...state.focusedPaneByTab };
			// Save current focused pane for the current tab
			const currentWorkspaceId = state.activeWorkspaceId;
			if (currentWorkspaceId && state.focusedPaneId) {
				const currentTabId = state.activeTabByWorkspace[currentWorkspaceId];
				if (currentTabId) {
					focusedPaneByTab[currentTabId] = state.focusedPaneId;
				}
			}
			// Restore focused pane for the new workspace's active tab
			const newTabId = id ? state.activeTabByWorkspace[id] : undefined;
			const restoredFocus =
				id && newTabId
					? restoreTabFocus(state.workspaces, id, newTabId, focusedPaneByTab)
					: null;
			return {
				activeWorkspaceId: id,
				focusedPaneId: restoredFocus,
				focusedPaneByTab,
			};
		});
		// Fetch real branch name and change stats for the newly active workspace.
		// Deferred so the workspace UI (terminals, layout) renders first.
		// Skipped for a Missing folder: there is no repository to ask.
		if (id && !missing && !orchestrator) {
			setTimeout(() => {
				const ws = get().workspaces.find((s) => s.id === id);
				if (ws) {
					useWorkspaceGitStore
						.getState()
						.fetch(id, ws.rootFolder, ws.baseBranch)
						.catch(() => {});
				}
			}, 500);
		}
	},

	beginWorkspaceSwitch: (id) => {
		// A Removing worktree is never entered (ADR-0068): every way in
		// (Navigator, palette, cycles, Switch to, notifications) ends here.
		if (id && isRemovingWorkspace(id)) return;
		// Any new switch supersedes a slow-path switch still waiting on its
		// frames — clearing `switchingWorkspaceId` makes that pending callback
		// bail. Without this a Workspace cycle pressed within ~2 frames of a
		// click was reverted by the click's switch landing afterwards.
		if (id === get().activeWorkspaceId) {
			if (get().switchingWorkspaceId !== null)
				set({ switchingWorkspaceId: null });
			// Selecting the Active workspace again still raises its Markdown
			// windows (GLOSSARY.md); the hook only hears real changes.
			if (id) void raiseFileWindows(id);
			return;
		}
		// Fast path: already mounted — switch instantly with no overlay. A
		// Missing folder has nothing to mount, so it takes this path too.
		if (
			id &&
			(usePtyActivityStore.getState().openedWorkspaceIds.has(id) ||
				get().missingFolderIds.has(id))
		) {
			set({ switchingWorkspaceId: null });
			get().setActiveWorkspace(id);
			return;
		}
		// Slow path: pre-mount the target workspace's DOM behind the overlay,
		// then flip once React has committed the new subtree (~2 frames).
		// Marking Opened before the flip also keeps the File window restore
		// ahead of the raise (see setActiveWorkspace).
		if (id) usePtyActivityStore.getState().markWorkspaceOpened(id);
		set({ switchingWorkspaceId: id });
		requestAnimationFrame(() => {
			requestAnimationFrame(() => {
				if (get().switchingWorkspaceId !== id) return;
				get().setActiveWorkspace(id);
				set({ switchingWorkspaceId: null });
			});
		});
	},

	refreshMissingFolders: () => {
		// One check at a time: on a hung mount each one can take long, and a
		// burst of focus changes would otherwise stack them up.
		refreshInFlight ??= runMissingFolderRefresh().finally(() => {
			refreshInFlight = null;
		});
		return refreshInFlight;
	},

	reorderWorkspaces: (ids) => {
		const previous = get().workspaces;
		const byId = new Map(previous.map((s) => [s.id, s]));
		// `ids` need not be the complete set: anything omitted keeps its relative
		// order after the listed ids, so no workspace is dropped from state and no
		// two end up sharing a `position`.
		const listed = new Set(ids);
		const ordered = [
			...ids
				.map((id) => byId.get(id))
				.filter((w): w is WorkspaceWithTabs => w !== undefined),
			...previous.filter((w) => !listed.has(w.id)),
		];
		// `position` — not array order — is what the sidebar sorts rows by
		// (`buildWorkspaceRows`), so it must be restamped here to match what the
		// backend writes (position = index), otherwise the drop snaps back.
		// Unmoved workspaces keep their identity so their rows don't re-render.
		const reordered = ordered.map((w, i) =>
			w.position === i ? w : { ...w, position: i },
		);
		set({ workspaces: reordered });
		// Persist the full order, not just `ids` — the backend stamps only the ids
		// it receives, so a partial list would leave stale positions in the DB.
		workspacesApi.reorder(reordered.map((w) => w.id)).catch(() => {
			// The write failed, so the DB still holds the old order. Roll the UI
			// back rather than showing an order that would vanish on restart.
			if (get().workspaces === reordered) set({ workspaces: previous });
		});
	},

	// ── Tab actions ──

	createTab: async (workspaceId, agent, seedLayout, opts) => {
		const activate = opts?.activate ?? true;
		const workspace = get().workspaces.find((s) => s.id === workspaceId);

		// The seed layout may be a bare file leaf, or — for markdown files opened
		// with an auto-opened preview — a split containing the file pane.
		const seedFilePane = seedLayout ? findFilePaneInTree(seedLayout) : null;
		let name: string;
		if (opts?.name) {
			name = opts.name;
		} else if (seedFilePane) {
			name = seedFilePane.filePath.split("/").pop() || "file";
		} else if (opts?.task) {
			name = opts.task.tabName;
		} else if (agent) {
			name = agent.name;
		} else {
			name = nextTabName(workspace?.tabs.map((t) => t.name) ?? []);
		}

		const tab = await tabsApi.create(workspaceId, name);

		// If caller provided a seed layout (e.g. a file leaf), override the default terminal layout.
		let finalLayout: PaneNode;
		if (seedLayout) {
			finalLayout = seedLayout;
			const layoutJson = JSON.stringify(finalLayout);
			tab.layoutJson = layoutJson;
			saveLayout(tab.id, layoutJson).catch(() => {});
		} else {
			finalLayout = parseTabLayout(tab.layoutJson) ?? defaultLayout();
		}

		let initialFocus: string | null = collectPaneIds(finalLayout)[0] ?? null;

		if (agent && !seedLayout) {
			const terminalFocus = collectTerminalIds(finalLayout)[0] ?? null;
			if (terminalFocus) {
				if (opts?.task) {
					setPendingTask(terminalFocus, {
						argv: opts.task.argv,
						agentId: opts.task.agentId,
					});
					opts.task.onSeeded?.(terminalFocus);
				} else {
					setPendingAgent(terminalFocus, {
						commands: [[agent.command, ...(agent.args ?? [])].join(" ")],
					});
				}
				// Persist the agent identity into the layout so it survives restarts.
				const stamped = setAgentId(finalLayout, terminalFocus, agent.id);
				const stampedJson = JSON.stringify(stamped);
				tab.layoutJson = stampedJson;
				saveLayout(tab.id, stampedJson).catch(() => {});
				initialFocus = terminalFocus;
			}
		}

		if (!activate) {
			set((state) => ({
				workspaces: state.workspaces.map((s) =>
					s.id === workspaceId ? { ...s, tabs: [...s.tabs, tab] } : s,
				),
				// A Workspace with no active Tab yet (never opened) still needs one,
				// or it renders nothing when it is later switched to.
				activeTabByWorkspace: state.activeTabByWorkspace[workspaceId]
					? state.activeTabByWorkspace
					: { ...state.activeTabByWorkspace, [workspaceId]: tab.id },
			}));
			return tab;
		}

		set((state) => ({
			workspaces: state.workspaces.map((s) =>
				s.id === workspaceId ? { ...s, tabs: [...s.tabs, tab] } : s,
			),
			activeTabByWorkspace: {
				...state.activeTabByWorkspace,
				[workspaceId]: tab.id,
			},
			focusedPaneId: initialFocus,
		}));
		return tab;
	},

	closeTab: async (tabId) => {
		// Its terminals end on its backend and its layout changes there: never
		// while that cannot be reached (ADR-0097).
		const unreachable = tabUnreachable(tabId);
		if (unreachable) throw new UnreachableError(unreachable);
		const state = get();
		// Find which workspace owns this tab
		const workspace = state.workspaces.find((s) =>
			s.tabs.some((t) => t.id === tabId),
		);
		if (!workspace) return;

		const tabIndex = workspace.tabs.findIndex((t) => t.id === tabId);
		const tab = workspace.tabs[tabIndex];

		// Permanently tear down every pane in this tab — kills PTYs, stops
		// background trackers, and purges activity entries so the Overview bar
		// counts drop (ADR-0020). File-pane explorer state is cleared alongside.
		if (tab) {
			const layout = parseTabLayout(tab.layoutJson);
			if (layout) {
				// A pane this Window never showed has only its layout's ptyId,
				// and on a Host that PTY can still run (ADR-0097).
				const fromLayout = layoutPtyIds(layout);
				for (const paneId of collectPaneIds(layout)) {
					teardownTerminal(paneId, fromLayout[paneId]);
					useExplorerStore.getState().unregisterFilePane(paneId);
				}
			}
		}

		// If this is the last tab, create a new one instead of closing
		if (workspace.tabs.length <= 1) {
			const newTab = await tabsApi.create(workspace.id, FIRST_TAB_NAME);
			await tabsApi.delete(tabId);
			forgetLayout(tabId);
			set((state) => ({
				workspaces: state.workspaces.map((s) =>
					s.id === workspace.id ? { ...s, tabs: [newTab] } : s,
				),
				activeTabByWorkspace: {
					...state.activeTabByWorkspace,
					[workspace.id]: newTab.id,
				},
				// Only the Workspace on screen owns focus: a Fleet tile can close a
				// background Workspace's last pane (ADR-0040).
				focusedPaneId:
					state.activeWorkspaceId === workspace.id ? null : state.focusedPaneId,
			}));
			return;
		}

		await tabsApi.delete(tabId);
		forgetLayout(tabId);

		// Pick the next active tab
		const remainingTabs = workspace.tabs.filter((t) => t.id !== tabId);
		const currentActiveTabId = state.activeTabByWorkspace[workspace.id];
		let newActiveTabId = currentActiveTabId;
		if (currentActiveTabId === tabId) {
			// Activate the tab to the left, or the first tab
			const newIndex = Math.min(tabIndex, remainingTabs.length - 1);
			newActiveTabId = remainingTabs[Math.max(0, newIndex)]?.id;
		}

		set((state) => ({
			workspaces: state.workspaces.map((s) =>
				s.id === workspace.id
					? { ...s, tabs: s.tabs.filter((t) => t.id !== tabId) }
					: s,
			),
			activeTabByWorkspace: {
				...state.activeTabByWorkspace,
				[workspace.id]: newActiveTabId,
			},
		}));
	},

	reorderTabs: (workspaceId, tabIds) => {
		if (workspaceUnreachable(workspaceId)) return;
		tabOrder.move(workspaceId, tabIds);
	},

	setActiveTab: (workspaceId, tabId) => {
		perfMark("abundio:switch-tab");
		set((state) => {
			const focusedPaneByTab = { ...state.focusedPaneByTab };
			// Save current focused pane for the old tab
			const oldTabId = state.activeTabByWorkspace[workspaceId];
			if (oldTabId && state.focusedPaneId) {
				focusedPaneByTab[oldTabId] = state.focusedPaneId;
			}
			// Restore focused pane for the new tab, falling back to first leaf in layout
			const restoredFocus = restoreTabFocus(
				state.workspaces,
				workspaceId,
				tabId,
				focusedPaneByTab,
			);
			return {
				activeTabByWorkspace: {
					...state.activeTabByWorkspace,
					[workspaceId]: tabId,
				},
				focusedPaneId: restoredFocus,
				focusedPaneByTab,
			};
		});
	},

	renameTab: async (tabId, name) => {
		await tabsApi.update(tabId, { name });
		set((state) => ({
			workspaces: state.workspaces.map((s) => ({
				...s,
				tabs: s.tabs.map((t) => (t.id === tabId ? { ...t, name } : t)),
			})),
		}));
	},

	// ── Pane/layout actions ──

	setFocusedPane: (paneId) => {
		if (get().focusedPaneId === paneId) return;
		set({ focusedPaneId: paneId });
	},

	// Persist an agent identity onto a terminal pane in its tab's layout.
	stampAgentOnPane: (paneId, agentId) => {
		const result = findMutatedTabLayout(get().workspaces, (layout) =>
			setAgentId(layout, paneId, agentId),
		);
		if (!result) return;
		set((s) => ({
			workspaces: updateTabInWorkspaces(
				s.workspaces,
				result.tabId,
				result.layoutJson,
			),
		}));
		saveLayout(result.tabId, result.layoutJson).catch(() => {});
		// Its Agent is known now: a pane still called "Agent 3" takes its
		// Agent's **Handle prefix**.
		if (agentId)
			get()
				.ensureDefaultHandle(paneId)
				.catch(() => {});
	},

	forgetAgentSessions: (workspaceId) => {
		const ws = get().workspaces.find((w) => w.id === workspaceId);
		for (const tab of ws?.tabs ?? []) {
			const layout = parseTabLayout(tab.layoutJson);
			if (!layout) continue;
			const cleared = clearAgentSessions(layout);
			if (cleared === layout) continue;
			const layoutJson = JSON.stringify(cleared);
			set((s) => ({
				workspaces: updateTabInWorkspaces(s.workspaces, tab.id, layoutJson),
			}));
			saveLayout(tab.id, layoutJson).catch(() => {});
		}
	},

	stampAgentSessionOnPane: (paneId, agentId, sessionId) => {
		const result = findMutatedTabLayout(get().workspaces, (layout) =>
			setAgentSessionId(layout, paneId, agentId, sessionId),
		);
		if (!result) return;
		set((s) => ({
			workspaces: updateTabInWorkspaces(
				s.workspaces,
				result.tabId,
				result.layoutJson,
			),
		}));
		saveLayout(result.tabId, result.layoutJson).catch(() => {});
	},

	setAgentHandle: async (paneId, handle) => {
		// Stored trimmed, inner spaces collapsed ("  Agent  Two " → "Agent Two").
		if (handle !== null) handle = normalizeHandle(handle) ?? handle;
		const ws = get().findWorkspaceForPane(paneId);
		if (!ws) {
			return {
				ok: false,
				code: "invalid_handle",
				message: "That pane is not open.",
			};
		}
		// The Orchestrator is found by its handle: renaming it, or clearing
		// it, would lose it (the exit picker, the badge, its prompt actions)
		// and free the name for a helper.
		if (isOrchestratorPane(get().workspaces, paneId)) {
			return {
				ok: false,
				code: "handle_taken",
				message: "The Orchestrator keeps its name.",
			};
		}
		if (handle !== null) {
			// Grammar and this Workspace first, without a round trip; then
			// Rust, which sees the whole Profile. A check that fails refuses
			// the name: letting it through could make a duplicate.
			const check = checkHandle(ws.tabs, paneId, handle);
			if (!check.ok) return check;
			const profileWide = await agentControlApi
				.handleCheck(ws.id, paneId, handle)
				.catch(
					() =>
						({
							ok: false,
							code: "invalid_handle",
							message: "Could not check the name. Try again.",
						}) as const,
				);
			if (!profileWide.ok) return profileWide;
		}
		const result = findMutatedTabLayout(
			[get().findWorkspaceForPane(paneId) ?? ws],
			(layout) => setAgentHandle(layout, paneId, handle ?? undefined),
		);
		if (result) {
			set((s) => ({
				workspaces: updateTabInWorkspaces(
					s.workspaces,
					result.tabId,
					result.layoutJson,
				),
			}));
			saveLayout(result.tabId, result.layoutJson).catch(() => {});
		}
		// Every Agent has a handle: clearing one hands out a default.
		if (handle === null) await get().ensureDefaultHandle(paneId);
		return { ok: true };
	},

	ensureDefaultHandle: async (paneId) => {
		const nodeNow = () => {
			const ws = get().findWorkspaceForPane(paneId);
			const tab = ws?.tabs.find((t) => {
				const l = parseTabLayout(t.layoutJson);
				return l ? containsPane(l, paneId) : false;
			});
			const layout = tab ? parseTabLayout(tab.layoutJson) : null;
			const node = layout ? findNode(layout, paneId) : null;
			return node?.type === "terminal" ? { ws, node } : null;
		};
		const before = nodeNow();
		if (!before?.ws) return;
		const act = usePtyActivityStore.getState();
		const ptyId = act.panePtyMap?.[paneId] || before.node.ptyId;
		const agentId =
			before.node.agentId ??
			(ptyId ? act.detectedAgentIds?.[ptyId] : undefined);
		const prefix = handlePrefixFor(agentId, useSettingsStore.getState().agents);
		// Named already, unless by the "Agent 3" given before its Agent was
		// known, which now takes its Agent's prefix.
		const had = before.node.agentHandle;
		if (had && !(isFallbackDefault(had) && prefix !== FALLBACK_PREFIX)) return;
		const inAgentMode =
			!!ptyId && act.activities?.[ptyId]?.detectionMode === "agent";
		if (!had && !before.node.agentId && !inAgentMode) return;
		const handle = await agentControlApi
			.handleDefault(before.ws.id, paneId, prefix)
			.catch(() => null);
		if (!handle) return;
		// Named meanwhile (by the user, or the Agent left): leave it. But an
		// earlier call for this pane, made before its Agent was known, may
		// have written "Agent 1" meanwhile: this call's real prefix wins.
		const after = nodeNow();
		const now = after?.node.agentHandle;
		const supersedes =
			prefix !== FALLBACK_PREFIX && !!now && isFallbackDefault(now);
		if (!after?.ws || (now !== had && !supersedes)) return;
		const result = findMutatedTabLayout([after.ws], (layout) =>
			setAgentHandle(layout, paneId, handle),
		);
		if (!result) return;
		set((s) => ({
			workspaces: updateTabInWorkspaces(
				s.workspaces,
				result.tabId,
				result.layoutJson,
			),
		}));
		saveLayout(result.tabId, result.layoutJson).catch(() => {});
	},

	stampCwdOnPane: (paneId, cwd) => {
		const result = findMutatedTabLayout(get().workspaces, (layout) =>
			setCwd(layout, paneId, cwd),
		);
		if (!result) return;
		set((s) => ({
			workspaces: updateTabInWorkspaces(
				s.workspaces,
				result.tabId,
				result.layoutJson,
			),
		}));
		saveLayout(result.tabId, result.layoutJson).catch(() => {});
	},

	// Full update: local state + persist to SQLite
	updateLayout: async (tabId, layout) => {
		const layoutJson = JSON.stringify(layout);
		// Shown at once; Rust's answer wins if it differs (layoutSync.ts).
		set((state) => ({
			workspaces: updateTabInWorkspaces(state.workspaces, tabId, layoutJson),
		}));
		await saveLayout(tabId, layoutJson);
	},

	// Local-only update (no IPC) — used during drag resize for smooth visuals
	updateLayoutLocal: (tabId, layout) => {
		const layoutJson = JSON.stringify(layout);
		set((state) => ({
			workspaces: updateTabInWorkspaces(state.workspaces, tabId, layoutJson),
		}));
	},

	// Persist current layout to SQLite — used on mouseup after drag
	persistLayout: async (tabId) => {
		const state = get();
		let tab: Tab | undefined;
		for (const s of state.workspaces) {
			tab = s.tabs.find((t) => t.id === tabId);
			if (tab) break;
		}
		if (!tab) return;
		await saveLayout(tabId, tab.layoutJson);
	},

	setPtyStatus: (ptyId, status) => {
		// A Workspace being closed: its PTYs' ends are the close, not news,
		// and its panes go as soon as its backend answers (ADR-0097).
		if (status.type === "exited" && closingWorkspaces.size > 0) {
			const ws = workspaceIdOfPty(ptyId);
			if (ws && closingWorkspaces.has(ws)) return;
		}
		set((state) => ({
			ptyStatuses: { ...state.ptyStatuses, [ptyId]: status },
		}));
	},

	toggleSearch: (paneId) =>
		set((state) => {
			const target = paneId ?? state.focusedPaneId;
			return { searchPaneId: state.searchPaneId === target ? null : target };
		}),

	setWorkspaceBaseBranch: (workspaceId, baseBranch) =>
		set((state) => ({
			workspaces: state.workspaces.map((s) =>
				s.id === workspaceId ? { ...s, baseBranch } : s,
			),
		})),

	movePaneToTarget: async (sourceTabId, sourcePaneId, target) => {
		const state = get();
		const workspace = state.workspaces.find((ws) =>
			ws.tabs.some((t) => t.id === sourceTabId),
		);
		if (!workspace) return;

		const sourceTab = workspace.tabs.find((t) => t.id === sourceTabId);
		if (!sourceTab) return;

		const sourceLayout = parseTabLayout(sourceTab.layoutJson);
		if (!sourceLayout) return;

		const { remaining: sourceRemaining, removed: movedNode } = extractNode(
			sourceLayout,
			sourcePaneId,
		);
		if (!movedNode) return;

		if (target.kind === "pane-edge") {
			const { tabId: destTabId, paneId: targetPaneId, edge } = target;

			if (destTabId === sourceTabId) {
				// Same-tab move: insert beside in the post-extract remaining tree
				if (!sourceRemaining) return;
				const newLayout = insertBesideNode(
					sourceRemaining,
					targetPaneId,
					movedNode,
					edge,
				);
				await get().updateLayout(sourceTabId, newLayout);
				get().setFocusedPane(sourcePaneId);
			} else {
				// Cross-tab move
				const destTab = workspace.tabs.find((t) => t.id === destTabId);
				if (!destTab) return;
				const destLayout = parseTabLayout(destTab.layoutJson);
				if (!destLayout) return;
				const newDestLayout = insertBesideNode(
					destLayout,
					targetPaneId,
					movedNode,
					edge,
				);
				const destJson = JSON.stringify(newDestLayout);

				if (sourceRemaining) {
					const srcJson = JSON.stringify(sourceRemaining);
					await saveLayout(sourceTabId, srcJson);
					await saveLayout(destTabId, destJson);
					set((s) => ({
						workspaces: s.workspaces.map((ws) =>
							ws.id !== workspace.id
								? ws
								: {
										...ws,
										tabs: ws.tabs.map((t) => {
											if (t.id === sourceTabId)
												return { ...t, layoutJson: srcJson };
											if (t.id === destTabId)
												return { ...t, layoutJson: destJson };
											return t;
										}),
									},
						),
						activeTabByWorkspace: {
							...s.activeTabByWorkspace,
							[workspace.id]: destTabId,
						},
						focusedPaneId: sourcePaneId,
					}));
				} else {
					// Source tab becomes empty — do NOT call closeTab (it would
					// pty.deleteLog the moved pane). Do all DB writes first, then
					// a single atomic set so the pane is never in both layouts.
					await saveLayout(destTabId, destJson);
					await tabsApi.delete(sourceTabId);
					forgetLayout(sourceTabId);

					set((s) => ({
						workspaces: s.workspaces.map((ws) =>
							ws.id !== workspace.id
								? ws
								: {
										...ws,
										tabs: ws.tabs
											.filter((t) => t.id !== sourceTabId)
											.map((t) =>
												t.id === destTabId ? { ...t, layoutJson: destJson } : t,
											),
									},
						),
						activeTabByWorkspace: {
							...s.activeTabByWorkspace,
							[workspace.id]: destTabId,
						},
						focusedPaneId: sourcePaneId,
					}));
				}
			}
		} else if (target.kind === "new-tab") {
			// Build the new tab name from the moved node type
			const tabName =
				movedNode.type === "file"
					? (movedNode.filePath.split("/").pop() ?? "file")
					: nextTabName(workspace.tabs.map((t) => t.name));

			// Do all DB writes BEFORE any state update so React never sees
			// the moved paneId in two layouts at the same time (which would
			// cause TerminalPool duplicate-key unmount + deferred destroy).
			const newTab = await tabsApi.create(workspace.id, tabName);
			const movedJson = JSON.stringify(movedNode);
			newTab.layoutJson = movedJson;
			await saveLayout(newTab.id, movedJson);

			if (sourceRemaining) {
				const srcJson = JSON.stringify(sourceRemaining);
				await saveLayout(sourceTabId, srcJson);

				// Single atomic set: source shrinks + new tab appears
				set((s) => ({
					workspaces: s.workspaces.map((ws) =>
						ws.id !== workspace.id
							? ws
							: {
									...ws,
									tabs: [
										...ws.tabs.map((t) =>
											t.id === sourceTabId ? { ...t, layoutJson: srcJson } : t,
										),
										newTab,
									],
								},
					),
					activeTabByWorkspace: {
						...s.activeTabByWorkspace,
						[workspace.id]: newTab.id,
					},
					focusedPaneId: sourcePaneId,
				}));
			} else {
				// Source tab had only the moved pane — delete it.
				// Do NOT call closeTab (which would pty.deleteLog the moved pane).
				await tabsApi.delete(sourceTabId);
				forgetLayout(sourceTabId);

				set((s) => ({
					workspaces: s.workspaces.map((ws) =>
						ws.id !== workspace.id
							? ws
							: {
									...ws,
									tabs: [
										...ws.tabs.filter((t) => t.id !== sourceTabId),
										newTab,
									],
								},
					),
					activeTabByWorkspace: {
						...s.activeTabByWorkspace,
						[workspace.id]: newTab.id,
					},
					focusedPaneId: sourcePaneId,
				}));
			}
		}
	},

	// ── Derived ──

	getActiveWorkspace: () => {
		const { workspaces, activeWorkspaceId } = get();
		return workspaces.find((s) => s.id === activeWorkspaceId);
	},

	findWorkspaceForPane: (paneId: string) => {
		// Searched across ALL workspaces' tabs, not just the active one:
		// TerminalPool mounts panes for every *opened* workspace, so a pane can
		// spawn, restart or write back its ptyId while its workspace is in the
		// background. `getActiveWorkspace()` is the wrong lens for anything
		// pane-scoped.
		for (const workspace of get().workspaces) {
			for (const tab of workspace.tabs) {
				const layout = parseTabLayout(tab.layoutJson);
				if (layout && containsPane(layout, paneId)) return workspace;
			}
		}
		return null;
	},

	getActiveTab: () => {
		const state = get();
		const workspace = state.workspaces.find(
			(s) => s.id === state.activeWorkspaceId,
		);
		if (!workspace) return undefined;
		const tabId = state.activeTabByWorkspace[workspace.id];
		return workspace.tabs.find((t) => t.id === tabId);
	},

	getActiveLayout: () => {
		const tab = get().getActiveTab();
		if (!tab) return null;
		return parseTabLayout(tab.layoutJson) ?? defaultLayout();
	},

	getTabsForWorkspace: (workspaceId) => {
		const workspace = get().workspaces.find((s) => s.id === workspaceId);
		return workspace?.tabs ?? [];
	},
}));

// Rust's layout, when it differs from what this Window predicted or another
// Window changed it (ADR-0063).
onLayoutFromRust((tabId, layoutJson) => {
	const ws = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.tabs.some((t) => t.id === tabId));
	const before = ws?.tabs.find((t) => t.id === tabId)?.layoutJson ?? "";
	useWorkspaceStore.setState((state) => ({
		workspaces: updateTabInWorkspaces(state.workspaces, tabId, layoutJson),
	}));
	for (const p of replacedPtys(before, layoutJson)) {
		void followReplacedPty(p.paneId, p.ptyId, p.cwd ?? ws?.rootFolder ?? "");
	}
});

/** A Profile's Workspaces changed on their backend (`workspaces-changed`). */
export interface WorkspacesChanged {
	profileId: string;
	/** An Agent opened these: they open in every app, in the background. */
	opened?: string[];
	/** An Agent closed these, for every app; their terminals ended. */
	closed?: string[];
}

/** Told when a Joined profile's Workspaces changed on its Host. */
const joinedListeners = new Set<
	(hostId: string, change: WorkspacesChanged) => void
>();
export function onJoinedWorkspacesChanged(
	fn: (hostId: string, change: WorkspacesChanged) => void,
): () => void {
	joinedListeners.add(fn);
	return () => joinedListeners.delete(fn);
}

/** Exported for tests. */
export function tellJoinedWorkspacesChanged(
	hostId: string,
	change: WorkspacesChanged,
): void {
	for (const fn of joinedListeners) fn(hostId, change);
}

/** Which Workspace a new worktree's Workspace takes its container setting
 *  from (ABIO-16), and which Workspace's Agent made it (`worktree new`). */
export interface WorktreeContainerOpts {
	inheritFrom?: string;
	madeBy?: string | null;
}

/**
 * A worktree of a **Container workspace** is one too, with a container of
 * its own (`container_inherit`). Asked before the new Workspace is opened,
 * so its first pane waits for that container; opening it prepares it
 * (`containerSync`). A failure throws when the worktree must be a
 * container: one an Agent made (`madeBy`), or one of a Container workspace
 * (or when that cannot be told), so nothing of a container's ever runs on
 * the Host (the Host also refuses a Workspace switched off). Any other
 * worktree stays an ordinary one.
 */
async function inheritContainer(
	workspaceId: string,
	opts: WorktreeContainerOpts | undefined,
): Promise<void> {
	if (!opts?.inheritFrom) return;
	try {
		const became = await containersApi.inherit(
			workspaceId,
			opts.inheritFrom,
			opts.madeBy ?? null,
		);
		if (!became) return;
		useContainerStore.getState().apply(await containersApi.get(workspaceId));
	} catch (e) {
		// Never fall back to the Host: a worktree of a Container workspace
		// would otherwise run its Agents unsandboxed.
		let primaryBoxed = true;
		try {
			primaryBoxed =
				(await containersApi.get(opts.inheritFrom))?.enabled ?? true;
		} catch {
			// Unknown: counted as one.
		}
		if (!opts.madeBy && !primaryBoxed) {
			console.warn("[container] cannot check the worktree's container", e);
			return;
		}
		throw new Error(
			`The worktree's workspace could not be made a container (${String(e)}).`,
		);
	}
}

/** Discovered worktrees whose Workspace is being made, by folder: made on the
 *  backend, not in the store yet. */
const discovering = new Map<string, Promise<WorkspaceWithTabs | null>>();

/** `list` with `ws`, in place of its own row when a reload of the list
 *  brought that first. */
function withWorkspace(
	list: WorkspaceWithTabs[],
	ws: WorkspaceWithTabs,
): WorkspaceWithTabs[] {
	return [...list.filter((w) => w.id !== ws.id), ws];
}

/** `addDiscoveredWorktree`, once its folder is known to be new. */
async function addDiscovered(
	name: string,
	rootFolder: string,
	inheritFrom: string | undefined,
	baseBranchFrom: string | null | undefined,
): Promise<WorkspaceWithTabs | null> {
	const profileId = fallbackProfileId();
	let ws = await workspacesApi.create(name, rootFolder, profileId);
	// A worktree an Agent added inside a container is the container's
	// too: never kept as a Host Workspace.
	try {
		await inheritContainer(ws.id, { inheritFrom });
	} catch (e) {
		console.warn("[container] discovered worktree not added", rootFolder, e);
		await discardNewWorkspace(ws.id);
		return null;
	}
	ws = await inheritBaseBranch(ws, baseBranchFrom);
	// Unopened: not marked opened, not activated, no PTY, no agent. We still
	// record the active tab so switching to it later renders the first tab —
	// mirrors loadWorkspaces' default. Without this, activeTabByWorkspace[id]
	// is undefined and no tab content shows until an app restart.
	const firstTabId = ws.tabs[0]?.id;
	useWorkspaceStore.setState((state) => ({
		workspaces: withWorkspace(state.workspaces, ws),
		activeTabByWorkspace: firstTabId
			? { ...state.activeTabByWorkspace, [ws.id]: firstTabId }
			: state.activeTabByWorkspace,
	}));
	useWorkspaceGitStore
		.getState()
		.fetch(ws.id, rootFolder, ws.baseBranch)
		.catch(() => {});
	return ws;
}

/** This computer's Workspace of `profileId` on the worktree at `root` (as git
 *  spells it): by its folder, else by the worktree git found it in. */
function workspaceIdAtRoot(
	workspaces: WorkspaceWithTabs[],
	profileId: string,
	root: string,
): string | undefined {
	const key = folderKey(root);
	const facts = useWorkspaceGitStore.getState().worktreeFacts;
	const own = workWorkspaces(workspaces).filter(
		(w) => !w.joined && w.profileId === profileId,
	);
	return (
		own.find((w) => folderKey(w.rootFolder) === key) ??
		own.find((w) => {
			const found = facts[w.id]?.worktreeRoot;
			return !!found && folderKey(found) === key;
		})
	)?.id;
}

/**
 * `ws`, a worktree's new Workspace, with the **Base branch** of the Workspace
 * `sourceId` (its repository's main worktree) saved on it: copied once, never
 * over one it has, and only within one Profile of one backend. `ws` itself
 * when there is nothing to copy, or when saving failed: it then stays on
 * Auto-detect, which is no reason to lose the worktree.
 */
async function inheritBaseBranch(
	ws: WorkspaceWithTabs,
	sourceId: string | null | undefined,
): Promise<WorkspaceWithTabs> {
	if (ws.baseBranch || !sourceId) return ws;
	const source = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.id === sourceId);
	const baseBranch = source?.baseBranch;
	if (
		!baseBranch ||
		source.profileId !== ws.profileId ||
		source.joined?.hostId !== ws.joined?.hostId
	) {
		return ws;
	}
	try {
		await workspacesApi.update(ws.id, { baseBranch });
	} catch (e) {
		console.warn("[worktree] cannot save the base branch", ws.rootFolder, e);
		return ws;
	}
	return { ...ws, baseBranch };
}

/** Throws when `workspaceId` is open on the Host but `inheritContainer`
 *  would make it a Container workspace: its terminals run on the Host. */
async function refuseOpenHostWorkspace(
	workspaceId: string,
	opts: WorktreeContainerOpts,
): Promise<void> {
	if (!opts.inheritFrom) return;
	const enabled = async (id: string | null | undefined) =>
		id ? ((await containersApi.get(id))?.enabled ?? false) : false;
	if (await enabled(workspaceId)) return;
	if ((await enabled(opts.madeBy)) || (await enabled(opts.inheritFrom))) {
		throw new Error(
			"That worktree's workspace is open and runs on this computer, so an Agent in a container cannot start there.",
		);
	}
}

/** Prepare an open Container workspace's container (a no-op on the Host
 *  when it already runs, but it counts the Workspace as open there, which a
 *  **Shared container** needs); refused panes start once it is
 *  (`container-changed`). */
async function startOpenContainer(workspaceId: string): Promise<void> {
	const info = useContainerStore.getState().byWorkspace[workspaceId];
	if (!info?.enabled) return;
	try {
		useContainerStore
			.getState()
			.apply(await containersApi.prepare(workspaceId));
	} catch (e) {
		console.warn("[container] cannot prepare", workspaceId, e);
	}
}

/** Delete a Workspace this Window just made and has not shown yet (its
 *  container could not be set up). */
async function discardNewWorkspace(workspaceId: string): Promise<void> {
	try {
		await workspacesApi.delete(workspaceId);
	} catch (e) {
		console.warn("[container] cannot delete the unfinished workspace", e);
	}
	setJoinedWorkspace(workspaceId, null);
}

/** Tear down what this Window shows of Workspaces it no longer has: their
 *  panes (the PTYs are killed only where they run on this computer; a
 *  Host's keep running) and their per-Workspace state. */
function dropWorkspacesLocally(ids: string[]): void {
	const state = useWorkspaceStore.getState();
	for (const id of ids) {
		const ws = state.workspaces.find((w) => w.id === id);
		for (const tab of ws?.tabs ?? []) {
			const layout = parseTabLayout(tab.layoutJson);
			if (!layout) continue;
			for (const paneId of collectPaneIds(layout)) {
				if (ws?.joined) detachTerminal(paneId);
				else teardownTerminal(paneId);
			}
			forgetLayout(tab.id);
		}
		useExplorerStore.getState().clearWorkspaceFilePanes(id);
		useNotesStore.getState().cancelPendingSave(id);
		usePtyActivityStore.getState().unmarkWorkspaceOpened(id);
		useWorkspaceGitStore.getState().remove(id);
		setJoinedWorkspace(id, null);
	}
}

/**
 * A Joined profile's Workspaces as its Host listed them now (`fresh`, PTY ids
 * of panes no longer running already cleared), or `null` to drop them all
 * (Leave). One the Window already has keeps its Tabs (`tabs-changed` and
 * `layout-changed` bring the Host's); one gone is dropped (phase 10).
 * `back` (`heardJoinedLayouts`, from before the list was asked for): this
 * Window was away from the Host, so those Tabs take what their panes' Agents
 * did meanwhile, without an edit: a Tab's first edit is sent whole, and would
 * undo what others changed there. A Tab whose layout came in since has newer.
 */
export function setJoinedWorkspaces(
	hostId: string,
	fresh: WorkspaceWithTabs[] | null,
	back?: Map<string, number | undefined>,
): void {
	const all = useWorkspaceStore.getState();
	const mine = all.workspaces.filter((w) => w.joined?.hostId === hostId);
	const others = all.workspaces.filter((w) => w.joined?.hostId !== hostId);
	// Only a Workspace Opened here keeps the Tabs it shows; the rest (the
	// rows cached while the Host was away, too) take the Host's.
	const opened = usePtyActivityStore.getState().openedWorkspaceIds;
	const takes = (tabId: string) =>
		back?.get(tabId) === heardLayoutVersion(tabId);
	const merged = mergeRemoteWorkspaces(
		{
			workspaces: mine.filter((w) => opened.has(w.id)),
			activeWorkspaceId: null,
		},
		(fresh ?? []).map((w) => ({ ...w, joined: { hostId } })),
		true,
		back ? takes : null,
	);
	if (back) {
		for (const w of fresh ?? []) {
			const panes = terminalsOf(w);
			const mineNow = mine.find((m) => m.id === w.id);
			for (const t of mineNow?.tabs ?? []) {
				if (!takes(t.id)) continue;
				resumeLayout(t.id, (layout) => takeAgents(layout, panes));
			}
		}
	}
	const kept = new Set((fresh ?? []).map((w) => w.id));
	const removedIds = mine.map((w) => w.id).filter((id) => !kept.has(id));
	if (fresh) {
		keepUnsavedText(removedIds, { removed: true });
		leaveGoneWorkspaces(removedIds);
	}
	dropWorkspacesLocally(removedIds);
	for (const w of merged.workspaces) setJoinedWorkspace(w.id, hostId);
	const { activeWorkspaceId } = useWorkspaceStore.getState();
	const activeGone =
		activeWorkspaceId !== null && removedIds.includes(activeWorkspaceId);
	const activeTabByWorkspace = { ...all.activeTabByWorkspace };
	for (const w of merged.workspaces) {
		if (!activeTabByWorkspace[w.id] && w.tabs[0]) {
			activeTabByWorkspace[w.id] = w.tabs[0].id;
		}
	}
	useWorkspaceStore.setState({
		workspaces: [...others, ...merged.workspaces],
		activeTabByWorkspace,
		...(activeGone ? { activeWorkspaceId: null, focusedPaneId: null } : {}),
	});
}

// Which Workspace a Tab, pane, PTY or path belongs to, for routing calls
// about a Joined profile's Workspace to its Host (phase 10).
setRoutingLookups({
	workspaceOfTab: (tabId) =>
		useWorkspaceStore
			.getState()
			.workspaces.find((w) => w.tabs.some((t) => t.id === tabId))?.id,
	workspaceOfPane: (paneId) =>
		useWorkspaceStore.getState().findWorkspaceForPane(paneId)?.id,
	workspaceOfPty: (ptyId) => {
		// A new pane's PTY is in this map before its layout says so.
		const map = usePtyActivityStore.getState().panePtyMap;
		for (const [paneId, id] of Object.entries(map)) {
			if (id === ptyId) {
				const ws = useWorkspaceStore.getState().findWorkspaceForPane(paneId);
				if (ws) return ws.id;
			}
		}
		for (const ws of useWorkspaceStore.getState().workspaces) {
			for (const t of ws.tabs) {
				const layout = parseTabLayout(t.layoutJson);
				if (layout && terminalNodes(layout).some((n) => n.ptyId === ptyId)) {
					return ws.id;
				}
			}
		}
		return undefined;
	},
	// This Window's own Workspaces win over joined ones (pathOwner.ts).
	workspaceOfPath: (path) =>
		workspaceForPath(useWorkspaceStore.getState().workspaces, path),
});

/**
 * Leave a Workspace that is becoming a **Removing worktree**: if this Window
 * shows it, go to its Worktree set's primary at once (ADR-0068).
 */
function leaveRemovingWorkspace(workspaceId: string, primaryCwd: string): void {
	const state = useWorkspaceStore.getState();
	const shown =
		state.activeWorkspaceId === workspaceId ||
		state.switchingWorkspaceId === workspaceId;
	if (!shown) return;
	const primary = state.workspaces.find(
		(w) => w.rootFolder === primaryCwd && !w.joined,
	);
	if (primary && !isRemovingWorkspace(primary.id)) {
		state.beginWorkspaceSwitch(primary.id);
	} else {
		state.setActiveWorkspace(null);
	}
}

function takeHostRemovals(list: WorktreeRemoval[], ended?: RemovalEnded): void {
	const started = useWorktreeRemovalStore
		.getState()
		.setHostRemovals(list, ended);
	for (const r of started) leaveRemovingWorkspace(r.workspaceId, r.primaryCwd);
}

// The Profile's Removing worktrees changed (ADR-0068): one started or ended,
// in this Window or another.
onSharedFromRust<{
	profileId: string;
	removals: WorktreeRemoval[];
	ended?: RemovalEnded;
	fromHost?: string;
}>("worktree-removals-changed", (change) => {
	const own = useProfileStore.getState().remote?.hostId ?? null;
	if ((change.fromHost ?? null) !== own) return;
	if (change.profileId !== fallbackProfileId()) return;
	takeHostRemovals(change.removals, change.ended);
});

// A removed worktree's row stays greyed until its Workspace leaves the list.
useWorkspaceStore.subscribe((state, prev) => {
	if (state.workspaces === prev.workspaces) return;
	useWorktreeRemovalStore
		.getState()
		.pruneGone(new Set(state.workspaces.map((w) => w.id)));
});

/** Never leave the user looking at nothing: if the Workspace on screen was
 *  closed or removed elsewhere, go to another Opened one. */
function leaveGoneWorkspaces(removedIds: readonly string[]): void {
	const { activeWorkspaceId, workspaces, setActiveWorkspace } =
		useWorkspaceStore.getState();
	if (!activeWorkspaceId || !removedIds.includes(activeWorkspaceId)) return;
	const { openedWorkspaceIds } = usePtyActivityStore.getState();
	const next = workWorkspaces(workspaces).find(
		(w) =>
			openedWorkspaceIds.has(w.id) &&
			!removedIds.includes(w.id) &&
			!isRemovingWorkspace(w.id),
	);
	setActiveWorkspace(next?.id ?? null);
}

/** The Workspaces of this Window's own backend as they are now, with what
 *  changed: closed for all, or opened, by an Agent. Exported for tests. */
export async function takeWorkspaceChange(
	change: WorkspacesChanged,
): Promise<void> {
	for (const id of change.closed ?? []) detachClosedElsewhere(id);
	const listed = await workspacesApi.list(change.profileId);
	const known = new Set(
		useWorkspaceStore.getState().workspaces.map((w) => w.id),
	);
	// Ones not seen here come with the terminals already running in them.
	const added = listed.filter((w) => !known.has(w.id));
	const alive = await alivePtys(added);
	// Another Profile is on screen by now.
	if (change.profileId !== fallbackProfileId()) return;
	const host = useProfileStore.getState().remote?.hostId ?? null;
	const prepared = new Map(
		prepareLoadedWorkspaces(
			added,
			alive,
			agentsForHost(host),
			[],
			resumeForHost(host),
		).map((w) => [w.id, w]),
	);
	const all = useWorkspaceStore.getState();
	const joined = all.workspaces.filter((w) => w.joined);
	const merged = mergeRemoteWorkspaces(
		{ ...all, workspaces: all.workspaces.filter((w) => !w.joined) },
		listed.map((w) => prepared.get(w.id) ?? w),
		true,
	);
	keepUnsavedText(merged.removedIds, { removed: true });
	leaveGoneWorkspaces(merged.removedIds);
	dropWorkspacesLocally(merged.removedIds);
	const activeTabByWorkspace = { ...all.activeTabByWorkspace };
	for (const w of prepared.values()) {
		if (!activeTabByWorkspace[w.id] && w.tabs[0]) {
			activeTabByWorkspace[w.id] = w.tabs[0].id;
		}
	}
	useWorkspaceStore.setState({
		workspaces: [...merged.workspaces, ...joined],
		activeTabByWorkspace,
	});
	for (const id of change.opened ?? []) {
		if (merged.workspaces.some((w) => w.id === id)) {
			usePtyActivityStore.getState().markWorkspaceOpened(id);
		}
	}
}

/** Taken one at a time: an older list must not land last. */
let workspaceChanges: Promise<void> = Promise.resolve();

// Another Window of this Profile made, renamed, moved or deleted a
// Workspace (phase 9: another app on the same Host), or an Agent opened or
// closed one (ADR-0100).
onSharedFromRust<WorkspacesChanged & { fromHost?: string }>(
	"workspaces-changed",
	(change) => {
		// Ids are unique only within one backend: where it came from decides.
		const own = useProfileStore.getState().remote?.hostId ?? null;
		const from = change.fromHost ?? null;
		// A Joined profile's list is read again by its own section (phase 10).
		if (from !== own) {
			if (from) tellJoinedWorkspacesChanged(from, change);
			return;
		}
		// Another Profile of this Window's own backend: not shown here.
		if (change.profileId !== fallbackProfileId()) return;
		workspaceChanges = workspaceChanges.then(() =>
			takeWorkspaceChange(change).catch((e) =>
				console.warn("[sync] cannot read the Workspaces again", e),
			),
		);
	},
);

const tabOrder = createTabOrderSaver({
	read: (workspaceId) =>
		useWorkspaceStore
			.getState()
			.workspaces.find((w) => w.id === workspaceId)
			?.tabs.map((t) => t.id) ?? null,
	show: (workspaceId, ids) =>
		useWorkspaceStore.setState((state) => ({
			workspaces: state.workspaces.map((w) =>
				w.id === workspaceId ? { ...w, tabs: tabsInOrder(w.tabs, ids) } : w,
			),
		})),
	save: (workspaceId, ids) => tabsApi.reorder(workspaceId, ids),
	load: async (workspaceId) =>
		(await tabsApi.list(workspaceId)).map((t) => t.id),
});

// Another Window of this Profile created, closed, renamed or moved a Tab.
onTabsFromRust((change) => {
	tabOrder.changedElsewhere(change.workspaceId);
	const merged = mergeRemoteTabs(useWorkspaceStore.getState(), change);
	if (!merged) return;
	const { removedTabIds, ...next } = merged;
	for (const id of removedTabIds) forgetLayout(id);
	useWorkspaceStore.setState(next);
});

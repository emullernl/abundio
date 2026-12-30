/**
 * The Window side of the **Orchestrator** (ADR-0057): entering and leaving
 * the Orchestrator view, picking its Agent, and starting it.
 *
 * While the view is on screen the Orchestrator workspace is the **Active
 * workspace**, so its Tab bar, panes, focus and every pane shortcut work as
 * they do in any Workspace. Leaving the view makes the Workspace that was
 * Active before Active again.
 *
 * The **Agents list** shows the Orchestrator too, and starts it in the
 * Workspace view (`startOrchestratorFromList`, ADR-0106). Both ways share one
 * start (`ensureStarted`), so it never starts twice.
 */

import {
	agentsForWorkspace,
	hostOfWorkspace,
	resumeForHost,
} from "../stores/hostAgentsStore";
import { useOrchestratorStore } from "../stores/orchestratorStore";
import { fallbackProfileId, useProfileStore } from "../stores/profileStore";
import {
	isAttaching,
	usePtyActivityStore,
	wasPtyRemoved,
} from "../stores/ptyActivityStore";
import { useSettingsStore } from "../stores/settingsStore";
import { useWindowUiStore, viewCovered } from "../stores/windowUiStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { sizeForHiddenPane } from "./hiddenAgentStart";
import {
	FOLDER_MISSING_PREFIX,
	listen,
	orchestrator as orchestratorApi,
	shells,
} from "./ipc";
import { folderMissingReason } from "./missingFolder";
import { shellSupportsTasks } from "./newTask";
import {
	agentLeftPane,
	orchestratorPane,
	orchestratorSessionOf,
	type PaneRef,
	paneRunsAgent,
	stampOrchestrator,
	startPane,
} from "./orchestrator";
import { focusWhenPlaced } from "./orchestratorActions";
import { badgeAgents, orchestratorBadge } from "./orchestratorBadge";
import { orchestratorStart } from "./orchestratorLaunch";
import { loadOrchestratorTabs } from "./orchestratorTabs";
import { revealPane } from "./paneLocation";
import { clearPaneSignals, restartUnmountedPane } from "./paneRestart";
import {
	collectTerminals,
	findNode,
	parseTabLayout,
	setAgentHandle,
	setAgentId,
} from "./paneTree";
import { setPendingAgent, setPendingTask } from "./pendingAgentRegistry";
import {
	followHiddenPty,
	getTerminal,
	restartPanePty,
	shownGrid,
	startPtyUnlessShown,
} from "./terminalManager";
import type { Tab, WorkspaceWithTabs } from "./types";
import { isOrchestrator } from "./workspaceKind";

const store = () => useOrchestratorStore.getState();
const workspaces = () => useWorkspaceStore.getState();

/** Puts `ws` into the workspace store if it is not there yet (first ever
 *  ensure), with an active Tab so it renders when switched to. */
function upsertWorkspace(ws: WorkspaceWithTabs): void {
	useWorkspaceStore.setState((s) => {
		const present = s.workspaces.some((w) => w.id === ws.id);
		const first = [...ws.tabs].sort((a, b) => a.position - b.position)[0];
		return {
			workspaces: present
				? s.workspaces.map((w) =>
						w.id === ws.id ? { ...w, rootFolder: ws.rootFolder } : w,
					)
				: [...s.workspaces, ws],
			activeTabByWorkspace:
				s.activeTabByWorkspace[ws.id] || !first
					? s.activeTabByWorkspace
					: { ...s.activeTabByWorkspace, [ws.id]: first.id },
		};
	});
}

function storedWorkspace(id: string): WorkspaceWithTabs | undefined {
	return workspaces().workspaces.find((w) => w.id === id);
}

/** This Window's own Profile's Orchestrator workspace (a Joined profile's is
 *  never in the store). */
function ownWorkspace(): WorkspaceWithTabs | undefined {
	return workspaces().workspaces.find(isOrchestrator);
}

// ── A start in progress ──

/** Counts installs: a start begun for another Profile reports nothing. */
let session = 0;
/** The shared start, until the Agent's pane has been set up. */
let preparing: Promise<Prepared | null> | null = null;
/** The pane it was started in, until it reaches agent mode there. */
let launchedPane: string | null = null;
let launchTimer: ReturnType<typeof setTimeout> | null = null;
/** The Orchestrator's pane, also after its Agent exited there. */
let ownPaneId: string | null = null;

/** A start not in agent mode by then counts as over: the row can be clicked
 *  again (a refused spawn, a shell that never came up). */
export const LAUNCH_LIMIT_MS = 20_000;

/** A click before this never starts it over: on a slow Host its Agent may
 *  only be late. */
export const SLOW_LAUNCH_MS = 120_000;
/** The last start that did not reach agent mode yet. */
let lateLaunch: { paneId: string; at: number } | null = null;

function syncStarting(): void {
	const starting = preparing !== null || launchedPane !== null;
	if (store().starting !== starting) store().set({ starting });
}

function setLaunched(paneId: string | null): void {
	if (launchTimer) clearTimeout(launchTimer);
	launchTimer = paneId
		? setTimeout(() => {
				launchedPane = null;
				syncStarting();
			}, LAUNCH_LIMIT_MS)
		: null;
	launchedPane = paneId;
	lateLaunch = paneId ? { paneId, at: Date.now() } : null;
	syncStarting();
}

/** The activity entry of what runs in `paneId`, and its PTY. */
function paneActivity(paneId: string) {
	const { panePtyMap, activities } = usePtyActivityStore.getState();
	const ptyId = panePtyMap[paneId] || getTerminal(paneId)?.ptyId;
	return ptyId ? { ptyId, entry: activities[ptyId] } : null;
}

function ptyExited(ptyId: string): boolean {
	return workspaces().ptyStatuses[ptyId]?.type === "exited";
}

/** The launched pane reached agent mode, or its shell ended. */
function checkLaunched(): void {
	if (!lateLaunch) return;
	const at = paneActivity(lateLaunch.paneId);
	if (!at) return;
	if (at.entry?.detectionMode === "agent" || ptyExited(at.ptyId)) {
		setLaunched(null);
	}
}

/**
 * The pane to start in. Never one the user or a helper is using: not a pane
 * running an Agent or a command, and, once the Orchestrator's own pane was
 * closed, no other live terminal either.
 */
function pickStartPane(tabs: readonly Tab[]): PaneRef | null {
	const { panePtyMap, activities } = usePtyActivityStore.getState();
	const agents = new Set(
		badgeAgents(tabs, panePtyMap, activities).map((a) => a.paneId),
	);
	return startPane(tabs, {
		lastPaneId: ownPaneId,
		busy: (paneId) => {
			if (agents.has(paneId)) return true;
			const at = paneActivity(paneId);
			if (!at || ptyExited(at.ptyId)) return false;
			if (at.entry?.shellCommandRunning) return true;
			return ownPaneId !== null && paneId !== ownPaneId;
		},
	});
}

/** Whether what runs in the pane is known not to be the Agent it is stamped
 *  with: its shell ended, or it is a plain shell (one that started when a
 *  helper's row opened the Workspace). Unknown counts as running. */
function agentIsNotThere(paneId: string): boolean {
	const at = paneActivity(paneId);
	if (!at) return false;
	if (ptyExited(at.ptyId)) return true;
	if (
		lateLaunch?.paneId === paneId &&
		Date.now() - lateLaunch.at < SLOW_LAUNCH_MS
	) {
		return false;
	}
	// Just attached: which Agent it runs is not known yet.
	return at.entry?.detectionMode === "shell" && !isAttaching(at.ptyId);
}

/** Whether the user runs a command of their own in the pane: a plain shell
 *  started there when a helper's row opened the Workspace. */
function runsOwnCommand(paneId: string): boolean {
	const at = paneActivity(paneId);
	return (
		launchedPane !== paneId &&
		!!at?.entry?.shellCommandRunning &&
		agentIsNotThere(paneId) &&
		!ptyExited(at.ptyId)
	);
}

/** The pane is the user's now: it is no longer the Orchestrator's. Its
 *  session stays remembered (`lastSession`), so a start elsewhere resumes. */
async function releasePane(pane: PaneRef): Promise<void> {
	const tab = ownWorkspace()?.tabs.find((t) => t.id === pane.tabId);
	const layout = tab ? parseTabLayout(tab.layoutJson) : null;
	if (!tab || !layout) return;
	await workspaces().updateLayout(
		tab.id,
		setAgentHandle(
			setAgentId(layout, pane.paneId, undefined),
			pane.paneId,
			undefined,
		),
	);
}

/** `keep`: start it only if the pane does not run it yet. `fresh`: a new
 *  conversation (a new pick). `resume`: start it again, resuming. */
type StartMode = "keep" | "fresh" | "resume";

/**
 * Makes `agentId` the Agent of the Orchestrator's pane and starts it there:
 * stamps the pane (Agent and handle), then starts it with the spawn (or, in
 * a shell other than zsh or bash, by typing its line), restarting a live
 * PTY. See `orchestratorLaunch.ts` for how a failed resume falls back.
 */
async function startAgentIn(
	ws: WorkspaceWithTabs,
	agentId: string,
	mode: StartMode,
): Promise<void> {
	// A Profile switch meanwhile: this start is not the new Profile's.
	const mine = session;
	const settings = useSettingsStore.getState();
	// Its Host's Agents: a remote Window's Orchestrator runs on its Host
	// (ADR-0064).
	const agents = agentsForWorkspace(ws.id);
	if (!agents.some((a) => a.id === agentId)) {
		throw new Error("That agent is not available any more.");
	}
	let { tabs } = ws;
	if (mode === "keep") {
		// Starting it there would kill what the user runs.
		const own = orchestratorPane(tabs);
		if (own && runsOwnCommand(own.paneId)) {
			await releasePane(own);
			if (mine !== session) return;
			tabs = storedWorkspace(ws.id)?.tabs ?? tabs;
		}
	}
	let target = pickStartPane(tabs);
	if (!target) {
		// Every Tab was closed: open a new one for the Agent.
		// Not activated: while the user works elsewhere, that would move the
		// Focused pane. Its Tab only comes forward in its own Workspace.
		const tab = await workspaces().createTab(ws.id, undefined, undefined, {
			activate: false,
			name: "Orchestrator",
		});
		if (mine !== session) return;
		if (workspaces().activeWorkspaceId === ws.id) {
			workspaces().setActiveTab(ws.id, tab.id);
		} else {
			useWorkspaceStore.setState((s) => ({
				activeTabByWorkspace: { ...s.activeTabByWorkspace, [ws.id]: tab.id },
			}));
		}
		target = startPane([tab]);
		if (!target) return;
	}
	const tab = storedWorkspace(ws.id)?.tabs.find((t) => t.id === target.tabId);
	const layout = tab ? parseTabLayout(tab.layoutJson) : null;
	if (!tab || !layout) return;
	const sameAgent = paneRunsAgent(layout, target.paneId, agentId);
	// Another Agent ran here: nothing of this one's to resume. A pane with no
	// Agent (it exited) resumes the conversation it left.
	const before = findNode(layout, target.paneId);
	const ranOtherAgent =
		before?.type === "terminal" &&
		before.agentId !== undefined &&
		before.agentId !== agentId;
	const stamped = stampOrchestrator(layout, target.paneId, agentId);
	if (stamped !== layout) {
		await workspaces().updateLayout(tab.id, stamped);
		if (mine !== session) return;
	}

	const live = getTerminal(target.paneId)?.ptyId;
	// It can also run with no terminal mounted here: on a Host, or in a
	// Workspace not Opened in this Window.
	const running =
		live ||
		paneActivity(target.paneId)?.ptyId ||
		(before?.type === "terminal" ? before.ptyId : "");
	// Already running this Agent: leave it, unless asked to start it again.
	if (mode === "keep" && sameAgent) {
		if (launchedPane === target.paneId) return;
		if (running && !agentIsNotThere(target.paneId)) return;
	}
	// A newly picked or changed Agent starts a new conversation (there is
	// none of its own to resume here); otherwise its last one is resumed.
	const node = findNode(stamped, target.paneId);
	// The pane forgets its session when its Agent exits; the same Agent
	// picked again resumes by the id remembered while it ran (ADR-0060).
	const last = store().lastSession;
	const sessionId =
		(node?.type === "terminal" ? node.agentSessionId : undefined) ??
		(last?.agentId === agentId ? last.sessionId : undefined);
	// This computer's shell setting is this computer's; on a Host, its own.
	const ownShell = hostOfWorkspace(ws.id) === null ? settings.shellPath : null;
	const shell = ownShell || (await shells.default().catch(() => ""));
	if (mine !== session) return;
	const start = orchestratorStart({
		agents,
		agentId,
		sessionId,
		mode: mode === "fresh" || ranOtherAgent ? "fresh" : "resume",
		resumeSetting: resumeForHost(hostOfWorkspace(ws.id)),
		shellOk: !shell || shellSupportsTasks(shell),
	});
	if (!start) return;
	const cwd = storedWorkspace(ws.id)?.rootFolder ?? ws.rootFolder;
	ownPaneId = target.paneId;
	// What the old process said is not about the new one.
	if (running) clearPaneSignals(target.paneId, running);
	if (live) {
		// The old PTY is dropped before this returns, so the pane is not taken
		// for started because of it.
		const restarted = restartPanePty(target.paneId, {
			cwd,
			...(start.kind === "spawn"
				? { task: start.task }
				: { agentCommand: start.command }),
			preserveScrollback: true,
		});
		setLaunched(target.paneId);
		await restarted;
		return;
	}
	if (running) {
		restartUnmountedPane({
			paneId: target.paneId,
			ptyId: running,
			tabId: target.tabId,
		});
	}
	if (start.kind === "spawn") {
		setPendingTask(target.paneId, start.task);
	} else {
		setPendingAgent(target.paneId, { commands: [start.command] });
	}
	setLaunched(target.paneId);
}

interface Prepared {
	ws: WorkspaceWithTabs;
	/** `null`: no Agent chosen yet, so nothing was started. */
	agentId: string | null;
}

/**
 * The one way the Orchestrator is started where it does not run yet: finds or
 * makes its Workspace, reads its Agent and starts that (`keep`). A second
 * call while one is going on gets the same answer. `null`: the Window
 * changed Profile meanwhile.
 */
function ensureStarted(): Promise<Prepared | null> {
	if (preparing) return preparing;
	const mine = session;
	const run = (async () => {
		const profileId = fallbackProfileId();
		const ensured = await orchestratorApi.ensure(profileId);
		if (mine !== session) return null;
		upsertWorkspace(ensured);
		// Its folder is there now, whatever the last check found.
		if (workspaces().missingFolderIds.has(ensured.id)) {
			const missing = new Set(workspaces().missingFolderIds);
			missing.delete(ensured.id);
			useWorkspaceStore.setState({ missingFolderIds: missing });
		}
		const agentId = await orchestratorApi.agent(profileId);
		if (mine !== session) return null;
		store().set({ workspaceId: ensured.id, agentId, agentChosen: !!agentId });
		if (agentId) {
			await startAgentIn(
				storedWorkspace(ensured.id) ?? ensured,
				agentId,
				"keep",
			);
			if (mine !== session) return null;
		}
		return { ws: storedWorkspace(ensured.id) ?? ensured, agentId };
	})().finally(() => {
		if (preparing !== run) return;
		preparing = null;
		syncStarting();
	});
	preparing = run;
	syncStarting();
	return run;
}

/** The user went elsewhere while it was starting: it starts all the same,
 *  unseen, and they stay where they are. */
function startUnseen(ws: WorkspaceWithTabs): void {
	usePtyActivityStore.getState().markWorkspaceOpened(ws.id);
	const pane = launchedPane;
	if (!pane) return;
	startPtyUnlessShown(pane, () => {
		const s = workspaces();
		return sizeForHiddenPane(pane, s.workspaces, s.focusedPaneId, shownGrid);
	});
}

/**
 * A click on the Orchestrator's dimmed row in the Agents list: start it in
 * the Workspace view and go there, unless the user went elsewhere meanwhile.
 * What needs an answer (no Agent chosen, a missing folder, a Host that is
 * not connected) is asked by the Orchestrator view.
 */
export async function startOrchestratorFromList(): Promise<void> {
	if (store().starting) return;
	useWindowUiStore.getState().showWorkspaceView();
	const here = () =>
		workspaces().switchingWorkspaceId ?? workspaces().activeWorkspaceId;
	const from = here();
	const stillWanted = () => {
		const ui = useWindowUiStore.getState();
		return (
			!ui.orchestratorViewOpen &&
			!ui.fleetConsoleOpen &&
			!viewCovered(ui) &&
			here() === from
		);
	};
	const askInView = () => {
		if (stillWanted())
			useWindowUiStore.getState().setOrchestratorViewOpen(true);
	};
	try {
		const started = await ensureStarted();
		if (!started) return;
		const pane = orchestratorPane(started.ws.tabs);
		if (!started.agentId || !pane) {
			askInView();
		} else if (stillWanted()) {
			usePtyActivityStore.getState().markWorkspaceOpened(started.ws.id);
			revealPane(pane.paneId, started.ws.id, pane.tabId);
		} else if (!orchestratorViewWanted()) {
			startUnseen(started.ws);
		}
	} catch (e) {
		console.warn("The Orchestrator could not be started:", e);
		askInView();
	}
}

/** Makes the Orchestrator workspace Active; `setActiveWorkspace` remembers
 *  what to go back to. */
function activate(ws: WorkspaceWithTabs): void {
	const stays = workspaces().activeWorkspaceId === ws.id;
	if (!stays) workspaces().setActiveWorkspace(ws.id);
	store().set({ phase: "ready" });
	// After the caller has chosen which pane gets the focus.
	if (stays) refocusSoon();
}

/** The Orchestrator workspace stayed Active while the view around it came or
 *  went, so nothing else gives its terminal the keyboard back. */
function refocusSoon(): void {
	// A frame later: a Switch to chooses its pane only after the view closed.
	requestAnimationFrame(() => {
		const { focusedPaneId, activeWorkspaceId } = workspaces();
		const ui = useWindowUiStore.getState();
		// Never a terminal behind the Fleet Console or an overlay.
		if (ui.fleetConsoleOpen || viewCovered(ui)) return;
		// Nor over a file the Orchestrator just opened the view for.
		if (ui.orchestratorViewOpen && store().fileTabFocused) return;
		if (!activeWorkspaceId || activeWorkspaceId !== ownWorkspace()?.id) return;
		if (focusedPaneId && getTerminal(focusedPaneId)) {
			focusWhenPlaced(focusedPaneId, null);
		}
	});
}

/** On entering the view: the pane that wants the user most (the
 *  Orchestrator, or a helper, Waiting or Ready) gets keyboard focus, its Tab
 *  made active. Otherwise focus stays where the view last left it. */
function focusWhoWantsYou(ws: WorkspaceWithTabs): void {
	const { panePtyMap, activities } = usePtyActivityStore.getState();
	const target = orchestratorBadge(
		badgeAgents(ws.tabs, panePtyMap, activities),
	)?.focus;
	if (!target) return;
	workspaces().setActiveTab(ws.id, target.tabId);
	workspaces().setFocusedPane(target.paneId);
}

let entering: Promise<void> | null = null;
/** The Profile's file tabs were read: a file the Orchestrator opened before
 *  the view was ever open is not all of them. */
let tabsLoaded = false;

/** The view came on screen (opened, or restored at launch). */
export function enterOrchestratorView(): Promise<void> {
	if (entering) return entering;
	const run = (async () => {
		const mine = session;
		const selected = store().selectedTabId;
		store().set({ phase: "loading", error: null, missingFolder: null });
		try {
			const started = await ensureStarted();
			if (!started) return;
			if (!tabsLoaded || store().fileTabs.length === 0) {
				await loadOrchestratorTabs(fallbackProfileId());
				if (mine !== session) return;
				tabsLoaded = true;
				// Opened by the Orchestrator just before the view came up.
				if (selected) store().set({ selectedTabId: selected });
			}
			// Leaving while we waited: stay out.
			if (!orchestratorViewWanted()) {
				if (started.agentId) startUnseen(started.ws);
				return;
			}
			if (!started.agentId) {
				store().set({ phase: "pick" });
				return;
			}
			const live = storedWorkspace(started.ws.id) ?? started.ws;
			activate(live);
			focusWhoWantsYou(live);
		} catch (e) {
			if (mine !== session) return;
			const missing = folderMissingReason(e);
			store().set({
				phase: "error",
				error: e instanceof Error ? e.message : String(e),
				missingFolder: missing
					? missing.slice(FOLDER_MISSING_PREFIX.length).trim()
					: null,
			});
		}
	})().finally(() => {
		if (entering === run) entering = null;
	});
	entering = run;
	return run;
}

/** The view left the screen: give the Workspace view its Workspace back. That
 *  is the Orchestrator's own when the view was opened from there. */
export function leaveOrchestratorView(): void {
	const { returnWorkspaceId, returnToOrchestrator } = store();
	store().set({
		phase: "idle",
		changingAgent: false,
		peekFocused: false,
		returnToOrchestrator: false,
		// The question which Agent to start is the view's; its row starts it.
		exited: false,
	});
	const active = workspaces().activeWorkspaceId;
	const own = ownWorkspace();
	if (!own || active !== own.id) return;
	const opened = usePtyActivityStore.getState().openedWorkspaceIds;
	if (returnToOrchestrator && opened.has(own.id)) {
		refocusSoon();
		return;
	}
	const back =
		returnWorkspaceId &&
		storedWorkspace(returnWorkspaceId) &&
		opened.has(returnWorkspaceId)
			? returnWorkspaceId
			: (workspaces().workspaces.find(
					(w) => !isOrchestrator(w) && opened.has(w.id),
				)?.id ?? null);
	workspaces().setActiveWorkspace(back);
}

/** The user picked (or changed) the Orchestrator's Agent. */
export async function pickOrchestratorAgent(agentId: string): Promise<void> {
	const profileId = fallbackProfileId();
	const { workspaceId, agentId: before } = store();
	const ws = workspaceId ? storedWorkspace(workspaceId) : undefined;
	if (!ws) return;
	const mine = session;
	try {
		await orchestratorApi.setAgent(profileId, agentId);
		if (mine !== session) return;
		store().set({
			agentId,
			agentChosen: true,
			changingAgent: false,
			exited: false,
		});
		if (before !== agentId) await startAgentIn(ws, agentId, "fresh");
		else await startAgentIn(ws, agentId, "keep");
		if (mine !== session) return;
		activate(storedWorkspace(ws.id) ?? ws);
	} catch (e) {
		if (mine !== session) return;
		store().set({
			phase: "error",
			error: e instanceof Error ? e.message : String(e),
		});
	}
}

/** The Orchestrator's Agent: as known here, else asked (the view was never
 *  opened in this Window). */
async function chosenAgent(): Promise<string | null> {
	return store().agentId ?? (await orchestratorApi.agent(fallbackProfileId()));
}

/** "Start the Orchestrator" after its Agent exited, and Restart Agent on its
 *  row. */
export async function restartOrchestrator(): Promise<void> {
	store().set({ exited: false });
	const mine = session;
	const agentId = await chosenAgent();
	const ws = ownWorkspace();
	if (mine !== session || !ws || !agentId) return;
	await startAgentIn(ws, agentId, "resume");
	if (mine !== session || !launchedPane) return;
	// No terminal of its own here yet: start it unseen.
	if (!getTerminal(launchedPane)?.ptyId) startUnseen(ws);
}

/** Moves the Orchestrator to `path` (`null`: its default folder), from the
 *  view's "folder is missing" card, then starts it there. */
export async function chooseOrchestratorFolder(
	path: string | null,
): Promise<void> {
	try {
		await orchestratorApi.setFolder(fallbackProfileId(), path);
	} catch (e) {
		store().set({ error: e instanceof Error ? e.message : String(e) });
		return;
	}
	await enterOrchestratorView();
}

/**
 * The Profile's **Orchestrator folder** changed (Settings, or the view's
 * missing-folder card; ADR-0059). The Workspace now points there; a running
 * Orchestrator restarts in it with a new conversation (its history is kept
 * per folder), and a view stuck on the missing folder tries again.
 */
export async function orchestratorFolderChanged(
	profileId: string,
): Promise<void> {
	if (profileId !== fallbackProfileId()) return;
	if (store().phase === "error") {
		if (orchestratorViewWanted()) await enterOrchestratorView();
		return;
	}
	if (!ownWorkspace()) return;
	let agentId: string | null;
	try {
		upsertWorkspace(await orchestratorApi.ensure(profileId));
		agentId = await chosenAgent();
	} catch {
		return;
	}
	const ws = ownWorkspace();
	const pane = ws ? orchestratorPane(ws.tabs) : null;
	if (!ws || !agentId || !pane || !getTerminal(pane.paneId)?.ptyId) return;
	await startAgentIn(ws, agentId, "fresh");
}

function orchestratorViewWanted(): boolean {
	return useWindowUiStore.getState().orchestratorViewOpen;
}

/** Wires the session to the view: enter when it shows, leave when it goes.
 *  Runs once the Window's Workspaces are loaded, and again for each Profile
 *  (`App.tsx`). Returns the unsubscribe. */
export function installOrchestratorSession(): () => void {
	const mine = ++session;
	preparing = null;
	entering = null;
	tabsLoaded = false;
	ownPaneId = null;
	setLaunched(null);
	store().set({
		phase: "idle",
		workspaceId: ownWorkspace()?.id ?? null,
		agentId: null,
		agentChosen: null,
		returnToOrchestrator: false,
		exited: false,
		// Another Profile's Orchestrator, tabs and session are not this one's.
		lastSession: null,
		fileTabs: [],
		selectedTabId: null,
		peekPaneId: null,
		peekFocused: false,
	});
	// What its row says while it does not run: is there an Agent to start?
	void Promise.resolve(orchestratorApi.agent(fallbackProfileId())).then(
		(agentId) => {
			if (mine === session && store().agentChosen === null) {
				store().set({ agentChosen: !!agentId });
			}
		},
		() => {},
	);
	if (orchestratorViewWanted()) void enterOrchestratorView();
	const stopView = useWindowUiStore.subscribe((s, prev) => {
		if (s.orchestratorViewOpen === prev.orchestratorViewOpen) return;
		if (s.orchestratorViewOpen) {
			// Opened from the Orchestrator in the Workspace view: back to it.
			const own = ownWorkspace();
			store().set({
				returnToOrchestrator:
					!!own && workspaces().activeWorkspaceId === own.id,
			});
			void enterOrchestratorView();
		} else leaveOrchestratorView();
	});
	const stopExit = watchForExit();
	const stopLaunch = usePtyActivityStore.subscribe(checkLaunched);
	let stopFolder: (() => void) | null = null;
	let gone = false;
	void listen<{ profileId: string; fromHost?: string }>(
		"orchestrator-folder-changed",
		(e) => {
			// Only this Window's own backend's: a joined Host's Profile may
			// have the same id (every database seeds the same Default id).
			const own = useProfileStore.getState().remote?.hostId ?? null;
			if ((e.payload.fromHost ?? null) !== own) return;
			void orchestratorFolderChanged(e.payload.profileId);
		},
	).then((un) => {
		if (gone) un();
		else stopFolder = un;
	});
	return () => {
		gone = true;
		stopFolder?.();
		stopView();
		stopExit();
		stopLaunch();
		setLaunched(null);
	};
}

/** What already runs in the Orchestrator workspace (on a Host it outlives the
 *  app) is followed even while that Workspace is not Opened here, so its rows
 *  and badge are right from the start. */
function followRunning(tabs: readonly Tab[]): void {
	const root = ownWorkspace()?.rootFolder ?? "";
	for (const tab of tabs) {
		const layout = parseTabLayout(tab.layoutJson);
		for (const t of layout ? collectTerminals(layout) : []) {
			if (!t.ptyId || wasPtyRemoved(t.ptyId) || ptyExited(t.ptyId)) continue;
			followHiddenPty(t.id, t.ptyId, t.cwd ?? root);
		}
	}
}

/** How long the pane stays readable after the Agent exits, before the
 *  picker covers it. */
export const EXIT_PICKER_DELAY_MS = 3000;

/**
 * When the Orchestrator's Agent exits (`/exit`, Ctrl+C, a crash) and its pane
 * is still there, the view asks which Agent to start: the same one resumes
 * its conversation by the id remembered while it ran, another starts fresh.
 * Closing the pane is not an exit. In the Workspace view nothing is asked:
 * its row in the Agents list dims, and a click resumes it.
 */
function watchForExit(): () => void {
	let paneId: string | null = null;
	let timer: ReturnType<typeof setTimeout> | null = null;
	const tabsNow = () => ownWorkspace()?.tabs ?? null;
	let followed: readonly Tab[] | null = null;
	const check = () => {
		checkLaunched();
		const tabs = tabsNow();
		if (!tabs) return;
		if (tabs !== followed) {
			followed = tabs;
			followRunning(tabs);
		}
		const own = orchestratorPane(tabs);
		if (own) {
			paneId = own.paneId;
			ownPaneId = own.paneId;
			const now = orchestratorSessionOf(tabs, own);
			const last = store().lastSession;
			if (
				now &&
				(now.agentId !== last?.agentId || now.sessionId !== last?.sessionId)
			) {
				store().set({ lastSession: now });
			}
			return;
		}
		// Exited before it reached agent mode, or its pane was closed.
		if (lateLaunch) setLaunched(null);
		if (!agentLeftPane(tabs, paneId) || timer) return;
		const { agentId, phase } = store();
		if (!agentId || phase !== "ready") return;
		// Wait before covering the pane, so what the Agent printed as it
		// stopped (an error) can be read first.
		timer = setTimeout(() => {
			timer = null;
			const now = tabsNow();
			// Started again meanwhile (picked, or restarted): nothing to ask.
			if (!now || !agentLeftPane(now, paneId)) return;
			paneId = null;
			if (store().phase === "ready") store().set({ exited: true });
		}, EXIT_PICKER_DELAY_MS);
	};
	// Its last session is remembered from the start, view opened or not.
	check();
	const unsubscribe = useWorkspaceStore.subscribe(check);
	return () => {
		unsubscribe();
		if (timer) clearTimeout(timer);
	};
}

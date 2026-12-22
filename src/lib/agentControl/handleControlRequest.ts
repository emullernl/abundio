// The Window side of **Agent control** (ADR-0054): Rust checks the caller's
// token and parses the command, then asks the Window that owns the caller's
// Workspace to carry it out. This module answers.

import { useAgentSignalsStore } from "../../stores/agentSignalsStore";
import { useContainerStore } from "../../stores/containerStore";
import { useControlBadgeStore } from "../../stores/controlBadgeStore";
import { useExplorerStore } from "../../stores/explorerStore";
import { agentsForWorkspace } from "../../stores/hostAgentsStore";
import {
	subscribeStatusChange,
	usePtyActivityStore,
} from "../../stores/ptyActivityStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { useWorkspaceGitStore } from "../../stores/workspaceGitStore";
import { type TaskSeed, useWorkspaceStore } from "../../stores/workspaceStore";
import { isRemovingWorkspace } from "../../stores/worktreeRemovalStore";
import { checkHandle } from "../agentHandle";
import { closePaneNow, releaseOwner } from "../closePane";
import {
	controlKind,
	pulseControlActivity,
	startControlActivity,
} from "../controlActivity";
import { fleetConsoleShowing } from "../fleetFocus";
import { checkClose, mergedActivities } from "../hostPtyStatus";
import { sentByOwnerOf } from "../hostRouting";
import {
	type AgentControlEffect,
	type AgentControlReply,
	type AgentControlRequestEvent,
	agentControl,
	agentHooks,
	fileWindows,
	pty,
	shells,
	type WorkspaceCloseCheck,
	worktrees as worktreesApi,
} from "../ipc";
import { defaultWorktreeFolder, shellSupportsTasks } from "../newTask";
import { revealPane } from "../paneLocation";
import {
	collectPaneIds,
	collectTerminalIds,
	markSpawned,
	parseTabLayout,
	wrapInSplit,
} from "../paneTree";
import { setPendingTask, takePendingTask } from "../pendingAgentRegistry";
import { taskTabName } from "../taskPrompt";
import {
	getTerminal,
	noteControlInput,
	startPtyUnlessShown,
} from "../terminalManager";
import type { CodingAgent, WorkspaceWithTabs } from "../types";
import { workWorkspaces } from "../workspaceKind";
import {
	paneUnreachable,
	UnreachableError,
	workspaceUnreachable,
} from "../workspaceReach";
import { addWorktreeTargetId } from "../worktreeGrouping";
import { basename, resolvePath } from "../worktreePath";
import {
	addPtyBlocker,
	blockersWhenOpenElsewhere,
	type CloseBlockers,
	closeWorkspaceRefusal,
	hostOfflineRefusal,
	noBlockers,
} from "./closeWorkspace";
import { crowdHint } from "./crowding";
import {
	describeAgent,
	describePane,
	type PaneDescription,
	type PaneLiveFacts,
	paneLabel,
} from "./describe";
import { openFileFor } from "./fileOpen";
import { appendNotes, editNotes, readNotes, writeNotes } from "./notesOps";
import { startPaneFactsSync } from "./paneFactsSync";
import { cleanPromptText } from "./promptText";
import {
	resolveTarget,
	type TerminalNode,
	type WorkspacePane,
	workspacePanes,
} from "./resolveTarget";
import {
	autoDirection,
	closeRefusal,
	layoutDirection,
	startArgv,
} from "./spawn";
import {
	type ControlCaller,
	ControlError,
	type ControlRequest,
	type Direction,
} from "./types";
import { notifyUser, startSignalClearing } from "./userSignals";
import {
	compilePattern,
	EscapeStripper,
	hasNestedRepetition,
	LineMatcher,
} from "./watchLines";

/** The caller's Workspace as this Window sees it right now. */
/** Where a call acts (ADR-0055): the caller's own Workspace unless Rust
 *  resolved `--workspace` to another one of its Profile. */
export interface ControlTarget {
	workspaceId: string;
	/** Not Opened anywhere: open it in this Window first, in the background. */
	open: boolean;
}

interface Scope {
	caller: ControlCaller;
	/** The Workspace the call acts on. */
	workspaceId: string;
	/** It is the caller's own Workspace. */
	home: boolean;
	panes: WorkspacePane[];
	numbers: Map<string, number>;
	/** Owners of this Workspace's Spawned panes that sit in another
	 *  Workspace: pane id → `p2 · api`. */
	ownersElsewhere: Map<string, string>;
	/** The caller as the Control badge names it. */
	callerName: string;
}

/** `p2 · api` for a pane in another Workspace of this Window, if found. */
async function labelElsewhere(paneId: string): Promise<string | undefined> {
	const ws = useWorkspaceStore.getState().findWorkspaceForPane(paneId);
	if (!ws) return undefined;
	const [[, n] = ["", 0]] = await agentControl.paneNumbers(ws.id, [paneId]);
	return `${paneLabel(n)} · ${ws.name}`;
}

/** The caller as a badge in `workspaceId` shows it: its handle, else its
 *  Pane number; plus its Workspace's name when that is another one. */
async function nameOfCaller(
	caller: ControlCaller,
	workspaceId: string,
): Promise<string> {
	// From another computer: named as it is there (ADR-0065).
	if (caller.label) return caller.label;
	const store = useWorkspaceStore.getState();
	const home = store.workspaces.find((w) => w.id === caller.workspaceId);
	const self = home
		? workspacePanes(home.tabs).find((p) => p.node.id === caller.paneId)
		: undefined;
	let name = self?.node.agentHandle;
	if (!name) {
		const [[, n] = ["", 0]] = await agentControl.paneNumbers(
			caller.workspaceId,
			[caller.paneId],
		);
		name = n ? paneLabel(n) : "an Agent";
	}
	return workspaceId === caller.workspaceId || !home
		? name
		: `${name} · ${home.name}`;
}

async function loadScope(
	caller: ControlCaller,
	target?: ControlTarget,
	signal?: AbortSignal,
): Promise<Scope> {
	const workspaceId = target?.workspaceId ?? caller.workspaceId;
	const home = workspaceId === caller.workspaceId;
	if (!home && target?.open) await openInBackground(workspaceId, signal);
	const ws = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.id === workspaceId);
	if (!ws) {
		throw new ControlError(
			"not_found",
			home
				? "your Workspace is not open in this Window"
				: "that Workspace is not loaded in this Window",
		);
	}
	const panes = workspacePanes(ws.tabs);
	const numbers = new Map(
		await agentControl.paneNumbers(
			ws.id,
			panes.map((p) => p.node.id),
		),
	);
	const ownersElsewhere = new Map<string, string>();
	for (const p of panes) {
		const owner = p.node.spawnedBy;
		if (!owner || numbers.has(owner) || ownersElsewhere.has(owner)) continue;
		const label = await labelElsewhere(owner);
		if (label) ownersElsewhere.set(owner, label);
	}
	return {
		caller,
		workspaceId,
		home,
		panes,
		numbers,
		ownersElsewhere,
		callerName: await nameOfCaller(caller, workspaceId),
	};
}

/**
 * Open a Workspace that is Opened nowhere, in this Window and in the
 * background, as the user would (ADR-0055): its panes spawn and its Agents
 * relaunch, and the user's view does not move. Resolves once its terminals
 * are mounted, so the call can act on them.
 */
async function openInBackground(
	workspaceId: string,
	signal: AbortSignal | undefined,
): Promise<void> {
	const activity = usePtyActivityStore.getState();
	activity.markWorkspaceOpened(workspaceId);
	if (!usePtyActivityStore.getState().openedWorkspaceIds.has(workspaceId)) {
		// markWorkspaceOpened refuses a Missing folder (ADR-0053).
		throw new ControlError(
			"folder_missing",
			"that Workspace's folder is missing, so it cannot be opened",
		);
	}
	await waitUntil(
		() => {
			const ws = useWorkspaceStore
				.getState()
				.workspaces.find((w) => w.id === workspaceId);
			if (!ws) return false;
			return workspacePanes(ws.tabs).every((p) => !!getTerminal(p.node.id));
		},
		START_STALL_MS,
		signal ?? new AbortController().signal,
		"the Workspace was opened, but its panes did not load within 30 seconds",
	);
}

function ptyIdOf(pane: WorkspacePane): string {
	const id = pane.node.id;
	return (
		getTerminal(id)?.ptyId ||
		usePtyActivityStore.getState().panePtyMap[id] ||
		pane.node.ptyId
	);
}

function liveFacts(pane: WorkspacePane): PaneLiveFacts {
	const ptyId = ptyIdOf(pane);
	const act = usePtyActivityStore.getState();
	const entry = ptyId ? act.activities[ptyId] : undefined;
	const status = ptyId
		? useWorkspaceStore.getState().ptyStatuses[ptyId]
		: undefined;
	return {
		state: entry?.state ?? null,
		mode: entry?.detectionMode ?? null,
		exited: status?.type === "exited",
		detectedAgentId: (ptyId && act.detectedAgentIds[ptyId]) || null,
		cwd: (ptyId && act.cwds[ptyId]) || null,
		title: act.titles[pane.node.id] || null,
		runningCommand: (ptyId && act.runningCommands[ptyId]) || null,
		progress: useAgentSignalsStore.getState().progress[pane.node.id] ?? null,
		subagents: act.subagentCounts[ptyId]?.count ?? 0,
	};
}

function describeIn(scope: Scope, p: WorkspacePane): PaneDescription {
	return describePane(
		p,
		liveFacts(p),
		scope.numbers,
		scope.caller.paneId,
		scope.ownersElsewhere,
	);
}

/** Commands that speak or act in an Agent's name (ADR-0056). */
const AGENTS_ONLY = new Set<ControlRequest["op"]>([
	"notify",
	"progress",
	"worktree.new",
]);

/** Refuse a caller whose pane runs no Agent: a plain shell has no Agent to
 *  speak for. */
export function requireAgentCaller(caller: ControlCaller): void {
	const entry = usePtyActivityStore.getState().activities[caller.ptyId];
	if (entry?.detectionMode !== "agent") {
		throw new ControlError(
			"agents_only",
			"only an Agent can do this, and your pane is running a plain shell",
		);
	}
}

/** Tells the Orchestrator view's graph which pane this call is aimed at, if
 *  any. Best effort: a target that does not resolve is the call's own error
 *  to report, not this one's. */
function noteActivity(
	caller: ControlCaller,
	request: ControlRequest,
	scope: Awaited<ReturnType<typeof loadScope>>,
): () => void {
	const ref = "target" in request ? request.target : null;
	if (!ref) return () => {};
	try {
		const pane = resolveTarget(ref, scope.panes, scope.numbers);
		return startControlActivity({
			callerPaneId: caller.paneId,
			targetPaneId: pane.node.id,
			kind: controlKind(request.op),
		});
	} catch {
		// Not resolvable: the call itself reports it.
		return () => {};
	}
}

/** Carry out one request. Throws `ControlError` for an answer the Agent
 *  should see as an error. `target` is where Rust routed it (ADR-0055);
 *  without one, the caller's own Workspace. Exported for tests. */
export async function runRequest(
	caller: ControlCaller,
	request: ControlRequest,
	signal: AbortSignal = new AbortController().signal,
	target?: ControlTarget,
): Promise<unknown> {
	if (AGENTS_ONLY.has(request.op)) requireAgentCaller(caller);
	// Never through loadScope: that would open a closed Workspace.
	if (request.op === "workspace.close") {
		return closeWorkspaceFor(caller, request.force, target);
	}
	// Neither opens anything first: a removed Workspace is never started,
	// and an added one opens in the background (ADR-0079).
	if (request.op === "workspace.remove") {
		return removeWorkspacesFor(caller, request);
	}
	if (request.op === "worktree.remove") {
		return removeWorktreeFor(caller, request);
	}
	if (request.op === "workspace.add") {
		return addWorkspaceFor(caller, request);
	}
	// Not through loadScope either: an Orchestrator tab shows a file of a
	// Workspace without opening it (ADR-0058). A Tab or window opens it.
	if (request.op === "file.open") {
		const workspaceId = target?.workspaceId ?? caller.workspaceId;
		const reply = await openFileFor(caller, request, workspaceId, async () => {
			await loadScope(caller, target, signal);
		});
		// The caller's node pulses in the Orchestrator graph.
		pulseControlActivity(caller.paneId);
		return reply;
	}
	// Rust answers the reads itself, but a Workspace Opened nowhere is
	// opened here first, in the background (control_local.rs).
	if (request.op === "workspace.open") {
		await loadScope(caller, target, signal);
		return { opened: true };
	}
	const scope = await loadScope(caller, target, signal);
	// The graph draws the call for as long as it runs.
	const ended = noteActivity(caller, request, scope);
	try {
		return await runOp(caller, request, signal, scope);
	} finally {
		ended();
	}
}

/** `runRequest`'s body once the scope is loaded: one case per op. */
async function runOp(
	caller: ControlCaller,
	request: ControlRequest,
	signal: AbortSignal,
	scope: Awaited<ReturnType<typeof loadScope>>,
): Promise<unknown> {
	switch (request.op) {
		case "notes.read":
			return { notes: await readNotes(scope.workspaceId) };
		case "notes.append": {
			await appendNotes(scope.workspaceId, request.text, scope.callerName);
			return { appended: true };
		}
		case "notes.write":
			await writeNotes(scope.workspaceId, request.text);
			return { written: true };
		case "notes.edit":
			await editNotes(scope.workspaceId, request.old, request.new);
			return { edited: true };
		case "worktree.new":
			return newWorktree(scope, request, signal);
		case "progress": {
			useAgentSignalsStore.getState().setProgress(caller.paneId, request.text);
			return { progress: request.text };
		}
		case "notify": {
			const name = await nameOfCaller(caller, caller.workspaceId);
			const { popup } = notifyUser(caller.paneId, name, request.message);
			return { flagged: true, notification: popup };
		}
		case "pane.watch": {
			const pane = resolveTarget(request.target, scope.panes, scope.numbers);
			if (hasNestedRepetition(request.pattern)) {
				throw new ControlError(
					"invalid_pattern",
					"--match repeats a group that itself repeats, like (a+)+, which can take forever on some lines; simplify it",
				);
			}
			const pattern = compilePattern(request.pattern, request.ignoreCase);
			if (!pattern) {
				throw new ControlError(
					"invalid_pattern",
					"--match is not a valid JavaScript regular expression",
				);
			}
			return withBadge(scope, pane, () =>
				watchPane(ptyIdOf(pane), pattern, signal),
			);
		}
		case "pane.split": {
			// In another Workspace there is no caller pane to split, and its
			// layout is not the caller's to rearrange: a Tab of its own instead.
			if (!scope.home) {
				const paneId = await openSpawnedTab(scope, {
					handle: null,
					name: undefined,
					focus: request.focus,
				});
				return describeNew(scope, paneId);
			}
			const { paneId, hint } = await splitCaller(scope, request.direction, {});
			if (request.focus) focusNewPane(scope, paneId);
			return withHint(await describeNew(scope, paneId), hint);
		}
		case "agent.start":
			return startAgent(scope, request, signal);
		case "tab.new": {
			const paneId = await openSpawnedTab(scope, {
				handle: null,
				name: request.name ?? undefined,
				focus: request.focus,
			});
			return describeNew(scope, paneId);
		}
		case "pane.close": {
			const pane = resolveTarget(request.target, scope.panes, scope.numbers);
			const refusal = closeRefusal(caller.paneId, pane.node.id);
			if (refusal) throw refusal;
			const offline = hostOfflineRefusal(paneUnreachable(pane.node.id));
			if (offline) throw offline;
			const label = paneLabel(scope.numbers.get(pane.node.id) ?? 0);
			await closePaneNow(pane.node.id, { keepFocus: true });
			return { pane: label, closed: true };
		}
		default:
			throw new ControlError(
				"unsupported",
				`\`${(request as { op: string }).op}\` is not available in this version of Abundio`,
			);
	}
}

/** `workspace close`: the Left sidebar's Close Workspace, without its
 *  confirmations. What they would ask about is refused instead. */
async function closeWorkspaceFor(
	caller: ControlCaller,
	force: boolean,
	target: ControlTarget | undefined,
): Promise<unknown> {
	const workspaceId = target?.workspaceId;
	// Rust refuses this first; kept so the Window never closes the caller.
	// An outside caller's own Workspace is only a stand-in (ADR-0079).
	if (!workspaceId || (workspaceId === caller.workspaceId && !caller.label)) {
		throw new ControlError(
			"own_workspace",
			"you cannot close your own Workspace; that would stop you too",
		);
	}
	const ws = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.id === workspaceId);
	if (!ws) {
		throw new ControlError(
			"not_found",
			"that Workspace is not loaded in this Window",
		);
	}
	if (!usePtyActivityStore.getState().openedWorkspaceIds.has(ws.id)) {
		return { workspace: ws.name, closed: true, alreadyClosed: true };
	}
	const offline = hostOfflineRefusal(workspaceUnreachable(ws.id));
	if (offline) throw offline;
	// What its backend says still runs there, also in Tabs never shown here;
	// open in another Window, nothing will stop (ADR-0097).
	const check = await checkClose(ws.id);
	const blockers = await workspaceBlockers([ws], new Map([[ws.id, check]]));
	const refusal = closeWorkspaceRefusal(
		ws.name,
		check?.openElsewhere ? blockersWhenOpenElsewhere(blockers) : blockers,
		force,
	);
	if (refusal) throw refusal;
	// Live work let through only because another Window keeps it: the close
	// must not end it if that Window went before the close lands. Then the
	// backend changes nothing (`wouldEnd`), and the call is decided again.
	const onlyIfKept =
		!!check?.openElsewhere && !!closeWorkspaceRefusal(ws.name, blockers, force);
	let answer: Awaited<
		ReturnType<ReturnType<typeof useWorkspaceStore.getState>["closeWorkspace"]>
	>;
	try {
		answer = await useWorkspaceStore
			.getState()
			.closeWorkspace(ws.id, { onlyIfKept });
		if (answer === "wouldEnd") {
			const again = await checkClose(ws.id);
			const now = await workspaceBlockers([ws], new Map([[ws.id, again]]));
			const refused = closeWorkspaceRefusal(ws.name, now, force);
			if (refused) throw refused;
			answer = await useWorkspaceStore.getState().closeWorkspace(ws.id);
		}
	} catch (e) {
		if (e instanceof ControlError) throw e;
		if (e instanceof UnreachableError) throw hostOfflineRefusal(e.message);
		throw new ControlError(
			"internal",
			`the Workspace ${JSON.stringify(ws.name)} is still open: ${e instanceof Error ? e.message : String(e)}`,
		);
	}
	return {
		workspace: ws.name,
		closed: true,
		...(answer === "kept" ? { terminalsKept: true } : {}),
	};
}

/** What stands in the way of closing or removing `list`: live work in its
 *  PTYs and unsaved edits in its File panes and File windows. Every await
 *  comes first; the snapshot after them is taken in one go, so an Agent
 *  starting a turn or an edit made meanwhile is seen. */
async function workspaceBlockers(
	list: WorkspaceWithTabs[],
	/** What each Workspace's backend said of its terminals (ADR-0097). */
	checks: ReadonlyMap<string, WorkspaceCloseCheck | null> = new Map(),
): Promise<CloseBlockers> {
	const many = list.length > 1;
	const paneSets = await Promise.all(
		list.map(async (ws) => {
			const panes = workspacePanes(ws.tabs);
			const numbers = new Map(
				await agentControl.paneNumbers(
					ws.id,
					panes.map((p) => p.node.id),
				),
			);
			return { ws, panes, numbers };
		}),
	);
	// Edits in its File windows live in other webviews; Rust knows them. Not
	// knowing is no licence to go on: nobody could be asked.
	let dirtyWindows: Awaited<ReturnType<typeof fileWindows.dirty>>;
	try {
		dirtyWindows = await fileWindows.dirty(list.map((w) => w.id));
	} catch {
		throw new ControlError(
			"state_unknown",
			"could not check that Workspace's File windows for unsaved edits",
		);
	}

	const blockers: CloseBlockers = noBlockers();
	for (const d of dirtyWindows) {
		const file = d.filePath.split(/[\\/]/).pop() || d.filePath;
		// In a set, say whose window it is: the Workspace holding the file.
		// Either separator: Windows paths use `\\`.
		const slash = (p: string) => p.replace(/\\/g, "/");
		const owner = many
			? list
					.filter((w) =>
						slash(d.filePath).startsWith(`${slash(w.rootFolder)}/`),
					)
					.sort((a, b) => b.rootFolder.length - a.rootFolder.length)[0]
			: undefined;
		blockers.unsaved.push(owner ? `${owner.name}: ${file}` : file);
	}
	const { activities: own } = usePtyActivityStore.getState();
	const { filePanes } = useExplorerStore.getState();
	for (const { ws, panes, numbers } of paneSets) {
		const activities = mergedActivities(own, checks.get(ws.id) ?? null);
		// In a set, say whose pane it is.
		const where = many ? `${ws.name}: ` : "";
		for (const p of panes) {
			const ptyId = ptyIdOf(p);
			if (!ptyId) continue;
			const n = paneLabel(numbers.get(p.node.id) ?? 0);
			const label = p.node.agentHandle ? `${n} ${p.node.agentHandle}` : n;
			addPtyBlocker(blockers, `${where}${label}`, activities[ptyId]);
		}
		for (const tab of ws.tabs) {
			const layout = parseTabLayout(tab.layoutJson);
			if (!layout) continue;
			for (const id of collectPaneIds(layout)) {
				const file = filePanes[id];
				if (file?.isDirty) blockers.unsaved.push(`${where}${file.fileName}`);
			}
		}
	}
	return blockers;
}

type WorkspaceAdd = Extract<ControlRequest, { op: "workspace.add" }>;
type WorkspaceRemove = Extract<ControlRequest, { op: "workspace.remove" }>;
type WorktreeRemove = Extract<ControlRequest, { op: "worktree.remove" }>;

/** `workspace add`: New Workspace, opened in the background so the user
 *  stays where they are (ADR-0079). Rust checked the folder and the name;
 *  worktree expansion can move the folder to its worktree's top, so a name
 *  taken from the folder is checked again here. */
async function addWorkspaceFor(
	caller: ControlCaller,
	request: WorkspaceAdd,
): Promise<unknown> {
	const store = useWorkspaceStore.getState();
	const home = store.workspaces.find((w) => w.id === caller.workspaceId);
	const joined = home?.joined
		? { hostId: home.joined.hostId, profileId: home.profileId }
		: undefined;
	const before = new Set(store.workspaces.map((w) => w.id));
	const nameFor = (folder: string): string => {
		if (request.name) return request.name;
		const name = basename(folder) || folder;
		// Only the caller's own Profile: a Joined profile's Workspaces share
		// this store but not its names.
		const sameProfile = (w: WorkspaceWithTabs) =>
			w.profileId === home?.profileId &&
			(w.joined?.hostId ?? null) === (home?.joined?.hostId ?? null);
		const clash = workWorkspaces(useWorkspaceStore.getState().workspaces).find(
			(w) => sameProfile(w) && w.name.toLowerCase() === name.toLowerCase(),
		);
		if (clash) {
			throw new ControlError(
				"name_taken",
				`a Workspace is already called ${JSON.stringify(clash.name)} (in ${clash.rootFolder}); pick another name with --name`,
			);
		}
		return name;
	};
	let ws: WorkspaceWithTabs;
	let leftOut: string | null = null;
	try {
		ws = await store.createWorkspace(
			request.name ?? basename(request.folder),
			request.folder,
			undefined,
			joined,
			// The Profile's switch puts it in the Profile container (ADR-0086).
			{
				background: true,
				nameFor,
				followProfileContainer: true,
				onLeftOut: (reason) => {
					leftOut = reason;
				},
			},
		);
	} catch (e) {
		throw addError(e);
	}
	const worktrees = useWorkspaceStore
		.getState()
		.workspaces.filter((w) => !before.has(w.id) && w.id !== ws.id)
		.map((w) => w.name);
	// In a running Profile container that does not see its folder yet
	// (ADR-0086): its terminals wait for the user, never for an Agent.
	const waits =
		useContainerStore.getState().byWorkspace[ws.id]?.needsRestart === true;
	return {
		workspace: ws.name,
		folder: ws.rootFolder,
		...(leftOut
			? {
					note: `it runs on the host, not in the Profile container: ${leftOut}`,
				}
			: waits
				? {
						note: "it joined the running Profile container, which does not see its folder yet: its terminals start once the user restarts that container; ask the user",
					}
				: {}),
		...(request.otherProfiles.length > 0
			? { otherProfiles: request.otherProfiles }
			: {}),
		...(worktrees.length > 0 ? { worktrees } : {}),
	};
}

/** A failed create as the Agent should see it. Rust's checks ran before
 *  this Window saw the call, so these meet only a folder that changed since,
 *  or one worktree expansion moved to. */
export function addError(e: unknown): ControlError {
	if (e instanceof ControlError) return e;
	const message = e instanceof Error ? e.message : String(e);
	if (message.startsWith("Folder not found: ")) {
		return new ControlError("folder_missing", message);
	}
	// Rust's refusal arrives as `Invalid operation: E_FOLDER_TAKEN:<id>: …`.
	const taken = /E_FOLDER_TAKEN:[^:]*: (.*)$/.exec(message);
	if (taken) {
		return new ControlError(
			"folder_taken",
			`${taken[1]}; work there with --workspace`,
		);
	}
	if (message.includes("Orchestrator's folder")) {
		return new ControlError("orchestrator_folder", message);
	}
	return new ControlError("internal", message);
}

/** `workspace remove`: the Left sidebar's Remove Workspace, without its
 *  confirmation (ADR-0079). Takes each Workspace of the set off the list
 *  and stops its terminals; never a file or folder. What the user would be
 *  asked about is refused instead, across the whole set. */
async function removeWorkspacesFor(
	caller: ControlCaller,
	request: WorkspaceRemove,
): Promise<unknown> {
	// Rust refuses this first; kept so the Window never removes the caller.
	if (
		request.ids.length === 0 ||
		(!caller.label && request.ids.includes(caller.workspaceId))
	) {
		throw new ControlError(
			"own_workspace",
			"you cannot remove your own Workspace; that would stop you too",
		);
	}
	const all = useWorkspaceStore.getState().workspaces;
	const set = request.ids
		.map((id) => all.find((w) => w.id === id))
		.filter((w): w is WorkspaceWithTabs => w !== undefined);
	if (set[0]?.id !== request.ids[0]) {
		throw new ControlError(
			"not_found",
			"that Workspace is not loaded in this Window",
		);
	}
	for (const w of set) {
		const offline = hostOfflineRefusal(workspaceUnreachable(w.id));
		if (offline) throw offline;
	}
	// Removing ends every terminal, also in another Window and in Tabs never
	// shown here: its backend says which are busy (ADR-0097).
	const checks = new Map(
		await Promise.all(
			set.map(async (w) => [w.id, await checkClose(w.id)] as const),
		),
	);
	const blockers = await workspaceBlockers(set, checks);
	const refusal = closeWorkspaceRefusal(
		request.name,
		blockers,
		request.force,
		"removing",
	);
	if (refusal) throw refusal;
	// Never leave the user looking at nothing: if they are in one of these,
	// they move to another Opened workspace first, as at Close.
	const removing = new Set(set.map((w) => w.id));
	const { activeWorkspaceId } = useWorkspaceStore.getState();
	if (activeWorkspaceId && removing.has(activeWorkspaceId)) {
		const { openedWorkspaceIds } = usePtyActivityStore.getState();
		const next = workWorkspaces(useWorkspaceStore.getState().workspaces).find(
			(w) => !removing.has(w.id) && openedWorkspaceIds.has(w.id),
		);
		if (next) useWorkspaceStore.getState().setActiveWorkspace(next.id);
	}
	// Unsaved edits were refused above, so the File windows close unasked.
	const results = await Promise.allSettled(
		set.map((w) => useWorkspaceStore.getState().deleteWorkspace(w.id)),
	);
	const removed = set
		.filter((_, i) => results[i].status === "fulfilled")
		.map((w) => w.name);
	const failed = results.find(
		(r): r is PromiseRejectedResult => r.status === "rejected",
	);
	if (removed.length === 0 && failed) {
		throw new ControlError("internal", String(failed.reason));
	}
	const containers = set
		.filter(
			(w, i) =>
				request.containerIds.includes(w.id) &&
				results[i].status === "fulfilled",
		)
		.map((w) => w.name);
	return {
		removed,
		...(containers.length > 0 ? { containersRemoved: containers } : {}),
		...(failed
			? {
					failed: set
						.filter((_, i) => results[i].status === "rejected")
						.map((w) => w.name),
				}
			: {}),
	};
}

/** `worktree remove`: the Left sidebar's Remove worktree, without its
 *  confirmation. Rust refused what git says would be lost; busy work and
 *  unsaved edits are refused here. Answers when the deletion has ended, and
 *  only the caller hears of a failure. */
async function removeWorktreeFor(
	caller: ControlCaller,
	request: WorktreeRemove,
): Promise<unknown> {
	const { workspaceId } = request;
	// Rust refuses this first; kept so the Window never removes the caller.
	if (workspaceId === caller.workspaceId && !caller.label) {
		throw new ControlError(
			"own_workspace",
			"you cannot remove your own worktree; that would stop you too",
		);
	}
	const ws = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.id === workspaceId);
	if (!ws) {
		throw new ControlError(
			"not_found",
			"that Workspace is not loaded in this Window",
		);
	}
	const refusal = closeWorkspaceRefusal(
		ws.name,
		await workspaceBlockers([ws]),
		request.force,
		"removing",
	);
	if (refusal) throw refusal;
	if (isRemovingWorkspace(workspaceId)) {
		throw new ControlError(
			"workspace_removing",
			`the worktree ${JSON.stringify(ws.name)} is already being removed`,
		);
	}
	const result = await useWorkspaceStore
		.getState()
		.removeWorktreeWorkspace(workspaceId, request.primaryCwd, request.folder);
	if (!result) {
		throw new ControlError(
			"connection_lost",
			"the connection to the Host was lost; the removal may still be running there, so check `abundio workspace list` before trying again",
		);
	}
	if (!result.ok) {
		const error = result.error ?? "the worktree could not be removed";
		// On Windows a terminal standing in the folder keeps it from going.
		const hint = error.includes("could not delete")
			? '. If a terminal there is using the folder, run `abundio workspace close` on it first, then try again. Part of the folder may already be deleted: a second try refused as "state_unknown" or "uncommitted" needs --force, which is safe here if nobody worked in it since'
			: "";
		throw new ControlError(
			"remove_failed",
			`${error}${hint}. The Workspace stays in the list`,
		);
	}
	return {
		workspace: ws.name,
		folder: request.folder,
		branch: request.branch,
	};
}

/** `pane watch`: the first line of output from now on that matches. Ends
 *  early when the PTY exits, or when Rust cancels the call (its timeout). */
async function watchPane(
	ptyId: string,
	pattern: RegExp,
	signal: AbortSignal,
): Promise<{ line: string }> {
	if (!ptyId) {
		throw new ControlError("state_unknown", "that pane has no running PTY");
	}
	const exited = () =>
		useWorkspaceStore.getState().ptyStatuses[ptyId]?.type === "exited";
	if (exited()) throw new ControlError("exited", "that pane's PTY has exited");
	const stripper = new EscapeStripper();
	const lines = new LineMatcher(pattern);
	let stop = () => {};
	try {
		return await new Promise<{ line: string }>((resolve, reject) => {
			const unlisten = pty.onOutput(ptyId, (data) => {
				const line = lines.feed(stripper.feed(data));
				if (line !== null) resolve({ line });
			});
			const unsubStatus = useWorkspaceStore.subscribe(() => {
				if (exited()) {
					reject(new ControlError("exited", "that pane's PTY exited"));
				}
			});
			const onAbort = () =>
				reject(new ControlError("cancelled", "the watch was stopped"));
			if (signal.aborted) onAbort();
			signal.addEventListener("abort", onAbort);
			stop = () => {
				unlisten.then((fn) => fn()).catch(() => {});
				unsubStatus();
				signal.removeEventListener("abort", onAbort);
			};
		});
	} finally {
		stop();
	}
}

/** A name for a new Agent: free in the scope's Workspace, then across the
 *  Profile (Rust, which holds it for `paneId` until its layout carries it). */
async function checkNewHandle(
	scope: Scope,
	handle: string,
	paneId: string = crypto.randomUUID(),
): Promise<void> {
	const ws = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.id === scope.workspaceId);
	const check = checkHandle(ws?.tabs ?? [], "", handle);
	if (!check.ok) throw new ControlError(check.code, check.message);
	const profileWide = await agentControl
		.handleCheck(scope.workspaceId, paneId, handle)
		.catch(() => {
			throw new ControlError("internal", "could not check the name; try again");
		});
	if (!profileWide.ok) {
		throw new ControlError(
			profileWide.code === "handle_taken" ? "handle_taken" : "invalid_handle",
			profileWide.message,
		);
	}
}

/** Start a new pane's Agent even when nothing shows the pane: a Tab or
 *  Workspace the user is not looking at would otherwise hold it until the
 *  user went there. It starts at the caller's terminal size. */
function startEvenIfHidden(scope: Scope, paneId: string): void {
	const term = getTerminal(scope.caller.paneId)?.term;
	startPtyUnlessShown(
		paneId,
		term ? { cols: term.cols, rows: term.rows } : null,
	);
}

/** Resolve once `paneId` is in agent mode; `stalled` after 30 s. */
function untilAgentMode(paneId: string, signal: AbortSignal): Promise<void> {
	return waitUntil(
		() => {
			const ptyId =
				getTerminal(paneId)?.ptyId ||
				usePtyActivityStore.getState().panePtyMap[paneId];
			return (
				!!ptyId &&
				usePtyActivityStore.getState().activities[ptyId]?.detectionMode ===
					"agent"
			);
		},
		START_STALL_MS,
		signal,
		"the pane opened, but its Agent did not start within 30 seconds; read the pane to see why",
	);
}

/**
 * `worktree new` (ADR-0056): a git worktree of the scope's repository, in
 * the usual folder, as a new Workspace opened in the background (or made
 * Active with `focus`), with the primary's setup commands. With an Agent,
 * it starts in the new Workspace's first pane as a **Spawned pane** of the
 * caller.
 */
async function newWorktree(
	scope: Scope,
	request: Extract<ControlRequest, { op: "worktree.new" }>,
	signal: AbortSignal,
) {
	const store = useWorkspaceStore.getState();
	const primary = store.workspaces.find(
		(w) =>
			w.id ===
			addWorktreeTargetId(
				store.workspaces,
				useWorkspaceGitStore.getState().worktreeFacts,
				scope.workspaceId,
			),
	);
	if (!primary) {
		throw new ControlError(
			"unsupported",
			"this Workspace is not in a git repository whose main worktree is a Workspace of this Profile",
		);
	}
	const primaryCwd = primary.rootFolder;
	const inUse = (await worktreesApi.list(primaryCwd).catch(() => [])).find(
		(e) => e.branch === request.branch,
	);
	if (inUse) {
		throw new ControlError(
			"branch_in_use",
			`the branch "${request.branch}" is already checked out in ${inUse.path}`,
		);
	}
	const path = resolvePath(
		primaryCwd,
		defaultWorktreeFolder(basename(primaryCwd), request.branch),
	);

	const spec = request.agent;
	let agent: CodingAgent | undefined;
	let task: TaskSeed | undefined;
	let seeded: string | null = null;
	if (spec) {
		const settings = useSettingsStore.getState();
		const prompt = spec.prompt === null ? null : cleanPromptText(spec.prompt);
		const start = startArgv(
			agentsForWorkspace(scope.workspaceId),
			spec.kind,
			prompt,
			spec.args,
		);
		agent = start.agent;
		const shell =
			settings.shellPath || (await shells.default().catch(() => ""));
		if (shell && !shellSupportsTasks(shell)) {
			throw new ControlError(
				"unsupported_shell",
				"agents can only be started in zsh or bash panes; change the shell in Settings",
			);
		}
		if (spec.handle !== null) await checkNewHandle(scope, spec.handle);
		if (settings.agentHooksEnabled) {
			await Promise.race([
				agentHooks.ensure(agent.id, true).catch(() => {}),
				new Promise((r) => setTimeout(r, 2000)),
			]);
		}
		task = {
			argv: start.argv,
			agentId: agent.id,
			tabName:
				prompt !== null
					? taskTabName({ kind: "text", input: prompt })
					: (spec.handle ?? agent.name),
			onSeeded: (id) => {
				seeded = id;
			},
		};
	}

	let ws: WorkspaceWithTabs;
	try {
		ws = await store.createWorktreeWorkspace(
			primaryCwd,
			request.branch,
			path,
			primary.worktreeSetupCommands ?? "",
			agent,
			{
				background: !request.focus,
				primaryId: primary.id,
				task,
				// A worktree of a Container workspace gets a container of its
				// own; it records which Workspace's Agent made it (ABIO-16).
				inheritFrom: primary.id,
				madeBy: scope.caller.workspaceId,
			},
		);
	} catch (e) {
		const message = String(e);
		throw new ControlError(
			/exist/i.test(message) ? "exists" : "internal",
			`could not create the worktree: ${message}`,
		);
	}
	const reply = {
		workspace: ws.name,
		folder: ws.rootFolder,
		branch: request.branch,
	};
	const paneId: string | null = seeded;
	if (!spec || !paneId) return reply;

	// The caller owns the new Agent, and it carries its name from the start.
	const fresh = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.id === ws.id);
	for (const tab of fresh?.tabs ?? []) {
		const layout = parseTabLayout(tab.layoutJson);
		if (!layout || !collectTerminalIds(layout).includes(paneId)) continue;
		await useWorkspaceStore
			.getState()
			.updateLayout(
				tab.id,
				markSpawned(
					layout,
					paneId,
					scope.caller.paneId,
					spec.handle ?? undefined,
				),
			);
	}
	startEvenIfHidden(scope, paneId);
	await untilAgentMode(paneId, signal);
	await useWorkspaceStore.getState().ensureDefaultHandle(paneId);
	return {
		...reply,
		agent: describeAgent(
			await describeNew({ ...scope, workspaceId: ws.id }, paneId),
		),
	};
}

/** How long `agent start` waits for the new pane to reach agent mode. */
export const START_STALL_MS = 30_000;
const START_POLL_MS = 200;

/** Resolve once `ready()` holds; reject with `stalled` after `limitMs`, or
 *  when `signal` aborts. */
function waitUntil(
	ready: () => boolean,
	limitMs: number,
	signal: AbortSignal,
	stalledMessage: string,
): Promise<void> {
	return new Promise((resolve, reject) => {
		const started = Date.now();
		const tick = () => {
			if (signal.aborted) return reject(new Error("cancelled"));
			if (ready()) return resolve();
			if (Date.now() - started >= limitMs) {
				return reject(new ControlError("stalled", stalledMessage));
			}
			setTimeout(tick, START_POLL_MS);
		};
		tick();
	});
}

/**
 * Split the caller's pane and return the new pane's id. The new pane is a
 * **Spawned pane** owned by the caller. Keyboard focus does not move: the
 * user may be typing somewhere else entirely.
 */
async function splitCaller(
	scope: Scope,
	direction: Direction | null,
	extra: Partial<TerminalNode>,
): Promise<{ paneId: string; hint: string | null }> {
	const self = scope.panes.find((p) => p.node.id === scope.caller.paneId);
	if (!self && scope.caller.label) {
		// An Agent on another computer (ADR-0065) has no pane here to split.
		throw new ControlError(
			"unsupported",
			"you have no pane on this Host to split beside; start it in a new Tab instead (agent start --tab)",
		);
	}
	if (!self) {
		throw new ControlError("not_found", "your pane is no longer open");
	}
	const store = useWorkspaceStore.getState();
	const tab = store.workspaces
		.find((w) => w.id === scope.caller.workspaceId)
		?.tabs.find((t) => t.id === self.tabId);
	const layout = tab ? parseTabLayout(tab.layoutJson) : null;
	if (!tab || !layout) {
		throw new ControlError("not_found", "your pane's Tab is no longer open");
	}
	const term = getTerminal(self.node.id)?.term;
	const side = direction ?? autoDirection(term?.cols ?? 80, term?.rows ?? 24);
	const node: TerminalNode = {
		type: "terminal",
		id: crypto.randomUUID(),
		ptyId: "",
		...extra,
		spawnedBy: scope.caller.paneId,
	};
	const hint = crowdHint({
		terminalPanes: collectTerminalIds(layout).length,
		cols: term?.cols ?? 80,
		rows: term?.rows ?? 24,
		direction: side,
	});
	const next = wrapInSplit(layout, self.node.id, node, layoutDirection(side));
	await store.updateLayout(tab.id, next);
	startEvenIfHidden(scope, node.id);
	return { paneId: node.id, hint };
}

function focusNewPane(scope: Scope, paneId: string): void {
	const self = scope.panes.find((p) => p.node.id === scope.caller.paneId);
	if (self) revealPane(paneId, scope.caller.workspaceId, self.tabId);
}

/** The new pane as `pane list` would show it (which also numbers it). */
async function describeNew(within: Scope, paneId: string) {
	const scope = await loadScope(within.caller, {
		workspaceId: within.workspaceId,
		open: false,
	});
	const pane = scope.panes.find((p) => p.node.id === paneId);
	if (!pane) throw new ControlError("not_found", "the new pane closed again");
	return describeIn(scope, pane);
}

/**
 * `agent start`: split the caller and launch an Agent in the new pane
 * through the **New task** path (its argv rides the spawn; nothing is
 * typed). Answers once the pane is in agent mode.
 */
async function startAgent(
	scope: Scope,
	request: Extract<ControlRequest, { op: "agent.start" }>,
	signal: AbortSignal,
) {
	const settings = useSettingsStore.getState();
	const { agent, argv } = startArgv(
		agentsForWorkspace(scope.workspaceId),
		request.kind,
		request.prompt === null ? null : cleanPromptText(request.prompt),
		request.args,
	);
	const shell = settings.shellPath || (await shells.default().catch(() => ""));
	if (shell && !shellSupportsTasks(shell)) {
		throw new ControlError(
			"unsupported_shell",
			"agents can only be started in zsh or bash panes; change the shell in Settings",
		);
	}
	// The new pane's id, known up front so the name check can hold the name
	// for it until its layout carries it.
	const newPaneId = crypto.randomUUID();
	if (request.handle !== null) {
		await checkNewHandle(scope, request.handle, newPaneId);
	}
	// Register the Agent's hooks before it starts, as a split launch does,
	// capped so a slow disk cannot hold the call up.
	if (settings.agentHooksEnabled) {
		await Promise.race([
			agentHooks.ensure(agent.id, true).catch(() => {}),
			new Promise((r) => setTimeout(r, 2000)),
		]);
	}
	let paneId: string;
	let hint: string | null = null;
	// In another Workspace a new pane always gets a Tab of its own (ADR-0055).
	if (request.tab || !scope.home) {
		paneId = await openSpawnedTab(scope, {
			agent,
			argv,
			handle: request.handle,
			name:
				request.tabName ??
				(request.prompt !== null
					? taskTabName({ kind: "text", input: request.prompt })
					: (request.handle ?? agent.name)),
			focus: request.focus,
		});
	} else {
		// Seeded before the pane is in the layout: its terminal takes the task
		// when it spawns, which can happen as soon as the layout renders.
		paneId = newPaneId;
		setPendingTask(paneId, { argv, agentId: agent.id });
		try {
			({ hint } = await splitCaller(scope, request.direction, {
				id: paneId,
				agentId: agent.id,
				...(request.handle !== null ? { agentHandle: request.handle } : {}),
			}));
		} catch (e) {
			takePendingTask(paneId);
			throw e;
		}
		if (request.focus) focusNewPane(scope, paneId);
	}
	await untilAgentMode(paneId, signal);
	// Named before the reply, so the caller learns its default handle.
	await useWorkspaceStore.getState().ensureDefaultHandle(paneId);
	// In the Fleet Console its tile exists only now that it is in agent mode.
	if (request.focus && fleetConsoleShowing()) {
		useWindowUiStore.getState().setFocusedTile(paneId);
	}
	return withHint(describeAgent(await describeNew(scope, paneId)), hint);
}

/** A reply with a crowded-Tab `hint` when there is one (`crowding.ts`). */
function withHint<T extends object>(reply: T, hint: string | null): T {
	return hint ? { ...reply, hint } : reply;
}

/**
 * Open a Tab whose pane the caller owns: at the end of the Tab bar,
 * through the same path as New task's New tab (an Agent's argv rides the
 * spawn). The user's view does not change unless `focus`. Returns the new
 * pane's id.
 */
async function openSpawnedTab(
	scope: Scope,
	opts: {
		agent?: CodingAgent;
		argv?: string[];
		handle: string | null;
		name: string | undefined;
		focus: boolean;
	},
): Promise<string> {
	let seeded: string | null = null;
	const { agent, argv } = opts;
	const tab = await useWorkspaceStore
		.getState()
		.createTab(scope.workspaceId, agent, undefined, {
			activate: false,
			name: opts.name,
			...(agent && argv
				? {
						task: {
							argv,
							agentId: agent.id,
							tabName: opts.name ?? agent.name,
							onSeeded: (id: string) => {
								seeded = id;
							},
						},
					}
				: {}),
			spawn: {
				ownerPaneId: scope.caller.paneId,
				...(opts.handle !== null ? { handle: opts.handle } : {}),
			},
		});
	const layout = parseTabLayout(tab.layoutJson);
	const paneId = seeded ?? (layout ? collectTerminalIds(layout)[0] : undefined);
	if (!paneId) throw new ControlError("internal", "the new Tab has no pane");
	if (opts.focus) revealPane(paneId, scope.workspaceId, tab.id);
	startEvenIfHidden(scope, paneId);
	return paneId;
}

/** The caller as the badge names it: its handle, else its Pane number. */
export function callerLabel(scope: Scope): string {
	return scope.callerName;
}

/** Run `fn` with the **Control badge** on `pane`. An Agent acting on its own
 *  pane gets no badge: nobody else is driving it. */
async function withBadge<T>(
	scope: Scope,
	pane: WorkspacePane,
	fn: () => T | Promise<T>,
): Promise<T> {
	if (pane.node.id === scope.caller.paneId) return fn();
	const end = useControlBadgeStore
		.getState()
		.begin(pane.node.id, callerLabel(scope));
	try {
		return await fn();
	} finally {
		end();
	}
}

/** Turn a handler's outcome into the reply Rust expects. */
export function toReply(
	outcome: PromiseSettledResult<unknown>,
): AgentControlReply {
	if (outcome.status === "fulfilled") return { result: outcome.value ?? null };
	const err = outcome.reason;
	if (err instanceof ControlError) {
		return { error: { code: err.code, message: err.message } };
	}
	return {
		error: {
			code: "internal",
			message: err instanceof Error ? err.message : String(err),
		},
	};
}

/** Requests still running, so Rust's cancel (its timeout) can stop a wait. */
const running = new Map<string, AbortController>();

async function onRequest(e: AgentControlRequestEvent): Promise<void> {
	// A Host acts only on its own Workspaces, never this computer's: a
	// request naming another backend's Workspace is refused (ADR-0065).
	const named = [e.caller.workspaceId, e.target?.workspaceId].filter(
		(id): id is string => !!id,
	);
	if (
		(e.fromHost && named.length === 0) ||
		!named.every((id) => sentByOwnerOf(e.fromHost, "workspace", id))
	) {
		console.warn("[control] refused a request for another backend's Workspace");
		await agentControl
			.reply(
				e.id,
				toReply({
					status: "rejected",
					reason: new ControlError(
						"out_of_reach",
						"that Workspace is not on the machine that asked",
					),
				}),
			)
			.catch(() => {});
		return;
	}
	const abort = new AbortController();
	running.set(e.id, abort);
	const [outcome] = await Promise.allSettled([
		runRequest(e.caller, e.request as ControlRequest, abort.signal, e.target),
	]);
	running.delete(e.id);
	// Rust has stopped listening; it already answered the Agent.
	if (abort.signal.aborted) return;
	await agentControl.reply(e.id, toReply(outcome)).catch(() => {});
}

/**
 * Answer Agent control requests aimed at this Window. Profile windows only:
 * File windows and Settings own no Workspace panes. Returns the unlisten.
 */
/** The pane a PTY belongs to, among this Window's panes. */
function paneOfPty(ptyId: string): string | undefined {
	const map = usePtyActivityStore.getState().panePtyMap;
	return Object.keys(map).find((paneId) => map[paneId] === ptyId);
}

const effectEnds = new Map<string, () => void>();

/** Draw (or end) what the user sees of a call Rust answers itself: the
 *  target's Control badge and the Orchestrator graph's line. Exported for
 *  tests. */
export function applyControlEffect(e: AgentControlEffect): void {
	if (e.type === "input") {
		noteControlInput(e.paneId, e.data);
		return;
	}
	if (e.type === "end") {
		effectEnds.get(e.id)?.();
		effectEnds.delete(e.id);
		return;
	}
	const endBadge = useControlBadgeStore.getState().begin(e.targetPaneId, e.by);
	const endLine = startControlActivity({
		callerPaneId: e.callerPaneId,
		targetPaneId: e.targetPaneId,
		kind: e.kind,
	});
	effectEnds.set(e.id, () => {
		endBadge();
		endLine();
	});
}

export function startAgentControl(): () => void {
	const unlistens = [
		agentControl.onRequest((e) => {
			void onRequest(e);
		}),
		agentControl.onCancel((id) => {
			running.get(id)?.abort();
		}),
		// A call Rust answers: its badge and graph line are drawn here.
		agentControl.onEffect(applyControlEffect),
		// Another Window (or this one) closed a pane that may own panes and
		// Tabs here (ADR-0055).
		agentControl.onPaneClosed((paneId) => {
			void releaseOwner(paneId);
		}),
	];
	// Every Agent has a handle (ADR-0055): a pane entering agent mode
	// without one gets the lowest free Default handle.
	const unsubscribe = subscribeStatusChange((c) => {
		if (c.next.detectionMode !== "agent" || c.prev.detectionMode === "agent") {
			return;
		}
		const paneId = paneOfPty(c.ptyId);
		if (paneId) void useWorkspaceStore.getState().ensureDefaultHandle(paneId);
	});
	// A typed Agent is often recognised a moment after it entered agent mode:
	// its "Agent 3" then takes the Agent's **Handle prefix**.
	const unsubscribeDetected = usePtyActivityStore.subscribe((s, prev) => {
		if (s.detectedAgentIds === prev.detectedAgentIds) return;
		for (const [ptyId, agentId] of Object.entries(s.detectedAgentIds)) {
			if (prev.detectedAgentIds[ptyId] === agentId) continue;
			const paneId = paneOfPty(ptyId);
			if (paneId) {
				useWorkspaceStore
					.getState()
					.ensureDefaultHandle(paneId)
					.catch(() => {});
			}
		}
	});
	const stopSignals = startSignalClearing();
	const stopFacts = startPaneFactsSync();
	return () => {
		unsubscribe();
		unsubscribeDetected();
		stopSignals();
		stopFacts();
		for (const u of unlistens) u.then((fn) => fn()).catch(() => {});
	};
}

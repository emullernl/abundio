import { create } from "zustand";
import { sendNotification } from "../lib/desktop";
import { takeKept } from "../lib/keptWorkspaces";
import { sameJson } from "../lib/layoutOps";
import { findPaneLocation, isPaneVisible } from "../lib/notificationRouter";
import { isOrchestratorPane } from "../lib/orchestrator";
import { findNode, parseTabLayout } from "../lib/paneTree";
import {
	eventStartsTurn,
	NO_SUBAGENTS,
	type StatusEvent,
	type StatusState,
	type StatusTransition,
	type Subagent,
	type SubagentEvent,
	statusReducer,
	type TitleStatus,
} from "../lib/statusReducer";
import {
	hasPendingStatusOps,
	isRustStatusAuthority,
	onStatusSettled,
	onStatusUpdate,
	recordScanTickForTests,
	type StatusOp,
	type StatusUpdate,
	type StatusView,
	sendStatusOp,
} from "../lib/statusSync";
import { subagentsRunning } from "../lib/subagentCount";
import type {
	PaneNode,
	PtyActivityState,
	PtyDetectionMode,
	Tab,
} from "../lib/types";
import {
	getWindowBlurredMs,
	NOTIFICATION_BLUR_THRESHOLD_MS,
} from "../lib/windowFocus";
import { rememberOpened } from "../lib/workspaceRestore";
import { currentNotificationTitle } from "./profileStore";
import { isQuietPane, useRepeatingTasksStore } from "./repeatingTasksStore";
import { useWorkspaceStore } from "./workspaceStore";

// ── Constants ──

// Used by DebugActivityMeter for its progress ring; the idle-scan threshold
// itself now lives in statusReducer (IDLE_THRESHOLD_MS / HOOK_IDLE_BACKSTOP_MS).
export const IDLE_THRESHOLD_MS = 2000;
const SCAN_INTERVAL_MS = 2000;

// Hot-path optimization: track last output timestamps outside Zustand state
// to avoid triggering re-renders on every output chunk.
const lastOutputTimestamps = new Map<string, number>();

// Live Subagents + the "Stop held" flag per PTY (ADR-0022,
// docs/plans/subagent-aware-status.md). Stored outside Zustand like the maps
// above: per-Start/Stop churn must not re-render — only the resulting state
// flips and the `subagentCounts` slice (the **Subagent count**) do. Change it
// through `setSubagentState`, which keeps the two in step.
const subagentState = new Map<
	string,
	{
		subagents: ReadonlyArray<Subagent>;
		stopHeld: boolean;
	}
>();

// Whether each PTY's Agent has sent its own list of running Subagents
// (`StatusState.subagentLists`); no entry means "unseen". Only where the store
// is its own authority: Rust applies the hooks elsewhere.
const subagentLists = new Map<string, "sent" | "missing">();

function syncSubagentLists(ptyId: string, after: StatusState): void {
	if (after.subagentLists === "unseen") subagentLists.delete(ptyId);
	else subagentLists.set(ptyId, after.subagentLists);
}

/** How many Subagents a PTY's Agent runs, for the **Subagent count**. */
export interface SubagentCount {
	count: number;
	/** The Agent's own Turn has ended; only its Subagents still run. */
	held: boolean;
}

/** Keep a PTY's Subagents, and publish their count when it (or the hold)
 *  changed. No Subagents and no hold means no entry in either. */
function setSubagentState(
	ptyId: string,
	subagents: ReadonlyArray<Subagent>,
	stopHeld: boolean,
): void {
	if (subagents.length > 0 || stopHeld) {
		subagentState.set(ptyId, { subagents, stopHeld });
	} else {
		subagentState.delete(ptyId);
	}
	const { subagentCounts } = usePtyActivityStore.getState();
	const shown = subagentCounts[ptyId];
	const count = subagents.length;
	if (count === 0) {
		if (!shown) return;
		const { [ptyId]: _, ...rest } = subagentCounts;
		usePtyActivityStore.setState({ subagentCounts: rest });
	} else if (shown?.count !== count || shown.held !== stopHeld) {
		usePtyActivityStore.setState({
			subagentCounts: {
				...subagentCounts,
				[ptyId]: { count, held: stopHeld },
			},
		});
	}
}

// What a PTY was doing when a **Mid-turn failure** turned it red (ADR-0026).
// Out-of-band like the maps above rather than a `PtyActivityEntry` field: it is
// read only by `clearError` and the keystroke handler, and putting it in the
// entry would ripple through project/entriesEqual/snap and emit same-state
// StatusChanges. Non-null only while the entry state is "error".
const preErrorStates = new Map<string, "working" | "waiting">();

// PTYs whose Agent's terminal title says it is busy (a **Title status**,
// ADR-0047). Out-of-band like the maps above: it only gates the idle backstop,
// so it must not ripple through project/entriesEqual/snap.
const titleHeldPtys = new Set<string>();

// When each PTY's running **Cancel check** began (ADR-0069). Only where the
// store is its own authority (tests, the browser demo): where Rust is, Rust
// sees the Cancel key in the PTY's input and runs the check itself.
const cancelChecks = new Map<string, number>();

/** What the pane was doing before a **Mid-turn failure**, or null if the red
 *  icon came from a **Turn failure** (or the PTY isn't in Error at all). Lets
 *  the keystroke handler give a key the meaning it would have had without the
 *  failure — answering a permission prompt still answers it. See ADR-0026. */
export function peekPreErrorState(ptyId: string): "working" | "waiting" | null {
	return preErrorStates.get(ptyId) ?? null;
}

/** Output reached an agent-mode pane while the store runs a **Cancel check**
 *  of its own (no Rust: tests, the browser demo). The reducer decides whether
 *  it only pushes the quiet window back or shows the Agent carried on
 *  (ADR-0069). Where Rust is the authority there is never a check here: Rust
 *  sees the output itself. */
export function noteCancelCheckOutput(ptyId: string, now: number): void {
	if (!cancelChecks.has(ptyId)) return;
	applyStatusEvent(ptyId, { kind: "output", bytes: 0, now });
}

/** Get the last output timestamp for a PTY (for use outside the store, e.g. DebugActivityMeter). */
export function getLastOutputAt(ptyId: string): number | null {
	return lastOutputTimestamps.get(ptyId) ?? null;
}

/** Refresh the last-output timestamp without triggering a Zustand state transition.
 *  Used in agent mode to keep the idle scanner from transitioning "active" → "ready"
 *  while output is still flowing but below the byte-accumulation threshold. */
export function touchLastOutput(ptyId: string, now?: number): void {
	const at = now ?? Date.now();
	lastOutputTimestamps.set(ptyId, at);
	sendStatusOp({ op: "touch", ptyId, now: at });
}

// ── Types ──

export interface PtyActivityEntry {
	state: PtyActivityState;
	lastOutputAt: number | null;
	hasEverReceivedOutput: boolean;
	detectionMode: PtyDetectionMode;
	// True once an Agent hook event has driven this PTY's state. Hook events
	// are authoritative, so the byte-accumulation heuristic backs off.
	hookDriven: boolean;
	/** A shell command is in flight (between `command_start` and `command_end`).
	 *  Lives on the entry rather than in an out-of-band map so that the one
	 *  question "is this terminal busy?" has one answer: the **Status
	 *  indicator** and the close confirmations both read it from here, and a
	 *  **Busy PTY** is a pure function of this object. Also what suppresses the
	 *  idle backstop, so a long *silent* build keeps counting as busy
	 *  (`reduceTick`). See ADR-0034. */
	shellCommandRunning: boolean;
}

interface PtyActivityState_Store {
	activities: Record<string, PtyActivityEntry>;
	titles: Record<string, string>;
	panePtyMap: Record<string, string>; // paneId → ptyId
	runningCommands: Record<string, string>; // ptyId → command text (empty when idle)
	cwds: Record<string, string>; // ptyId → live cwd path
	openedWorkspaceIds: Set<string>;
	agentPtyIds: Set<string>;
	detectedAgentIds: Record<string, string>; // ptyId → agentId detected via command_start
	/** ptyId → its running Subagents; no entry when there are none. */
	subagentCounts: Record<string, SubagentCount>;

	/** `back`: its Host was away, so what Rust answers is no news. */
	initPty: (
		ptyId: string,
		mode?: PtyDetectionMode,
		opts?: { back?: boolean },
	) => void;
	recordOutput: (ptyId: string) => void;
	setShellCommandRunning: (ptyId: string, running: boolean) => void;
	/** A failed command or PTY. Only tests call it: the app takes this from Rust, and the recording Rust
	 *  replays (`statusShadowStore.test.ts`) needs it. */
	recordError: (ptyId: string) => void;
	recordExitSuccess: (ptyId: string) => void;
	markIdle: (ptyId: string) => void;
	clearError: (ptyId: string) => void;
	click: (ptyId: string) => void;
	applyHookEvent: (
		ptyId: string,
		transition:
			| "active"
			| "waiting"
			| "ready"
			| "idle"
			| "error"
			| "errorMidTurn"
			| "resume"
			| "attach",
		startsTurn?: boolean,
	) => void;
	/** A **Title status** change in the Agent's terminal title (ADR-0047).
	 *  Only tests call it: the app takes this from Rust, and the recording Rust
	 *  replays (`statusShadowStore.test.ts`) needs it. */
	applyTitleStatus: (
		ptyId: string,
		status: TitleStatus,
		startsTurn: boolean,
	) => void;
	/** The title ended the Turn and no turn-finished hook followed: → Idle.
	 *  Called only by tests, as `applyTitleStatus`. */
	titleTurnEnded: (ptyId: string) => void;
	clearWaiting: (ptyId: string) => void;
	clearActive: (ptyId: string) => void;
	/** A **Cancel key** reached an agent-mode pane: start a Cancel check
	 *  (ADR-0069). Only where the store is its own authority. */
	cancelKey: (ptyId: string) => void;
	/** One event of the Agent's Subagents: a start, a stop, its own list, a
	 *  sign of life (ADR-0022). */
	applySubagentEvent: (ptyId: string, event: SubagentEvent) => void;
	/** **Forget running subagents**: drop them all, and let a held pane
	 *  reach Ready. */
	forgetSubagents: (ptyId: string) => void;
	setAgentPty: (ptyId: string, agentId?: string) => void;
	/** `setAgentPty` without its status half: Rust applied that (a hook it
	 *  routed, phase 6d). Records which Agent runs in the PTY. */
	noteAgentFromHost: (ptyId: string, agentId: string) => void;
	clearAgentPty: (ptyId: string) => void;
	/** `clearAgentPty` without its status half: Rust applied that (the
	 *  shell reported the Agent's end, phase 6d-4). */
	noteAgentExitFromHost: (ptyId: string) => void;
	setTitle: (paneId: string, title: string) => void;
	setRunningCommand: (ptyId: string, text: string | null) => void;
	setCwd: (ptyId: string, path: string) => void;
	registerPane: (paneId: string, ptyId: string) => void;
	markWorkspaceOpened: (workspaceId: string) => void;
	unmarkWorkspaceOpened: (workspaceId: string) => void;
	/** Forget a PTY. `local`: only in this Window, its status kept in Rust
	 *  (a Joined profile's pane that runs on, phase 10). */
	removePty: (ptyId: string, opts?: { local?: boolean }) => void;
	removePane: (paneId: string) => void;
}

// ── Status machine bridge ──
//
// The discrete transition logic lives in the pure `statusReducer`; the store is
// its dispatcher. Each status action method hydrates a reducer StatusState from
// the stored entry + the out-of-band hot maps, reduces, syncs the maps, projects
// back into the legacy `PtyActivityEntry` shape (so every consumer + the pure
// aggregation functions are untouched), and emits a Status transition. See
// docs/plans/status-machine.md.

const LEGACY_STATE: Record<StatusState["state"], PtyActivityState> = {
	idle: "idle",
	working: "active", // canonical → legacy string (rename deferred, GLOSSARY.md)
	waiting: "waiting",
	ready: "ready",
	error: "error",
};
const CANONICAL_STATE: Record<PtyActivityState, StatusState["state"]> = {
	idle: "idle",
	active: "working",
	waiting: "waiting",
	ready: "ready",
	error: "error",
};

/** Hydrate a reducer StatusState from the stored entry + the hot maps. The
 *  heuristic fields are unused by store-level events (terminalManager still
 *  owns the byte heuristic), so they default. */
function hydrate(
	entry: PtyActivityEntry | undefined,
	ptyId: string,
): StatusState {
	return {
		state: entry ? CANONICAL_STATE[entry.state] : "idle",
		mode: entry?.detectionMode ?? "shell",
		hookDriven: entry?.hookDriven ?? false,
		workingSince: entry?.lastOutputAt ?? null,
		lastActivityAt:
			lastOutputTimestamps.get(ptyId) ?? entry?.lastOutputAt ?? null,
		shellCommandRunning: entry?.shellCommandRunning ?? false,
		bytesSinceIdle: 0,
		thresholdHitTimes: [],
		lastInputAt: 0,
		lastOutputChunkAt: null,
		cancelCheckSince: cancelChecks.get(ptyId) ?? null,
		activeSubagents: subagentState.get(ptyId)?.subagents ?? NO_SUBAGENTS,
		subagentLists: subagentLists.get(ptyId) ?? "unseen",
		stopHeldForSubagents: subagentState.get(ptyId)?.stopHeld ?? false,
		preErrorState: preErrorStates.get(ptyId) ?? null,
		titleHeld: titleHeldPtys.has(ptyId),
	};
}

/** This PTY's status as the store keeps it, for shadow mode
 *  and Rust (`lib/statusSync.ts`); `null` when it has no entry. */
function statusView(ptyId: string): StatusView | null {
	const entry = usePtyActivityStore.getState().activities[ptyId];
	if (!entry) return null;
	return {
		state: CANONICAL_STATE[entry.state],
		mode: entry.detectionMode,
		hookDriven: entry.hookDriven,
		shellCommandRunning: entry.shellCommandRunning,
		workingSince: entry.lastOutputAt,
		lastActivityAt:
			lastOutputTimestamps.get(ptyId) ?? entry.lastOutputAt ?? null,
		activeSubagents: subagentState.get(ptyId)?.subagents ?? NO_SUBAGENTS,
		stopHeldForSubagents: subagentState.get(ptyId)?.stopHeld ?? false,
		preErrorState: preErrorStates.get(ptyId) ?? null,
		titleHeld: titleHeldPtys.has(ptyId),
	};
}

function syncCancelCheck(ptyId: string, after: StatusState): void {
	if (after.cancelCheckSince !== null) {
		cancelChecks.set(ptyId, after.cancelCheckSince);
	} else {
		cancelChecks.delete(ptyId);
	}
}

function project(
	st: StatusState,
	prev: PtyActivityEntry | undefined,
): PtyActivityEntry {
	return {
		state: LEGACY_STATE[st.state],
		lastOutputAt: st.workingSince,
		hasEverReceivedOutput: prev?.hasEverReceivedOutput ?? true,
		detectionMode: st.mode,
		hookDriven: st.hookDriven,
		shellCommandRunning: st.shellCommandRunning,
	};
}

function entriesEqual(a: PtyActivityEntry, b: PtyActivityEntry): boolean {
	return (
		a.state === b.state &&
		a.lastOutputAt === b.lastOutputAt &&
		a.hasEverReceivedOutput === b.hasEverReceivedOutput &&
		a.detectionMode === b.detectionMode &&
		a.hookDriven === b.hookDriven &&
		// Must be compared, or the write-skip would leave the store's copy stale
		// while the reducer's stayed fresh — the exact drift moving this field
		// onto the entry exists to remove (ADR-0034).
		a.shellCommandRunning === b.shellCommandRunning
	);
}

// ── Status transition output seam ──
// Emitted whenever a PTY's status tuple changes, carrying the cause in-band.
// Consumed by notifications and Turn telemetry (see docs/plans/status-machine.md).

export interface StatusSnapshot {
	state: PtyActivityState;
	detectionMode: PtyDetectionMode;
	hookDriven: boolean;
}
export interface StatusChange {
	ptyId: string;
	prev: StatusSnapshot;
	next: StatusSnapshot;
	cause: StatusEvent;
	/** The Window only now took the status of a PTY that already ran: nothing
	 *  happened, so no Turn starts and nobody is notified. */
	attached?: boolean;
}

const statusChangeListeners = new Set<(c: StatusChange) => void>();

/** Subscribe to Status transitions. Returns an unsubscribe fn. */
export function subscribeStatusChange(
	fn: (c: StatusChange) => void,
): () => void {
	statusChangeListeners.add(fn);
	return () => statusChangeListeners.delete(fn);
}

/** Which Working→Ready backstop a scanner tick trips, given the pane's state
 *  *before* the tick. Live Subagents mean the drain path: a turn-finished hook
 *  was observed and merely held for the tail (ADR-0022). Anything else is pure
 *  silence, whose boundary is a **Presumed end** (ADR-0027). Only the scanner
 *  holds `before`, which is why the answer must ride the cause rather than be
 *  re-derived downstream. */
export function backstopRule(
	before: Pick<StatusState, "activeSubagents">,
): "idle_backstop" | "subagent_drain" {
	return before.activeSubagents.length > 0 ? "subagent_drain" : "idle_backstop";
}

/** Test-only: publish a Status transition without going through a real event. */
export function __emitStatusChangeForTests(c: StatusChange): void {
	emitStatusChange(c);
}

function emitStatusChange(c: StatusChange): void {
	for (const fn of statusChangeListeners) {
		try {
			fn(c);
		} catch (err) {
			console.error("[statusChange] listener failed:", err);
		}
	}
}

function snap(e: PtyActivityEntry): StatusSnapshot {
	return {
		state: e.state,
		detectionMode: e.detectionMode,
		hookDriven: e.hookDriven,
	};
}

/** Apply one reducer event to a PTY: reduce, sync the hot maps, project back
 *  into `activities` (skipping the write when the projected entry is unchanged —
 *  preserving the hot-path no-re-render), and emit a StatusChange on a real tuple
 *  change. `extra` folds identity-set mutations into the same set(). */
function applyStatusEvent(
	ptyId: string,
	event: StatusEvent,
	extra?: Partial<PtyActivityState_Store>,
): void {
	const prevEntry = usePtyActivityStore.getState().activities[ptyId];
	const before = hydrate(prevEntry, ptyId);
	const after = statusReducer(before, event);

	// Sync the out-of-band hot maps from the reducer result.
	if (after.lastActivityAt !== null) {
		lastOutputTimestamps.set(ptyId, after.lastActivityAt);
	}
	setSubagentState(ptyId, after.activeSubagents, after.stopHeldForSubagents);
	syncSubagentLists(ptyId, after);
	if (after.preErrorState !== null) {
		preErrorStates.set(ptyId, after.preErrorState);
	} else {
		preErrorStates.delete(ptyId);
	}
	if (after.titleHeld) titleHeldPtys.add(ptyId);
	else titleHeldPtys.delete(ptyId);
	syncCancelCheck(ptyId, after);

	const nextEntry = project(after, prevEntry);
	const changed = !prevEntry || !entriesEqual(prevEntry, nextEntry);

	// A turn-start hook is a **Turn** boundary whether or not the icon moves, so it
	// must reach the seam even when the projected entry is identical — Turn
	// telemetry has no other way to learn a new Turn began. This used to hold only
	// by luck: the known case (a command-detected Agent whose TUI flood tripped the
	// byte heuristic into Working before its first hook) also flipped `hookDriven`,
	// so the entry changed. On an already-hook-driven pane sitting at Working it
	// emitted nothing, and the whole next Turn went unrecorded — reachable via a
	// **Mid-turn failure** acknowledged back to Working, or simply a queued prompt.
	//
	// Gated on `startsTurn` (from `isTurnStartEvent`), NOT on the transition: a
	// permission reply also resolves to Working and is not a boundary. The one
	// hot case left is OpenCode, whose only Working signal is per-token streaming
	// (see TURN_START_EVENTS) — there this forces an emission per delta. That
	// stays behaviourally inert (the tracker no-ops on an open Turn and the
	// notification subscriber early-returns on an unchanged state); the cost is
	// two `snap()` allocations and a listener walk.
	const isTurnStart = eventStartsTurn(event);

	if (extra || changed) {
		usePtyActivityStore.setState((s) => ({
			...(extra ?? {}),
			...(changed
				? { activities: { ...s.activities, [ptyId]: nextEntry } }
				: {}),
		}));
	}
	sendStatusOp({ op: "apply", ptyId, event });
	if (changed || isTurnStart) {
		const prevSnap = snap(prevEntry ?? project(before, undefined));
		emitStatusChange({
			ptyId,
			prev: prevSnap,
			next: snap(nextEntry),
			cause: event,
		});
	}
}

// The bodies of `initPty` and `setShellCommandRunning`, which change status
// outside the reducer; the actions also mirror them in shadow mode.

function initPtyNow(ptyId: string, mode?: PtyDetectionMode): void {
	const existing = usePtyActivityStore.getState().activities[ptyId];
	if (existing) {
		// Update mode if explicitly provided
		if (mode && existing.detectionMode !== mode) {
			usePtyActivityStore.setState((s) => ({
				activities: {
					...s.activities,
					[ptyId]: { ...s.activities[ptyId], detectionMode: mode },
				},
			}));
		}
		return;
	}
	// A fresh entry starts Idle, so the mid-turn-failure memory must not
	// survive into it (the invariant is: non-null only while Error). This
	// set() bypasses applyStatusEvent, so clear it by hand. Same for a
	// Cancel check (only on a busy Agent).
	preErrorStates.delete(ptyId);
	cancelChecks.delete(ptyId);
	usePtyActivityStore.setState((s) => ({
		activities: {
			...s.activities,
			[ptyId]: {
				state: "idle",
				lastOutputAt: null,
				hasEverReceivedOutput: true,
				detectionMode: mode ?? "shell",
				hookDriven: false,
				shellCommandRunning: false,
			},
		},
	}));
}

function setShellCommandRunningNow(ptyId: string, running: boolean): void {
	// Deliberately not a reducer event: this only records *that* a command
	// is in flight. The status moves that go with it (recordOutput on
	// start, recordError / recordExitSuccess on end) are dispatched by
	// terminalManager, which is the only caller and the only place that
	// knows the exit code. Skips the set() when unchanged, preserving the
	// hot-path no-re-render the out-of-band map used to give.
	usePtyActivityStore.setState((s) => {
		const entry = s.activities[ptyId];
		if (!entry || entry.shellCommandRunning === running) return s;
		return {
			activities: {
				...s.activities,
				[ptyId]: { ...entry, shellCommandRunning: running },
			},
		};
	});
}

// ── Store ──

/** PTYs this Window newly tracks, or is back at after its Host was away:
 *  they may have run for long without it. The value is the answer's seq, null
 *  until it comes; what Rust changed by itself up to there is no news. */
const attaching = new Map<string, number | null>();

/** How often this Window heard for itself which Agent a PTY runs, or that it
 *  exited; and that count when each `init` was sent. An answer to an `init`
 *  sent before the last time says something older. */
const agentHeard = new Map<string, number>();
const agentHeardAtInit = new WeakMap<StatusOp, number>();
function noteAgentHeard(ptyId: string): void {
	agentHeard.set(ptyId, (agentHeard.get(ptyId) ?? 0) + 1);
}

/** Set while the store takes from Rust which Agent a PTY runs: telling Rust
 *  the same again could undo what it has learnt since. */
let agentFromRust = false;
function takeFromRust(change: () => void): void {
	agentFromRust = true;
	try {
		change();
	} finally {
		agentFromRust = false;
	}
}

/** PTYs this Window removed (a restart, a close). A status Rust sent before
 *  it heard the removal (an exit's Error) must not bring the entry back: it
 *  would count in the Attention count with no pane to show it. Bounded. */
const removedPtys = new Set<string>();
const REMOVED_PTYS_KEPT = 500;
function noteRemoved(ptyId: string): void {
	removedPtys.add(ptyId);
	if (removedPtys.size > REMOVED_PTYS_KEPT) {
		const oldest = removedPtys.values().next().value;
		if (oldest !== undefined) removedPtys.delete(oldest);
	}
}
/** Whether this Window just attached to `ptyId` and has not heard from Rust
 *  yet what runs in it. */
export function isAttaching(ptyId: string): boolean {
	return attaching.has(ptyId);
}
/** Whether this Window removed `ptyId`: a layout may still name it. */
export function wasPtyRemoved(ptyId: string): boolean {
	return removedPtys.has(ptyId);
}

export const usePtyActivityStore = create<PtyActivityState_Store>(
	(set, get) => ({
		activities: {},
		titles: {},
		panePtyMap: {},
		runningCommands: {},
		cwds: {},
		openedWorkspaceIds: new Set(),
		agentPtyIds: new Set(),
		detectedAgentIds: {},
		subagentCounts: {},

		initPty: (ptyId, mode, opts) => {
			if (opts?.back || !get().activities[ptyId]) attaching.set(ptyId, null);
			// Tracked again (a Host's PTY that ran on while it was away).
			removedPtys.delete(ptyId);
			initPtyNow(ptyId, mode);
			const op: StatusOp = { op: "init", ptyId, mode: mode ?? null };
			agentHeardAtInit.set(op, agentHeard.get(ptyId) ?? 0);
			sendStatusOp(op);
		},

		setShellCommandRunning: (ptyId, running) => {
			setShellCommandRunningNow(ptyId, running);
			sendStatusOp({ op: "shellCommandRunning", ptyId, running });
		},

		recordOutput: (ptyId) => {
			// The reducer holds the ADR-0015 Waiting guard and the already-Working
			// short-circuit; applyStatusEvent skips the set() (and the re-render)
			// when the projected entry is unchanged, only bumping the hot map.
			applyStatusEvent(ptyId, { kind: "recordOutput", now: Date.now() });
		},

		markIdle: (ptyId) => {
			// markIdle == the reducer's `focus` event: dismiss an acknowledged
			// Ready/Error-shell alert, but never cancel a Working agent, a Waiting
			// agent, or a running shell command. All those guards live in the reducer.
			if (!get().activities[ptyId]) return;
			applyStatusEvent(ptyId, { kind: "focus" });
		},

		clearError: (ptyId) => {
			if (!get().activities[ptyId]) return;
			applyStatusEvent(ptyId, { kind: "clearError" });
		},

		click: (ptyId) => {
			// A deliberate left-click on the terminal screen, as ONE event: the
			// reducer's `click` runs clearError → markIdle. It acknowledges Error
			// and dismisses Ready, but leaves Waiting alone — the Agent is still
			// blocked, and a click is not an answer (ADR-0015 amendment, ADR-0026).
			// Dispatching the steps separately, from two different handlers, is what
			// once inverted their order and dropped a restored Waiting to Idle.
			if (!get().activities[ptyId]) return;
			applyStatusEvent(ptyId, { kind: "click" });
		},

		recordError: (ptyId) => {
			// No guard: a recordError on an absent PTY creates the Error entry
			// (mirrors the old unconditional set()).
			applyStatusEvent(ptyId, { kind: "recordError" });
		},

		applyHookEvent: (ptyId, transition, startsTurn) => {
			if (!get().activities[ptyId]) return;
			// The store's legacy "active" maps to the reducer's canonical "working".
			const t: StatusTransition =
				transition === "active" ? "working" : transition;
			applyStatusEvent(ptyId, {
				kind: "hook",
				transition: t,
				now: Date.now(),
				startsTurn,
			});
		},

		applyTitleStatus: (ptyId, status, startsTurn) => {
			if (!get().activities[ptyId]) return;
			applyStatusEvent(ptyId, {
				kind: "title",
				status,
				now: Date.now(),
				startsTurn,
			});
		},

		titleTurnEnded: (ptyId) => {
			if (!get().activities[ptyId]) return;
			applyStatusEvent(ptyId, { kind: "titleTurnEnded", now: Date.now() });
		},

		clearWaiting: (ptyId) => {
			if (!get().activities[ptyId]) return;
			applyStatusEvent(ptyId, { kind: "clearWaiting" });
		},

		clearActive: (ptyId) => {
			if (!get().activities[ptyId]) return;
			applyStatusEvent(ptyId, { kind: "clearActive" });
		},

		cancelKey: (ptyId) => {
			// Where Rust is the authority it reads the key from the PTY's input
			// and runs the Cancel check there; the Window predicts nothing.
			if (isRustStatusAuthority()) return;
			if (!get().activities[ptyId]) return;
			applyStatusEvent(ptyId, {
				kind: "keystroke",
				key: "cancel",
				now: Date.now(),
			});
		},

		applySubagentEvent: (ptyId, event) => {
			if (!get().activities[ptyId]) return;
			applyStatusEvent(ptyId, { ...event, now: Date.now() } as StatusEvent);
		},

		forgetSubagents: (ptyId) => {
			if (!get().subagentCounts[ptyId]) return;
			applyStatusEvent(ptyId, { kind: "subagentsForgotten" });
		},

		recordExitSuccess: (ptyId) => {
			if (!get().activities[ptyId]) return;
			applyStatusEvent(ptyId, { kind: "recordExitSuccess" });
		},

		noteAgentFromHost: (ptyId, agentId) => {
			noteAgentHeard(ptyId);
			recordAgent(ptyId, agentId);
		},

		setAgentPty: (ptyId, agentId) => {
			noteAgentHeard(ptyId);
			const s = get();
			if (s.agentPtyIds.has(ptyId)) {
				// Already in agent mode — but the auto-launch path marks the PTY as
				// an agent WITHOUT an id (it only knows the command string, not which
				// Agent — see terminalManager `takePendingAgent`). The id-bearing
				// detection that follows (a `command_start` title match or the first
				// Agent hook) must still be able to record it; otherwise
				// `detectedAgentIds` stays empty, the titlebar keeps the terminal icon
				// instead of the Agent's, and the Turn tracker can't resolve the Agent
				// so no Turns are recorded. Backfill the id without re-running the
				// agentDetected transition (mode is already agent).
				if (agentId && s.detectedAgentIds[ptyId] !== agentId) {
					set({
						detectedAgentIds: { ...s.detectedAgentIds, [ptyId]: agentId },
					});
				}
				return;
			}
			const newSet = new Set(s.agentPtyIds);
			newSet.add(ptyId);
			// Shell command tracking is cleared by the `agentDetected` event below:
			// agent mode doesn't use shell integration sequences, so command_end
			// will never fire to clear the flag.
			const detectedUpdate = agentId
				? { detectedAgentIds: { ...s.detectedAgentIds, [ptyId]: agentId } }
				: {};
			if (s.activities[ptyId]) {
				applyStatusEvent(
					ptyId,
					{ kind: "agentDetected" },
					{ agentPtyIds: newSet, ...detectedUpdate },
				);
			} else {
				set({ agentPtyIds: newSet, ...detectedUpdate });
			}
		},

		noteAgentExitFromHost: (ptyId) => {
			noteAgentHeard(ptyId);
			recordAgentGone(ptyId);
		},

		clearAgentPty: (ptyId) => {
			noteAgentHeard(ptyId);
			const s = get();
			if (!s.agentPtyIds.has(ptyId)) return;
			const newSet = new Set(s.agentPtyIds);
			newSet.delete(ptyId);
			const { [ptyId]: _, ...restDetected } = s.detectedAgentIds;
			if (s.activities[ptyId]) {
				applyStatusEvent(
					ptyId,
					{ kind: "agentExited" },
					{ agentPtyIds: newSet, detectedAgentIds: restDetected },
				);
			} else {
				set({ agentPtyIds: newSet, detectedAgentIds: restDetected });
			}
		},

		registerPane: (paneId, ptyId) => {
			if (get().panePtyMap[paneId] === ptyId) return;
			set((s) => ({ panePtyMap: { ...s.panePtyMap, [paneId]: ptyId } }));
		},

		setTitle: (paneId, title) => {
			if (get().titles[paneId] === title) return;
			set((s) => ({ titles: { ...s.titles, [paneId]: title } }));
		},

		setRunningCommand: (ptyId, text) => {
			const next = text ?? "";
			if (get().runningCommands[ptyId] === next) return;
			set((s) => ({
				runningCommands: { ...s.runningCommands, [ptyId]: next },
			}));
		},

		setCwd: (ptyId, path) => {
			if (get().cwds[ptyId] === path) return;
			set((s) => ({ cwds: { ...s.cwds, [ptyId]: path } }));
		},

		markWorkspaceOpened: (workspaceId) => {
			const s = get();
			if (s.openedWorkspaceIds.has(workspaceId)) return;
			// A Missing folder is never newly Opened (ADR-0053): nothing may
			// start there. This is the one place every opening path passes
			// through, so no picker can get around it. One already Opened when
			// its folder vanished stays Opened (the early return above).
			if (useWorkspaceStore.getState().missingFolderIds?.has(workspaceId))
				return;
			// Every way into Opened passes here (sidebar, Workspace cycle, Fleet
			// Console, New task, a new Workspace), so this is the one place that
			// puts a Workspace on its Profile's restore list (ADR-0052).
			rememberOpened(workspaceId);
			set({
				openedWorkspaceIds: new Set([...s.openedWorkspaceIds, workspaceId]),
			});
			// Closed here while another Window kept its terminals running: they
			// reattach, unless they ended meanwhile (ADR-0097).
			if (takeKept(workspaceId)) {
				void import("../lib/paneRestart").then((m) =>
					m.recoverKeptWorkspace(workspaceId),
				);
			}
		},

		unmarkWorkspaceOpened: (workspaceId) => {
			const s = get();
			if (!s.openedWorkspaceIds.has(workspaceId)) return;
			const next = new Set(s.openedWorkspaceIds);
			next.delete(workspaceId);
			set({ openedWorkspaceIds: next });
		},

		removePty: (ptyId, opts) => {
			noteRemoved(ptyId);
			attaching.delete(ptyId);
			agentHeard.delete(ptyId);
			if (!opts?.local) sendStatusOp({ op: "remove", ptyId });
			lastOutputTimestamps.delete(ptyId);
			setSubagentState(ptyId, [], false);
			subagentLists.delete(ptyId);
			preErrorStates.delete(ptyId);
			titleHeldPtys.delete(ptyId);
			cancelChecks.delete(ptyId);
			set((s) => {
				const { [ptyId]: _, ...rest } = s.activities;
				const { [ptyId]: _rc, ...restRunning } = s.runningCommands;
				const { [ptyId]: _cwd, ...restCwds } = s.cwds;
				const newAgentIds = new Set(s.agentPtyIds);
				const changed = newAgentIds.delete(ptyId);
				return changed
					? {
							activities: rest,
							agentPtyIds: newAgentIds,
							runningCommands: restRunning,
							cwds: restCwds,
						}
					: { activities: rest, runningCommands: restRunning, cwds: restCwds };
			});
		},

		removePane: (paneId) => {
			set((s) => {
				const { [paneId]: _t, ...restTitles } = s.titles;
				const { [paneId]: _p, ...restMap } = s.panePtyMap;
				return { titles: restTitles, panePtyMap: restMap };
			});
		},
	}),
);

// ── Idle scanner ──

// Cached reverse map: only rebuilt when panePtyMap reference changes. Used
// by the notifications subscriber (hottest path — fires on every recordOutput
// / setCwd / setTitle / setRunningCommand). The previous
// Object.entries(...).find(...) reverse lookup in the subscriber was
// O(panes) per state change.
let _cachedPanePtyMapRef: Record<string, string> | null = null;
let _cachedPtyToPaneMap: Record<string, string> = {};

function getPtyToPaneMap(
	panePtyMap: Record<string, string>,
): Record<string, string> {
	// Zustand produces a new object reference on mutation, so === is sufficient.
	if (panePtyMap !== _cachedPanePtyMapRef) {
		_cachedPanePtyMapRef = panePtyMap;
		_cachedPtyToPaneMap = {};
		for (const [paneId, ptyId] of Object.entries(panePtyMap)) {
			_cachedPtyToPaneMap[ptyId] = paneId;
		}
	}
	return _cachedPtyToPaneMap;
}

// Where Rust is the authority, the idle scan runs there and its changes
// arrive through `applyRustUpdate` below. Tests and the browser demo have no
// Rust, so the store scans for itself.
if (!isRustStatusAuthority()) setInterval(scanForIdle, SCAN_INTERVAL_MS);

function scanForIdle(): void {
	const { activities } = usePtyActivityStore.getState();
	const now = Date.now();
	const updates: Record<string, PtyActivityEntry> = {};
	const changes: StatusChange[] = [];

	for (const [ptyId, entry] of Object.entries(activities)) {
		// The reducer's Tick holds the whole idle-scan rule: only a stuck Working
		// PTY transitions, with the hook-driven backstop vs heuristic threshold,
		// the shell-command guard, and agent→Ready / shell→Idle (ADR-0009).
		const before = hydrate(entry, ptyId);
		const after = statusReducer(before, { kind: "tick", now });
		// The silence limit can shrink the set WITHOUT a state flip — sync
		// the out-of-band map before the equal-state early-continue (ADR-0022).
		if (after.activeSubagents !== before.activeSubagents) {
			setSubagentState(
				ptyId,
				after.activeSubagents,
				after.stopHeldForSubagents,
			);
		}
		if (after.state === before.state) continue;
		syncCancelCheck(ptyId, after);
		const nextEntry = project(after, entry);
		updates[ptyId] = nextEntry;
		changes.push({
			ptyId,
			prev: snap(entry),
			next: snap(nextEntry),
			// Name which backstop this tick tripped. Only the scanner holds
			// `before`, so only the scanner can tell them apart: a pane with live
			// Subagents took the drain path (a turn-finished hook was observed and
			// merely held, ADR-0022); anything else is pure silence and its boundary
			// is a **Presumed end** (ADR-0027).
			cause: {
				kind: "tick",
				now,
				rule:
					before.cancelCheckSince !== null && after.state === "idle"
						? "cancel_check"
						: backstopRule(before),
			},
		});
	}

	if (changes.length > 0) {
		usePtyActivityStore.setState((s) => ({
			activities: { ...s.activities, ...updates },
		}));
		for (const c of changes) emitStatusChange(c);
	}
	recordScanTickForTests(now);
}

// ── Rust's answers (phase 3c) ──

/** Newest Rust update applied per pane, so an older one never wins. */
const appliedSeq = new Map<string, number>();
/** A scan change Rust sent while the pane still had changes in flight: the
 *  answer to those will carry its effect, and this names its cause. */
const deferredScanCause = new Map<string, StatusEvent>();
/** The newest update Rust made by itself that arrived while the pane had
 *  changes in flight, per pane. */
const deferredUpdates = new Map<string, StatusUpdate>();
/** The last Turn start among the updates held back: a later one in the same
 *  wait must not hide it (it is a **Turn** boundary, not only a status). */
const deferredTurnStart = new Map<string, StatusEvent>();
/** The newest change Rust made by itself that has reached this Window, per
 *  pane, whether it was applied, deferred or overtaken. */
const heardHostSeq = new Map<string, number>();

function viewToEntry(
	v: StatusView,
	prev: PtyActivityEntry | undefined,
): PtyActivityEntry {
	return {
		state: LEGACY_STATE[v.state],
		lastOutputAt: v.workingSince,
		hasEverReceivedOutput: prev?.hasEverReceivedOutput ?? true,
		detectionMode: v.mode,
		hookDriven: v.hookDriven,
		shellCommandRunning: v.shellCommandRunning,
	};
}

/** Whatever the order of their keys: Rust's answers come through a JSON
 *  value whose keys are sorted, never as the Window built its own. */
function viewsEqual(a: StatusView | null, b: StatusView | null): boolean {
	return sameJson(a, b);
}

/** Take Rust's view of a pane: the entry and the hot maps. */
function writeView(ptyId: string, v: StatusView): void {
	if (v.lastActivityAt !== null)
		lastOutputTimestamps.set(ptyId, v.lastActivityAt);
	setSubagentState(ptyId, v.activeSubagents, v.stopHeldForSubagents);
	if (v.preErrorState !== null) preErrorStates.set(ptyId, v.preErrorState);
	else preErrorStates.delete(ptyId);
	if (v.titleHeld) titleHeldPtys.add(ptyId);
	else titleHeldPtys.delete(ptyId);
	usePtyActivityStore.setState((s) => ({
		activities: {
			...s.activities,
			[ptyId]: viewToEntry(v, s.activities[ptyId]),
		},
	}));
}

/** Record that `ptyId` runs an Agent, and which when it is known. Only the
 *  record: its status is Rust's. */
function recordAgent(ptyId: string, agentId: string | undefined): void {
	const s = usePtyActivityStore.getState();
	const known = agentId ?? s.detectedAgentIds[ptyId];
	if (s.agentPtyIds.has(ptyId) && s.detectedAgentIds[ptyId] === known) return;
	takeFromRust(() =>
		usePtyActivityStore.setState({
			agentPtyIds: new Set(s.agentPtyIds).add(ptyId),
			...(known === undefined
				? {}
				: { detectedAgentIds: { ...s.detectedAgentIds, [ptyId]: known } }),
		}),
	);
}

/** Record that no Agent runs in `ptyId` any more. */
function recordAgentGone(ptyId: string): void {
	const s = usePtyActivityStore.getState();
	if (!s.agentPtyIds.has(ptyId) && !(ptyId in s.detectedAgentIds)) return;
	const agentPtyIds = new Set(s.agentPtyIds);
	agentPtyIds.delete(ptyId);
	const { [ptyId]: _, ...detectedAgentIds } = s.detectedAgentIds;
	takeFromRust(() =>
		usePtyActivityStore.setState({ agentPtyIds, detectedAgentIds }),
	);
}

/** The Agent saved on the pane that runs `ptyId`. */
function savedAgentOf(ptyId: string): string | undefined {
	const { panePtyMap } = usePtyActivityStore.getState();
	const paneId = getPtyToPaneMap(panePtyMap)[ptyId];
	const ws = paneId
		? useWorkspaceStore.getState().findWorkspaceForPane(paneId)
		: undefined;
	for (const tab of ws?.tabs ?? []) {
		const layout = parseTabLayout(tab.layoutJson);
		const node = layout ? findNode(layout, paneId) : null;
		if (node?.type === "terminal") return node.agentId;
	}
	return undefined;
}

/**
 * Take which Agent a PTY runs from Rust's answer to an `init`: a Window that
 * attaches to a running PTY was not there to see it start (ABUNDIO-63).
 * Nothing happened, so nothing is stamped, sent back or announced. An answer
 * older than what this Window heard since is dropped.
 */
function takeHostAgent(u: StatusUpdate, init: StatusOp | undefined): void {
	const { ptyId, agent } = u;
	if (!agent) return;
	const heardAt = init && agentHeardAtInit.get(init);
	if (heardAt !== undefined && heardAt !== (agentHeard.get(ptyId) ?? 0)) return;
	// A newer update is applied already: the answer must still fit it.
	const newest = u.seq > (appliedSeq.get(ptyId) ?? 0);
	const mode = newest
		? u.view?.mode
		: usePtyActivityStore.getState().activities[ptyId]?.detectionMode;
	if (mode === "agent" && agent.state !== "exited") {
		const id = agent.state === "running" ? agent.agentId : null;
		recordAgent(ptyId, id ?? savedAgentOf(ptyId));
	} else if (
		mode === "shell" &&
		agent.state === "exited" &&
		attaching.has(ptyId)
	) {
		// Only when attaching: a Window that was there reads the exit from the
		// shell itself, and then forgets the pane's Agent too.
		recordAgentGone(ptyId);
		// The Host leaves the Orchestrator's pane to a Window
		// (`pane_agent_saver.rs`), which asks which Agent to start.
		const paneId = getPtyToPaneMap(usePtyActivityStore.getState().panePtyMap)[
			ptyId
		];
		const store = useWorkspaceStore.getState();
		if (paneId && isOrchestratorPane(store.workspaces, paneId)) {
			store.stampAgentOnPane(paneId, undefined);
		}
	}
}

/**
 * Apply one update from Rust. The Window already applied its own changes,
 * so an answer to them is only compared, and only once the pane has nothing
 * else in flight; a difference means the prediction was wrong, and Rust's
 * view is taken and announced. A change from Rust's idle scan is the
 * Window's only source of those transitions and is always taken.
 * Exported for tests.
 */
export function applyRustUpdate(
	incoming: StatusUpdate,
	incomingFromScan: boolean,
	init?: StatusOp,
): void {
	// Sent before Rust heard the removal: nothing is shown for it any more.
	if (removedPtys.has(incoming.ptyId)) return;
	// First: the rest returns early when the view needs no change.
	takeHostAgent(incoming, init);
	if (incoming.agent && attaching.has(incoming.ptyId)) {
		attaching.set(incoming.ptyId, incoming.seq);
	}
	let u = incoming;
	let fromScan = incomingFromScan;
	if (fromScan && u.change) {
		heardHostSeq.set(u.ptyId, Math.max(heardHostSeq.get(u.ptyId) ?? 0, u.seq));
	}
	if (u.seq <= (appliedSeq.get(u.ptyId) ?? 0)) return;
	if (hasPendingStatusOps(u.ptyId)) {
		if (fromScan) {
			// Kept, not dropped: an answer to the change in flight can still
			// arrive with a lower seq (Rust answered it first), and then this
			// is the newer view.
			const held = deferredUpdates.get(u.ptyId);
			if (!held || held.seq < u.seq) deferredUpdates.set(u.ptyId, u);
			if (u.change) {
				deferredScanCause.set(u.ptyId, u.change.cause);
				if (eventStartsTurn(u.change.cause))
					deferredTurnStart.set(u.ptyId, u.change.cause);
			}
		} else {
			appliedSeq.set(u.ptyId, u.seq);
		}
		return;
	}
	// Nothing in flight: of this and an update held back meanwhile, the one
	// with the higher seq is Rust's latest view.
	const held = deferredUpdates.get(u.ptyId);
	deferredUpdates.delete(u.ptyId);
	if (held && held.seq > u.seq) {
		u = held;
		fromScan = true;
	}
	appliedSeq.set(u.ptyId, u.seq);
	const askedAt = attaching.get(u.ptyId) ?? null;
	const attached = askedAt !== null && !fromScan && (u.hostSeq ?? 0) <= askedAt;
	if (askedAt !== null) attaching.delete(u.ptyId);
	// An answer can overtake the event that carries a change Rust made by
	// itself: the answer already shows it, under the Window's own cause.
	const unheardHost =
		!fromScan &&
		u.hostSeq != null &&
		u.hostSeq > (heardHostSeq.get(u.ptyId) ?? 0);
	// Heard now, so a later answer does not take it for news.
	if (attached && unheardHost && u.hostSeq != null) {
		heardHostSeq.set(u.ptyId, u.hostSeq);
	}
	const local = statusView(u.ptyId);
	// A Turn start from Rust reaches the seam even when nothing else changed,
	// as one of the Window's own does in `applyStatusEvent`: a prompt sent while the
	// Agent still works is the next Turn's start all the same.
	const hostChange = fromScan
		? u.change?.cause
		: unheardHost
			? u.hostCause
			: undefined;
	const turnStart = attached
		? undefined
		: hostChange && eventStartsTurn(hostChange)
			? hostChange
			: deferredTurnStart.get(u.ptyId);
	deferredTurnStart.delete(u.ptyId);
	if (viewsEqual(local, u.view)) {
		deferredScanCause.delete(u.ptyId);
		const entry = usePtyActivityStore.getState().activities[u.ptyId];
		if (turnStart && entry?.state === "active") {
			const same = snap(entry);
			emitStatusChange({
				ptyId: u.ptyId,
				prev: same,
				next: same,
				cause: turnStart,
			});
		} else if (attached && unheardHost && entry && u.hostCause) {
			// The same as before, but things happened in between.
			const same = snap(entry);
			emitStatusChange({
				ptyId: u.ptyId,
				prev: same,
				next: same,
				cause: u.hostCause,
				attached,
			});
		}
		return;
	}
	const prevEntry = usePtyActivityStore.getState().activities[u.ptyId];
	if (u.view === null) {
		// Rust has no entry: the pane was removed there.
		if (!prevEntry) return;
		console.warn(
			"[status] Rust has no status for a pane the Window keeps",
			u.ptyId,
		);
		return;
	}
	// A change Rust made by itself (a hook, an exit, a title, the idle scan)
	// that landed while the Window's own change was in flight, or that this
	// answer overtook, is what the Window could not predict: credit it, not
	// the Window's change, and it is no correction.
	const deferred = deferredScanCause.get(u.ptyId);
	deferredScanCause.delete(u.ptyId);
	const hostCause = unheardHost ? (u.hostCause ?? undefined) : undefined;
	const cause = deferred ?? hostCause ?? u.change?.cause ?? null;
	const fields = (Object.keys(u.view) as (keyof StatusView)[]).filter(
		(k) => !sameJson(local?.[k], u.view?.[k]),
	);
	// The last activity time is stamped by both sides as each sees output, a
	// hook or a title, so a few milliseconds apart is no wrong prediction (it
	// leaves the Window when output activity moves to Rust, phase 6d-5).
	const onlyActivityTime =
		fields.length === 1 && fields[0] === "lastActivityAt";
	if (
		!fromScan &&
		!attached &&
		!deferred &&
		!hostCause &&
		!onlyActivityTime &&
		cause?.kind !== "tick"
	) {
		const shown = fields.map(
			(k) =>
				`${k}: ${JSON.stringify(local?.[k])} → ${JSON.stringify(u.view?.[k])}`,
		);
		console.warn(
			`[status] Rust corrected the Window's status (${shown.join(", ")}; cause ${cause?.kind ?? "none"})`,
			{ ptyId: u.ptyId, window: local, rust: u.view },
		);
	}
	writeView(u.ptyId, u.view);
	const nextEntry = usePtyActivityStore.getState().activities[u.ptyId];
	if (!prevEntry || !nextEntry) return;
	const prevSnap = snap(prevEntry);
	const nextSnap = snap(nextEntry);
	const started = nextSnap.state === "active" ? turnStart : undefined;
	if (
		!started &&
		prevSnap.state === nextSnap.state &&
		prevSnap.detectionMode === nextSnap.detectionMode &&
		prevSnap.hookDriven === nextSnap.hookDriven
	) {
		return;
	}
	emitStatusChange({
		ptyId: u.ptyId,
		prev: prevSnap,
		next: nextSnap,
		cause: started ?? cause ?? { kind: "focus" },
		...(attached ? { attached } : {}),
	});
}

onStatusUpdate(applyRustUpdate);

/** A pane has nothing in flight any more: apply what Rust sent meanwhile,
 *  if no answer did. Exported for tests. */
export function applyHeldRustUpdate(ptyId: string): void {
	const held = deferredUpdates.get(ptyId);
	if (held) applyRustUpdate(held, true);
}
onStatusSettled(applyHeldRustUpdate);

/** Test-only: a pane's status as the store keeps it. */
export const __statusViewForTests = statusView;

// ── Notifications for state transitions ──
//
// Consumes the Status transition output seam: each StatusChange names the one
// PTY that moved and carries its prev/next, so the per-pty diff the old
// store.subscribe did by scanning all activities is now implicit. See
// docs/plans/status-machine.md.

subscribeStatusChange(({ ptyId, prev, next, cause, attached }) => {
	if (attached) return;
	if (prev.state === next.state) return; // a mode-only change (e.g. agentExited)
	// A **Mid-turn failure** is not worth pulling the user back to the machine:
	// the Agent is still generating and an agentStop will follow, so this would
	// be the first of two pings for one Turn — and the alarming one is the one
	// the Agent handles itself. Turn failures still notify (ADR-0026).
	if (cause.kind === "hook" && cause.transition === "errorMidTurn") return;
	// A new Turn, whoever started it: what it ends in is news again.
	if (next.state === "active" && prev.state !== "waiting") {
		const { panePtyMap } = usePtyActivityStore.getState();
		const paneId = getPtyToPaneMap(panePtyMap)[ptyId];
		if (paneId) useRepeatingTasksStore.getState().noteNewTurn(paneId);
		return;
	}
	if (
		next.state !== "ready" &&
		next.state !== "error" &&
		next.state !== "waiting"
	)
		return;

	const { titles, panePtyMap } = usePtyActivityStore.getState();
	const blurredMs = getWindowBlurredMs();
	const windowAwayLongEnough =
		blurredMs !== null && blurredMs >= NOTIFICATION_BLUR_THRESHOLD_MS;
	const paneId = getPtyToPaneMap(panePtyMap)[ptyId];

	// A Repeating task's Run that goes well asks for nothing (ADR-0103).
	if (next.state === "ready" && paneId && isQuietPane(paneId)) return;

	// "waiting" (agent blocked on the user) notifies whenever the pane is not on
	// screen — window blurred OR the pane is in a background tab/workspace.
	// "ready"/"error" keep the blurred-only gate.
	const shouldNotify =
		next.state === "waiting"
			? windowAwayLongEnough || !paneId || !isPaneVisible(paneId)
			: windowAwayLongEnough;
	if (!shouldNotify) return;

	const title = paneId ? titles[paneId] : undefined;
	const label =
		title || (next.detectionMode === "agent" ? "Agent" : "Terminal");
	const baseBody =
		next.state === "error"
			? `${label} encountered an error`
			: next.state === "waiting"
				? `${label} needs your input`
				: `${label} is ready`;

	const location = paneId ? findPaneLocation(paneId) : null;
	const workspaceName = location
		? useWorkspaceStore
				.getState()
				.workspaces.find((w) => w.id === location.workspaceId)?.name
		: undefined;
	// Title uses the profile-qualified format (matches the window title);
	// workspace context that previously lived in the title is folded into the
	// body so it isn't lost.
	const body = workspaceName ? `${workspaceName}: ${baseBody}` : baseBody;
	try {
		sendNotification({
			title: currentNotificationTitle(),
			body,
			extra:
				location && paneId
					? {
							type: "pty",
							paneId,
							workspaceId: location.workspaceId,
							tabId: location.tabId,
						}
					: { type: "pty" },
		});
	} catch {
		// Notifications may not be permitted
	}
});

// ── Helpers ──

export function collectPtyIds(
	node: PaneNode,
	panePtyMap?: Record<string, string>,
): string[] {
	if (node.type === "terminal") {
		const ptyId = node.ptyId || panePtyMap?.[node.id] || "";
		return ptyId ? [ptyId] : [];
	}
	if (node.type !== "split") return [];
	return [
		...collectPtyIds(node.first, panePtyMap),
		...collectPtyIds(node.second, panePtyMap),
	];
}

// ── Aggregation ──

export type DotStatus =
	| "grey"
	| "green"
	| "amber"
	| "cyan"
	| "purple"
	| "red"
	| "skyblue";

/** Precedence over already-computed statuses, highest-attention first. Used
 *  wherever two statuses must collapse into one — the narrow sidebar's single
 *  Hidden-rollup badge, and a hidden worktree's line in its tooltip. */
const DOT_STATUS_PRECEDENCE: DotStatus[] = [
	"red",
	"skyblue",
	"purple",
	"amber",
	"cyan",
	"green",
	"grey",
];

export function rollupDotStatus(statuses: DotStatus[]): DotStatus {
	for (const candidate of DOT_STATUS_PRECEDENCE) {
		if (statuses.includes(candidate)) return candidate;
	}
	return "grey";
}

/** Human label for a status, for tooltips. Mirrors the Overview bar's wording. */
export function dotStatusLabel(status: DotStatus): string {
	switch (status) {
		case "red":
			return "Error";
		case "skyblue":
			return "Waiting";
		case "purple":
			return "Ready";
		case "amber":
			return "Working";
		case "cyan":
			return "Shell running";
		case "green":
			return "Idle";
		case "grey":
			return "Not opened";
	}
}

// A Tab or Workspace carries two rollups, never one mixed icon: the **Agent
// rollup** over its agent-mode PTYs and the **Terminal rollup** over its
// shell-mode PTYs. A rollup with no PTYs of its kind is `null` — drawn as no
// icon, not as Idle. See ADR-0032 and GLOSSARY.md.

export type RollupKind = "agent" | "terminal";

/** How many PTYs of one kind sit in each state. */
export interface StatusCounts {
	error: number;
	waiting: number;
	ready: number;
	working: number;
	idle: number;
}

export interface KindRollup {
	status: DotStatus;
	counts: StatusCounts;
	/** The Agent rollup's **Subagent count**: every Subagent its Agents run,
	 *  together. Absent when there are none. */
	subagents?: number;
}

export interface Rollups {
	agent: KindRollup | null;
	terminal: KindRollup | null;
}

export interface WorkspaceRollups extends Rollups {
	/** Never opened in this Window and nothing to report: drawn as the single
	 *  grey "Not opened" icon, with both rollups `null`. */
	notOpened: boolean;
}

/** Most urgent first — the order of both the precedence and the tooltip. */
const COUNT_ORDER: Array<[keyof StatusCounts, string]> = [
	["error", "Error"],
	["waiting", "Waiting"],
	["ready", "Ready"],
	["working", "Working"],
	["idle", "Idle"],
];

function emptyCounts(): StatusCounts {
	return { error: 0, waiting: 0, ready: 0, working: 0, idle: 0 };
}

function countKey(state: PtyActivityState): keyof StatusCounts {
	return state === "active" ? "working" : state;
}

function totalOf(counts: StatusCounts): number {
	return (
		counts.error + counts.waiting + counts.ready + counts.working + counts.idle
	);
}

/** The status a rollup draws. Working is amber for Agents and cyan for
 *  terminals, as at the pane (ADR-0009). Shells never reach Waiting or Ready,
 *  but they are ranked here rather than silently dropped. */
function statusOfCounts(kind: RollupKind, counts: StatusCounts): DotStatus {
	if (counts.error > 0) return "red";
	if (counts.waiting > 0) return "skyblue";
	if (counts.ready > 0) return "purple";
	if (counts.working > 0) return kind === "agent" ? "amber" : "cyan";
	return "green";
}

function rollupOf(
	kind: RollupKind,
	counts: StatusCounts,
	subagents = 0,
): KindRollup | null {
	if (totalOf(counts) === 0) return null;
	const rollup = { status: statusOfCounts(kind, counts), counts };
	return subagents > 0 ? { ...rollup, subagents } : rollup;
}

function tallyPtys(
	ptyIds: string[],
	activities: Record<string, PtyActivityEntry>,
	subagentCounts: Record<string, SubagentCount>,
): Rollups {
	let subagents = 0;
	const agent = emptyCounts();
	const terminal = emptyCounts();
	for (const id of ptyIds) {
		const entry = activities[id];
		if (!entry) continue;
		const isAgent = entry.detectionMode === "agent";
		(isAgent ? agent : terminal)[countKey(entry.state)]++;
		if (isAgent) subagents += subagentCounts[id]?.count ?? 0;
	}
	return {
		agent: rollupOf("agent", agent, subagents),
		terminal: rollupOf("terminal", terminal),
	};
}

/** Sums several sets of rollups into one — the **Hidden rollup** across a
 *  Folded set's hidden members. */
export function mergeRollups(list: Rollups[]): Rollups {
	const sum = (kind: RollupKind): KindRollup | null => {
		const counts = emptyCounts();
		let subagents = 0;
		for (const r of list) {
			const part = r[kind];
			if (!part) continue;
			subagents += part.subagents ?? 0;
			for (const [key] of COUNT_ORDER) counts[key] += part.counts[key];
		}
		return rollupOf(kind, counts, subagents);
	};
	return { agent: sum("agent"), terminal: sum("terminal") };
}

/** The more urgent of the two rollups, for places with room for one icon
 *  only. `grey` when there is nothing to report. */
export function mostUrgentStatus(rollups: Rollups): DotStatus {
	const present: DotStatus[] = [];
	if (rollups.agent) present.push(rollups.agent.status);
	if (rollups.terminal) present.push(rollups.terminal.status);
	return rollupDotStatus(present);
}

/** Hover text for one rollup icon: its full breakdown, most urgent first,
 *  zero counts left out — e.g. "Agents: 2 Waiting · 1 Working · 3 Idle". */
export function rollupTooltip(
	kind: RollupKind,
	counts: StatusCounts,
	subagents = 0,
): string {
	const parts = COUNT_ORDER.filter(([key]) => counts[key] > 0).map(
		([key, label]) => `${counts[key]} ${label}`,
	);
	if (subagents > 0) parts.push(subagentsRunning(subagents));
	return `${kind === "agent" ? "Agents" : "Terminals"}: ${parts.join(" · ")}`;
}

// ── Rollup keys ──
// Components subscribe to a rollup through a string key rather than the
// object: the store changes on every status transition anywhere, and a
// primitive lets Zustand's default equality skip the re-render unless this
// rollup changed. Fixed shape, so a hand-rolled format is both cheaper than
// JSON and exact: `<n|o>|<agent>|<terminal>`, each rollup `-` or
// `status:error,waiting,ready,working,idle,subagents`.

function encodeKind(r: KindRollup | null): string {
	if (!r) return "-";
	const c = r.counts;
	return `${r.status}:${c.error},${c.waiting},${c.ready},${c.working},${c.idle},${r.subagents ?? 0}`;
}

function decodeKind(key: string): KindRollup | null {
	if (key === "-") return null;
	const [status, nums] = key.split(":");
	const [error, waiting, ready, working, idle, subagents] = nums
		.split(",")
		.map(Number);
	return {
		status: status as DotStatus,
		counts: { error, waiting, ready, working, idle },
		...(subagents > 0 ? { subagents } : {}),
	};
}

/** Encodes rollups as a primitive store-selector key. A Tab's rollups have
 *  no `notOpened` and encode as opened. */
export function encodeRollups(r: Rollups & { notOpened?: boolean }): string {
	return `${r.notOpened ? "n" : "o"}|${encodeKind(r.agent)}|${encodeKind(r.terminal)}`;
}

/** The inverse of `encodeRollups`. */
export function decodeRollups(key: string): WorkspaceRollups {
	const [flag, agent, terminal] = key.split("|");
	return {
		agent: decodeKind(agent),
		terminal: decodeKind(terminal),
		notOpened: flag === "n",
	};
}

export function computeWorkspaceRollups(
	workspaceId: string,
	tabLayouts: PaneNode[],
	activities: Record<string, PtyActivityEntry>,
	openedWorkspaceIds: Set<string>,
	panePtyMap?: Record<string, string>,
	subagentCounts: Record<string, SubagentCount> = {},
): WorkspaceRollups {
	const ptyIds: string[] = [];
	for (const layout of tabLayouts) {
		ptyIds.push(...collectPtyIds(layout, panePtyMap));
	}
	const rollups = tallyPtys(ptyIds, activities, subagentCounts);
	// A Workspace not opened in this Window reads "Not opened" unless one of its
	// PTYs has something worth saying anyway. `grey` here means no PTYs at all,
	// `green` means all of them idle — neither is worth saying.
	const urgent = mostUrgentStatus(rollups);
	if (
		!openedWorkspaceIds.has(workspaceId) &&
		(urgent === "green" || urgent === "grey")
	) {
		return { agent: null, terminal: null, notOpened: true };
	}
	return { ...rollups, notOpened: false };
}

export function computeTabRollups(
	tab: Tab,
	activities: Record<string, PtyActivityEntry>,
	panePtyMap?: Record<string, string>,
	subagentCounts: Record<string, SubagentCount> = {},
): Rollups {
	const layout = parseTabLayout(tab.layoutJson);
	if (!layout) return { agent: null, terminal: null };
	return tallyPtys(
		collectPtyIds(layout, panePtyMap),
		activities,
		subagentCounts,
	);
}

export function computePtyDotStatus(
	ptyId: string,
	activities: Record<string, PtyActivityEntry>,
): DotStatus {
	const entry = activities[ptyId];
	if (!entry) return "green";

	switch (entry.state) {
		case "active":
			// Working amber for an Agent (attention-worthy mid-turn), cyan for a
			// shell-mode PTY (neutral throughput — you started the command, no
			// alarm needed). See ADR-0009.
			return entry.detectionMode === "agent" ? "amber" : "cyan";
		case "waiting":
			return "skyblue";
		case "ready":
			return "purple";
		case "error":
			return "red";
		default:
			return "green";
	}
}

// ── Agent state count selectors ──
// One per Agent state, returning a primitive so Zustand's default Object.is
// equality bails re-render unless the count actually changed. Used by the
// Overview bar. The internal state string `"active"` maps to the glossary
// term Working (see GLOSSARY.md).

type AgentCountSelectorState = {
	agentPtyIds: Set<string>;
	activities: Record<string, PtyActivityEntry>;
};

function makeAgentCountSelector(target: PtyActivityState) {
	return (s: AgentCountSelectorState): number => {
		let n = 0;
		for (const id of s.agentPtyIds) {
			if (s.activities[id]?.state === target) n++;
		}
		return n;
	};
}

export const selectIdleAgentCount = makeAgentCountSelector("idle");
export const selectWorkingAgentCount = makeAgentCountSelector("active");
export const selectWaitingAgentCount = makeAgentCountSelector("waiting");
export const selectReadyAgentCount = makeAgentCountSelector("ready");
export const selectErrorAgentCount = makeAgentCountSelector("error");

/** How many Subagents the Agents in each state run together, for the number
 *  on that state's Overview bar tile. An encoded key, as for rollups:
 *  `error,waiting,ready,working,idle`. */
export function selectSubagentsByState(
	s: AgentCountSelectorState & {
		subagentCounts: Record<string, SubagentCount>;
	},
): string {
	const sums = emptyCounts();
	for (const [id, { count }] of Object.entries(s.subagentCounts)) {
		const entry = s.activities[id];
		if (entry && s.agentPtyIds.has(id)) sums[countKey(entry.state)] += count;
	}
	return COUNT_ORDER.map(([key]) => sums[key]).join(",");
}

/** The inverse of `selectSubagentsByState`'s encoding. */
export function decodeSubagentsByState(key: string): StatusCounts {
	const [error, waiting, ready, working, idle] = key.split(",").map(Number);
	return { error, waiting, ready, working, idle };
}

// Shell-mode counterparts: a PTY is shell-mode iff it's NOT in agentPtyIds.
// Iterating the activities map and skipping agents covers shell PTYs whether
// or not they've ever flipped through agent mode this session.

function makeShellCountSelector(target: PtyActivityState) {
	return (s: AgentCountSelectorState): number => {
		let n = 0;
		for (const ptyId of Object.keys(s.activities)) {
			if (s.agentPtyIds.has(ptyId)) continue;
			if (s.activities[ptyId]?.state === target) n++;
		}
		return n;
	};
}

// Shell-mode PTYs only ever occupy Idle / Working / Error — Ready is
// agent-only (see ADR-0009). No `selectReadyShellCount` exists.
export const selectIdleShellCount = makeShellCountSelector("idle");
export const selectWorkingShellCount = makeShellCountSelector("active");
export const selectErrorShellCount = makeShellCountSelector("error");

// Rust reads each Agent's Title status from the PTY's own title (phase
// 6d-3), so it needs to know which Agent a PTY runs: tell it on every change.
usePtyActivityStore.subscribe((s, prev) => {
	if (s.detectedAgentIds === prev.detectedAgentIds || agentFromRust) return;
	for (const [ptyId, agentId] of Object.entries(s.detectedAgentIds)) {
		if (prev.detectedAgentIds[ptyId] !== agentId) {
			sendStatusOp({ op: "agent", ptyId, agentId });
		}
	}
	for (const ptyId of Object.keys(prev.detectedAgentIds)) {
		if (!(ptyId in s.detectedAgentIds)) {
			sendStatusOp({ op: "agent", ptyId, agentId: null });
		}
	}
});

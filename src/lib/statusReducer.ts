// Status machine — the pure reducer at the heart of PTY status derivation.
//
// `statusReducer(state, event) → state` is the SINGLE home for every transition
// between the Status-indicator states (Idle / Working / Waiting / Ready / Error).
// It is pure: no clock (time arrives on the event), no IPC, no DOM, no store — so
// every documented behaviour (ADR-0009 agent/shell asymmetry, ADR-0015 Waiting
// guard, the Cancel check, the idle backstop) is a table test. See
// docs/plans/status-machine.md and GLOSSARY.md (Status machine / Status event).
//
// This module is wired to nothing in Stage 1 — it is built and tested in
// isolation against the behaviour the scattered code currently produces
// (ptyActivityStore's action methods + idle scanner, plus terminalManager's
// inline transition decisions). Stage 2 makes a dispatcher feed it.
//
// State names are the canonical glossary terms (Working, not the legacy
// `"active"`); the dispatcher bridges `working → "active"` at the store boundary
// until the app-wide rename lands.

import { classifyShellExit, recordThresholdHit } from "./activityGate";

export type StatusDotState = "idle" | "working" | "waiting" | "ready" | "error";
export type StatusMode = "agent" | "shell";

/** What an Agent's terminal title says about its Turn (**Title status**,
 *  ADR-0047; read in Rust, `title_status.rs`). "none" means the title carries
 *  no status: the Turn is over, or the Agent is not announcing one. */
export type TitleStatus = "working" | "waiting" | "none";

/** A hook-driven transition, as Rust resolves it
 *  (`hook_route.rs`). A **Session end** hook arrives as an "idle" hook; it never leaves agent mode — only the shell's
 *  `command_end` does, as the `agentExited` event.
 *  "idle" is an authoritative user-cancel (Kimi's `Interrupt`): straight to
 *  Idle — not Ready, the user just acted so nothing is unacknowledged — and
 *  the delegated-work set is dropped, as a settled **Cancel check** does.
 *  "resume" proves the agent is not blocked (a tool is executing — Grok's
 *  PreToolUse): it lifts Waiting → Working and is otherwise a strict no-op,
 *  so a per-tool-call event can never reset the working window or drop a
 *  Subagent-held Stop (ADR-0022).
 *  "attach" proves hooks are live in this PTY (Grok's SessionStart): it sets
 *  `hookDriven` — silencing the byte heuristic, which Grok's welcome-screen
 *  animation would otherwise trip — and changes nothing else.
 *  "error" is a **Turn failure**: the Turn ended in failure (Claude/Kimi/Qwen
 *  StopFailure, Grok Stop{reason:"error"}), so acknowledging it lands on Idle.
 *  "errorMidTurn" is a **Mid-turn failure**: an operation inside the Turn failed
 *  and the Agent kept generating (Copilot errorOccurred, which is always
 *  followed by an agentStop). It paints the same red icon, but acknowledging it
 *  returns the pane to whatever it was doing — see `clearError` and ADR-0026. */
export type StatusTransition =
	| "working"
	| "waiting"
	| "ready"
	| "idle"
	| "error"
	| "errorMidTurn"
	| "resume"
	| "attach";

/** A keystroke pre-classified by the translator (after focus/mouse-report
 *  filtering). `answer` = Enter or a 0-9 choice; `cancel` = a **Cancel key**
 *  (a bare ESC or Ctrl+C, `cancelKeyOf`). */
export type KeystrokeKey = "cancel" | "answer" | "other";

/** Whether the bytes of one input are a **Cancel key**: a bare ESC or a
 *  Ctrl+C. Longer ESC-prefixed sequences (arrows, focus and mouse reports)
 *  are never one. Mirrored by `status_machine::is_cancel_key`. */
export function isCancelKey(data: string): boolean {
	return data === "\x1b" || data === "\x03";
}

/** One running Subagent of a pane's Agent (ADR-0022). */
export interface Subagent {
	id: string;
	startedAt: number;
	/** The last sign of life: its start, a step it took, or the Agent's list
	 *  naming it. The silence limit counts from here. */
	lastSeenAt: number;
	/** How the Agent's own list knows it. "none": the Agent sends no list.
	 *  "new": no list has come since it started. "missed": a list left it out
	 *  right after its start, when Agents do not name it yet. */
	list: "none" | "new" | "listed" | "missed";
	/** Its last message was an error, which it may still recover from. */
	failing: boolean;
}

export interface StatusState {
	state: StatusDotState;
	mode: StatusMode;
	/** True once a hook event has driven this PTY. Hook events are authoritative,
	 *  so the byte heuristic backs off and the idle scan uses a far longer
	 *  backstop. Mirrors the old `PtyActivityEntry.hookDriven`. */
	hookDriven: boolean;
	/** When the current Working stretch began (the "active window" start). Idle-
	 *  scan fallback. Mirrors the old `PtyActivityEntry.lastOutputAt`. */
	workingSince: number | null;
	/** Last moment any activity was seen — bumped on every output chunk even
	 *  while already Working/Waiting, so the backstop sees fresh output. Primary
	 *  idle-scan input. Mirrors the old out-of-band `lastOutputTimestamps`. */
	lastActivityAt: number | null;
	/** A shell command is in flight (between start and end). Blocks the idle
	 *  scan. Mirrors the old out-of-band `shellCommandRunning`. */
	shellCommandRunning: boolean;
	// ── Activity heuristic (agent-mode, non-hook-driven fallback) ──
	bytesSinceIdle: number;
	thresholdHitTimes: number[];
	lastInputAt: number;
	lastOutputChunkAt: number | null;
	/** When the running **Cancel check** began: the last **Cancel key** on a
	 *  Working or Waiting Agent (ADR-0069). Non-null only while the pane is an
	 *  agent-mode Working or Waiting pane; every hook clears it. */
	cancelCheckSince: number | null;
	// ── Subagent tracking (ADR-0022, docs/plans/subagent-aware-status.md) ──
	/** Live Subagents of this pane's Agent. Mirrored in the store's out-of-band
	 *  `subagentState` map. */
	activeSubagents: ReadonlyArray<Subagent>;
	/** Whether this session's Agent has sent its own list of running Subagents.
	 *  "missing": a Turn ended without one and none came before, so it is an
	 *  Agent version that sends none and the silence limit applies. */
	subagentLists: "unseen" | "sent" | "missing";
	/** The main agent's turn-finished hook arrived while Subagents were alive —
	 *  the pane "owes a Ready" once the set drains (ADR-0022). */
	stopHeldForSubagents: boolean;
	// ── Mid-turn failure (ADR-0026) ──
	/** What the pane was doing when a **Mid-turn failure** turned it red. The
	 *  Agent never stopped working, so acknowledging the failure must return it
	 *  here rather than claim it went Idle. Invariant: non-null only while
	 *  `state === "error"` — every route INTO Error writes this field, and every
	 *  route out of Error clears it, so it can never go stale. */
	preErrorState: "working" | "waiting" | null;
	// ── Title status (ADR-0047) ──
	/** The Agent's terminal title says it is busy (Working or Waiting). While it
	 *  does, quiet output proves nothing — a long tool run prints nothing yet the
	 *  title still says busy — so the idle backstop stands down. */
	titleHeld: boolean;
}

export interface StatusConfig {
	/** Bytes of agent output that constitute one heuristic "hit". Mirrors the
	 *  configurable `ACTIVITY_BYTE_THRESHOLD` (settings `activityByteThreshold`). */
	activityByteThreshold: number;
}

export const DEFAULT_STATUS_CONFIG: StatusConfig = {
	activityByteThreshold: 1024,
};

// Timing constants — values preserved verbatim from the pre-refactor code
// (ptyActivityStore.ts / terminalManager.ts). Stage 2 makes these the single
// source those modules import.
export const IDLE_THRESHOLD_MS = 2000; // non-hook-driven idle scan
export const HOOK_IDLE_BACKSTOP_MS = 30000; // hook-driven backstop (dropped Stop)
export const INPUT_GATE_MS = 2000; // ignore output right after a keystroke
export const INACTIVITY_RESET_MS = 3000; // reset byte counter after an output gap
// A **Cancel check** settles to Idle after this long with no output, and output
// this long after the Cancel key means the Agent carried on (ADR-0069).
export const CANCEL_QUIET_MS = 3000;
// A Subagent whose Agent sends no list of its running Subagents is dropped
// after this long without a sign of life: its stop was lost, or never sent
// (ADR-0022). Generous, because saying "done" while it still runs is worse than
// a late Ready. An Agent's own list has no limit: the list decides.
export const SUBAGENT_SILENCE_MS = 2 * 60 * 60_000;
// An Agent's list can leave out a Subagent it has only just started (Grok Build
// sends an empty one a second after the start). The first list that misses a
// Subagent this young spares it.
export const SUBAGENT_LIST_GRACE_MS = 10_000;

export type StatusEvent =
	// Hook-driven transition (resolved in Rust, `hook_route.rs`).
	// `startsTurn` marks the events that may open a **Turn** (`is_turn_start` there),
	// which is narrower than `transition === "working"` — permission replies and
	// token streaming also resolve to Working mid-Turn. Turn telemetry rides it
	// (ADR-0027), and the reducer reads it to tell a new prompt, which clears a
	// held Stop, from an answer, which keeps it (ADR-0022).
	| {
			kind: "hook";
			transition: StatusTransition;
			now: number;
			startsTurn?: boolean;
	  }
	// An agent was detected in this PTY (title match or any hook). → agent mode.
	| { kind: "agentDetected" }
	// The Agent's launching command finished (shell `command_end`). → shell mode.
	// The only way out of agent mode: an Agent's Session end hook never is.
	| { kind: "agentExited" }
	// Shell-integration `command_start` (or process-monitor `CommandStarted`).
	| { kind: "shellCommandStarted"; now: number }
	// Shell-integration `command_end` (or process-monitor `CommandFinished`,
	// `exit` undefined). Whichever source fired — they're mutually exclusive by
	// shell type.
	| { kind: "shellCommandEnded"; exit: number | null | undefined }
	// One agent-mode output chunk feeding the byte heuristic.
	| { kind: "output"; bytes: number; now: number }
	// A pre-classified keystroke.
	| { kind: "keystroke"; key: KeystrokeKey; now: number }
	// A Subagent started / stopped (subagent lifecycle hooks — they
	// carry an id, not a transition). ADR-0022.
	// `listed`: its Agent sends a list of its running Subagents.
	| {
			kind: "subagentStarted";
			agentId: string;
			now: number;
			listed?: boolean;
	  }
	| { kind: "subagentStopped"; agentId: string; now: number }
	// The Agent's own list of the Subagents it runs now. A list without `adds`
	// only drops those it no longer names.
	| {
			kind: "subagentsListed";
			agentIds: string[];
			now: number;
			adds?: boolean;
			/** It may leave out Subagents that still run. */
			partial?: boolean;
	  }
	// A Turn ended with no such list, from an Agent that should send one.
	| { kind: "subagentListMissing" }
	// A sign of life from a Subagent: only moves when a known one was last seen.
	| {
			kind: "subagentSeen";
			agentId: string;
			now: number;
			failing?: boolean;
	  }
	// The Agent says a Subagent failed, without saying which (Copilot).
	| { kind: "subagentFailed" }
	// The user dropped every tracked Subagent (**Forget running subagents**),
	// because a lost stop left the count stuck. ADR-0022.
	| { kind: "subagentsForgotten" }
	// The Agent's terminal title changed its **Title status** (ADR-0047).
	// `startsTurn` as on the hook event: the title's Working is the only
	// turn-start signal an Agent like Mistral Vibe gives.
	| { kind: "title"; status: TitleStatus; now: number; startsTurn?: boolean }
	// A Turn end announced by the title, with no turn-finished hook inside the
	// grace window: the Turn was cancelled or failed. → Idle.
	| { kind: "titleTurnEnded"; now: number }
	// The PTY process exited.
	| { kind: "ptyExited"; code: number | null }
	// The global idle scanner ticked. `rule` names which backstop the scanner
	// expects this tick to trip, so a consumer can tell the two Working→Ready
	// backstops apart (the reducer itself ignores it): `idle_backstop` is pure
	// silence — nothing was observed, the boundary is a **Presumed end**;
	// `subagent_drain` releases a turn-finished hook that WAS observed and only
	// held for a Subagent tail (ADR-0022, ADR-0027). Optional so the many
	// hand-built ticks in tests and non-scanner callers stay valid.
	// `cancel_check` names a settled **Cancel check** (→ Idle, ADR-0069).
	| {
			kind: "tick";
			now: number;
			rule?: "idle_backstop" | "subagent_drain" | "cancel_check";
	  }
	// Focus reassertion (workspace switch / projection) — acknowledge alerts.
	| { kind: "focus" }
	// A deliberate click/mousedown in the pane — acknowledge Error/Ready. It
	// never dismisses Waiting: a click is not an answer (ADR-0015 amendment).
	| { kind: "click" }
	// ── Atomic transitions (the old ptyActivityStore action methods, kept as
	// events so the store layer can drive the reducer 1:1 during migration). The
	// store's `markIdle` maps to the `focus` event above (same transition). ──
	| { kind: "recordOutput"; now: number }
	| { kind: "recordError" }
	| { kind: "recordExitSuccess" }
	| { kind: "clearError" }
	| { kind: "clearWaiting" }
	| { kind: "clearActive" };

/** A Status event about the Agent's Subagents, without its time: what a hook
 *  says (`HookStep`), to which the store adds the clock. */
export type SubagentEvent = {
	[K in StatusEvent["kind"]]: K extends
		| "subagentStarted"
		| "subagentStopped"
		| "subagentsListed"
		| "subagentListMissing"
		| "subagentSeen"
		| "subagentFailed"
		? Omit<Extract<StatusEvent, { kind: K }>, "now">
		: never;
}[StatusEvent["kind"]];

export function initialStatusState(mode: StatusMode): StatusState {
	return {
		state: "idle",
		mode,
		hookDriven: false,
		workingSince: null,
		lastActivityAt: null,
		shellCommandRunning: false,
		bytesSinceIdle: 0,
		thresholdHitTimes: [],
		lastInputAt: 0,
		lastOutputChunkAt: null,
		cancelCheckSince: null,
		activeSubagents: NO_SUBAGENTS,
		subagentLists: "unseen",
		stopHeldForSubagents: false,
		preErrorState: null,
		titleHeld: false,
	};
}

/** Whether a Status event opens a **Turn** (ADR-0027): a turn-start hook, or a
 *  Title status of Working reached from outside a Turn. */
export function eventStartsTurn(e: StatusEvent): boolean {
	return (e.kind === "hook" || e.kind === "title") && e.startsTurn === true;
}

/** Shared empty set — keeps referential equality so `hydrate`/sync can use
 *  cheap identity checks on the common no-subagents path. */
export const NO_SUBAGENTS: ReadonlyArray<Subagent> = [];

// ── Atomic transitions (mirror the old ptyActivityStore action methods) ──

/** `recordOutput`: idle/ready/error → Working and bump the activity markers. A
 *  Waiting agent and an already-Working PTY only refresh `lastActivityAt` — the
 *  dot is held (ADR-0015: a Waiting agent isn't cleared by its own output). */
function recordActivity(s: StatusState, now: number): StatusState {
	if (s.state === "waiting" && s.mode === "agent") {
		return { ...s, lastActivityAt: now };
	}
	if (s.state === "working") {
		return { ...s, lastActivityAt: now };
	}
	return {
		...s,
		state: "working",
		workingSince: now,
		lastActivityAt: now,
		preErrorState: null,
	};
}

/** `recordError`: → Error, preserving `hookDriven` (a shell/exit error, unlike a
 *  hook error, doesn't assert hook-drivenness). Always a **Turn failure** — its
 *  producers are a PTY exit and a shell `command_end`, both of which mean the
 *  work is over — so it records no `preErrorState`, and any Subagent went with
 *  the process (ADR-0022). */
function recordError(s: StatusState): StatusState {
	return {
		...s,
		state: "error",
		preErrorState: null,
		activeSubagents: NO_SUBAGENTS,
		stopHeldForSubagents: false,
	};
}

/** `recordExitSuccess`: agents take the Ready hop (notification); shells skip it
 *  straight to Idle (ADR-0009). Subagents went with the process, as above. */
function recordExitSuccess(s: StatusState): StatusState {
	return {
		...s,
		state: s.mode === "agent" ? "ready" : "idle",
		preErrorState: null,
		activeSubagents: NO_SUBAGENTS,
		stopHeldForSubagents: false,
	};
}

/** `markIdle`: dismiss an acknowledged Ready/Error-shell alert. Never cancels an
 *  in-progress Working agent, a Waiting agent, or a running shell command. */
function markIdle(s: StatusState): StatusState {
	if (s.state === "idle" || s.state === "error") return s;
	if (s.state === "waiting" && s.mode === "agent") return s;
	if (s.state === "working" && s.mode === "agent") return s;
	if (s.state === "working" && s.shellCommandRunning) return s;
	return { ...s, state: "idle" };
}

/** `clearError`: the user acknowledged the red icon (click, keystroke, or the
 *  explicit store action). Where that lands depends on which kind of failure it
 *  was — see ADR-0026.
 *
 *  A **Mid-turn failure** left a `preErrorState`: the Agent never stopped
 *  working, so acknowledging it returns the pane to what it was doing — Working,
 *  or Waiting if it was blocked on the user. A `click` runs this too, and the
 *  restored Waiting survives it: `click` never dismisses Waiting, because the
 *  Agent really is still blocked and a click is not an answer.
 *  `workingSince`/`lastActivityAt` are deliberately NOT refreshed —
 *  `touchLastOutput` keeps `lastActivityAt` current even while Error (the gate
 *  in terminalManager is `hookDriven`, not `state`), so if the Agent did fall
 *  silent the 30s backstop fires on the very next tick instead of 30s after the
 *  click.
 *
 *  A **Turn failure** goes to Idle and drops the Subagent set with it: a failed
 *  Turn has no tail worth tracking (ADR-0022 — "a failed turn never
 *  resurrects"), and an orphaned set would hold the NEXT Turn's Stop as Working
 *  until SUBAGENT_SILENCE_MS. Mirrors `clearActive` and `applyHook("idle")`. */
function clearError(s: StatusState): StatusState {
	if (s.state !== "error") return s;
	if (s.preErrorState !== null) {
		return { ...s, state: s.preErrorState, preErrorState: null };
	}
	return {
		...s,
		state: "idle",
		preErrorState: null,
		activeSubagents: NO_SUBAGENTS,
		stopHeldForSubagents: false,
	};
}

function clearWaiting(s: StatusState): StatusState {
	return s.state === "waiting" ? { ...s, state: "idle" } : s;
}

/** `clearActive`: the explicit cancel of an in-flight agent task (no longer
 *  sent on a keystroke: a **Cancel key** starts a Cancel check, ADR-0069). Only
 *  a Working agent is cancellable here — focus/click must not lie about progress.
 *  The user aborted, so the Subagent set is dropped too: a stale set must not
 *  hold the next turn's Stop or resurrect state on a late SubagentStop. */
function clearActive(s: StatusState): StatusState {
	return s.state === "working" && s.mode === "agent"
		? {
				...s,
				state: "idle",
				activeSubagents: NO_SUBAGENTS,
				stopHeldForSubagents: false,
			}
		: s;
}

/** `applyHookEvent`: hooks are authoritative, so `hookDriven` becomes true. Only
 *  the Working transition resets the activity-window markers.
 *
 *  Subagent interplay (ADR-0022): a "ready" (turn-finished) with live Subagents
 *  is HELD — the pane stays Working and owes a Ready once the set drains. A
 *  "working" that starts a Turn (prompt submit) clears the hold but keeps the
 *  set (survivors must hold the next Stop too); any other "working" (an answer
 *  to a Subagent's question) keeps both. An "error" clears the hold — an errored turn must
 *  not flip to Ready later when the set drains. */
function applyHook(
	s: StatusState,
	transition: StatusTransition,
	now: number,
	startsTurn = false,
): StatusState {
	// Hooks win: whatever the Agent says ends a running **Cancel check**.
	const after = applyHookInner(s, transition, now, startsTurn);
	return after.cancelCheckSince === null
		? after
		: { ...after, cancelCheckSince: null };
}

function applyHookInner(
	s: StatusState,
	transition: StatusTransition,
	now: number,
	startsTurn: boolean,
): StatusState {
	if (transition === "attach") {
		// Session-start marker: the hooks pipeline is provably wired, so the
		// byte heuristic backs off from here on. No state transition — the
		// session just started, nothing is running yet.
		return s.hookDriven ? s : { ...s, hookDriven: true };
	}
	if (transition === "resume") {
		// Only a Waiting agent has anything to resume from. A prompt that
		// resolved without a local keystroke (auto-approve, LLM classifier,
		// remembered grant, relay approval) still runs the tool — this is the
		// authoritative "not blocked" signal. Everywhere else it is a strict
		// no-op: it must not reset `workingSince` or clear a Subagent hold.
		if (s.state === "waiting" && s.mode === "agent") {
			return {
				...s,
				state: "working",
				hookDriven: true,
				workingSince: now,
				lastActivityAt: now,
			};
		}
		return s;
	}
	if (transition === "working") {
		return {
			...s,
			state: "working",
			hookDriven: true,
			workingSince: now,
			lastActivityAt: now,
			stopHeldForSubagents:
				!startsTurn && s.stopHeldForSubagents && s.activeSubagents.length > 0,
			preErrorState: null,
		};
	}
	if (transition === "ready" && s.activeSubagents.length > 0) {
		return {
			...s,
			state: "working",
			hookDriven: true,
			stopHeldForSubagents: true,
			preErrorState: null,
		};
	}
	if (transition === "errorMidTurn") {
		// A **Mid-turn failure**: the Agent reported a failure and kept
		// generating, so remember what it was doing. The Subagent hold is
		// deliberately NOT cleared (unlike a Turn failure) — the Turn continues,
		// so delegated work is still this Turn's work (ADR-0022, ADR-0026).
		// Already in Error? Keep the memory the FIRST failure recorded. A second
		// errorOccurred in one Turn (two failing tool calls, a retried request)
		// would otherwise read `"error"` off `s.state`, fall through to null, and
		// land the acknowledgement back on Idle — the very bug this fixes.
		//
		// **Ready** counts as Working: the only way a hook-driven pane reaches
		// Ready without a turn-finished hook is the 30s idle backstop, which merely
		// *guessed* the Turn had ended — and a turn-continuing failure is proof it
		// hadn't. If the Agent really has fallen silent the backstop simply re-fires
		// on the next tick after acknowledgement (ADR-0027).
		//
		// **Idle** deliberately records nothing. Unlike Ready it is an observed
		// intent — a settled **Cancel check**, an authoritative idle hook, or a
		// `clearActive` — and a late failure from the operation that was
		// in flight must not put the spinner back, or the cancel would feel like it
		// didn't take.
		return {
			...s,
			state: "error",
			hookDriven: true,
			preErrorState:
				s.state === "error"
					? s.preErrorState
					: s.mode !== "agent"
						? null
						: s.state === "waiting"
							? "waiting"
							: s.state === "working" || s.state === "ready"
								? "working"
								: null,
		};
	}
	if (transition === "error") {
		return {
			...s,
			state: "error",
			hookDriven: true,
			stopHeldForSubagents: false,
			preErrorState: null,
		};
	}
	if (transition === "idle") {
		// Authoritative user-cancel (Kimi's Interrupt): the abort also drops the
		// Subagent set, as a settled Cancel check does (ADR-0022).
		return {
			...s,
			state: "idle",
			hookDriven: true,
			activeSubagents: NO_SUBAGENTS,
			subagentLists: "unseen",
			stopHeldForSubagents: false,
			preErrorState: null,
		};
	}
	return { ...s, state: transition, hookDriven: true, preErrorState: null };
}

// ── Subagent lifecycle (ADR-0022, docs/plans/subagent-aware-status.md) ──

/** Put `activeSubagents`, which gained one, in the pane and make sure it reads
 *  busy. A Waiting or Error pane keeps its state: blocked-on-you and failed
 *  outrank "delegated work in progress". `turnIsOver`: a pane at rest is then
 *  held for its Subagents, so it turns Ready when the last one ends. */
function busyWithSubagents(
	s: StatusState,
	activeSubagents: ReadonlyArray<Subagent>,
	now: number,
	turnIsOver: boolean,
): StatusState {
	if (s.state === "working") {
		return { ...s, activeSubagents, hookDriven: true, lastActivityAt: now };
	}
	if (s.state === "waiting" || s.state === "error") {
		return { ...s, activeSubagents, hookDriven: true };
	}
	return {
		...s,
		activeSubagents,
		state: "working",
		hookDriven: true,
		workingSince: now,
		lastActivityAt: now,
		stopHeldForSubagents: turnIsOver,
	};
}

/** A Subagent started: add it, or take a repeated start of a known one as a
 *  sign of life. */
function subagentStarted(
	s: StatusState,
	id: string,
	now: number,
	listed: boolean,
): StatusState {
	const known = s.activeSubagents.some((a) => a.id === id);
	const next: ReadonlyArray<Subagent> = known
		? s.activeSubagents.map((a) =>
				a.id === id ? { ...a, lastSeenAt: now, failing: false } : a,
			)
		: [
				...s.activeSubagents,
				{
					id,
					startedAt: now,
					lastSeenAt: now,
					list: listed ? "new" : "none",
					failing: false,
				},
			];
	// Hooks can overtake each other: on a Ready pane the Turn's end came first.
	return busyWithSubagents(s, next, now, s.state === "ready");
}

/** The Agent's own list of its running Subagents: the set becomes the list. A
 *  known Subagent keeps its start time, one the list does not name is gone
 *  (except right after its start, SUBAGENT_LIST_GRACE_MS), and only `adds` lets
 *  in one that was unknown. A list with a stop, or a `partial` one, drops only
 *  those an earlier list named: Claude Code lists background Subagents only, so
 *  the others may run in the foreground. */
function subagentsListed(
	before: StatusState,
	ids: string[],
	now: number,
	adds: boolean,
	partial: boolean,
): StatusState {
	const s: StatusState =
		before.subagentLists === "sent"
			? before
			: { ...before, subagentLists: "sent" };
	// Such a list speaks only for those an earlier one named.
	const loose = partial || !adds;
	const spared = (a: Subagent) =>
		loose
			? a.list !== "listed"
			: a.list === "new" && now - a.startedAt < SUBAGENT_LIST_GRACE_MS;
	const added: Subagent[] = adds
		? [...new Set(ids)]
				.filter((id) => !s.activeSubagents.some((a) => a.id === id))
				.map((id) => ({
					id,
					startedAt: now,
					lastSeenAt: now,
					list: "listed",
					failing: false,
				}))
		: [];
	const kept = s.activeSubagents.flatMap((a): Subagent[] => {
		if (ids.includes(a.id)) {
			return [{ ...a, lastSeenAt: now, list: "listed", failing: false }];
		}
		if (!spared(a)) return [];
		return [loose ? a : { ...a, list: "missed" }];
	});
	// A pane at rest has no Turn of its own, so it only waits for these.
	if (added.length > 0)
		return busyWithSubagents(s, [...kept, ...added], now, true);
	if (kept.length === 0) return keepSubagents(s, () => false);
	return { ...s, activeSubagents: kept };
}

/** A sign of life. An unknown id is nothing: a late sign must not bring a
 *  finished Subagent back. */
function subagentSeen(
	s: StatusState,
	id: string,
	now: number,
	failing: boolean,
): StatusState {
	if (!s.activeSubagents.some((a) => a.id === id)) return s;
	return {
		...s,
		activeSubagents: s.activeSubagents.map((a) =>
			a.id === id ? { ...a, lastSeenAt: now, failing } : a,
		),
	};
}

/** The Agent says one of its Subagents failed. It is the one whose last
 *  message was an error; with several such, none is dropped, because one may
 *  still recover. */
function subagentFailed(s: StatusState): StatusState {
	if (s.activeSubagents.filter((a) => a.failing).length !== 1) return s;
	return keepSubagents(s, (a) => !a.failing);
}

/** A Subagent stopped: drain it from the set (unknown id → no-op, covering
 *  mid-session provisioning and post-clear stragglers). The last stop releases
 *  a held turn-finished → Ready; it never mutates Waiting or Error. */
function subagentStopped(s: StatusState, id: string): StatusState {
	return keepSubagents(s, (a) => a.id !== id);
}

/** Shrink the Subagent set to those `keep` accepts, however they left it: a
 *  stop, the Agent's list, the silence limit, or the user forgetting them. Emptying it releases a
 *  held turn-finished on a Working pane (agent → Ready; shell → Idle,
 *  ADR-0009), and never touches Waiting or Error. */
function keepSubagents(
	s: StatusState,
	keep: (a: Subagent) => boolean,
): StatusState {
	const kept = s.activeSubagents.filter(keep);
	if (kept.length === s.activeSubagents.length) return s;
	if (kept.length > 0) return { ...s, activeSubagents: kept };
	if (s.stopHeldForSubagents && s.state === "working") {
		return {
			...s,
			activeSubagents: NO_SUBAGENTS,
			stopHeldForSubagents: false,
			state: s.mode === "agent" ? "ready" : "idle",
		};
	}
	return { ...s, activeSubagents: NO_SUBAGENTS };
}

// ── Compound event handlers ──

function reduceOutput(
	s: StatusState,
	bytes: number,
	now: number,
	config: StatusConfig,
): StatusState {
	// The translator only emits `output` for agent-mode PTYs; defensive guard.
	if (s.mode !== "agent") return s;
	if (s.cancelCheckSince !== null) {
		// The echo of the user's own typing (a correction typed after the
		// Cancel key) is neither the Agent carrying on nor the Agent at work:
		// it must not end the check, nor push its quiet window back.
		if (now - s.lastInputAt <= INPUT_GATE_MS) return s;
		s = cancelCheckOutput(s, now);
	}
	// Hook-driven: trust the hooks, just keep activity fresh so the backstop only
	// fires on a genuinely stuck agent (a dropped Stop). Mirrors `touchLastOutput`.
	if (s.hookDriven) return { ...s, lastActivityAt: now };
	// Input gate: ignore output for INPUT_GATE_MS after a keystroke so the echo
	// of the user's own typing doesn't read as agent activity.
	if (now - s.lastInputAt <= INPUT_GATE_MS) return s;

	let bytesSinceIdle = s.bytesSinceIdle;
	let thresholdHitTimes = s.thresholdHitTimes;
	// A long output gap resets the byte counter (filters slow trickle), but NOT
	// the hit history — agents pause for seconds between bursts while thinking.
	if (
		s.lastOutputChunkAt !== null &&
		now - s.lastOutputChunkAt > INACTIVITY_RESET_MS
	) {
		bytesSinceIdle = 0;
	}
	bytesSinceIdle += bytes;

	// Already Working: keep it fresh, don't re-fire.
	if (s.state === "working") {
		return {
			...s,
			bytesSinceIdle,
			thresholdHitTimes,
			lastOutputChunkAt: now,
			lastActivityAt: now,
		};
	}

	if (bytesSinceIdle >= config.activityByteThreshold) {
		bytesSinceIdle = 0;
		const result = recordThresholdHit(thresholdHitTimes, now);
		thresholdHitTimes = result.hitTimes;
		const base: StatusState = {
			...s,
			bytesSinceIdle,
			thresholdHitTimes,
			lastOutputChunkAt: now,
		};
		return result.fire ? recordActivity(base, now) : base;
	}
	return { ...s, bytesSinceIdle, thresholdHitTimes, lastOutputChunkAt: now };
}

/** Output during a **Cancel check** (ADR-0069). Output soon after the key (a
 *  closing popup's redraw, the Agent's own "Interrupted" line) only pushes the
 *  quiet window back. Output `CANCEL_QUIET_MS` or more after the key means the
 *  Agent carried on: the check ends, and a Waiting Agent shows Working. */
function cancelCheckOutput(s: StatusState, now: number): StatusState {
	const since = s.cancelCheckSince ?? now;
	if (now - since < CANCEL_QUIET_MS) return { ...s, lastActivityAt: now };
	if (s.state === "waiting") {
		return {
			...s,
			state: "working",
			cancelCheckSince: null,
			workingSince: now,
			lastActivityAt: now,
		};
	}
	return { ...s, cancelCheckSince: null, lastActivityAt: now };
}

/** A settled **Cancel check**: the Agent went quiet after a Cancel key, so the
 *  Turn was cancelled. → Idle, and the abort drops the Subagent set (ADR-0022,
 *  ADR-0069). `null` while the check is still waiting. */
function settleCancelCheck(s: StatusState, now: number): StatusState | null {
	if (s.cancelCheckSince === null) return null;
	// The Agent's own title says it is still busy — silence proves nothing.
	if (s.titleHeld) return null;
	const quietSince = Math.max(s.cancelCheckSince, s.lastActivityAt ?? 0);
	if (now - quietSince < CANCEL_QUIET_MS) return null;
	return {
		...s,
		state: "idle",
		cancelCheckSince: null,
		activeSubagents: NO_SUBAGENTS,
		stopHeldForSubagents: false,
	};
}

function reduceKeystroke(
	s: StatusState,
	key: KeystrokeKey,
	now: number,
): StatusState {
	// A **Mid-turn failure** painted this pane red while the Agent kept working
	// (ADR-0026). Acknowledge it up front so the branches below see what the pane
	// was actually doing and the key means what it would have meant without the
	// failure — mirroring terminalManager's onData. A Turn failure has no memory
	// (`preErrorState === null`) and so falls through to the Idle path below.
	const acked =
		s.state === "error" && s.preErrorState !== null ? clearError(s) : s;
	// Every keystroke resets the input-gate clock and byte accumulator (the
	// terminalManager onData top-level effect).
	const base: StatusState = { ...acked, lastInputAt: now, bytesSinceIdle: 0 };

	const busyAgent =
		base.mode === "agent" &&
		(base.state === "working" || base.state === "waiting");
	// A **Cancel key** may cancel the Turn, or may only close a menu: it changes
	// nothing yet, it starts (or restarts) a **Cancel check** (ADR-0069).
	if (key === "cancel" && busyAgent) return { ...base, cancelCheckSince: now };

	if (base.state === "waiting" && base.mode === "agent") {
		// A Waiting agent is answered only by genuine input.
		if (key === "answer") return applyHook(base, "working", now); // → Working
		return base; // any other key leaves it Waiting
	}

	if (base.state === "working" && base.mode === "agent") return base;

	// Otherwise a keystroke acknowledges: clear Error, dismiss Ready/idle-able.
	return markIdle(clearError(base));
}

function reduceTick(s: StatusState, now: number): StatusState {
	// A Cancel check settles before anything else: live Subagents do not hold
	// it, because the cancel aborts them.
	const settled = settleCancelCheck(s, now);
	if (settled) return settled;
	// A Subagent no list vouches for is dropped after a long silence, in every
	// state: the count is on screen in Waiting and Error too (ADR-0022).
	const pruned = keepSubagents(
		s,
		(a) =>
			now - a.lastSeenAt <= SUBAGENT_SILENCE_MS ||
			(s.subagentLists !== "missing" &&
				(a.list === "new" || a.list === "listed")),
	);
	if (pruned !== s) return pruned;
	// While it runs, the check decides: the heuristic's 2 s backstop would
	// otherwise beat it and show a cancelled Agent as Ready.
	if (s.cancelCheckSince !== null) return s;
	if (s.state !== "working") return s;
	if (s.shellCommandRunning) return s;
	// The Agent's own title says it is still busy — silence proves nothing.
	if (s.titleHeld) return s;
	// Live Subagents hold Working and SUPPRESS the idle backstop — background
	// Subagents produce no pane output, so quietness proves nothing (ADR-0022).
	if (s.activeSubagents.length > 0) return s;
	const last = s.lastActivityAt ?? s.workingSince;
	if (last === null) return s;
	const threshold = s.hookDriven ? HOOK_IDLE_BACKSTOP_MS : IDLE_THRESHOLD_MS;
	if (now - last > threshold) {
		// Agent → Ready (finished, awaits acknowledgement); shell → Idle (no Ready
		// hop, ADR-0009).
		return { ...s, state: s.mode === "agent" ? "ready" : "idle" };
	}
	return s;
}

/** A **Title status** change (ADR-0047). The title is trusted over the byte
 *  heuristic (`hookDriven`) and, while busy, over the idle backstop
 *  (`titleHeld`). "none" only releases the hold: the title cannot say *how* the
 *  Turn ended, so the turn-finished hook (Ready) or `titleTurnEnded` (Idle)
 *  decides. Agent mode only — a shell's title means nothing here. */
function reduceTitle(
	s: StatusState,
	status: TitleStatus,
	now: number,
): StatusState {
	if (s.mode !== "agent") return s;
	if (status === "none") return s.titleHeld ? { ...s, titleHeld: false } : s;
	// A busy title is the Agent speaking, like a hook: it ends a Cancel check.
	s = s.cancelCheckSince === null ? s : { ...s, cancelCheckSince: null };
	if (status === "waiting") {
		return {
			...s,
			state: "waiting",
			hookDriven: true,
			titleHeld: true,
			preErrorState: null,
		};
	}
	if (s.state === "working") {
		return { ...s, hookDriven: true, titleHeld: true, lastActivityAt: now };
	}
	return {
		...s,
		state: "working",
		hookDriven: true,
		titleHeld: true,
		workingSince: now,
		lastActivityAt: now,
		stopHeldForSubagents: false,
		preErrorState: null,
	};
}

/** The pure status reducer. */
export function statusReducer(
	s: StatusState,
	e: StatusEvent,
	config: StatusConfig = DEFAULT_STATUS_CONFIG,
): StatusState {
	const after = reduceEvent(s, e, config);
	// A **Cancel check** lives only on a busy Agent: whatever moved the pane
	// elsewhere (an exit, leaving agent mode, an acknowledgement) ended it.
	if (
		after.cancelCheckSince !== null &&
		(after.mode !== "agent" ||
			(after.state !== "working" && after.state !== "waiting"))
	) {
		return { ...after, cancelCheckSince: null };
	}
	return after;
}

function reduceEvent(
	s: StatusState,
	e: StatusEvent,
	config: StatusConfig,
): StatusState {
	switch (e.kind) {
		case "hook":
			return applyHook(s, e.transition, e.now, e.startsTurn);
		case "title":
			return reduceTitle(s, e.status, e.now);
		case "titleTurnEnded":
			// Only a Turn still showing busy ends here — a turn-finished hook
			// that beat the grace window already moved the pane to Ready.
			return s.mode === "agent" &&
				(s.state === "working" || s.state === "waiting")
				? applyHook(s, "idle", e.now)
				: s;
		case "agentDetected":
			return s.mode === "agent"
				? s
				: { ...s, mode: "agent", shellCommandRunning: false };
		case "agentExited":
			return s.mode === "shell"
				? s
				: {
						...s,
						mode: "shell",
						hookDriven: false,
						activeSubagents: NO_SUBAGENTS,
						subagentLists: "unseen",
						stopHeldForSubagents: false,
						titleHeld: false,
					};
		case "shellCommandStarted":
			if (s.mode === "agent") return s;
			return recordActivity({ ...s, shellCommandRunning: true }, e.now);
		case "shellCommandEnded": {
			if (s.mode === "agent") return s;
			const next: StatusState = { ...s, shellCommandRunning: false };
			return classifyShellExit(e.exit) === "error"
				? recordError(next)
				: recordExitSuccess(next);
		}
		case "output":
			return reduceOutput(s, e.bytes, e.now, config);
		case "keystroke":
			return reduceKeystroke(s, e.key, e.now);
		case "subagentStarted":
			return subagentStarted(s, e.agentId, e.now, e.listed === true);
		case "subagentStopped":
			return subagentStopped(s, e.agentId);
		case "subagentsListed":
			return subagentsListed(
				s,
				e.agentIds,
				e.now,
				e.adds === true,
				e.partial === true,
			);
		case "subagentListMissing":
			return s.subagentLists === "unseen"
				? { ...s, subagentLists: "missing" }
				: s;
		case "subagentSeen":
			return subagentSeen(s, e.agentId, e.now, e.failing === true);
		case "subagentFailed":
			return subagentFailed(s);
		case "subagentsForgotten":
			return keepSubagents(s, () => false);
		case "ptyExited": {
			// The process died — any Subagent bookkeeping died with it (ADR-0022).
			const cleared: StatusState = {
				...s,
				activeSubagents: NO_SUBAGENTS,
				subagentLists: "unseen",
				stopHeldForSubagents: false,
				titleHeld: false,
			};
			return classifyShellExit(e.code) === "error"
				? recordError(cleared)
				: recordExitSuccess(cleared);
		}
		case "tick":
			return reduceTick(s, e.now);
		case "focus":
			return markIdle(s);
		case "click":
			// No clearWaiting: a click is not an answer. Dismissing Waiting here
			// left a hook-driven pane Idle for the rest of the Turn once the user
			// answered — Enter only lifts Waiting, and nothing else lifts Idle.
			// markIdle already holds a Waiting agent.
			return markIdle(clearError(s));
		case "recordOutput":
			return recordActivity(s, e.now);
		case "recordError":
			return recordError(s);
		case "recordExitSuccess":
			return recordExitSuccess(s);
		case "clearError":
			return clearError(s);
		case "clearWaiting":
			return clearWaiting(s);
		case "clearActive":
			return clearActive(s);
	}
}

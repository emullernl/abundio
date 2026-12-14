import { hasTitleStatus } from "./agentTitleMap";
import type { SubagentEvent } from "./statusReducer";

// Maps an Agent's lifecycle hook event to a status-indicator transition.
//
// Hooks are authoritative ground truth for Agent status — see
// docs/plans/agent-hooks-status-integration.md. "sessionReset" is every
// Agent's **Session end** hook (GLOSSARY.md): the *session* ended, which is NOT
// the process exiting. Claude Code and Copilot both fire it on `/clear`, which
// starts a new session in the same process, and Copilot reports
// `reason: "user_exit"` for `/clear` and `/exit` alike, so the payload cannot
// tell them apart. It finalizes the open Turn and must never drop agent mode:
// doing so took the Agent icon out of the title bar, flipped the status icon to
// shell, and unmounted the pane's Action bar, all while the Agent sat there
// waiting for input. Leaving agent mode belongs to the Agent process exiting
// alone, as the directly-spawned shell reports it (`command_end`, or the
// child-process poll) — see applyAgentExit. Known gap: an Agent run from a
// nested shell (`nix develop`, `poetry shell`, a typed `bash`) stays in agent
// mode until that inner shell exits, since only its exit is reported.
// "idle" means the user cancelled the turn
// (Kimi's Interrupt) — the pane goes straight to Idle, NOT Ready: the user
// just acted in the pane, so there is nothing unacknowledged, and an
// interrupt is not a clean finish (see GLOSSARY.md's Ready definition).
// "resume" means "the agent is provably not blocked" (a tool is executing):
// it lifts Waiting → Working and is otherwise a strict no-op — unlike
// "active" it never resets the working window or drops a Subagent-held Stop,
// so it is safe for per-tool-call events. "attach" means "hooks are live in
// this PTY": it marks the PTY hook-driven (silencing the byte heuristic)
// without driving any state transition — for events that fire before any
// work starts, like Grok's SessionStart. The other values are
// PtyActivityState transitions.

// "error" vs "errorMidTurn" (ADR-0026): "error" is a **Turn failure** — the
// Turn ended in failure, so acknowledging the red icon lands on Idle and drops
// any live Subagents. "errorMidTurn" is a **Mid-turn failure** — an operation
// inside the Turn failed while the Agent kept generating, so acknowledging it
// returns the pane to Working/Waiting and the Turn still ends Ready if it
// completes. Same red icon; the difference is what clearing it means.
export type HookTransition =
	| "active"
	| "waiting"
	| "ready"
	| "idle"
	| "error"
	| "errorMidTurn"
	| "resume"
	| "attach"
	| "sessionReset";

// Per-agent (event name → transition). Event names match each Agent's own
// hook system; see the per-agent mapping table in the plan.
const HOOK_EVENT_MAP: Record<string, Record<string, HookTransition>> = {
	claude: {
		UserPromptSubmit: "active",
		PermissionRequest: "waiting",
		Stop: "ready",
		StopFailure: "error",
		SessionEnd: "sessionReset",
	},
	copilot: {
		userPromptSubmitted: "active",
		// Copilot's genuine permission-block signal. Its `notification` hook is
		// provisioned with `matcher: "permission_prompt"` (see agent_hooks.rs),
		// so the only `notification` events that reach us are real prompts —
		// map them straight to "waiting". This replaces the old
		// `permissionRequest` + 1500ms debounce, which fired for every
		// permission-gated tool even on autopilot. The Waiting dot is held
		// against the prompt's own render output by a recordOutput guard in
		// ptyActivityStore, and cleared by the user's keystroke in
		// terminalManager — ESC starts a Cancel check (ADR-0069); Enter/0-9
		// answers and goes straight to active (applyHookEvent), not via idle —
		// or by agentStop. See ADR-0015.
		notification: "waiting",
		// No default `preToolUse` mapping: it's provisioned ONLY for
		// exit_plan_mode/ask_user (matcher-scoped), and the COPILOT_WAITING_TOOLS
		// branch in mapHookEvent turns those into "waiting". preToolUse never
		// fires for other tools, and would map to null here if it did.
		agentStop: "ready",
		// Turn-continuing: Copilot reports the failure and keeps generating, and
		// an `agentStop` always follows to end the Turn. Mapping this to a plain
		// "error" left the pane Idle for the rest of the turn once the user
		// acknowledged the red icon — hook-driven PTYs have no output-driven way
		// back to Working. See ADR-0026.
		errorOccurred: "errorMidTurn",
		sessionEnd: "sessionReset",
	},
	gemini: {
		BeforeAgent: "active",
		AfterAgent: "ready",
		Notification: "waiting",
		SessionEnd: "sessionReset",
	},
	codex: {
		UserPromptSubmit: "active",
		PermissionRequest: "waiting",
		Stop: "ready",
	},
	opencode: {
		// OpenCode 1.x. Every name here must exist in the 1.x SDK's Event union
		// — agentHookMap.test.ts guards it, after four made-up names
		// (message.part.delta, permission.asked, question.*) went unnoticed for
		// months. Keys with a ":" are compound keys built by openCodeEventKey
		// from a payload discriminator; see docs/plans/opencode-event-vocabulary.md.
		// A turn start is session status turning busy, once per turn rather than
		// once per streamed token.
		"session.status:busy": "active",
		// A retry between attempts: never blocked on the user.
		"session.status:retry": "resume",
		// `Permission` has no status field: the event IS "a permission was asked".
		"permission.updated": "waiting",
		"permission.replied": "active",
		"session.idle": "ready",
		// A user cancel is not a failure (same rationale as Kimi's Interrupt).
		"session.error:MessageAbortedError": "idle",
		"session.error": "error",
		"session.deleted": "sessionReset",
	},
};

HOOK_EVENT_MAP.kimi = {
	// Kimi Code uses Claude's hook vocabulary (Moonshot docs, hooks Beta) plus
	// two events Claude lacks, both provisioned (see agent_hooks.rs):
	// PermissionResult — the permission prompt was answered, the turn resumes —
	// and Interrupt — the user cancelled the turn, the authoritative cancel
	// signal (a Cancel check is only the fallback, ADR-0069).
	// PermissionResult likely fires on deny as well as grant (its payload isn't
	// split by outcome in the docs): on a deny the pane may read Working for a
	// beat before the ensuing Stop/StopFailure corrects it — accepted as
	// self-correcting. Confirm on the first live turn (hook-server log).
	UserPromptSubmit: "active",
	PermissionRequest: "waiting",
	PermissionResult: "active",
	Stop: "ready",
	StopFailure: "error",
	Interrupt: "idle",
	SessionEnd: "sessionReset",
};

HOOK_EVENT_MAP.grok = {
	// Grok Build (xAI) reimplements Claude's hook schema (it can even load
	// .claude/settings.json), but Abundio provisions a standalone file in
	// ~/.grok/hooks/ — see GROK_EVENTS in agent_hooks.rs. Grok has no
	// PermissionRequest event; its Notification hook is provisioned
	// matcher-scoped to the two first-party blocking notification types
	// (permission_prompt | elicitation_dialog), so — like Copilot — only
	// genuine prompts reach the "waiting" mapping. Grok has NO
	// permission-granted event (unlike Kimi's PermissionResult). Crucially,
	// PreToolUse fires BEFORE the permission gate, not after it (verified
	// against grok-build tool_calls.rs: the PreToolUse dispatch precedes
	// `permissions.request_with_edit_path_context`), so within one tool call
	// the order is always PreToolUse → permission_prompt Notification —
	// PreToolUse can only heal the PREVIOUS tool's stale Waiting, never its
	// own. In `auto` (LLM classifier) mode the prompt usually self-resolves
	// with no keystroke and nothing fires after approval, which left the pane
	// stuck Waiting for the rest of the tool run; the envelope's
	// `permissionMode` field discriminates this — see the grok Notification
	// branch in mapHookEvent. PermissionDenied fires
	// AFTER a deny: the user (or policy) just acted and the turn continues,
	// so it resumes "active"; Stop/StopFailure corrects if the turn ends
	// instead. Stop is reason-branched in mapHookEvent (end_turn → ready,
	// cancelled → idle, error → error) because Grok fires a single Stop for
	// completed, cancelled, AND errored turns — and on errors it fires AFTER
	// StopFailure, so an unconditional "ready" would overwrite the Error
	// icon. Verified against github.com/xai-org/grok-build
	// (acp_session_impl/turn.rs).
	// SessionStart maps to "attach" (mark hook-driven, no state change):
	// Grok's welcome screen plays an animated logo that emits 8-10KB redraw
	// bursts every few seconds, which the byte heuristic reads as Working —
	// but no hook fires before the first prompt, so the heuristic stays live
	// exactly there. SessionStart lands ~100ms after launch (verified against
	// the 0.2.111 binary with a logging hook probe), flipping the PTY to
	// hook-driven before the first burst (~2s in).
	SessionStart: "attach",
	UserPromptSubmit: "active",
	Notification: "waiting",
	PreToolUse: "resume",
	PermissionDenied: "active",
	Stop: "ready",
	StopFailure: "error",
	SessionEnd: "sessionReset",
};

// Qwen Code forked from Gemini CLI but has since adopted Claude-style hooks
// (verified against qwen 0.15.6: PascalCase UserPromptSubmit/Stop/StopFailure/
// SessionEnd etc., zero BeforeAgent/AfterAgent) — see
// docs/plans/subagent-aware-status.md.
HOOK_EVENT_MAP.qwen = HOOK_EVENT_MAP.claude;

// Mistral Vibe 3 announces its state on the terminal itself (a **Program
// status**, OSC 7501, read only in Rust: ADR-0090), and then this table does
// not count. It is for a Vibe that does not: Working and Waiting come from its
// terminal title (a **Title status**, agentTitleMap.ts), and `post_agent` says
// the Turn *finished*, which the title cannot tell apart from a cancel or
// failure. It is dropped until the pane has shown a Title status, so a Vibe
// with tab status off stays on the byte heuristic. See ADR-0047. Its session
// hooks (3.1.1 and later) are `vibeSessionStep`'s.
HOOK_EVENT_MAP.vibe = {
	post_agent: "ready",
};

// Antigravity CLI (`agy`): an `abundio` entry in `~/.gemini/config/hooks.json`
// (agent_hooks.rs). Events are routed by `agyEventKey`:
// - `PreInvocation` fires before every model call of a Turn, numbered by
//   `invocationNum` from 0 in each Turn. Only the first starts the Turn; the
//   rest (`PreInvocation:next`) only lift a stale Waiting.
// - `PreToolUse` / `PostToolUse` are provisioned matcher-scoped to
//   `ask_question` alone, so they are the question opening and being answered.
// - `Stop` carries `terminationReason`: `ERROR` is a Turn failure, a user
//   cancel goes to Idle, and every other reason (the `MAX_*` limits included)
//   handed control back: Ready.
// No hook fires while an approval prompt waits; that Waiting is a **Screen
// status** read in Rust (screen_status.rs, ADR-0070). There is no Session end
// hook: leaving agent mode comes from the process exiting.
HOOK_EVENT_MAP.agy = {
	SessionStart: "attach",
	PreInvocation: "active",
	"PreInvocation:next": "resume",
	PreToolUse: "waiting",
	PostToolUse: "active",
	Stop: "ready",
	"Stop:ERROR": "error",
	"Stop:USER_CANCELED": "idle",
};

/** Antigravity's routing key: `PreInvocation:next` after a Turn's first model
 *  call, `Stop:<terminationReason>` for a Stop that says why. */
export function agyEventKey(eventName: string, payload: unknown): string {
	const p = payload as Record<string, unknown> | undefined;
	if (eventName === "PreInvocation") {
		const n = p?.invocationNum;
		return typeof n === "number" && n > 0 ? "PreInvocation:next" : eventName;
	}
	if (eventName === "Stop") {
		const reason = hookPayloadString(payload, "terminationReason");
		return reason ? `Stop:${reason}` : eventName;
	}
	return eventName;
}

// Copilot tools whose preToolUse IS the act of blocking on the user: running
// the tool presents a plan / question and waits for an answer. Copilot emits no
// `notification` for these (and no permissionRequest) — preToolUse is the only
// signal — so the tool name is the discriminator. preToolUse is provisioned
// matcher-scoped to exactly these tools (see agent_hooks.rs), so it doesn't
// fire for any other tool.
const COPILOT_WAITING_TOOLS = new Set(["exit_plan_mode", "ask_user"]);

// Grok permission_prompt messages that fire at the moment a modal dialog is
// actually shown — the exit_plan_mode approval ("Plan approval requested",
// tool_calls.rs request_plan_approval) and the diff-review UI ("Diff review
// requested", hook_dispatch.rs notification_hook_for_update). These always
// block on the user, in every permission mode — unlike the gate-entry
// "Tool permission requested", which fires BEFORE the permission resolves
// and frequently self-resolves (Read/Grep/WebSearch are unconditionally
// auto-allowed as SAFE_COMMAND in permission/manager.rs). The strings are
// stable literals in grok-build source.
const GROK_BLOCKING_PROMPT_MESSAGES = new Set([
	"Plan approval requested",
	"Diff review requested",
]);

/**
 * Resolve an Agent hook event to a status transition, or `null` when the
 * event is not one we drive status from.
 *
 * `toolName` (from the hook payload, when present) lets a specific tool
 * override the event's default transition — see the exit_plan_mode case.
 * `stopReason` (Grok's `Stop.reason` payload field) lets a turn-end event
 * distinguish how the turn ended — see the grok case.
 * `permissionMode` (Grok's envelope field: `default` | `auto` | `plan` |
 * `bypassPermissions`), `notificationType` (Grok's Notification payload
 * field), and `message` (the Notification's human-readable text — the only
 * field that separates Grok's dialog-on-screen prompts from its gate-entry
 * prompts) let a permission_prompt that will self-resolve map to "resume"
 * instead of "waiting" — see the grok Notification case.
 */
export function mapHookEvent(
	agentId: string,
	eventName: string,
	toolName?: string,
	stopReason?: string,
	permissionMode?: string,
	notificationType?: string,
	message?: string,
): HookTransition | null {
	// Grok's single Stop event covers completed, cancelled, and errored turns,
	// discriminated by `reason`. A user-cancel goes straight to Idle, not Ready
	// (GLOSSARY.md: Ready = clean finish; same rationale as Kimi's Interrupt).
	// An errored turn must NOT map to "ready": Grok fires Stop AFTER
	// StopFailure on errors, and "ready" would overwrite the Error icon.
	// Unknown/missing reasons fall through to the map's default ("ready").
	// Grok fires the gate-entry permission_prompt notification BEFORE the
	// permission resolves, and nothing fires after an approval. Which of
	// them self-resolve depends on the mode and the tool:
	// - `auto` (LLM classifier) / `bypassPermissions`: (almost) all prompts
	//   self-resolve without a keystroke, so "waiting" would stick for the
	//   whole tool run (the next PreToolUse fires before the NEXT prompt's
	//   notification, so the pane read Waiting for essentially the entire
	//   turn). Suppress every gate-entry prompt.
	// - `plan`: Read/Grep/WebSearch are unconditionally auto-allowed
	//   (SAFE_COMMAND, permission/manager.rs) and dominate planning turns,
	//   which left panes falsely Waiting for most of a planning turn.
	//   Suppress gate-entry prompts here too — but only when `message`
	//   confirms gate entry, so older Grok binaries without the field keep
	//   the conservative "waiting".
	// - dialog-on-screen prompts (plan approval, diff review — see
	//   GROK_BLOCKING_PROMPT_MESSAGES) always block: "waiting" in EVERY
	//   mode, including auto/bypass where they were previously suppressed.
	// "resume" is a strict no-op unless Waiting, which also heals a stale
	// Waiting left by a mid-prompt Ctrl+O mode toggle.
	// Known trade-off: a genuine tool prompt in auto or plan mode (a
	// classifier escalation, an ungrated bash/MCP call) shares the
	// "Tool permission requested" message with the self-resolving case, so
	// it shows Working, not Waiting; the 30s hook-idle backstop flips it to
	// Ready as the attention signal. elicitation_dialog genuinely blocks
	// regardless of mode and keeps the "waiting" mapping.
	if (
		agentId === "grok" &&
		eventName === "Notification" &&
		notificationType === "permission_prompt" &&
		!(message !== undefined && GROK_BLOCKING_PROMPT_MESSAGES.has(message))
	) {
		if (permissionMode === "auto" || permissionMode === "bypassPermissions") {
			return "resume";
		}
		if (permissionMode === "plan" && message === "Tool permission requested") {
			return "resume";
		}
	}
	if (agentId === "grok" && eventName === "Stop") {
		if (stopReason === "cancelled") return "idle";
		if (stopReason === "error") return "error";
		return "ready";
	}
	// Copilot's preToolUse is provisioned only for the two tools whose execution
	// IS a prompt blocking on the user (exit_plan_mode's plan review, ask_user's
	// multiple-choice question) — those go to "waiting" until the user answers
	// (a keystroke then clears it). There is no default preToolUse mapping.
	if (
		agentId === "copilot" &&
		eventName === "preToolUse" &&
		toolName !== undefined &&
		COPILOT_WAITING_TOOLS.has(toolName)
	) {
		return "waiting";
	}
	const table = HOOK_EVENT_MAP[agentId];
	// A compound key (`session.error:APIError`) with no entry of its own falls
	// back to its base event.
	const colon = eventName.indexOf(":");
	return (
		table?.[eventName] ??
		(colon > 0 ? table?.[eventName.slice(0, colon)] : undefined) ??
		null
	);
}

/** The event names `mapHookEvent` has an entry for, for one Agent. */
export function mappedHookEventNames(agentId: string): string[] {
	return Object.keys(HOOK_EVENT_MAP[agentId] ?? {});
}

/**
 * OpenCode 1.x: keep a cancelled turn on Idle. After an abort, 1.x's prompt
 * loop resets the session in its cleanup, so `session.idle` (→ Ready) can
 * arrive right after `session.error:MessageAbortedError` (→ Idle) and
 * overwrite it. `cancelled` is whether the PTY's last turn was cancelled;
 * the result says whether to drop this event, and the new flag. The flag
 * covers only the one `session.idle` that follows, and is cleared by the next
 * turn start.
 */
export function openCodeCancelGate(
	cancelled: boolean,
	eventKey: string,
): { skip: boolean; cancelled: boolean } {
	if (eventKey === "session.error:MessageAbortedError") {
		return { skip: false, cancelled: true };
	}
	if (eventKey === "session.idle" && cancelled) {
		return { skip: true, cancelled: false };
	}
	if (eventKey === "session.status:busy") {
		return { skip: false, cancelled: false };
	}
	return { skip: false, cancelled };
}

/**
 * OpenCode 1.x: fold the payload discriminator into the event name, so the
 * table stays a plain string map. `session.status` becomes
 * `session.status:<status.type>`, and `session.error` becomes
 * `session.error:<error.name>` (note `APIError`'s literal name is
 * `"APIError"`, not the TypeScript type name). Other events pass through.
 * Must run AFTER `subagentRoute`, which keys on the raw names.
 */
export function openCodeEventKey(eventName: string, payload: unknown): string {
	const p = payload as Record<string, unknown> | undefined;
	if (eventName === "session.status") {
		const type = str((p?.status as Record<string, unknown> | undefined)?.type);
		return type ? `${eventName}:${type}` : eventName;
	}
	if (eventName === "session.error") {
		const name = str((p?.error as Record<string, unknown> | undefined)?.name);
		return name ? `${eventName}:${name}` : eventName;
	}
	return eventName;
}

/** The hook events that mean **a new Turn may begin**, per Agent.
 *
 *  Deliberately NOT "every event that maps to Working". Several mid-Turn events
 *  resolve to Working because the pane really is working again — the permission
 *  replies (`PermissionResult` on kimi, `PermissionDenied` on grok,
 *  `permission.replied` on opencode). None of them starts a
 *  Turn, and counting them as turn boundaries lets the tracker open a Turn timed
 *  from a permission answer whenever the previous one is already closed — the
 *  same "attributed to the wrong event" fabrication Rule A exists to prevent,
 *  with a hook standing in for the mouse (ADR-0027).
 *
 *  **OpenCode 1.x has no prompt-submitted hook.** Its turn start is session
 *  status turning busy (`session.status:busy`, a compound key — see
 *  `openCodeEventKey`), so a Turn start is observed from status rather than
 *  from the prompt. OpenCode 2.x reports its own turn start
 *  (`session.execution.started`) and is handled by `mapOpenCodeV2Event`. */
const TURN_START_EVENTS: Record<string, ReadonlySet<string>> = {
	claude: new Set(["UserPromptSubmit"]),
	qwen: new Set(["UserPromptSubmit"]),
	kimi: new Set(["UserPromptSubmit"]),
	codex: new Set(["UserPromptSubmit"]),
	grok: new Set(["UserPromptSubmit"]),
	copilot: new Set(["userPromptSubmitted"]),
	gemini: new Set(["BeforeAgent"]),
	opencode: new Set(["session.status:busy"]),
	agy: new Set(["PreInvocation"]),
};

/** Whether this hook event may open a **Turn**. See `TURN_START_EVENTS`. */
export function isTurnStartEvent(agentId: string, eventName: string): boolean {
	return TURN_START_EVENTS[agentId]?.has(eventName) ?? false;
}

// ── Subagent events (ADR-0022) ──
//
// These deliberately have NO entry in HOOK_EVENT_MAP: they say something about a
// Subagent, not a status transition, and become `subagent…` reducer events.

/** What a hook means for the pane's Subagents. With `pass`, the hook goes on to
 *  the pane's own rules after these steps; without, the steps are all of it. */
interface SubagentRoute {
	steps: HookStep[];
	pass?: boolean;
}

/** A Subagent's own hook that must not drive the pane. */
const NOT_THE_PANES: SubagentRoute = { steps: [] };

function str(v: unknown): string | undefined {
	return typeof v === "string" && v.length > 0 ? v : undefined;
}

/** States in an Agent's own list that mean the work is over. Any other counts
 *  as still to do: Claude Code lists work that is yet to start as well. */
const ENDED = new Set([
	"completed",
	"failed",
	"cancelled",
	"canceled",
	"killed",
	"stopped",
	"paused",
]);

/** Entries in such a list that never run Subagents themselves. */
const RUNS_NO_SUBAGENTS = new Set(["shell", "monitor"]);

/** What an Agent's own list says: the ids of the Subagents it runs, and whether
 *  it may leave some out, because other work in it can run Subagents that the
 *  list does not name (a workflow). Undefined when there is no list or it cannot
 *  be read: that is unknown, never "none". */
function listedSubagents(
	list: unknown,
): { agentIds: string[]; partial?: true } | undefined {
	if (!Array.isArray(list)) return undefined;
	const agentIds: string[] = [];
	let partial = false;
	for (const entry of list) {
		const e = entry as Record<string, unknown> | null;
		const id = str(e?.id);
		if (!id) return undefined;
		if (ENDED.has(str(e?.status) ?? "")) continue;
		const type = str(e?.type) ?? "subagent";
		if (type === "subagent") agentIds.push(id);
		else if (!RUNS_NO_SUBAGENTS.has(type)) partial = true;
	}
	return partial ? { agentIds, partial } : { agentIds };
}

const seen = (agentId: string, failing = false): SubagentRoute => ({
	steps: [{ kind: "subagentSeen", agentId, failing }],
});

/** Claude Code, Qwen Code and Grok Build: every `Stop` carries the Agent's list
 *  of background work, and Claude Code's and Qwen Code's `SubagentStop` too. */
function listingAgentRoute(
	eventName: string,
	p: Record<string, unknown> | undefined,
): SubagentRoute | null {
	const id = str(p?.agent_id) ?? str(p?.agentId) ?? str(p?.subagentId);
	const listed = listedSubagents(p?.background_tasks ?? p?.backgroundTasks);
	switch (eventName) {
		case "SubagentStart":
			return id
				? { steps: [{ kind: "subagentStarted", agentId: id, listed: true }] }
				: null;
		case "SubagentStop": {
			// The list still holds the one that is stopping. It only removes: a
			// Subagent that finished a moment ago must not come back.
			const steps: HookStep[] = [];
			if (id) steps.push({ kind: "subagentStopped", agentId: id });
			if (listed) {
				const agentIds = listed.agentIds.filter((other) => other !== id);
				steps.push({ kind: "subagentsListed", agentIds, adds: false });
			}
			return steps.length > 0 ? { steps } : null;
		}
		case "Stop":
			if (listed) {
				return {
					steps: [{ kind: "subagentsListed", ...listed, adds: true }],
					pass: true,
				};
			}
			// Grok Build's last Stop, as the session shuts down, never has one.
			if (str(p?.reason) === "shutdown") return null;
			return { steps: [{ kind: "subagentListMissing" }], pass: true };
		default:
			return null;
	}
}

/** Copilot tells its main Agent in a prompt that a background Subagent failed,
 *  by a name the Subagent's own hooks do not carry. */
const COPILOT_FAILED_NOTICE =
	/^<system_notification>\s*Agent "[^\n]*" \([^\n]*\) has failed\./;

/** Kimi Code's tools that start Subagents; its tool hooks are scoped to them. */
const KIMI_SUBAGENT_TOOLS = new Set(["Agent", "AgentSwarm"]);

/** Kimi Code's main Agent and each Subagent keep a transcript of their own; only
 *  some hooks name it. */
const KIMI_TRANSCRIPT = /[\\/]agents[\\/]([^\\/]+)[\\/][^\\/]+$/;

/**
 * What a hook says about the pane's Subagents, or `null` when that is nothing
 * (fall through to `mapHookEvent`). `payload` is the parsed hook JSON (undefined
 * when unparseable).
 *
 * A Subagent's own hooks reach the pane too, under the names of the main
 * Agent's. They never drive the pane, or a child finishing would flip it Ready
 * mid-Turn: at most they are a sign of life. The exception is a permission
 * request, which blocks on the user whoever asks it, and what lifts it. Each
 * Agent marks them differently (all recorded live in December 2026, except
 * OpenCode 1.x):
 *
 * - claude / qwen: `listingAgentRoute`; no child hook reaches these events.
 * - grok: `subagentType` with no id. Its `SubagentStart`/`Stop` say `subagentId`.
 * - codex: `agent_id`. A closed Subagent sends nothing; the main Agent's
 *   `close_agent` tool call names it.
 * - copilot: `agentId`; before that existed, start and stop had only the name.
 * - kimi: `SubagentStart`/`Stop` have no id, so the calls of the `Agent` tool are
 *   followed instead, each with its `tool_call_id`.
 * - vibe, agy, lumo: no Subagent start or stop exists, so they are not tracked.
 * - opencode (1.x): child sessions. `session.created`/`updated` with a
 *   `parentID` is a start; after that the id in the live set tells a child's
 *   events apart. It excludes known children rather than recognising the pane's
 *   own session, because a resumed session may never announce its own id.
 *   2.x events are classified by the plugin itself (`mapOpenCodeV2Event`).
 */
function subagentRoute(
	agentId: string,
	eventName: string,
	payload: unknown,
	state: HookRouteState,
): SubagentRoute | null {
	const p = payload as Record<string, unknown> | undefined;
	switch (agentId) {
		case "claude":
		case "qwen":
			return listingAgentRoute(eventName, p);
		case "grok": {
			const own = eventName === "SubagentStart" || eventName === "SubagentStop";
			if (own || !str(p?.subagentType)) return listingAgentRoute(eventName, p);
			switch (eventName) {
				case "Notification":
				case "PreToolUse":
					return null;
				case "PermissionDenied":
					return { steps: transitionSteps("resume", false) };
				case "SessionEnd": {
					// A failed Subagent sends no stop. Its session has its id.
					const agentId = str(p?.sessionId);
					return agentId
						? { steps: [{ kind: "subagentStopped", agentId }] }
						: NOT_THE_PANES;
				}
				default:
					return NOT_THE_PANES;
			}
		}
		case "codex": {
			const id = str(p?.agent_id);
			if (eventName === "SubagentStart")
				return id
					? { steps: [{ kind: "subagentStarted", agentId: id }] }
					: null;
			if (eventName === "SubagentStop")
				return id
					? { steps: [{ kind: "subagentStopped", agentId: id }] }
					: null;
			if (
				eventName === "PostToolUse" &&
				str(p?.tool_name)?.endsWith("close_agent")
			) {
				const input = p?.tool_input as Record<string, unknown> | undefined;
				const closed = str(input?.target);
				return closed
					? { steps: [{ kind: "subagentStopped", agentId: closed }] }
					: null;
			}
			if (!id || eventName === "PermissionRequest") return null;
			// More work for one that had stopped comes with no new start.
			return eventName === "UserPromptSubmit"
				? { steps: [{ kind: "subagentStarted", agentId: id }] }
				: seen(id);
		}
		case "copilot": {
			const id = str(p?.agentId);
			const named = id ?? str(p?.agentName);
			if (eventName === "subagentStart")
				return named
					? { steps: [{ kind: "subagentStarted", agentId: named }] }
					: null;
			if (eventName === "subagentStop")
				return named
					? { steps: [{ kind: "subagentStopped", agentId: named }] }
					: null;
			if (!id) {
				return eventName === "userPromptSubmitted" &&
					COPILOT_FAILED_NOTICE.test(str(p?.prompt) ?? "")
					? { steps: [{ kind: "subagentFailed" }], pass: true }
					: null;
			}
			if (
				eventName === "notification" ||
				(eventName === "preToolUse" &&
					COPILOT_WAITING_TOOLS.has(str(p?.toolName) ?? ""))
			)
				return null;
			// As for Codex.
			return eventName === "userPromptSubmitted"
				? { steps: [{ kind: "subagentStarted", agentId: id }] }
				: seen(id, eventName === "errorOccurred");
		}
		case "kimi": {
			const call = KIMI_SUBAGENT_TOOLS.has(str(p?.tool_name) ?? "")
				? str(p?.tool_call_id)
				: undefined;
			if (eventName === "PreToolUse")
				return call
					? { steps: [{ kind: "subagentStarted", agentId: call }] }
					: null;
			if (eventName === "PostToolUse" || eventName === "PostToolUseFailure")
				return call
					? { steps: [{ kind: "subagentStopped", agentId: call }] }
					: null;
			const whose = KIMI_TRANSCRIPT.exec(str(p?.transcript_path) ?? "")?.[1];
			if (eventName === "Stop" && whose && whose !== "main")
				return NOT_THE_PANES;
			// These never say whose they are. While Subagents run, staying busy is
			// the smaller mistake; a user's Esc still settles as a Cancel check.
			if (
				(eventName === "StopFailure" || eventName === "Interrupt") &&
				state.subagentsRunning
			)
				return NOT_THE_PANES;
			return null;
		}
		case "vibe":
			// Vibe's Subagents are child sessions that inherit the parent's hooks,
			// so a child finishing fires `post_agent` too. ADR-0047.
			return str(p?.parent_session_id) ? NOT_THE_PANES : null;
		case "agy": {
			// A Subagent runs in a conversation of its own under the pane's.
			const own = str(p?.conversationId);
			const root = str(p?.rootConversationId);
			return own && root && own !== root ? NOT_THE_PANES : null;
		}
		case "opencode": {
			const info = p?.info as Record<string, unknown> | undefined;
			if (eventName === "session.created" || eventName === "session.updated") {
				const id = str(info?.id);
				return id && str(info?.parentID)
					? { steps: [{ kind: "subagentStarted", agentId: id }] }
					: null;
			}
			const id = str(p?.sessionID) ?? str(info?.id);
			if (!id || !state.hasSubagent(id)) return null;
			if (
				eventName === "session.idle" ||
				eventName === "session.error" ||
				eventName === "session.deleted"
			)
				return { steps: [{ kind: "subagentStopped", agentId: id }] };
			// A child's permission request is the pane's "waiting" (same rule as
			// 2.x). Its reply only resumes: "active" would restart the Working
			// window.
			if (eventName === "permission.updated") return null;
			if (eventName === "permission.replied")
				return { steps: transitionSteps("resume", false) };
			return seen(id);
		}
		default:
			return null;
	}
}

// ── OpenCode 2.x (ADR-0045, docs/plans/opencode-v2-status.md) ──
//
// 2.x hooks come from a TUI plugin that runs in the pane's own process. It has
// already dropped other panes' sessions and tags each event it forwards with
// `{ v: 2, scope: "self" | "child", sessionID }`. Event data is not forwarded.

/** Whether a hook payload came from the OpenCode 2.x TUI plugin. */
export function isOpenCodeV2Payload(payload: unknown): boolean {
	return (payload as { v?: unknown } | undefined)?.v === 2;
}

/** OpenCode 2.x events of the on-screen session. `session.idle` and
 *  `session.status` are deliberately absent: `session.execution.*` already
 *  reports how a turn ended, and neither fired in the live probe. */
const OPENCODE_V2_SELF: Record<string, HookTransition> = {
	"session.execution.started": "active",
	"permission.asked": "waiting",
	"form.created": "waiting",
	"permission.replied": "active",
	"form.replied": "active",
	"form.cancelled": "active",
	"session.execution.succeeded": "ready",
	"session.execution.failed": "error",
	"session.execution.interrupted": "idle",
	"session.retry.scheduled": "resume",
	"session.deleted": "sessionReset",
};

/** Every 2.x event name the table and the Subagent rules act on — the
 *  guard in agentHookMap.test.ts checks them against the 2.x SDK. */
export const OPENCODE_V2_EVENT_NAMES: readonly string[] =
	Object.keys(OPENCODE_V2_SELF);

/** The plugin's own event when the session on screen changes. */
export const OPENCODE_V2_SHOWN = "abundio.session.shown";

/** The plugin's own list of the on-screen session's running Subagents: sent when
 *  it changes, and once a minute while any run. */
export const OPENCODE_V2_SUBAGENTS = "abundio.subagents";

/**
 * The steps of an OpenCode 2.x hook, or `null` when it means nothing.
 *
 * A Subagent (`child`) opens and closes its hold on the Turn with its own
 * execution events; the plugin's list settles what those missed. Its permission
 * and question requests DO drive the pane to Waiting, because the user must
 * answer them either way; its answers only resume. Everything else from a child
 * is dropped.
 */
export function mapOpenCodeV2Event(
	eventName: string,
	payload: unknown,
): HookStep[] | null {
	const p = payload as Record<string, unknown> | undefined;
	if (eventName === OPENCODE_V2_SHOWN) {
		// A different session on screen: close out the old one, then pick up the
		// new one where it is: Working if it runs, Waiting if it (or one of its
		// Subagents) is already on a permission or question prompt.
		const running = p?.running === true;
		const steps: HookStep[] = [{ kind: "sessionEnd" }];
		if (running) steps.push(...transitionSteps("active", false));
		if (running && p?.waiting === true)
			steps.push(...transitionSteps("waiting", false));
		// In one message with the switch, or the switch could wipe it.
		const listed = listedSubagents(p?.subagents);
		if (listed) steps.push({ kind: "subagentsListed", ...listed, adds: true });
		return steps;
	}
	if (eventName === OPENCODE_V2_SUBAGENTS) {
		const listed = listedSubagents(p?.subagents);
		return listed ? [{ kind: "subagentsListed", ...listed, adds: true }] : null;
	}
	if (p?.scope === "self") {
		const transition = OPENCODE_V2_SELF[eventName];
		return transition
			? transitionSteps(transition, eventName === "session.execution.started")
			: null;
	}
	if (p?.scope !== "child") return null;
	const id = str(p.sessionID);
	if (!id) return null;
	switch (eventName) {
		case "session.execution.started":
			return [{ kind: "subagentStarted", agentId: id, listed: true }];
		case "session.execution.succeeded":
		case "session.execution.failed":
		case "session.execution.interrupted":
		case "session.deleted":
			return [{ kind: "subagentStopped", agentId: id }];
		case "permission.asked":
		case "form.created":
			return transitionSteps("waiting", false);
		case "permission.replied":
		case "form.replied":
		case "form.cancelled":
			return transitionSteps("resume", false);
		default:
			return null;
	}
}

// ── The whole route, one step after another ──

/** One step a hook event drives, in order (`routeHookEvent`). A transition
 *  and a Subagent step also prove an Agent runs in the pane (it is adopted);
 *  a Session end and a Subagent's sign of life, which can come late, never do. */
/** `sessionStart`: a session opened, so the Agent runs here (it is adopted)
 *  and its conversation is known; the status does not move. */
export type HookStep =
	| { kind: "sessionStart" }
	| { kind: "transition"; transition: HookTransition; turnStart: boolean }
	| SubagentEvent
	| { kind: "sessionEnd" };

/** What a pane knows that routing reads. */
export interface HookRouteState {
	/** The pane's live Subagents. */
	hasSubagent: (id: string) => boolean;
	/** Any Subagent is live. */
	subagentsRunning: boolean;
	/** The Agent's terminal title has shown a Title status (ADR-0047). */
	titleStatusSeen: boolean;
	/** OpenCode 1.x: the last turn was cancelled (`openCodeCancelGate`). */
	openCodeCancelled: boolean;
}

export interface HookRoute {
	steps: HookStep[];
	/** The new OpenCode 1.x cancel flag. */
	openCodeCancelled: boolean;
	/** Why nothing happens, when nothing does (for the debug log). */
	dropped?: string;
}

function hookPayloadString(payload: unknown, key: string): string | undefined {
	const v = (payload as Record<string, unknown> | undefined)?.[key];
	return typeof v === "string" ? v : undefined;
}

function transitionSteps(
	transition: HookTransition,
	turnStart: boolean,
): HookStep[] {
	return transition === "sessionReset"
		? [{ kind: "sessionEnd" }]
		: [{ kind: "transition", transition, turnStart }];
}

/**
 * Vibe's session hooks. Only a main session fires them, so a
 * `parent_session_id` here is the session a rewind came from, never a
 * Subagent's parent. Not "attach": with tab status off, Vibe has no status of
 * its own and the output heuristic must stay on. `/clear` (`reason: "clear"`)
 * ends nothing: the `session_start` after it brings the new session's id.
 */
function vibeSessionStep(
	eventName: string,
	payload: unknown,
): HookStep | undefined {
	if (eventName === "session_start") return { kind: "sessionStart" };
	if (
		eventName === "session_end" &&
		hookPayloadString(payload, "reason") === "exit"
	)
		return { kind: "sessionEnd" };
	return undefined;
}

/**
 * Lumo Code's hooks only tell which session the pane is in. Its status comes
 * from its **Progress status**, and what `turn_end` adds to that is decided
 * where both are heard (Rust's `hook_apply.rs`, ADR-0091).
 */
function lumoStep(eventName: string): HookStep | undefined {
	switch (eventName) {
		case "session_start":
		case "user_prompt":
		case "turn_end":
			return { kind: "sessionStart" };
		case "session_end":
			return { kind: "sessionEnd" };
		default:
			return undefined;
	}
}

/**
 * Every rule between an Agent's hook arriving and the pane's status, in the
 * order they apply: OpenCode 2.x, Vibe's session hooks, Lumo's hooks,
 * Subagents, a Title-status Agent's hooks before its title is live, OpenCode 1.x's compound keys and cancel gate,
 * then the per-Agent table. Pure: `status_store`'s Rust twin (`hook_route.rs`)
 * is held to it by `fixtures/hookRoute.json`.
 */
export function routeHookEvent(
	agentId: string,
	eventName: string,
	payload: unknown,
	state: HookRouteState,
): HookRoute {
	const keep = state.openCodeCancelled;
	if (agentId === "opencode" && isOpenCodeV2Payload(payload)) {
		const steps = mapOpenCodeV2Event(eventName, payload);
		return steps
			? { steps, openCodeCancelled: keep }
			: { steps: [], openCodeCancelled: keep, dropped: "unmapped" };
	}
	if (agentId === "vibe") {
		const step = vibeSessionStep(eventName, payload);
		if (step) return { steps: [step], openCodeCancelled: keep };
	}
	if (agentId === "lumo") {
		const step = lumoStep(eventName);
		return step
			? { steps: [step], openCodeCancelled: keep }
			: { steps: [], openCodeCancelled: keep, dropped: "unmapped" };
	}
	const subagent = subagentRoute(agentId, eventName, payload, state);
	if (subagent && !subagent.pass)
		return { steps: subagent.steps, openCodeCancelled: keep };
	if (hasTitleStatus(agentId) && !state.titleStatusSeen) {
		return { steps: [], openCodeCancelled: keep, dropped: "no_title_status" };
	}
	const eventKey =
		agentId === "opencode"
			? openCodeEventKey(eventName, payload)
			: agentId === "agy"
				? agyEventKey(eventName, payload)
				: eventName;
	const transition = mapHookEvent(
		agentId,
		eventKey,
		hookPayloadString(payload, "toolName"),
		hookPayloadString(payload, "reason"),
		hookPayloadString(payload, "permissionMode"),
		hookPayloadString(payload, "notificationType"),
		hookPayloadString(payload, "message"),
	);
	if (!transition)
		return { steps: [], openCodeCancelled: keep, dropped: "unmapped" };
	// What the Agent says of its Subagents comes before the end of its Turn in
	// the same message, or an emptied set would leave the pane held.
	const before = subagent?.steps ?? [];
	let cancelled = keep;
	if (agentId === "opencode") {
		const gate = openCodeCancelGate(keep, eventKey);
		cancelled = gate.cancelled;
		if (gate.skip)
			return {
				steps: [],
				openCodeCancelled: cancelled,
				dropped: "cancel_gate",
			};
	}
	return {
		steps: [
			...before,
			...transitionSteps(transition, isTurnStartEvent(agentId, eventKey)),
		],
		openCodeCancelled: cancelled,
	};
}

import { describe, expect, it } from "vitest";
// The Rust source that embeds the OpenCode 2.x TUI plugin.
import agentHooksRs from "../../../src-tauri/crates/abundio-core/src/agent_hooks.rs?raw";
import {
	type HookStep,
	isOpenCodeV2Payload,
	isTurnStartEvent,
	mapHookEvent,
	mapOpenCodeV2Event,
	mappedHookEventNames,
	OPENCODE_V2_EVENT_NAMES,
	OPENCODE_V2_SHOWN,
	OPENCODE_V2_SUBAGENTS,
	openCodeCancelGate,
	openCodeEventKey,
	routeHookEvent,
} from "../agentHookMap";
import {
	OPENCODE_V1_COMPOUND_SUFFIXES,
	OPENCODE_V1_EVENTS,
	OPENCODE_V2_EVENTS,
} from "./fixtures/opencodeEvents";
import recorded from "../../../src-tauri/crates/abundio-core/fixtures/subagent_hooks.json";

/** The steps of one hook, with these Subagents live. */
function steps(
	agent: string,
	event: string,
	payload: unknown,
	live: string[] = [],
): HookStep[] {
	return routeHookEvent(agent, event, payload, {
		hasSubagent: (id) => live.includes(id),
		subagentsRunning: live.length > 0,
		titleStatusSeen: true,
		openCodeCancelled: false,
	}).steps;
}

const go = (transition: string, turnStart = false) => ({
	kind: "transition",
	transition,
	turnStart,
});
const started = (agentId: string, listed?: true) => ({
	kind: "subagentStarted",
	agentId,
	...(listed ? { listed } : {}),
});
const stopped = (agentId: string) => ({ kind: "subagentStopped", agentId });
const seen = (agentId: string, failing = false) => ({
	kind: "subagentSeen",
	agentId,
	failing,
});
const listed = (agentIds: string[], adds: boolean, partial?: true) => ({
	kind: "subagentsListed",
	agentIds,
	adds,
	...(partial ? { partial } : {}),
});

describe("mapHookEvent", () => {
	it("maps Mistral Vibe's one hook to Ready (Working/Waiting come from its title)", () => {
		expect(mapHookEvent("vibe", "post_agent")).toBe("ready");
		expect(mapHookEvent("vibe", "pre_tool")).toBeNull();
		expect(isTurnStartEvent("vibe", "post_agent")).toBe(false);
	});

	it("maps Claude Code lifecycle events", () => {
		expect(mapHookEvent("claude", "UserPromptSubmit")).toBe("active");
		expect(mapHookEvent("claude", "PermissionRequest")).toBe("waiting");
		expect(mapHookEvent("claude", "Stop")).toBe("ready");
		expect(mapHookEvent("claude", "StopFailure")).toBe("error");
		expect(mapHookEvent("claude", "SessionEnd")).toBe("sessionReset");
	});

	it("maps every Agent's Session end to a session reset, never an exit", () => {
		// A Session end is not a process exit: Claude Code and Copilot both fire
		// it on `/clear`, which starts a new session in the SAME process. Mapping
		// it to an exit dropped the pane out of agent mode while the agent sat
		// there waiting for input. Leaving agent mode belongs to command_end.
		const sessionEnds = [
			["claude", "SessionEnd"],
			["copilot", "sessionEnd"],
			["gemini", "SessionEnd"],
			["qwen", "SessionEnd"],
			["kimi", "SessionEnd"],
			["grok", "SessionEnd"],
			["opencode", "session.deleted"],
		] as const;
		for (const [agent, event] of sessionEnds) {
			expect(mapHookEvent(agent, event)).toBe("sessionReset");
		}
	});

	it("ignores the Session end reason, which cannot tell /clear from /exit", () => {
		// Copilot reports `reason: "user_exit"` for `/clear` and `/exit` alike
		// (verified against copilot 1.0.88 with a logging hook), so no reason
		// may be read as "the process is gone".
		for (const reason of [
			"clear",
			"user_exit",
			"logout",
			"prompt_input_exit",
			"complete",
			"other",
			undefined,
		] as const) {
			expect(mapHookEvent("claude", "SessionEnd", undefined, reason)).toBe(
				"sessionReset",
			);
			expect(mapHookEvent("copilot", "sessionEnd", undefined, reason)).toBe(
				"sessionReset",
			);
		}
	});

	it("drives Copilot Waiting from the notification hook, not permissionRequest", () => {
		expect(mapHookEvent("copilot", "userPromptSubmitted")).toBe("active");
		// notification reaches us only as permission_prompt (matcher-scoped at
		// provisioning), so it maps straight to waiting. See ADR-0015.
		expect(mapHookEvent("copilot", "notification")).toBe("waiting");
		expect(mapHookEvent("copilot", "agentStop")).toBe("ready");
		expect(mapHookEvent("copilot", "errorOccurred")).toBe("errorMidTurn");
		expect(mapHookEvent("copilot", "sessionEnd")).toBe("sessionReset");
	});

	it("separates Turn failures from Mid-turn failures (ADR-0026)", () => {
		// Copilot is the only turn-continuing failure: it keeps generating and an
		// agentStop always follows, so acknowledging the red icon must return the
		// pane to what it was doing rather than claim it went Idle.
		expect(mapHookEvent("copilot", "errorOccurred")).toBe("errorMidTurn");

		// Everything else is turn-terminal and stays "error". StopFailure is the
		// failure counterpart of Stop — the two are mutually exclusive, so no Stop
		// follows it (ADR-0022: "a failed turn never resurrects").
		for (const agent of ["claude", "qwen", "kimi", "grok"]) {
			expect(mapHookEvent(agent, "StopFailure")).toBe("error");
		}
		// Grok fires Stop AFTER StopFailure on an errored turn; the reason-branch
		// keeps it an error rather than overwriting the icon with "ready".
		expect(mapHookEvent("grok", "Stop", undefined, "error")).toBe("error");
		// OpenCode's semantics are undocumented, so it keeps the conservative
		// turn-terminal mapping until verified.
		expect(mapHookEvent("opencode", "session.error")).toBe("error");
	});

	it("no longer maps Copilot's retired per-tool hooks", () => {
		// permissionRequest + the postToolUse/preToolUse-default dance (and the
		// copilotWaitingDebounce module) were removed with ADR-0015.
		expect(mapHookEvent("copilot", "permissionRequest")).toBeNull();
		expect(mapHookEvent("copilot", "postToolUse")).toBeNull();
		expect(mapHookEvent("copilot", "postToolUseFailure")).toBeNull();
		// preToolUse has no default mapping — only the two prompt-tools below.
		expect(mapHookEvent("copilot", "preToolUse")).toBeNull();
		expect(mapHookEvent("copilot", "preToolUse", "bash")).toBeNull();
	});

	it("keeps Copilot blocking tools (exit_plan_mode/ask_user) in waiting via preToolUse", () => {
		// These emit no notification; their preToolUse is provisioned
		// matcher-scoped and is the only signal, so it maps to waiting.
		expect(mapHookEvent("copilot", "preToolUse", "exit_plan_mode")).toBe(
			"waiting",
		);
		expect(mapHookEvent("copilot", "preToolUse", "ask_user")).toBe("waiting");
		// The override is Copilot-specific and event-specific.
		expect(mapHookEvent("claude", "preToolUse", "ask_user")).toBeNull();
	});

	it("maps Gemini events", () => {
		expect(mapHookEvent("gemini", "BeforeAgent")).toBe("active");
		expect(mapHookEvent("gemini", "AfterAgent")).toBe("ready");
		expect(mapHookEvent("gemini", "Notification")).toBe("waiting");
	});

	it("Qwen shares Claude's map, not Gemini's (qwen ≥0.15 speaks Claude-style hooks)", () => {
		expect(mapHookEvent("qwen", "UserPromptSubmit")).toBe("active");
		expect(mapHookEvent("qwen", "Stop")).toBe("ready");
		expect(mapHookEvent("qwen", "StopFailure")).toBe("error");
		expect(mapHookEvent("qwen", "SessionEnd")).toBe("sessionReset");
		expect(mapHookEvent("qwen", "BeforeAgent")).toBeNull();
		expect(mapHookEvent("qwen", "AfterAgent")).toBeNull();
	});

	it("maps Kimi Code events (Claude vocabulary plus PermissionResult/Interrupt)", () => {
		expect(mapHookEvent("kimi", "UserPromptSubmit")).toBe("active");
		expect(mapHookEvent("kimi", "PermissionRequest")).toBe("waiting");
		// Kimi (unlike Claude) emits an explicit "prompt answered" resume.
		expect(mapHookEvent("kimi", "PermissionResult")).toBe("active");
		expect(mapHookEvent("kimi", "Stop")).toBe("ready");
		expect(mapHookEvent("kimi", "StopFailure")).toBe("error");
		expect(mapHookEvent("kimi", "SessionEnd")).toBe("sessionReset");
	});

	it("maps Kimi's Interrupt to idle, never ready (user-cancel is acknowledged)", () => {
		// An interrupt is not a clean finish and the user just acted in the
		// pane — a Ready flash here would lie (see GLOSSARY.md's Ready).
		expect(mapHookEvent("kimi", "Interrupt")).toBe("idle");
		// Unprovisioned noise stays unmapped.
		expect(mapHookEvent("kimi", "PreToolUse")).toBeNull();
		expect(mapHookEvent("kimi", "Notification")).toBeNull();
	});

	it("maps Grok Build events (Claude-compatible schema, Notification-driven waiting)", () => {
		// SessionStart fires ~100ms after launch, while the welcome screen is
		// up. "attach" flips the PTY to hook-driven with no state change, so
		// the welcome-screen logo animation (8-10KB redraw bursts) can no
		// longer trip the byte heuristic into Working.
		expect(mapHookEvent("grok", "SessionStart")).toBe("attach");
		expect(mapHookEvent("grok", "UserPromptSubmit")).toBe("active");
		// Notification is matcher-scoped at provisioning to
		// permission_prompt|elicitation_dialog, so only genuine blocking
		// prompts reach this mapping (Copilot-style, not Gemini-style).
		expect(mapHookEvent("grok", "Notification")).toBe("waiting");
		// PermissionDenied fires AFTER the deny — the turn continues.
		expect(mapHookEvent("grok", "PermissionDenied")).toBe("active");
		// PreToolUse is the resume-out-of-Waiting signal: Grok has no
		// permission-granted event, and prompts frequently resolve without a
		// local keystroke (always-approve mode, LLM classifier, remembered
		// grants, mid-prompt Ctrl+O, relay approvals). "resume" lifts Waiting
		// and is a no-op otherwise, so the per-tool-call frequency is safe.
		expect(mapHookEvent("grok", "PreToolUse")).toBe("resume");
		expect(mapHookEvent("grok", "StopFailure")).toBe("error");
		expect(mapHookEvent("grok", "SessionEnd")).toBe("sessionReset");
		// Unprovisioned per-tool/compaction noise stays unmapped.
		expect(mapHookEvent("grok", "PostToolUse")).toBeNull();
		expect(mapHookEvent("grok", "PostToolUseFailure")).toBeNull();
		expect(mapHookEvent("grok", "PreCompact")).toBeNull();
		expect(mapHookEvent("grok", "PostCompact")).toBeNull();
	});

	it("resumes instead of waiting on Grok permission_prompts that self-resolve (auto/bypass modes)", () => {
		// Grok fires the permission_prompt notification BEFORE the permission
		// gate, and nothing fires after an approval (grok-build tool_calls.rs).
		// In auto (LLM classifier) mode the prompt self-resolves with no
		// keystroke, so "waiting" would stick for the whole tool run.
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"auto",
				"permission_prompt",
			),
		).toBe("resume");
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"bypassPermissions",
				"permission_prompt",
			),
		).toBe("resume");
		// default mode genuinely blocks on the user.
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"default",
				"permission_prompt",
			),
		).toBe("waiting");
		// Plan mode without a message (older Grok) keeps the conservative
		// "waiting" — suppression there requires the message to confirm a
		// gate-entry prompt (see the plan-mode test below).
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"plan",
				"permission_prompt",
			),
		).toBe("waiting");
		// An elicitation dialog blocks the user regardless of permission mode.
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"auto",
				"elicitation_dialog",
			),
		).toBe("waiting");
		// Missing payload fields (older Grok, unparseable payload) keep the
		// conservative "waiting" mapping.
		expect(mapHookEvent("grok", "Notification")).toBe("waiting");
		// The suppression is Grok-specific — Copilot's notification is already
		// only emitted for genuine prompts.
		expect(
			mapHookEvent(
				"copilot",
				"notification",
				undefined,
				undefined,
				"auto",
				"permission_prompt",
			),
		).toBe("waiting");
	});

	it("resumes on plan-mode gate-entry prompts, holds waiting for on-screen dialogs", () => {
		// Planning turns are dominated by Read/Grep/WebSearch, which the
		// permission actor auto-allows unconditionally (SAFE_COMMAND,
		// grok-build permission/manager.rs) — but the gate-entry
		// permission_prompt ("Tool permission requested") fires BEFORE that
		// resolution, so panes read a false Waiting for most of the turn.
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"plan",
				"permission_prompt",
				"Tool permission requested",
			),
		).toBe("resume");
		// The exit_plan_mode approval and diff-review dialogs fire their
		// permission_prompt at the moment the dialog is shown — they always
		// block, in every mode. Plan approval is itself an AccessKind::Read
		// (tool_calls.rs), so without the message discriminator plan-mode
		// suppression would hide plan mode's one guaranteed genuine block.
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"plan",
				"permission_prompt",
				"Plan approval requested",
			),
		).toBe("waiting");
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"plan",
				"permission_prompt",
				"Diff review requested",
			),
		).toBe("waiting");
		// The dialog-on-screen messages outrank the auto/bypass suppression
		// too — a diff review escalated in auto mode must show Waiting
		// (narrows the trade-off documented on the auto-mode mapping).
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"auto",
				"permission_prompt",
				"Diff review requested",
			),
		).toBe("waiting");
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"bypassPermissions",
				"permission_prompt",
				"Plan approval requested",
			),
		).toBe("waiting");
		// Auto/bypass keep suppressing gate-entry prompts, with or without
		// the message field (older Grok binaries omit it).
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"auto",
				"permission_prompt",
				"Tool permission requested",
			),
		).toBe("resume");
		// Default mode stays untouched even with a gate-entry message —
		// bash/MCP prompts genuinely block there and are common.
		expect(
			mapHookEvent(
				"grok",
				"Notification",
				undefined,
				undefined,
				"default",
				"permission_prompt",
				"Tool permission requested",
			),
		).toBe("waiting");
	});

	it("branches Grok's Stop on its reason payload (end_turn/cancelled/error)", () => {
		// Grok fires a single Stop for every turn end, discriminated by reason.
		expect(mapHookEvent("grok", "Stop", undefined, "end_turn")).toBe("ready");
		// A user-cancel goes straight to Idle, never Ready (GLOSSARY.md: Ready =
		// clean finish; same rationale as Kimi's Interrupt).
		expect(mapHookEvent("grok", "Stop", undefined, "cancelled")).toBe("idle");
		// Stop fires AFTER StopFailure on errored turns — "ready" here would
		// overwrite the Error icon.
		expect(mapHookEvent("grok", "Stop", undefined, "error")).toBe("error");
		// Missing/unknown reasons fall through to the map default.
		expect(mapHookEvent("grok", "Stop")).toBe("ready");
		expect(mapHookEvent("grok", "Stop", undefined, "future_reason")).toBe(
			"ready",
		);
		// The reason branch is Grok-specific — Claude's Stop ignores it.
		expect(mapHookEvent("claude", "Stop", undefined, "cancelled")).toBe(
			"ready",
		);
	});

	it("maps Codex events", () => {
		expect(mapHookEvent("codex", "UserPromptSubmit")).toBe("active");
		expect(mapHookEvent("codex", "PermissionRequest")).toBe("waiting");
		expect(mapHookEvent("codex", "Stop")).toBe("ready");
	});

	it("maps OpenCode 1.x plugin events", () => {
		expect(mapHookEvent("opencode", "session.status:busy")).toBe("active");
		expect(mapHookEvent("opencode", "session.status:retry")).toBe("resume");
		// session.idle alone owns Ready.
		expect(mapHookEvent("opencode", "session.status:idle")).toBeNull();
		expect(mapHookEvent("opencode", "permission.updated")).toBe("waiting");
		expect(mapHookEvent("opencode", "permission.replied")).toBe("active");
		expect(mapHookEvent("opencode", "session.idle")).toBe("ready");
		expect(mapHookEvent("opencode", "session.deleted")).toBe("sessionReset");
		// message.updated is intentionally unmapped — it fires post-idle and
		// would resurrect "active" on a finished turn.
		expect(mapHookEvent("opencode", "message.updated")).toBeNull();
	});

	it("OpenCode 1.x: a cancelled turn is Idle, any other error is Error", () => {
		expect(mapHookEvent("opencode", "session.error:MessageAbortedError")).toBe(
			"idle",
		);
		// No entry of its own: falls back to the base event.
		expect(mapHookEvent("opencode", "session.error:APIError")).toBe("error");
		expect(mapHookEvent("opencode", "session.error")).toBe("error");
	});

	it("OpenCode 1.x: only names from the SDK's Event union are mapped", () => {
		// The guard that would have caught message.part.delta,
		// permission.asked and question.*.
		const events = new Set<string>(OPENCODE_V1_EVENTS);
		const suffixes = OPENCODE_V1_COMPOUND_SUFFIXES as Record<
			string,
			readonly string[]
		>;
		for (const key of mappedHookEventNames("opencode")) {
			const [base, suffix] = key.split(":");
			expect(events.has(base), key).toBe(true);
			if (suffix !== undefined) {
				expect(suffixes[base]?.includes(suffix), key).toBe(true);
			}
		}
	});

	it("returns null for unknown agents and unmapped events", () => {
		expect(mapHookEvent("aider", "Stop")).toBeNull();
		expect(mapHookEvent("claude", "PreToolUse")).toBeNull();
		expect(mapHookEvent("totally-unknown", "whatever")).toBeNull();
	});

	it("has no transition mapping for subagent lifecycle events (they bypass it)", () => {
		// SubagentStart/SubagentStop carry an id, not a transition — the
		// translator dispatches them as reducer events (ADR-0022).
		expect(mapHookEvent("claude", "SubagentStart")).toBeNull();
		expect(mapHookEvent("claude", "SubagentStop")).toBeNull();
		expect(mapHookEvent("qwen", "SubagentStart")).toBeNull();
		expect(mapHookEvent("copilot", "subagentStart")).toBeNull();
	});
});

describe("Subagent hooks (ADR-0022)", () => {
	/** A recorded hook of this Agent, by its note. */
	const real = (
		agent: keyof typeof recorded.agents,
		note: string,
		running?: string[],
	) => {
		const hook = (
			recorded.agents[agent] as {
				note: string;
				event: string;
				payload: Record<string, unknown>;
			}[]
		).find((r) => r.note === note);
		if (!hook) throw new Error(`no ${agent} hook "${note}"`);
		return steps(agent, hook.event, hook.payload, running);
	};

	it("follows Claude Code's own list of what runs", () => {
		expect(real("claude", "start")).toEqual([
			started("ac331631d2ef74d87", true),
		]);
		expect(real("claude", "turn over, one runs")).toEqual([
			listed(["ac331631d2ef74d87"], true),
			go("ready"),
		]);
		// Before the end of the Turn, or the emptied set would hold it.
		expect(real("claude", "turn over, none runs")).toEqual([
			listed([], true),
			go("ready"),
		]);
		expect(real("claude", "stop, its list still has it")).toEqual([
			stopped("aaef3e1c850d897bb"),
			listed(["a7169a33170e13380"], false),
		]);
	});

	it("leaves out what Qwen Code's list says is over", () => {
		expect(real("qwen", "start")).toEqual([
			started("general-purpose-call_9ba47439", true),
		]);
		expect(real("qwen", "turn over, two run")).toEqual([
			listed(
				[
					"general-purpose-call_25683f6f",
					"general-purpose-call_9ba47439",
					"general-purpose-call_33073d8f",
				],
				true,
			),
			go("ready"),
		]);
		expect(real("qwen", "stop, its list has finished ones")).toEqual([
			stopped("general-purpose-call_33073d8f"),
			listed(["general-purpose-call_9ba47439"], false),
		]);
	});

	it("counts no commands or monitors", () => {
		const background_tasks = [
			{ id: "sh", type: "shell", status: "running" },
			{ id: "a", type: "subagent", status: "running" },
		];
		expect(steps("claude", "Stop", { background_tasks })).toEqual([
			listed(["a"], true),
			go("ready"),
		]);
	});

	it("counts a Subagent that is yet to start", () => {
		const background_tasks = [
			{ id: "a", type: "subagent", status: "pending" },
			{ id: "b", type: "subagent", status: "completed" },
		];
		expect(steps("claude", "Stop", { background_tasks })[0]).toEqual(
			listed(["a"], true),
		);
	});

	it("takes a list with a running workflow for one that may leave some out", () => {
		const entry = (status: string) => [{ id: "w", type: "workflow", status }];
		expect(
			steps("claude", "Stop", { background_tasks: entry("running") })[0],
		).toEqual(listed([], true, true));
		expect(
			steps("claude", "Stop", { background_tasks: entry("completed") })[0],
		).toEqual(listed([], true));
	});

	it("takes a missing or unreadable list for unknown, never for none", () => {
		for (const background_tasks of [
			undefined,
			null,
			"none",
			[{ type: "subagent" }],
			[null],
		]) {
			for (const agent of ["claude", "qwen", "grok"]) {
				expect(steps(agent, "Stop", { background_tasks })).toEqual([
					{ kind: "subagentListMissing" },
					go("ready"),
				]);
			}
			expect(
				steps("claude", "SubagentStop", { agent_id: "a", background_tasks }),
			).toEqual([stopped("a")]);
		}
	});

	it("follows Grok Build, whose Subagents' own hooks never drive the pane", () => {
		expect(real("grok", "start")).toEqual([
			started("01a26ff6-84db-7181-8385-e7f84d9440d4", true),
		]);
		const [list, end] = real("grok", "turn over, some run");
		expect(list).toMatchObject({ kind: "subagentsListed", adds: true });
		expect(end).toEqual(go("ready"));
		expect(real("grok", "stop, no list")).toEqual([
			stopped("01a26ff6-84db-7181-8385-e7f84d9440d4"),
		]);
		expect(real("grok", "a subagent's prompt")).toEqual([]);
		expect(real("grok", "a subagent failed")).toEqual([]);
		// It used to reset the whole pane. A failed one sends no other stop.
		expect(real("grok", "a subagent's session ended")).toEqual([
			stopped("01a26ff6-84db-7181-8385-e801f503aa9c"),
		]);
		for (const reason of ["error", "cancelled", "end_turn"])
			expect(
				steps("grok", "Stop", { reason, subagentType: "explore" }),
			).toEqual([]);
		expect(real("grok", "the last Stop has no list")).toEqual([go("ready")]);
		const child = { subagentType: "explore" };
		expect(
			steps("grok", "Notification", {
				...child,
				notificationType: "permission_prompt",
			}),
		).toEqual([go("waiting")]);
		for (const event of ["PreToolUse", "PermissionDenied"])
			expect(steps("grok", event, child)).toEqual([go("resume")]);
	});

	it("takes a Codex Subagent's hooks for signs of life", () => {
		const id = "01a26ff7-f0b8-7911-9b3f-88b579498840";
		expect(real("codex", "start")).toEqual([started(id)]);
		// Also how one that had stopped goes on.
		expect(real("codex", "a subagent's prompt")).toEqual([started(id)]);
		expect(real("codex", "a subagent's tool")).toEqual([seen(id)]);
		expect(real("codex", "closed by the main agent")).toEqual([stopped(id)]);
		expect(real("codex", "turn over")).toEqual([go("ready")]);
		expect(steps("codex", "PermissionRequest", { agent_id: id })).toEqual([
			go("waiting"),
		]);
		expect(steps("codex", "PreToolUse", { tool_name: "Bash" })).toEqual([]);
	});

	it("takes a Copilot Subagent's hooks for signs of life", () => {
		const id = "df67528c-b665-4bf5-9916-a68f0b5fb8e5";
		expect(real("copilot", "start")).toEqual([started(id)]);
		expect(real("copilot", "a subagent's prompt")).toEqual([started(id)]);
		expect(real("copilot", "a subagent's tool")).toEqual([seen(id)]);
		expect(real("copilot", "a subagent's error")).toEqual([seen(id, true)]);
		expect(real("copilot", "a subagent's own end")).toEqual([seen(id)]);
		expect(real("copilot", "stop")).toEqual([stopped(id)]);
		expect(real("copilot", "told that one failed")).toEqual([
			{ kind: "subagentFailed" },
			go("active", true),
		]);
		expect(real("copilot", "turn over")).toEqual([go("ready")]);
		for (const [event, payload] of [
			["preToolUse", { toolName: "ask_user" }],
			["notification", { notification_type: "permission_prompt" }],
		] as const)
			expect(steps("copilot", event, { ...payload, agentId: id })).toEqual([
				go("waiting"),
			]);
	});

	it("falls back to the name on an older Copilot", () => {
		expect(steps("copilot", "subagentStart", { agentName: "rev" })).toEqual([
			started("rev"),
		]);
		expect(steps("copilot", "subagentStop", { agentName: "rev" })).toEqual([
			stopped("rev"),
		]);
	});

	it("reads the failure notice only as Copilot writes it", () => {
		for (const prompt of [
			'Why does it say Agent "x" (explore) has failed.',
			'<system_notification>\nAgent "x" (explore) has finished processing.',
		])
			expect(steps("copilot", "userPromptSubmitted", { prompt })).toEqual([
				go("active", true),
			]);
	});

	it("tells Kimi Code's Subagents apart by their tool call", () => {
		expect(real("kimi", "start")).toEqual([started("call_606c8cd0")]);
		expect(real("kimi", "failed")).toEqual([stopped("call_9cd77f60")]);
		expect(real("kimi", "turn over")).toEqual([go("ready")]);
		const call = (tool_call_id: string, tool_name = "Agent") => ({
			tool_name,
			tool_call_id,
			tool_input: { subagent_type: "coder" },
		});
		// Two of the same type are two.
		expect(steps("kimi", "PreToolUse", call("c1"))).toEqual([started("c1")]);
		expect(steps("kimi", "PreToolUse", call("c2"))).toEqual([started("c2")]);
		expect(steps("kimi", "PostToolUse", call("c1"))).toEqual([stopped("c1")]);
		expect(steps("kimi", "PreToolUse", call("c3", "Bash"))).toEqual([]);
	});

	it("ignores what may be a Kimi Code Subagent's end while any run", () => {
		const child = { transcript_path: "/w/agents/agent-1/wire.jsonl" };
		expect(steps("kimi", "Stop", child)).toEqual([]);
		for (const [event, alone] of [
			["StopFailure", "error"],
			["Interrupt", "idle"],
		]) {
			expect(steps("kimi", event, {}, ["c1"])).toEqual([]);
			expect(steps("kimi", event, {})).toEqual([go(alone)]);
		}
		// Esc on the main Agent looks the same, and no end of the Subagent's
		// tool call follows: the Cancel check settles the pane.
		expect(real("kimi", "the user's Esc", ["c1"])).toEqual([]);
	});

	it("drops every Mistral Vibe event from a child session", () => {
		const child = { session_id: "c1", parent_session_id: "p1" };
		expect(steps("vibe", "post_agent", child)).toEqual([]);
		const own = { session_id: "p1", parent_session_id: null };
		expect(steps("vibe", "post_agent", own)).toEqual([go("ready")]);
	});

	it("tracks nothing without an id (never wedge on a bad payload)", () => {
		for (const payload of [undefined, {}, { agent_id: "" }, { agent_id: 3 }]) {
			expect(steps("claude", "SubagentStart", payload)).toEqual([]);
			expect(steps("codex", "SubagentStop", payload)).toEqual([]);
			expect(steps("copilot", "subagentStart", payload)).toEqual([]);
			expect(steps("kimi", "PreToolUse", payload)).toEqual([]);
		}
	});

	it("OpenCode 1.x: a child session is a Subagent until it idles", () => {
		const child = { info: { id: "ses_child", parentID: "ses_root" } };
		for (const event of ["session.created", "session.updated"])
			expect(steps("opencode", event, child)).toEqual([started("ses_child")]);
		expect(
			steps("opencode", "session.created", { info: { id: "ses_root" } }),
		).toEqual([]);
		for (const event of ["session.idle", "session.error", "session.deleted"]) {
			const payload = { sessionID: "ses_child" };
			expect(steps("opencode", event, payload, ["ses_child"])).toEqual([
				stopped("ses_child"),
			]);
		}
		expect(steps("opencode", "session.idle", { sessionID: "s" })).toEqual([
			go("ready"),
		]);
	});

	it("OpenCode 1.x: a Subagent's permission request reaches Waiting, its reply only resumes", () => {
		// The user must answer a child's prompt too (same rule as 2.x).
		const asked = { sessionID: "ses_child", id: "per_1" };
		expect(
			steps("opencode", "permission.updated", asked, ["ses_child"]),
		).toEqual([go("waiting")]);
		expect(
			steps("opencode", "permission.replied", asked, ["ses_child"]),
		).toEqual([go("resume")]);
	});

	it("OpenCode 1.x: any other event of a live Subagent's session is a sign of life", () => {
		// Its status must not drive the pane (a child going idle would flash it
		// Ready mid-Turn).
		for (const [event, status] of [
			["session.status", { type: "idle" }],
			["session.status", { type: "busy" }],
			["message.updated", undefined],
		] as const)
			expect(
				steps("opencode", event, { sessionID: "ses_child", status }, [
					"ses_child",
				]),
			).toEqual([seen("ses_child")]);
	});
});

describe("openCodeEventKey", () => {
	it("folds session.status and session.error discriminators into the name", () => {
		expect(
			openCodeEventKey("session.status", { status: { type: "busy" } }),
		).toBe("session.status:busy");
		expect(
			openCodeEventKey("session.error", {
				error: { name: "MessageAbortedError" },
			}),
		).toBe("session.error:MessageAbortedError");
	});

	it("leaves other events, and payloads without the field, alone", () => {
		expect(openCodeEventKey("session.idle", { sessionID: "s" })).toBe(
			"session.idle",
		);
		expect(openCodeEventKey("session.error", {})).toBe("session.error");
		expect(openCodeEventKey("session.status", undefined)).toBe(
			"session.status",
		);
	});
});

describe("mapOpenCodeV2Event (ADR-0045)", () => {
	const self = (sessionID = "ses_main") => ({ v: 2, scope: "self", sessionID });
	const child = (sessionID = "ses_child") => ({
		v: 2,
		scope: "child",
		sessionID,
	});

	it("recognises the 2.x plugin's payload", () => {
		expect(isOpenCodeV2Payload(self())).toBe(true);
		expect(isOpenCodeV2Payload({ sessionID: "s" })).toBe(false);
		expect(isOpenCodeV2Payload(undefined)).toBe(false);
	});

	it("maps the on-screen session's lifecycle", () => {
		const t = (event: string) => mapOpenCodeV2Event(event, self());
		expect(t("session.execution.started")).toEqual([go("active", true)]);
		for (const [event, transition] of [
			["permission.asked", "waiting"],
			["form.created", "waiting"],
			["permission.replied", "active"],
			["form.replied", "active"],
			["form.cancelled", "active"],
			["session.execution.succeeded", "ready"],
			["session.execution.failed", "error"],
			["session.execution.interrupted", "idle"],
			["session.retry.scheduled", "resume"],
		] as const) {
			expect(t(event), event).toEqual([go(transition)]);
		}
		expect(t("session.deleted")).toEqual([{ kind: "sessionEnd" }]);
		// Neither fired in the live probe; execution.* reports the outcome.
		expect(t("session.idle")).toBeNull();
		expect(t("session.status")).toBeNull();
	});

	it("turns a Subagent's execution into its hold on the Turn", () => {
		expect(mapOpenCodeV2Event("session.execution.started", child())).toEqual([
			started("ses_child", true),
		]);
		for (const event of [
			"session.execution.succeeded",
			"session.execution.failed",
			"session.execution.interrupted",
			"session.deleted",
		]) {
			expect(mapOpenCodeV2Event(event, child()), event).toEqual([
				stopped("ses_child"),
			]);
		}
	});

	it("lets a Subagent's permission or question put the pane in Waiting", () => {
		for (const event of ["permission.asked", "form.created"]) {
			expect(mapOpenCodeV2Event(event, child())).toEqual([go("waiting")]);
		}
		for (const event of [
			"permission.replied",
			"form.replied",
			"form.cancelled",
		]) {
			expect(mapOpenCodeV2Event(event, child())).toEqual([go("resume")]);
		}
		expect(mapOpenCodeV2Event("session.retry.scheduled", child())).toBeNull();
	});

	it("reports a session switch with the new session's state", () => {
		const shown = (extra: Record<string, unknown>) =>
			mapOpenCodeV2Event(OPENCODE_V2_SHOWN, {
				v: 2,
				scope: "self",
				sessionID: "ses_other",
				...extra,
			});
		const end = { kind: "sessionEnd" };
		expect(shown({ running: true })).toEqual([end, go("active")]);
		// Switched to a session already on a permission or question prompt.
		expect(shown({ running: true, waiting: true })).toEqual([
			end,
			go("active"),
			go("waiting"),
		]);
		// A session that isn't running can't be waiting on the user.
		expect(shown({ running: false, waiting: true })).toEqual([end]);
		expect(shown({ sessionID: null })).toEqual([end]);
		expect(shown({ subagents: [{ id: "a" }] })).toEqual([
			end,
			listed(["a"], true),
		]);
	});

	it("takes the plugin's list of the Subagents that run", () => {
		const list = (subagents: unknown) =>
			mapOpenCodeV2Event(OPENCODE_V2_SUBAGENTS, { v: 2, subagents });
		expect(list([{ id: "a" }, { id: "b" }])).toEqual([
			listed(["a", "b"], true),
		]);
		expect(list([])).toEqual([listed([], true)]);
		expect(list(undefined)).toBeNull();
	});

	it("drops events without a known scope", () => {
		expect(
			mapOpenCodeV2Event("session.execution.started", { v: 2 }),
		).toBeNull();
		expect(
			mapOpenCodeV2Event("session.execution.started", {
				v: 2,
				scope: "child",
			}),
		).toBeNull();
	});

	it("only maps names from the 2.x SDK's V2Event union", () => {
		const events = new Set<string>(OPENCODE_V2_EVENTS);
		for (const name of OPENCODE_V2_EVENT_NAMES) {
			expect(events.has(name), name).toBe(true);
		}
	});

	it("only maps names the 2.x TUI plugin actually forwards", () => {
		// The plugin's FORWARDED set lives in the JS embedded in agent_hooks.rs;
		// a name mapped here but missing there would silently never fire.
		const rust = agentHooksRs;
		const block = rust.match(/const FORWARDED = new Set\(\[([\s\S]*?)\]\);/);
		expect(block, "FORWARDED set not found in agent_hooks.rs").not.toBeNull();
		const forwarded = new Set(
			[...(block?.[1] ?? "").matchAll(/"([^"]+)"/g)].map((m) => m[1]),
		);
		for (const name of OPENCODE_V2_EVENT_NAMES) {
			expect(forwarded.has(name), name).toBe(true);
		}
	});
});

describe("openCodeCancelGate", () => {
	it("keeps a cancelled 1.x turn on Idle over the session.idle that follows", () => {
		let cancelled = false;
		const step = (key: string) => {
			const gate = openCodeCancelGate(cancelled, key);
			cancelled = gate.cancelled;
			return gate.skip;
		};
		expect(step("session.status:busy")).toBe(false);
		expect(step("session.error:MessageAbortedError")).toBe(false);
		expect(mapHookEvent("opencode", "session.error:MessageAbortedError")).toBe(
			"idle",
		);
		// The prompt loop's cleanup reports idle right after the abort: dropped.
		expect(step("session.idle")).toBe(true);
		// Only that one: the next finished turn reaches Ready again.
		expect(step("session.status:busy")).toBe(false);
		expect(step("session.idle")).toBe(false);
	});

	it("forgets a cancel once the next turn starts", () => {
		const after = openCodeCancelGate(true, "session.status:busy");
		expect(after).toEqual({ skip: false, cancelled: false });
		expect(openCodeCancelGate(after.cancelled, "session.idle").skip).toBe(
			false,
		);
	});

	it("never drops session.idle without a preceding cancel", () => {
		expect(openCodeCancelGate(false, "session.idle")).toEqual({
			skip: false,
			cancelled: false,
		});
		// A plain error is not a cancel.
		expect(openCodeCancelGate(false, "session.error:APIError").cancelled).toBe(
			false,
		);
	});
});

describe("isTurnStartEvent (ADR-0027)", () => {
	it("accepts each Agent's prompt-submitted event", () => {
		expect(isTurnStartEvent("claude", "UserPromptSubmit")).toBe(true);
		expect(isTurnStartEvent("qwen", "UserPromptSubmit")).toBe(true);
		expect(isTurnStartEvent("kimi", "UserPromptSubmit")).toBe(true);
		expect(isTurnStartEvent("codex", "UserPromptSubmit")).toBe(true);
		expect(isTurnStartEvent("grok", "UserPromptSubmit")).toBe(true);
		expect(isTurnStartEvent("copilot", "userPromptSubmitted")).toBe(true);
		expect(isTurnStartEvent("gemini", "BeforeAgent")).toBe(true);
	});

	it("rejects the mid-Turn events that also resolve to Working", () => {
		// These all map to "active" because the pane really is working again —
		// but resuming after an answer is not the start of a new Turn.
		for (const [agent, event] of [
			["kimi", "PermissionResult"],
			["grok", "PermissionDenied"],
			["opencode", "permission.replied"],
		] as const) {
			expect(mapHookEvent(agent, event)).toBe("active");
			expect(isTurnStartEvent(agent, event)).toBe(false);
		}
	});

	it("treats OpenCode 1.x's busy session status as its turn start", () => {
		// OpenCode 1.x has no prompt-submitted hook; session status turning
		// busy fires once per turn.
		expect(isTurnStartEvent("opencode", "session.status:busy")).toBe(true);
		expect(isTurnStartEvent("opencode", "session.status:retry")).toBe(false);
	});

	it("is false for unknown agents and unrelated events", () => {
		expect(isTurnStartEvent("aider", "UserPromptSubmit")).toBe(false);
		expect(isTurnStartEvent("claude", "Stop")).toBe(false);
	});
});

describe("Antigravity hooks", () => {
	const route = (event: string, payload: unknown) =>
		routeHookEvent("agy", event, payload, {
			hasSubagent: () => false,
			subagentsRunning: false,
			titleStatusSeen: false,
			openCodeCancelled: false,
		}).steps;
	const step = (transition: string, turnStart = false) => [
		{ kind: "transition", transition, turnStart },
	];

	it("starts a Turn on its first model call only", () => {
		expect(route("PreInvocation", { invocationNum: 0 })).toEqual(
			step("active", true),
		);
		expect(route("PreInvocation", { invocationNum: 2 })).toEqual(
			step("resume"),
		);
	});

	it("waits while its question is open", () => {
		expect(route("PreToolUse", { toolCall: { name: "ask_question" } })).toEqual(
			step("waiting"),
		);
		expect(
			route("PostToolUse", { toolCall: { name: "ask_question" } }),
		).toEqual(step("active"));
	});

	it("ends a Turn by its termination reason", () => {
		expect(route("Stop", { terminationReason: "NO_TOOL_CALL" })).toEqual(
			step("ready"),
		);
		expect(
			route("Stop", { terminationReason: "NO_TOOL_CALL", fullyIdle: false }),
		).toEqual(step("ready"));
		expect(route("Stop", { terminationReason: "MAX_INVOCATIONS" })).toEqual(
			step("ready"),
		);
		expect(route("Stop", { terminationReason: "ERROR" })).toEqual(
			step("error"),
		);
		expect(route("Stop", { terminationReason: "USER_CANCELED" })).toEqual(
			step("idle"),
		);
	});

	it("attaches on SessionStart and drops a Subagent's events", () => {
		expect(route("SessionStart", {})).toEqual(step("attach"));
		expect(
			route("Stop", {
				conversationId: "child",
				rootConversationId: "root",
				terminationReason: "NO_TOOL_CALL",
			}),
		).toEqual([]);
	});
});

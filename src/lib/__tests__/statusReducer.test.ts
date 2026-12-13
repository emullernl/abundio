import { describe, expect, it } from "vitest";
import {
	CANCEL_QUIET_MS,
	DEFAULT_STATUS_CONFIG,
	HOOK_IDLE_BACKSTOP_MS,
	IDLE_THRESHOLD_MS,
	INPUT_GATE_MS,
	initialStatusState,
	isCancelKey,
	type StatusEvent,
	type StatusMode,
	type StatusState,
	SUBAGENT_LIST_GRACE_MS,
	SUBAGENT_SILENCE_MS,
	type Subagent,
	statusReducer,
} from "../statusReducer";

/** Build a state, defaulting to a fresh shell PTY. */
const sub = (id: string, startedAt: number): Subagent => ({
	id,
	startedAt,
	lastSeenAt: startedAt,
	list: "none",
	failing: false,
});

function mk(
	overrides: Partial<StatusState> = {},
	mode: StatusMode = "shell",
): StatusState {
	return { ...initialStatusState(mode), ...overrides };
}

/** Fold a sequence of events. */
function run(state: StatusState, ...events: StatusEvent[]): StatusState {
	return events.reduce((s, e) => statusReducer(s, e), state);
}

describe("statusReducer — initial state", () => {
	it("starts Idle, shell mode, not hook-driven", () => {
		const s = initialStatusState("shell");
		expect(s.state).toBe("idle");
		expect(s.mode).toBe("shell");
		expect(s.hookDriven).toBe(false);
		expect(s.shellCommandRunning).toBe(false);
	});
});

describe("statusReducer — hook transitions (applyHookEvent parity)", () => {
	it("Working sets hookDriven + activity markers", () => {
		const s = statusReducer(mk({}, "agent"), {
			kind: "hook",
			transition: "working",
			now: 100,
		});
		expect(s.state).toBe("working");
		expect(s.hookDriven).toBe(true);
		expect(s.workingSince).toBe(100);
		expect(s.lastActivityAt).toBe(100);
	});

	it("Waiting / Ready / Error set hookDriven without touching activity markers", () => {
		for (const transition of ["waiting", "ready", "error"] as const) {
			const s = statusReducer(
				mk({ workingSince: 5, lastActivityAt: 5 }, "agent"),
				{
					kind: "hook",
					transition,
					now: 100,
				},
			);
			expect(s.state).toBe(transition);
			expect(s.hookDriven).toBe(true);
			expect(s.lastActivityAt).toBe(5);
		}
	});

	it("Idle (Kimi's Interrupt) cancels a Working agent and drops its Subagents", () => {
		// The authoritative user-cancel: straight to Idle — never a Ready flash
		// (the user just acted, nothing is unacknowledged) — and delegated work
		// is dropped, as a settled Cancel check does (ADR-0022). Hooks win over
		// a running Cancel check.
		const s = statusReducer(
			mk(
				{
					state: "working",
					hookDriven: true,
					activeSubagents: [sub("sub-1", 50)],
					stopHeldForSubagents: true,
					cancelCheckSince: 90,
				},
				"agent",
			),
			{ kind: "hook", transition: "idle", now: 100 },
		);
		expect(s.state).toBe("idle");
		expect(s.hookDriven).toBe(true);
		expect(s.activeSubagents).toEqual([]);
		expect(s.stopHeldForSubagents).toBe(false);
		expect(s.cancelCheckSince).toBeNull();
	});

	it("Resume lifts a Waiting agent to Working (Grok's PreToolUse)", () => {
		// A tool only runs after its permission resolves — the prompt is gone
		// even though no local keystroke answered it (always-approve mode, LLM
		// classifier, remembered grant, relay approval).
		const s = statusReducer(
			mk({ state: "waiting", hookDriven: true }, "agent"),
			{
				kind: "hook",
				transition: "resume",
				now: 100,
			},
		);
		expect(s.state).toBe("working");
		expect(s.hookDriven).toBe(true);
		expect(s.workingSince).toBe(100);
		expect(s.lastActivityAt).toBe(100);
	});

	it("Resume is a strict no-op outside Waiting (per-tool-call frequency)", () => {
		// PreToolUse fires on EVERY tool call. Outside Waiting it must not
		// reset the working window, drop a Subagent-held Stop, or resurrect a
		// finished/errored pane back to Working.
		const working = mk(
			{
				state: "working",
				hookDriven: true,
				workingSince: 5,
				lastActivityAt: 5,
				activeSubagents: [sub("sub-1", 3)],
				stopHeldForSubagents: true,
			},
			"agent",
		);
		expect(
			statusReducer(working, { kind: "hook", transition: "resume", now: 100 }),
		).toBe(working);
		for (const state of ["idle", "ready", "error"] as const) {
			const before = mk({ state }, "agent");
			expect(
				statusReducer(before, { kind: "hook", transition: "resume", now: 100 }),
			).toBe(before);
		}
		// Waiting in shell mode (not a real agent pane) is left alone too.
		const shellWaiting = mk({ state: "waiting" }, "shell");
		expect(
			statusReducer(shellWaiting, {
				kind: "hook",
				transition: "resume",
				now: 100,
			}),
		).toBe(shellWaiting);
	});

	it("Attach marks the PTY hook-driven without any state change (Grok's SessionStart)", () => {
		const s = statusReducer(mk({}, "agent"), {
			kind: "hook",
			transition: "attach",
			now: 100,
		});
		expect(s.state).toBe("idle");
		expect(s.hookDriven).toBe(true);
		// No activity markers — the session just started, nothing is running.
		expect(s.workingSince).toBeNull();
		expect(s.lastActivityAt).toBeNull();
		// Already hook-driven → referential no-op.
		expect(
			statusReducer(s, { kind: "hook", transition: "attach", now: 200 }),
		).toBe(s);
	});

	it("Attach silences the byte heuristic on Grok's welcome screen", () => {
		// The welcome screen plays an animated logo emitting 8-10KB bursts every
		// few seconds; before SessionStart the heuristic would read that as
		// Working. After attach, bursts only refresh activity — the pane stays
		// Idle until a real hook drives it.
		let s = statusReducer(mk({}, "agent"), {
			kind: "hook",
			transition: "attach",
			now: 100,
		});
		for (let i = 0; i < 10; i++) {
			s = statusReducer(s, {
				kind: "output",
				bytes: 9000,
				now: 4000 * (i + 1),
			});
			expect(s.state).toBe("idle");
		}
		expect(s.lastActivityAt).toBe(40000);
	});
});

describe("statusReducer — agent/session mode flips", () => {
	it("agentDetected flips shell → agent and clears shellCommandRunning", () => {
		const s = statusReducer(mk({ shellCommandRunning: true }), {
			kind: "agentDetected",
		});
		expect(s.mode).toBe("agent");
		expect(s.shellCommandRunning).toBe(false);
	});

	it("agentDetected is idempotent when already agent", () => {
		const before = mk({ state: "working" }, "agent");
		expect(statusReducer(before, { kind: "agentDetected" })).toBe(before);
	});

	it("agentExited flips agent → shell and drops hookDriven (state untouched)", () => {
		const s = statusReducer(mk({ state: "ready", hookDriven: true }, "agent"), {
			kind: "agentExited",
		});
		expect(s.mode).toBe("shell");
		expect(s.hookDriven).toBe(false);
		expect(s.state).toBe("ready");
	});

	it("agentExited is idempotent when already shell", () => {
		const before = mk({}, "shell");
		expect(statusReducer(before, { kind: "agentExited" })).toBe(before);
	});
});

describe("statusReducer — shell command lifecycle", () => {
	it("command start → Working + running flag", () => {
		const s = statusReducer(mk(), { kind: "shellCommandStarted", now: 10 });
		expect(s.state).toBe("working");
		expect(s.shellCommandRunning).toBe(true);
		expect(s.workingSince).toBe(10);
	});

	it("clean command end → Idle (no Ready hop for shells)", () => {
		const s = run(
			mk(),
			{ kind: "shellCommandStarted", now: 10 },
			{ kind: "shellCommandEnded", exit: 0 },
		);
		expect(s.state).toBe("idle");
		expect(s.shellCommandRunning).toBe(false);
	});

	it("failed command end → Error", () => {
		const s = run(
			mk(),
			{ kind: "shellCommandStarted", now: 10 },
			{ kind: "shellCommandEnded", exit: 1 },
		);
		expect(s.state).toBe("error");
	});

	it("user-stop codes 130/143 are clean exits", () => {
		for (const exit of [130, 143]) {
			const s = run(
				mk(),
				{ kind: "shellCommandStarted", now: 10 },
				{ kind: "shellCommandEnded", exit },
			);
			expect(s.state).toBe("idle");
		}
	});

	it("process-monitor end (exit undefined) → Idle", () => {
		const s = run(
			mk(),
			{ kind: "shellCommandStarted", now: 10 },
			{ kind: "shellCommandEnded", exit: undefined },
		);
		expect(s.state).toBe("idle");
	});

	it("shell command events are ignored in agent mode", () => {
		const before = mk({ state: "working" }, "agent");
		expect(statusReducer(before, { kind: "shellCommandStarted", now: 1 })).toBe(
			before,
		);
		expect(statusReducer(before, { kind: "shellCommandEnded", exit: 1 })).toBe(
			before,
		);
	});
});

describe("statusReducer — PTY exit classification (ADR-0009 asymmetry)", () => {
	it("agent clean exit → Ready, shell clean exit → Idle", () => {
		expect(
			statusReducer(mk({ state: "working" }, "agent"), {
				kind: "ptyExited",
				code: 0,
			}).state,
		).toBe("ready");
		expect(
			statusReducer(mk({ state: "working" }, "shell"), {
				kind: "ptyExited",
				code: 0,
			}).state,
		).toBe("idle");
	});

	it("non-zero exit → Error for both modes", () => {
		expect(
			statusReducer(mk({}, "agent"), { kind: "ptyExited", code: 1 }).state,
		).toBe("error");
		expect(
			statusReducer(mk({}, "shell"), { kind: "ptyExited", code: 1 }).state,
		).toBe("error");
	});

	it("user-stop exit is clean", () => {
		expect(
			statusReducer(mk({}, "agent"), { kind: "ptyExited", code: 130 }).state,
		).toBe("ready");
	});
});

describe("statusReducer — Waiting guard (ADR-0015)", () => {
	it("a Waiting agent's own output never clears the dot (only refreshes activity)", () => {
		// hookDriven Waiting agent — output keeps it Waiting, bumps lastActivityAt.
		const s = statusReducer(
			mk({ state: "waiting", hookDriven: true }, "agent"),
			{
				kind: "output",
				bytes: 100000,
				now: 9000,
			},
		);
		expect(s.state).toBe("waiting");
		expect(s.lastActivityAt).toBe(9000);
	});

	it("recordActivity refuses to leave Waiting even on a threshold fire", () => {
		// Synthetic non-hook Waiting agent: drive enough output to fire — still Waiting.
		let s = mk(
			{ state: "waiting", hookDriven: false, lastInputAt: 0 },
			"agent",
		);
		for (let i = 0; i < 6; i++)
			s = statusReducer(s, { kind: "output", bytes: 2048, now: 10000 + i });
		expect(s.state).toBe("waiting");
	});
});

describe("statusReducer — output heuristic (non-hook-driven agents)", () => {
	it("fires Working only after the required threshold hits", () => {
		let s = mk({ lastInputAt: 0 }, "agent");
		for (let i = 0; i < 4; i++)
			s = statusReducer(s, { kind: "output", bytes: 1024, now: 10000 + i });
		expect(s.state).toBe("idle"); // 4 hits — not yet
		s = statusReducer(s, { kind: "output", bytes: 1024, now: 10004 });
		expect(s.state).toBe("working"); // 5th hit fires
	});

	it("respects the input gate after a keystroke", () => {
		const within = statusReducer(mk({ lastInputAt: 10000 }, "agent"), {
			kind: "output",
			bytes: 100000,
			now: 10000 + INPUT_GATE_MS,
		});
		expect(within.bytesSinceIdle).toBe(0); // gated — not accumulated
		expect(within.state).toBe("idle");
	});

	it("hook-driven agents ignore the heuristic, only refreshing activity", () => {
		const s = statusReducer(
			mk({ state: "ready", hookDriven: true, lastInputAt: 0 }, "agent"),
			{
				kind: "output",
				bytes: 100000,
				now: 50000,
			},
		);
		expect(s.state).toBe("ready"); // unchanged
		expect(s.lastActivityAt).toBe(50000);
	});

	it("an already-Working agent stays Working and refreshes activity", () => {
		const s = statusReducer(mk({ state: "working", lastInputAt: 0 }, "agent"), {
			kind: "output",
			bytes: 100000,
			now: 60000,
		});
		expect(s.state).toBe("working");
		expect(s.lastActivityAt).toBe(60000);
	});

	it("output is ignored in shell mode", () => {
		const before = mk({}, "shell");
		expect(
			statusReducer(before, { kind: "output", bytes: 100000, now: 99999 }),
		).toBe(before);
	});
});

describe("statusReducer — keystrokes answering a Waiting agent", () => {
	it("Enter/digit answers → Working (hook-driven)", () => {
		const s = statusReducer(mk({ state: "waiting" }, "agent"), {
			kind: "keystroke",
			key: "answer",
			now: 5000,
		});
		expect(s.state).toBe("working");
		expect(s.hookDriven).toBe(true);
		expect(s.workingSince).toBe(5000);
	});

	it("a Cancel key leaves it Waiting and starts a Cancel check", () => {
		const s = statusReducer(mk({ state: "waiting" }, "agent"), {
			kind: "keystroke",
			key: "cancel",
			now: 5000,
		});
		expect(s.state).toBe("waiting");
		expect(s.cancelCheckSince).toBe(5000);
	});

	it("any other key leaves it Waiting", () => {
		const s = statusReducer(mk({ state: "waiting" }, "agent"), {
			kind: "keystroke",
			key: "other",
			now: 5000,
		});
		expect(s.state).toBe("waiting");
	});
});

describe("statusReducer — Cancel check (ADR-0069)", () => {
	const cancel = (now: number): StatusEvent => ({
		kind: "keystroke",
		key: "cancel",
		now,
	});
	const out = (now: number): StatusEvent => ({
		kind: "output",
		bytes: 40,
		now,
	});
	const tick = (now: number): StatusEvent => ({ kind: "tick", now });
	const working = (extra: Partial<StatusState> = {}) =>
		mk(
			{
				state: "working",
				hookDriven: true,
				workingSince: 0,
				lastActivityAt: 0,
				...extra,
			},
			"agent",
		);

	it("a Cancel key keeps a Working agent Working and starts the check", () => {
		const s = statusReducer(working(), cancel(1000));
		expect(s.state).toBe("working");
		expect(s.cancelCheckSince).toBe(1000);
	});

	it("3 s of quiet settles to Idle and drops the Subagents", () => {
		const armed = statusReducer(
			working({
				activeSubagents: [sub("a", 0)],
				stopHeldForSubagents: true,
			}),
			cancel(1000),
		);
		expect(statusReducer(armed, tick(3999)).state).toBe("working");
		const settled = statusReducer(armed, tick(4000));
		expect(settled.state).toBe("idle");
		expect(settled.cancelCheckSince).toBeNull();
		expect(settled.activeSubagents).toEqual([]);
		expect(settled.stopHeldForSubagents).toBe(false);
	});

	it("output right after the key (a closing popup) is inside the input gate", () => {
		const s = run(working(), cancel(1000), out(1200), out(2500));
		expect(s.cancelCheckSince).toBe(1000);
		expect(statusReducer(s, tick(3999)).state).toBe("working");
		expect(statusReducer(s, tick(4000)).state).toBe("idle");
	});

	it("later output within 3 s of the key pushes the quiet window back", () => {
		const s = run(working(), cancel(1000), out(3100));
		expect(s.cancelCheckSince).toBe(1000);
		expect(statusReducer(s, tick(6099)).state).toBe("working");
		expect(statusReducer(s, tick(6100)).state).toBe("idle");
	});

	it("the echo of typing after the key neither ends the check nor holds it", () => {
		const key = (now: number): StatusEvent => ({
			kind: "keystroke",
			key: "other",
			now,
		});
		const s = run(
			working(),
			cancel(1000),
			key(1500),
			out(1501),
			key(2500),
			out(2501),
			key(3500),
			out(3501),
			key(4200),
			out(4201),
		);
		expect(s.cancelCheckSince).toBe(1000);
		expect(statusReducer(s, tick(9000)).state).toBe("idle");
		// The same on a Waiting prompt: typing a reason never shows Working.
		const w = run(
			mk({ state: "waiting", hookDriven: true }, "agent"),
			cancel(1000),
			key(4000),
			out(4001),
		);
		expect(w.state).toBe("waiting");
	});

	it("output 3 s or more after the key means the Agent carried on", () => {
		const s = run(working(), cancel(1000), out(1500), out(4000));
		expect(s.state).toBe("working");
		expect(s.cancelCheckSince).toBeNull();
		// Back on the ordinary rules: only the 30 s hook backstop ends it.
		expect(statusReducer(s, tick(9000)).state).toBe("working");
	});

	it("Ctrl+C and ESC are the same Cancel key", () => {
		expect(isCancelKey("\x1b")).toBe(true);
		expect(isCancelKey("\x03")).toBe(true);
		expect(isCancelKey("\x1b[A")).toBe(false);
		expect(isCancelKey("\x1b[I")).toBe(false);
		expect(isCancelKey("q")).toBe(false);
	});

	it("a second Cancel key restarts the check", () => {
		const s = run(working(), cancel(1000), cancel(2500));
		expect(s.cancelCheckSince).toBe(2500);
		expect(statusReducer(s, tick(5000)).state).toBe("working");
		expect(statusReducer(s, tick(5500)).state).toBe("idle");
	});

	it("a turn-finished hook during the check still shows Ready", () => {
		const s = run(working(), cancel(1000), {
			kind: "hook",
			transition: "ready",
			now: 1500,
		});
		expect(s.state).toBe("ready");
		expect(s.cancelCheckSince).toBeNull();
	});

	it("a question hook during the check shows Waiting and ends it", () => {
		const s = run(working(), cancel(1000), {
			kind: "hook",
			transition: "waiting",
			now: 1500,
		});
		expect(s.state).toBe("waiting");
		expect(s.cancelCheckSince).toBeNull();
		expect(statusReducer(s, tick(9000)).state).toBe("waiting");
	});

	it("a failure hook during the check shows Error", () => {
		const s = run(working(), cancel(1000), {
			kind: "hook",
			transition: "error",
			now: 1500,
		});
		expect(s.state).toBe("error");
		expect(s.cancelCheckSince).toBeNull();
	});

	it("a cancel hook (Kimi, Grok, OpenCode) is still Idle at once", () => {
		const s = run(working(), cancel(1000), {
			kind: "hook",
			transition: "idle",
			now: 1100,
		});
		expect(s.state).toBe("idle");
		expect(s.cancelCheckSince).toBeNull();
	});

	it("Waiting: quiet settles to Idle", () => {
		const s = run(
			mk({ state: "waiting", hookDriven: true }, "agent"),
			cancel(1000),
			out(1100),
		);
		expect(s.state).toBe("waiting");
		expect(statusReducer(s, tick(4100)).state).toBe("idle");
	});

	it("Waiting: output 3 s+ after the key lifts it to Working", () => {
		const s = run(
			mk({ state: "waiting", hookDriven: true }, "agent"),
			cancel(1000),
			out(4200),
		);
		expect(s.state).toBe("working");
		expect(s.workingSince).toBe(4200);
		expect(s.cancelCheckSince).toBeNull();
	});

	it("Waiting without a check: output never lifts it (ADR-0015)", () => {
		const s = run(
			mk({ state: "waiting", hookDriven: true }, "agent"),
			out(4200),
			out(9000),
		);
		expect(s.state).toBe("waiting");
	});

	it("a busy title holds the check off", () => {
		const s = run(working({ titleHeld: true }), cancel(1000));
		expect(statusReducer(s, tick(60_000)).state).toBe("working");
	});

	it("an Agent with no hooks settles to Idle, not Ready", () => {
		const s = run(
			mk({ state: "working", workingSince: 0, lastActivityAt: 0 }, "agent"),
			cancel(1000),
		);
		// The heuristic's 2 s backstop holds off while the check runs.
		expect(statusReducer(s, tick(3100)).state).toBe("working");
		expect(statusReducer(s, tick(4000)).state).toBe("idle");
	});

	it("a Cancel key on an Idle or Ready Agent starts no check", () => {
		const idle = statusReducer(mk({}, "agent"), cancel(1000));
		expect(idle.cancelCheckSince).toBeNull();
		const ready = statusReducer(mk({ state: "ready" }, "agent"), cancel(1000));
		expect(ready.state).toBe("idle");
		expect(ready.cancelCheckSince).toBeNull();
	});

	it("a shell pane never starts a check", () => {
		const s = statusReducer(mk({ state: "working" }, "shell"), cancel(1000));
		expect(s.cancelCheckSince).toBeNull();
	});

	it("leaving agent mode or the PTY exiting ends the check", () => {
		const armed = statusReducer(working(), cancel(1000));
		expect(
			statusReducer(armed, { kind: "agentExited" }).cancelCheckSince,
		).toBeNull();
		expect(
			statusReducer(armed, { kind: "ptyExited", code: 0 }).cancelCheckSince,
		).toBeNull();
	});
});

describe("statusReducer — keystroke acknowledgement (else branch)", () => {
	it("clears Error and dismisses Ready", () => {
		expect(
			statusReducer(mk({ state: "error" }, "agent"), {
				kind: "keystroke",
				key: "other",
				now: 1,
			}).state,
		).toBe("idle");
		expect(
			statusReducer(mk({ state: "ready" }, "agent"), {
				kind: "keystroke",
				key: "other",
				now: 1,
			}).state,
		).toBe("idle");
	});

	it("resets the input-gate clock and byte accumulator", () => {
		const s = statusReducer(mk({ bytesSinceIdle: 999, lastInputAt: 0 }), {
			kind: "keystroke",
			key: "other",
			now: 7777,
		});
		expect(s.lastInputAt).toBe(7777);
		expect(s.bytesSinceIdle).toBe(0);
	});
});

describe("statusReducer — idle scan (Tick)", () => {
	it("non-hook-driven Working agent goes Ready past the 2s threshold", () => {
		const stale = mk(
			{ state: "working", hookDriven: false, lastActivityAt: 0 },
			"agent",
		);
		expect(
			statusReducer(stale, { kind: "tick", now: IDLE_THRESHOLD_MS + 1 }).state,
		).toBe("ready");
		expect(
			statusReducer(stale, { kind: "tick", now: IDLE_THRESHOLD_MS }).state,
		).toBe("working"); // not strictly past
	});

	it("hook-driven agents only time out at the 30s backstop", () => {
		const stale = mk(
			{ state: "working", hookDriven: true, lastActivityAt: 0 },
			"agent",
		);
		expect(
			statusReducer(stale, { kind: "tick", now: IDLE_THRESHOLD_MS + 1 }).state,
		).toBe("working");
		expect(
			statusReducer(stale, { kind: "tick", now: HOOK_IDLE_BACKSTOP_MS + 1 })
				.state,
		).toBe("ready");
	});

	it("a stale Working shell goes Idle, not Ready (ADR-0009)", () => {
		const stale = mk({ state: "working", lastActivityAt: 0 }, "shell");
		expect(
			statusReducer(stale, { kind: "tick", now: IDLE_THRESHOLD_MS + 1 }).state,
		).toBe("idle");
	});

	it("a running shell command blocks the scan", () => {
		const running = mk(
			{ state: "working", shellCommandRunning: true, lastActivityAt: 0 },
			"shell",
		);
		expect(statusReducer(running, { kind: "tick", now: 999999 }).state).toBe(
			"working",
		);
	});

	it("falls back to workingSince when lastActivityAt is null", () => {
		const s = mk(
			{ state: "working", lastActivityAt: null, workingSince: 0 },
			"agent",
		);
		expect(
			statusReducer(s, { kind: "tick", now: IDLE_THRESHOLD_MS + 1 }).state,
		).toBe("ready");
	});

	it("never touches non-Working states", () => {
		for (const state of ["idle", "waiting", "ready", "error"] as const) {
			const before = mk({ state, lastActivityAt: 0 }, "agent");
			expect(statusReducer(before, { kind: "tick", now: 999999 })).toBe(before);
		}
	});
});

describe("statusReducer — focus reassertion", () => {
	it("dismisses Ready but never cancels in-flight work or clears Error", () => {
		expect(
			statusReducer(mk({ state: "ready" }, "agent"), { kind: "focus" }).state,
		).toBe("idle");
		expect(
			statusReducer(mk({ state: "error" }, "agent"), { kind: "focus" }).state,
		).toBe("error");
		expect(
			statusReducer(mk({ state: "working" }, "agent"), { kind: "focus" }).state,
		).toBe("working");
		expect(
			statusReducer(mk({ state: "waiting" }, "agent"), { kind: "focus" }).state,
		).toBe("waiting");
	});

	it("idles a finished shell but not a running one", () => {
		expect(
			statusReducer(mk({ state: "working" }, "shell"), { kind: "focus" }).state,
		).toBe("idle");
		expect(
			statusReducer(
				mk({ state: "working", shellCommandRunning: true }, "shell"),
				{ kind: "focus" },
			).state,
		).toBe("working");
	});
});

describe("statusReducer — click", () => {
	it("leaves a Waiting agent Waiting — a click is not an answer", () => {
		expect(
			statusReducer(mk({ state: "waiting" }, "agent"), { kind: "click" }).state,
		).toBe("waiting");
	});

	it("click then Enter on a Waiting agent lands on Working", () => {
		// Regression: the click used to dismiss Waiting to Idle, so the answer
		// keystroke that followed found Idle and stayed there. A hook-driven pane
		// has no output path back to Working, so it read Idle for the whole Turn.
		const clicked = statusReducer(
			mk({ state: "waiting", hookDriven: true }, "agent"),
			{ kind: "click" },
		);
		const answered = statusReducer(clicked, {
			kind: "keystroke",
			key: "answer",
			now: 5000,
		});
		expect(answered.state).toBe("working");
	});

	it("clears Error and dismisses Ready", () => {
		expect(
			statusReducer(mk({ state: "error" }, "agent"), { kind: "click" }).state,
		).toBe("idle");
		expect(
			statusReducer(mk({ state: "ready" }, "agent"), { kind: "click" }).state,
		).toBe("idle");
	});

	it("never cancels an in-flight Working agent", () => {
		expect(
			statusReducer(mk({ state: "working" }, "agent"), { kind: "click" }).state,
		).toBe("working");
	});
});

describe("statusReducer — purity", () => {
	it("never mutates the input state", () => {
		const before = mk({ state: "working", lastActivityAt: 5 }, "agent");
		const snapshot = JSON.stringify(before);
		statusReducer(before, { kind: "tick", now: 999999 }, DEFAULT_STATUS_CONFIG);
		statusReducer(before, { kind: "hook", transition: "ready", now: 1 });
		expect(JSON.stringify(before)).toBe(snapshot);
	});
});

describe("statusReducer — Subagent hold (ADR-0022)", () => {
	const start = (id: string, now: number): StatusEvent => ({
		kind: "subagentStarted",
		agentId: id,
		now,
	});
	const stop = (id: string, now = 0): StatusEvent => ({
		kind: "subagentStopped",
		agentId: id,
		now,
	});
	const mainStop = (now: number): StatusEvent => ({
		kind: "hook",
		transition: "ready",
		now,
	});

	it("Stop with an empty set still goes Ready (regression guard)", () => {
		const s = run(mk({ state: "working" }, "agent"), mainStop(100));
		expect(s.state).toBe("ready");
		expect(s.stopHeldForSubagents).toBe(false);
	});

	it("Stop with live Subagents holds Working; stops drain; last stop releases Ready", () => {
		let s = run(
			mk({ state: "working" }, "agent"),
			start("a", 10),
			start("b", 20),
			mainStop(100),
		);
		expect(s.state).toBe("working");
		expect(s.stopHeldForSubagents).toBe(true);

		s = statusReducer(s, stop("a"));
		expect(s.state).toBe("working");
		expect(s.activeSubagents).toHaveLength(1);

		s = statusReducer(s, stop("b"));
		expect(s.state).toBe("ready");
		expect(s.stopHeldForSubagents).toBe(false);
		expect(s.activeSubagents).toHaveLength(0);
	});

	it("a stop with an unknown id is a no-op (mid-session provisioning)", () => {
		const before = mk({ state: "ready" }, "agent");
		expect(statusReducer(before, stop("ghost"))).toBe(before);
	});

	it("a duplicate start is a sign of life, and does not grow the set", () => {
		const s = run(
			mk({ state: "working" }, "agent"),
			start("a", 10),
			start("a", 500),
		);
		expect(s.activeSubagents).toHaveLength(1);
		expect(s.activeSubagents[0]).toMatchObject({
			startedAt: 10,
			lastSeenAt: 500,
		});
	});

	it("a start from idle/ready forces Working + hookDriven", () => {
		for (const state of ["idle", "ready"] as const) {
			const s = statusReducer(mk({ state }, "agent"), start("a", 10));
			expect(s.state).toBe("working");
			expect(s.hookDriven).toBe(true);
		}
	});

	it("a start never overrides Waiting or Error (blocked/failed outrank delegation)", () => {
		for (const state of ["waiting", "error"] as const) {
			const s = statusReducer(mk({ state }, "agent"), start("a", 10));
			expect(s.state).toBe(state);
			expect(s.activeSubagents).toHaveLength(1);
		}
	});

	it("the tick backstop is suppressed while Subagents are alive", () => {
		const held = run(
			mk({ state: "working", hookDriven: true, lastActivityAt: 0 }, "agent"),
			start("a", 0),
			mainStop(1),
		);
		// Way past HOOK_IDLE_BACKSTOP_MS but before SUBAGENT_SILENCE_MS: still held.
		const s = statusReducer(held, {
			kind: "tick",
			now: HOOK_IDLE_BACKSTOP_MS * 10,
		});
		expect(s.state).toBe("working");
	});

	const HOUR = 60 * 60_000;
	const tick = (now: number): StatusEvent => ({ kind: "tick", now });
	const list = (agentIds: string[], now: number, adds = true): StatusEvent => ({
		kind: "subagentsListed",
		agentIds,
		now,
		adds,
	});
	const seen = (agentId: string, now: number, failing = false) =>
		({ kind: "subagentSeen", agentId, now, failing }) as StatusEvent;
	const listedStart = (id: string, now: number) =>
		({ ...start(id, now), listed: true }) as StatusEvent;
	const ids = (s: StatusState) => s.activeSubagents.map((a) => a.id);

	it("two hours of silence drop a Subagent in every state", () => {
		expect(SUBAGENT_SILENCE_MS).toBe(2 * HOUR);
		const held = run(
			mk({ state: "working" }, "agent"),
			start("a", 0),
			mainStop(1),
		);
		const waiting = statusReducer(held, tick(2 * HOUR));
		expect(waiting.state).toBe("working");
		expect(ids(waiting)).toEqual(["a"]);
		const released = statusReducer(held, tick(2 * HOUR + 1));
		expect(released.state).toBe("ready");
		expect(released.stopHeldForSubagents).toBe(false);
		expect(ids(released)).toEqual([]);

		const error = run(
			mk({ state: "working" }, "agent"),
			start("a", 0),
			{ kind: "hook", transition: "error", now: 1 },
			tick(2 * HOUR + 1),
		);
		expect(error.state).toBe("error");
		expect(ids(error)).toEqual([]);
	});

	it("a sign of life starts the two hours again, and an unknown one does nothing", () => {
		const held = run(
			mk({ state: "working" }, "agent"),
			start("a", 0),
			mainStop(1),
		);
		expect(statusReducer(held, seen("z", HOUR))).toBe(held);
		const s = run(held, seen("a", HOUR), tick(3 * HOUR));
		expect(ids(s)).toEqual(["a"]);
		expect(s.activeSubagents[0].startedAt).toBe(0);
		expect(statusReducer(s, tick(3 * HOUR + 1)).state).toBe("ready");
		// It never changes what the pane shows.
		const done = mk({ state: "waiting", activeSubagents: [sub("a", 0)] });
		expect(statusReducer(done, seen("a", HOUR)).state).toBe("waiting");
	});

	it("a Subagent the Agent lists has no time limit", () => {
		const held = run(
			mk({ state: "working" }, "agent"),
			listedStart("a", 0),
			list(["a"], 1),
			mainStop(1),
			tick(50 * HOUR),
		);
		expect(held.state).toBe("working");
		expect(ids(held)).toEqual(["a"]);
		expect(statusReducer(held, list([], 51 * HOUR)).state).toBe("ready");
	});

	it("one lost hook does not keep a listed Subagent, before any list came", () => {
		const working = run(mk({ state: "working" }, "agent"), listedStart("a", 0));
		// The Turn's end is lost: the Subagent's own stop still drops it.
		const noTurnEnd = run(
			working,
			list([], HOUR, false),
			stop("a"),
			tick(HOUR + HOOK_IDLE_BACKSTOP_MS * 2),
		);
		expect(noTurnEnd.state).toBe("ready");
		// Its stop is lost: the list at the Turn's end drops it.
		const noStop = run(working, list([], HOUR), mainStop(HOUR));
		expect(noStop.state).toBe("ready");
		expect(ids(noStop)).toEqual([]);
		// Neither: no limit applies until a list shows whether the Agent sends
		// one, or a long first Turn would lose a Subagent that runs (ADR-0022).
		expect(ids(statusReducer(working, tick(5 * HOUR)))).toEqual(["a"]);
	});

	it("the user's Esc settles a Kimi Code pane whose Subagent sends no end", () => {
		// Recorded: after Esc come two Interrupts, which may be a Subagent's and
		// so do nothing, and no end of the Subagent's tool call.
		const s = run(
			mk({ state: "working", hookDriven: true }, "agent"),
			start("call_1", 0),
			{ kind: "keystroke", key: "cancel", now: 1000 },
			tick(1000 + CANCEL_QUIET_MS),
		);
		expect(s.state).toBe("idle");
		expect(ids(s)).toEqual([]);
	});

	it("the Agent's list replaces the set, or only removes from it", () => {
		const s = run(
			mk({ state: "working" }, "agent"),
			listedStart("a", 0),
			listedStart("b", 0),
			list(["b", "c"], HOUR),
		);
		expect(ids(s)).toEqual(["b", "c"]);
		expect(s.activeSubagents[0].startedAt).toBe(0);
		expect(ids(statusReducer(s, list(["c", "d"], HOUR, false)))).toEqual(["c"]);
	});

	it("a list that may leave some out drops only those it named before", () => {
		// Claude Code's list holds background work only: the Subagents it runs in
		// the foreground are never in it.
		const s = run(
			mk({ state: "working" }, "agent"),
			listedStart("named", 0),
			list(["named"], 1),
			listedStart("foreground", 2),
		);
		const partial = { ...list([], HOUR), partial: true } as StatusEvent;
		for (const e of [list([], HOUR, false), partial])
			expect(ids(statusReducer(s, e))).toEqual(["foreground"]);
		expect(ids(statusReducer(s, list([], HOUR)))).toEqual([]);
	});

	it("a start that comes after the Turn's end still ends in Ready", () => {
		// Codex and Copilot were seen to send them in that order.
		const late = run(
			mk({ state: "working" }, "agent"),
			mainStop(0),
			start("a", 1),
		);
		expect(late.state).toBe("working");
		expect(late.stopHeldForSubagents).toBe(true);
		expect(statusReducer(late, stop("a")).state).toBe("ready");
	});

	it("a list that adds one puts a finished pane back to Working", () => {
		const s = statusReducer(mk({ state: "ready" }, "agent"), list(["a"], 5));
		expect(s.state).toBe("working");
		// With no Turn of its own it only waits for that one.
		expect(s.stopHeldForSubagents).toBe(true);
		expect(statusReducer(s, list([], 20_000)).state).toBe("ready");
		const waiting = mk({ state: "waiting" }, "agent");
		expect(statusReducer(waiting, list(["a"], 5)).state).toBe("waiting");
		const removed = list(["a"], 5, false);
		expect(statusReducer(mk({ state: "ready" }, "agent"), removed).state).toBe(
			"ready",
		);
	});

	it("a Turn that ends with no list drops nothing, but starts the limit", () => {
		const missing: StatusEvent = { kind: "subagentListMissing" };
		const working = mk({ state: "working" }, "agent");
		const old = run(working, listedStart("a", 0), missing, mainStop(1));
		expect(old.state).toBe("working");
		expect(ids(old)).toEqual(["a"]);
		expect(statusReducer(old, tick(2 * HOUR + 1)).state).toBe("ready");
		// Not once this session has sent one.
		const s = run(
			working,
			listedStart("a", 0),
			list(["a"], 1),
			missing,
			tick(9 * HOUR),
		);
		expect(ids(s)).toEqual(["a"]);
		// A new session is judged again.
		const next = run(
			s,
			{ kind: "hook", transition: "idle", now: 1 },
			missing,
			listedStart("b", 0),
			tick(2 * HOUR + 1),
		);
		expect(ids(next)).toEqual([]);
	});

	it("the first list that misses a Subagent which just started spares it once", () => {
		const s = run(
			mk({ state: "working" }, "agent"),
			listedStart("a", 0),
			list([], SUBAGENT_LIST_GRACE_MS - 1),
			mainStop(SUBAGENT_LIST_GRACE_MS - 1),
		);
		expect(ids(s)).toEqual(["a"]);
		expect(s.state).toBe("working");
		expect(statusReducer(s, list([], SUBAGENT_LIST_GRACE_MS)).state).toBe(
			"ready",
		);
		expect(statusReducer(s, tick(2 * HOUR + 1)).state).toBe("ready");
		const named = run(s, list(["a"], 10_000), tick(9 * HOUR));
		expect(ids(named)).toEqual(["a"]);
		const late = run(
			mk({ state: "working" }, "agent"),
			listedStart("a", 0),
			list([], SUBAGENT_LIST_GRACE_MS),
		);
		expect(ids(late)).toEqual([]);
	});

	it("a failure notice drops the one Subagent that was failing", () => {
		const failed: StatusEvent = { kind: "subagentFailed" };
		const both = run(
			mk({ state: "working" }, "agent"),
			start("a", 0),
			start("b", 0),
			seen("a", 1, true),
		);
		expect(ids(statusReducer(both, failed))).toEqual(["b"]);
		// Two fit: neither goes. It recovered: it stays.
		expect(ids(run(both, seen("b", 2, true), failed))).toEqual(["a", "b"]);
		expect(ids(run(both, seen("a", 2), failed))).toEqual(["a", "b"]);
	});

	it("StopFailure while Subagents run goes Error and stays Error when drained", () => {
		let s = run(mk({ state: "working" }, "agent"), start("a", 0), {
			kind: "hook",
			transition: "error",
			now: 1,
		});
		expect(s.state).toBe("error");
		expect(s.stopHeldForSubagents).toBe(false);
		s = statusReducer(s, stop("a"));
		expect(s.state).toBe("error");
		expect(s.activeSubagents).toHaveLength(0);
	});

	it("a new prompt clears the hold but keeps the set; the next Stop re-holds", () => {
		let s = run(mk({ state: "working" }, "agent"), start("a", 0), mainStop(1), {
			kind: "hook",
			transition: "working",
			now: 2,
			startsTurn: true,
		});
		expect(s.state).toBe("working");
		expect(s.stopHeldForSubagents).toBe(false);
		expect(s.activeSubagents).toHaveLength(1);
		s = statusReducer(s, mainStop(3));
		expect(s.state).toBe("working");
		expect(s.stopHeldForSubagents).toBe(true);
	});

	it("answering a Subagent's question keeps the hold", () => {
		const asked = run(
			mk({ state: "working" }, "agent"),
			start("a", 0),
			mainStop(1),
			{ kind: "hook", transition: "waiting", now: 2 },
		);
		for (const answer of [
			{ kind: "keystroke", key: "answer", now: 3 },
			{ kind: "hook", transition: "working", now: 3, startsTurn: false },
			{ kind: "hook", transition: "resume", now: 3 },
		] as StatusEvent[]) {
			const s = statusReducer(asked, answer);
			expect(s.state).toBe("working");
			expect(s.stopHeldForSubagents).toBe(true);
			expect(statusReducer(s, stop("a")).state).toBe("ready");
		}
	});

	it("the limit runs in Waiting and Error too, for each Subagent by itself", () => {
		for (const transition of ["waiting", "error"] as const) {
			const s = run(
				mk({ state: "working" }, "agent"),
				start("a", 0),
				start("b", 10),
				{ kind: "hook", transition, now: 11 },
				{ kind: "tick", now: SUBAGENT_SILENCE_MS + 1 },
			);
			expect(s.state).toBe(transition);
			expect(s.activeSubagents.map((a) => a.id)).toEqual(["b"]);
		}
	});

	it("forgetting Subagents empties the set and releases a held Stop", () => {
		const forget: StatusEvent = { kind: "subagentsForgotten" };
		const busy = run(
			mk({ state: "working" }, "agent"),
			start("a", 0),
			start("b", 0),
		);
		const mid = statusReducer(busy, forget);
		expect(mid.state).toBe("working");
		expect(mid.activeSubagents).toHaveLength(0);

		const done = run(busy, mainStop(1), forget);
		expect(done.state).toBe("ready");
		expect(done.stopHeldForSubagents).toBe(false);

		const none = mk({ state: "working" }, "agent");
		expect(statusReducer(none, forget)).toBe(none);
	});

	it("acknowledging a Turn failure clears set and hold (ADR-0022/0026)", () => {
		// A failed Turn has no tail worth tracking, and an orphaned set would
		// hold the NEXT Turn's Stop as Working until SUBAGENT_SILENCE_MS.
		const failed = run(mk({ state: "working" }, "agent"), start("a", 0), {
			kind: "hook",
			transition: "error",
			now: 1,
		});
		expect(failed.activeSubagents).toHaveLength(1);

		const acked = statusReducer(failed, { kind: "clearError" });
		expect(acked.state).toBe("idle");
		expect(acked.activeSubagents).toHaveLength(0);
		expect(acked.stopHeldForSubagents).toBe(false);
	});

	it("acknowledging a Mid-turn failure KEEPS the set — the Turn continues", () => {
		const s = run(mk({ state: "working" }, "agent"), start("a", 0), {
			kind: "hook",
			transition: "errorMidTurn",
			now: 1,
		});
		expect(s.state).toBe("error");
		const acked = statusReducer(s, { kind: "clearError" });
		expect(acked.state).toBe("working");
		expect(acked.activeSubagents).toHaveLength(1);
	});

	it("a real PTY exit (recordError / recordExitSuccess) clears set and hold", () => {
		for (const kind of ["recordError", "recordExitSuccess"] as const) {
			const s = run(
				mk({ state: "working" }, "agent"),
				start("a", 0),
				mainStop(1),
				{ kind },
			);
			expect(s.state).toBe(kind === "recordError" ? "error" : "ready");
			expect(s.activeSubagents).toHaveLength(0);
			expect(s.stopHeldForSubagents).toBe(false);
		}
	});

	it("agentExited / ptyExited / ESC-cancel clear set and hold", () => {
		const held = () =>
			run(mk({ state: "working" }, "agent"), start("a", 0), mainStop(1));

		const ended = statusReducer(held(), { kind: "agentExited" });
		expect(ended.activeSubagents).toHaveLength(0);
		expect(ended.stopHeldForSubagents).toBe(false);

		const exited = statusReducer(held(), { kind: "ptyExited", code: 0 });
		expect(exited.activeSubagents).toHaveLength(0);
		expect(exited.stopHeldForSubagents).toBe(false);

		const escaped = run(
			held(),
			{ kind: "keystroke", key: "cancel", now: 2 },
			{ kind: "tick", now: 3002 },
		);
		expect(escaped.state).toBe("idle");
		expect(escaped.activeSubagents).toHaveLength(0);
		expect(escaped.stopHeldForSubagents).toBe(false);
	});

	it("a late stop after the release never resurrects state", () => {
		const s = run(
			mk({ state: "working" }, "agent"),
			start("a", 0),
			mainStop(1),
			stop("a"),
			{ kind: "focus" }, // user acknowledges → idle
			stop("a"), // straggler duplicate
		);
		expect(s.state).toBe("idle");
	});
});

describe("statusReducer — mid-turn failure acknowledgement (ADR-0026)", () => {
	const midTurnFail = (now = 1): StatusEvent => ({
		kind: "hook",
		transition: "errorMidTurn",
		now,
	});
	const turnFail = (now = 1): StatusEvent => ({
		kind: "hook",
		transition: "error",
		now,
	});

	it("remembers Working and restores it on acknowledgement", () => {
		const failed = statusReducer(
			mk({ state: "working", workingSince: 10, lastActivityAt: 20 }, "agent"),
			midTurnFail(),
		);
		expect(failed.state).toBe("error");
		expect(failed.preErrorState).toBe("working");
		expect(failed.hookDriven).toBe(true);

		const acked = statusReducer(failed, { kind: "clearError" });
		expect(acked.state).toBe("working");
		expect(acked.preErrorState).toBeNull();
		// Deliberately NOT refreshed — a silent agent must hit the backstop
		// promptly rather than 30s after the click.
		expect(acked.workingSince).toBe(10);
		expect(acked.lastActivityAt).toBe(20);
	});

	it("survives the click compound (clearError → markIdle)", () => {
		// This is the real code path: terminalManager's mousedown handler and the
		// keystroke fallthrough both clear then markIdle. markIdle must not undo
		// the restore.
		const s = run(mk({ state: "working" }, "agent"), midTurnFail(), {
			kind: "click",
		});
		expect(s.state).toBe("working");
	});

	it("remembers Waiting and restores it, held by markIdle", () => {
		const failed = statusReducer(
			mk({ state: "waiting" }, "agent"),
			midTurnFail(),
		);
		expect(failed.preErrorState).toBe("waiting");

		const acked = statusReducer(failed, { kind: "clearError" });
		expect(acked.state).toBe("waiting");
		expect(statusReducer(acked, { kind: "focus" }).state).toBe("waiting");
	});

	it("a click restores Waiting rather than dismissing it", () => {
		// `click` is markIdle(clearError(s)) and markIdle holds a Waiting agent,
		// so the restore survives. That is the honest outcome — the Agent really
		// is still blocked on the user, and a click is not an answer.
		const s = run(mk({ state: "waiting" }, "agent"), midTurnFail(), {
			kind: "click",
		});
		expect(s.state).toBe("waiting");
	});

	it("records nothing from Idle, or from a shell", () => {
		// Idle is an observed intent — an ESC-cancel, an authoritative idle hook, or
		// an ESC-dismissed Waiting. A late failure must not put the spinner back.
		const s = statusReducer(mk({ state: "idle" }, "agent"), midTurnFail());
		expect(s.preErrorState).toBeNull();
		expect(statusReducer(s, { kind: "clearError" }).state).toBe("idle");

		// Shell-mode PTYs have no Turn, so there is nothing to return to.
		const shell = statusReducer(
			mk({ state: "working" }, "shell"),
			midTurnFail(),
		);
		expect(shell.preErrorState).toBeNull();
		expect(statusReducer(shell, { kind: "clearError" }).state).toBe("idle");
	});

	it("treats Ready as Working — the backstop only guessed the Turn ended", () => {
		// The one way a hook-driven pane reaches Ready without a turn-finished hook
		// is the 30s idle backstop (ADR-0027). A turn-continuing failure is proof
		// that guess was wrong, so acknowledging it returns to Working rather than
		// resting at Idle mid-Turn.
		const s = statusReducer(mk({ state: "ready" }, "agent"), midTurnFail());
		expect(s.preErrorState).toBe("working");
		expect(statusReducer(s, { kind: "clearError" }).state).toBe("working");
	});

	it("re-fires the backstop if the Agent really had fallen silent", () => {
		// Restoring Working is safe precisely because it is not permanent: the
		// restore deliberately does not refresh lastActivityAt, so a genuinely
		// silent agent flips back to Ready on the very next tick.
		const s = run(
			mk({ state: "ready", lastActivityAt: 1_000 }, "agent"),
			midTurnFail(2_000),
			{ kind: "clearError" },
		);
		expect(s.state).toBe("working");
		expect(
			statusReducer(s, { kind: "tick", now: 1_000 + HOOK_IDLE_BACKSTOP_MS + 1 })
				.state,
		).toBe("ready");
	});

	it("a Turn failure still goes to Idle even from Working", () => {
		const s = run(mk({ state: "working" }, "agent"), turnFail(), {
			kind: "clearError",
		});
		expect(s.state).toBe("idle");
	});

	it("the memory cannot go stale across a second failure", () => {
		// Mid-turn failure → acknowledged → a later Turn failure must land on Idle,
		// not resurrect the first failure's memory.
		const s = run(
			mk({ state: "working" }, "agent"),
			midTurnFail(1),
			{ kind: "clearError" },
			turnFail(2),
			{ kind: "clearError" },
		);
		expect(s.state).toBe("idle");
	});

	it("a second mid-turn failure keeps the first one's memory", () => {
		// Two failures with no acknowledgement between them: the second must not
		// re-derive the memory from `s.state`, which is already "error" by then.
		const s = run(
			mk({ state: "working" }, "agent"),
			midTurnFail(1),
			midTurnFail(2),
		);
		expect(s.preErrorState).toBe("working");
		expect(statusReducer(s, { kind: "clearError" }).state).toBe("working");
	});

	it("a mid-turn failure on top of a Turn failure still rests at Idle", () => {
		const s = run(
			mk({ state: "working" }, "agent"),
			turnFail(1),
			midTurnFail(2),
		);
		expect(s.preErrorState).toBeNull();
		expect(statusReducer(s, { kind: "clearError" }).state).toBe("idle");
	});

	it("a keystroke acknowledges a mid-turn failure like terminalManager does", () => {
		// The reducer is the single home for every transition, so its keystroke
		// path must not drift from terminalManager's onData.
		const answered = run(mk({ state: "waiting" }, "agent"), midTurnFail(1), {
			kind: "keystroke",
			key: "answer",
			now: 2,
		});
		expect(answered.state).toBe("working");

		// A Cancel key on a restored Waiting starts a Cancel check.
		const dismissed = run(mk({ state: "waiting" }, "agent"), midTurnFail(1), {
			kind: "keystroke",
			key: "cancel",
			now: 2,
		});
		expect(dismissed.state).toBe("waiting");
		expect(dismissed.cancelCheckSince).toBe(2);

		// A Cancel key on a restored Working starts one too.
		const cancelled = run(mk({ state: "working" }, "agent"), midTurnFail(1), {
			kind: "keystroke",
			key: "cancel",
			now: 2,
		});
		expect(cancelled.state).toBe("working");
		expect(cancelled.cancelCheckSince).toBe(2);

		// A Turn failure has no memory, so a keystroke still rests at Idle.
		const turnFailed = run(mk({ state: "working" }, "agent"), turnFail(1), {
			kind: "keystroke",
			key: "other",
			now: 2,
		});
		expect(turnFailed.state).toBe("idle");
	});

	it("every route out of Error clears the memory", () => {
		const failed = statusReducer(
			mk({ state: "working" }, "agent"),
			midTurnFail(),
		);
		const routes: StatusEvent[] = [
			{ kind: "hook", transition: "working", now: 5 },
			{ kind: "hook", transition: "ready", now: 5 },
			{ kind: "hook", transition: "waiting", now: 5 },
			{ kind: "hook", transition: "idle", now: 5 },
			{ kind: "recordOutput", now: 5 },
			{ kind: "recordExitSuccess" },
			{ kind: "recordError" },
		];
		for (const e of routes) {
			expect(statusReducer(failed, e).preErrorState).toBeNull();
		}
	});

	it("the idle backstop still fires on a restored-but-silent agent", () => {
		const acked = run(
			mk({ state: "working", workingSince: 0, lastActivityAt: 0 }, "agent"),
			midTurnFail(1),
			{ kind: "clearError" },
		);
		expect(acked.state).toBe("working");
		const ticked = statusReducer(acked, {
			kind: "tick",
			now: HOOK_IDLE_BACKSTOP_MS + 1,
		});
		expect(ticked.state).toBe("ready");
	});

	it("clearError does not mutate its input", () => {
		const failed = statusReducer(
			mk({ state: "working" }, "agent"),
			midTurnFail(),
		);
		const copy = structuredClone(failed);
		statusReducer(failed, { kind: "clearError" });
		expect(failed).toEqual(copy);
	});
});

describe("statusReducer — Title status (ADR-0047)", () => {
	const agent = (o: Partial<StatusState> = {}) => mk(o, "agent");

	it("title Working opens Working and silences the heuristic", () => {
		const s = run(agent(), {
			kind: "title",
			status: "working",
			now: 100,
			startsTurn: true,
		});
		expect(s.state).toBe("working");
		expect(s.hookDriven).toBe(true);
		expect(s.titleHeld).toBe(true);
		expect(s.workingSince).toBe(100);
	});

	it("title Waiting shows Waiting", () => {
		const s = run(agent({ state: "working" }), {
			kind: "title",
			status: "waiting",
			now: 1,
		});
		expect(s.state).toBe("waiting");
		expect(s.titleHeld).toBe(true);
	});

	it("a held title suppresses the idle backstop", () => {
		const s = run(
			agent(),
			{ kind: "title", status: "working", now: 0 },
			{ kind: "tick", now: HOOK_IDLE_BACKSTOP_MS * 10 },
		);
		expect(s.state).toBe("working");
	});

	it("a plain title only releases the hold — the backstop is back", () => {
		const s = run(
			agent(),
			{ kind: "title", status: "working", now: 0 },
			{ kind: "title", status: "none", now: 1 },
		);
		expect(s.state).toBe("working");
		expect(s.titleHeld).toBe(false);
		expect(
			run(s, { kind: "tick", now: HOOK_IDLE_BACKSTOP_MS + 10 }).state,
		).toBe("ready");
	});

	it("turn-finished hook then grace expiry stays Ready", () => {
		const s = run(
			agent(),
			{ kind: "title", status: "working", now: 0 },
			{ kind: "hook", transition: "ready", now: 5 },
			{ kind: "title", status: "none", now: 6 },
			{ kind: "titleTurnEnded", now: 1 },
		);
		expect(s.state).toBe("ready");
	});

	it("no turn-finished hook: grace expiry lands on Idle (cancel or failure)", () => {
		const working = run(
			agent(),
			{ kind: "title", status: "working", now: 0 },
			{ kind: "title", status: "none", now: 6 },
			{ kind: "titleTurnEnded", now: 1 },
		);
		expect(working.state).toBe("idle");
		const waiting = run(
			agent(),
			{ kind: "title", status: "waiting", now: 0 },
			{ kind: "title", status: "none", now: 6 },
			{ kind: "titleTurnEnded", now: 1 },
		);
		expect(waiting.state).toBe("idle");
	});

	it("ignores titles outside agent mode, and agent exit drops the hold", () => {
		expect(run(mk(), { kind: "title", status: "working", now: 0 }).state).toBe(
			"idle",
		);
		const exited = run(
			agent(),
			{ kind: "title", status: "working", now: 0 },
			{ kind: "agentExited" },
		);
		expect(exited.titleHeld).toBe(false);
	});

	it("PTY exit drops the hold too", () => {
		const s = run(
			agent(),
			{ kind: "title", status: "working", now: 0 },
			{ kind: "ptyExited", code: 0 },
		);
		expect(s.titleHeld).toBe(false);
	});
});

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-notification", () => ({
	sendNotification: vi.fn(),
	onAction: vi.fn(),
}));

import {
	__captureStatusOpsForTests,
	type HostPaneAgent,
	type StatusView,
	sendStatusOp,
} from "../../lib/statusSync";
import {
	applyRustUpdate,
	type StatusChange,
	subscribeStatusChange,
	usePtyActivityStore,
} from "../ptyActivityStore";
import { useWorkspaceStore } from "../workspaceStore";

vi.mock("../../lib/statusSync", async (orig) => {
	const real = await orig<typeof import("../../lib/statusSync")>();
	return { ...real, sendStatusOp: vi.fn(real.sendStatusOp) };
});

describe("an Agent Rust found by its hook", () => {
	it("is recorded for the PTY without touching its status", () => {
		const s = usePtyActivityStore.getState();
		s.initPty("h", "shell");
		const before = usePtyActivityStore.getState().activities.h;
		s.noteAgentFromHost("h", "claude");
		const after = usePtyActivityStore.getState();
		expect(after.agentPtyIds.has("h")).toBe(true);
		expect(after.detectedAgentIds.h).toBe("claude");
		// Rust applied the status half; its update follows on its own.
		expect(after.activities.h).toBe(before);
	});
});

describe("which Agent a PTY runs", () => {
	it("is sent to Rust whenever it changes, for its Title status", () => {
		const ops: unknown[] = [];
		__captureStatusOpsForTests((op) => {
			if (op.op === "agent") ops.push(op);
		});
		try {
			const s = usePtyActivityStore.getState();
			s.initPty("v", "shell");
			s.setAgentPty("v", "vibe");
			s.noteAgentFromHost("v", "vibe");
			s.clearAgentPty("v");
			expect(ops).toEqual([
				{ op: "agent", ptyId: "v", agentId: "vibe" },
				{ op: "agent", ptyId: "v", agentId: null },
			]);
		} finally {
			__captureStatusOpsForTests(null);
		}
	});
});

describe("an Agent's end Rust read from the shell", () => {
	it("is forgotten for the PTY without touching its status", () => {
		const s = usePtyActivityStore.getState();
		s.initPty("x", "shell");
		s.noteAgentFromHost("x", "claude");
		const before = usePtyActivityStore.getState().activities.x;
		s.noteAgentExitFromHost("x");
		const after = usePtyActivityStore.getState();
		expect(after.agentPtyIds.has("x")).toBe(false);
		expect(after.detectedAgentIds.x).toBeUndefined();
		expect(after.activities.x).toBe(before);
	});
});

describe("the Agent of a PTY this Window attaches to (ABUNDIO-63)", () => {
	const s = () => usePtyActivityStore.getState();
	const view = (mode: "agent" | "shell", more: Partial<StatusView> = {}) => ({
		state: "idle" as const,
		mode,
		hookDriven: mode === "agent",
		shellCommandRunning: false,
		workingSince: null,
		lastActivityAt: null,
		activeSubagents: [],
		stopHeldForSubagents: false,
		preErrorState: null,
		titleHeld: false,
		...more,
	});
	const claude: HostPaneAgent = {
		state: "running",
		agentId: "claude",
		sessionId: "s1",
	};
	let seq = 0;
	let ops: unknown[] = [];
	let sent: Parameters<typeof applyRustUpdate>[2][] = [];
	let pty = "";

	/** Rust's answer to the `init` numbered `init` of this test. */
	const answer = (
		agent: HostPaneAgent,
		v: StatusView,
		init = 0,
		at = ++seq,
	) => {
		applyRustUpdate(
			{ ptyId: pty, seq: at, view: v, change: null, agent },
			false,
			sent[init],
		);
	};
	const known = () => [s().agentPtyIds.has(pty), s().detectedAgentIds[pty]];

	beforeEach(() => {
		pty = `attach-${++seq}`;
		ops = [];
		sent = [];
		vi.mocked(sendStatusOp).mockImplementation((op) => {
			if (op.op === "init") sent.push(op);
			else ops.push(op);
		});
		useWorkspaceStore.setState({
			workspaces: [
				{
					id: "ws",
					tabs: [
						{
							id: "t",
							layoutJson: JSON.stringify({
								type: "terminal",
								id: "pane",
								ptyId: "",
								agentId: "saved",
							}),
						},
					],
				},
			] as never,
		});
		s().initPty(pty);
		s().registerPane("pane", pty);
	});
	afterEach(() => {
		vi.mocked(sendStatusOp).mockReset();
		vi.restoreAllMocks();
	});

	it("is taken without telling Rust, a Turn start or a notification", () => {
		const changes: StatusChange[] = [];
		const off = subscribeStatusChange((c) => changes.push(c));
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		applyRustUpdate(
			{
				ptyId: pty,
				seq: ++seq,
				view: view("agent", { state: "working", workingSince: 5 }),
				change: null,
				agent: claude,
				// What Rust saw last, before this Window came.
				hostSeq: seq - 1,
				hostCause: {
					kind: "hook",
					transition: "working",
					now: 5,
					startsTurn: true,
				},
			},
			false,
			sent[0],
		);
		off();
		expect(known()).toEqual([true, "claude"]);
		expect(ops).toEqual([]);
		expect(changes).toHaveLength(1);
		expect(changes[0]).toMatchObject({ attached: true });
		expect(warn).not.toHaveBeenCalled();
		// The next one is news again.
		applyRustUpdate(
			{
				ptyId: pty,
				seq: ++seq,
				view: view("agent", { state: "ready" }),
				change: null,
			},
			true,
		);
		expect(s().activities[pty].state).toBe("ready");
	});

	it("is no news when its Host comes back either", () => {
		answer(claude, view("agent"));
		const changes: StatusChange[] = [];
		const off = subscribeStatusChange((c) => changes.push(c));
		s().initPty(pty, undefined, { back: true });
		// It started a Turn while this Window was away.
		const hook = {
			kind: "hook" as const,
			transition: "working" as const,
			now: 5,
			startsTurn: true,
		};
		const hostSeq = ++seq;
		const working = view("agent", { state: "working", workingSince: 5 });
		const update = (more: object) => ({
			ptyId: pty,
			seq: ++seq,
			view: working,
			change: null,
			hostSeq,
			hostCause: hook,
			...more,
		});
		applyRustUpdate(update({ agent: claude }), false, sent[1]);
		expect(changes.map((c) => c.attached)).toEqual([true]);
		// Nor when a later answer still names it.
		applyRustUpdate(update({}), false);
		expect(changes).toHaveLength(1);
		// One that starts after the answer is news.
		applyRustUpdate(update({ hostSeq: seq + 1 }), false);
		off();
		expect(changes).toHaveLength(2);
		expect(changes[1].attached).toBeUndefined();
	});

	it("is taken when the view already equals Rust's", () => {
		answer({ state: "unknown" }, view("agent"));
		s().noteAgentExitFromHost(pty);
		s().initPty(pty);
		answer(claude, view("agent"), 1);
		expect(known()).toEqual([true, "claude"]);
	});

	it("is the pane's saved one while Rust does not know which", () => {
		answer({ state: "running", agentId: null, sessionId: null }, view("agent"));
		expect(known()).toEqual([true, "saved"]);
	});

	it("is nothing for a plain shell", () => {
		answer({ state: "unknown" }, view("shell"));
		expect(known()).toEqual([false, undefined]);
	});

	it("keeps an Agent its Host's list does not have", () => {
		answer(
			{ state: "running", agentId: "not-listed", sessionId: null },
			view("agent"),
		);
		expect(known()).toEqual([true, "not-listed"]);
	});

	it("is left to the shell when it exits while this Window is there", () => {
		answer(claude, view("agent"));
		s().initPty(pty);
		answer({ state: "exited" }, view("shell"), 1);
		// Its `command_end` is still to come, and forgets the pane's Agent.
		expect(known()).toEqual([true, "claude"]);
	});

	it("goes when it exited while this Window was away", () => {
		answer(claude, view("agent"));
		s().initPty(pty, undefined, { back: true });
		answer({ state: "exited" }, view("shell"), 1);
		expect(known()).toEqual([false, undefined]);
		expect(ops).toEqual([]);
	});

	it("asks again for the Orchestrator's when that exited meanwhile", () => {
		const stamp = vi.fn();
		useWorkspaceStore.setState((w) => ({
			stampAgentOnPane: stamp,
			workspaces: w.workspaces.map((ws) => ({
				...ws,
				kind: "orchestrator" as const,
				tabs: ws.tabs.map((t) => ({
					...t,
					layoutJson: JSON.stringify({
						type: "terminal",
						id: "pane",
						ptyId: "",
						agentId: "claude",
						agentHandle: "Orchestrator",
					}),
				})),
			})),
		}));
		answer({ state: "exited" }, view("shell"));
		expect(stamp).toHaveBeenCalledWith("pane", undefined);
	});

	it("says so when it is as before but things happened meanwhile", () => {
		answer(claude, view("agent"));
		const changes: StatusChange[] = [];
		const off = subscribeStatusChange((c) => changes.push(c));
		s().initPty(pty, undefined, { back: true });
		const hostSeq = ++seq;
		applyRustUpdate(
			{
				ptyId: pty,
				seq: ++seq,
				view: view("agent"),
				change: null,
				hostSeq,
				hostCause: { kind: "hook", transition: "ready", now: 5 },
				agent: claude,
			},
			false,
			sent[1],
		);
		off();
		expect(changes.map((c) => c.attached)).toEqual([true]);
	});

	it("never overwrites what this Window heard after it asked", () => {
		// A hook of another Agent, then an exit, overtake the answer.
		s().noteAgentFromHost(pty, "codex");
		answer(claude, view("agent"));
		expect(known()).toEqual([true, "codex"]);
		s().initPty(pty);
		s().noteAgentExitFromHost(pty);
		answer(claude, view("agent"), 1);
		expect(known()).toEqual([false, undefined]);
	});

	it("is dropped when a newer status says otherwise", () => {
		const old = ++seq;
		applyRustUpdate(
			{ ptyId: pty, seq: ++seq, view: view("shell"), change: null },
			true,
		);
		answer(claude, view("agent"), 0, old);
		expect(known()).toEqual([false, undefined]);
	});
});

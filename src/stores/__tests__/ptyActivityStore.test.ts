// @vitest-environment jsdom
import { sendNotification } from "@tauri-apps/plugin-notification";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PaneNode, Tab, WorkspaceWithTabs } from "../../lib/types";
import {
	backstopRule,
	collectPtyIds,
	computePtyDotStatus,
	computeTabRollups,
	computeWorkspaceRollups,
	decodeRollups,
	decodeSubagentsByState,
	dotStatusLabel,
	encodeRollups,
	getLastOutputAt,
	mergeRollups,
	mostUrgentStatus,
	noteCancelCheckOutput,
	type PtyActivityEntry,
	peekPreErrorState,
	rollupDotStatus,
	rollupTooltip,
	type StatusCounts,
	selectErrorAgentCount,
	selectErrorShellCount,
	selectIdleAgentCount,
	selectIdleShellCount,
	selectReadyAgentCount,
	selectSubagentsByState,
	selectWaitingAgentCount,
	selectWorkingAgentCount,
	selectWorkingShellCount,
	touchLastOutput,
	usePtyActivityStore,
} from "../ptyActivityStore";
import { useWorkspaceStore } from "../workspaceStore";

vi.mock("@tauri-apps/plugin-notification", () => ({
	sendNotification: vi.fn(),
}));

vi.mock("../../lib/notificationRouter", () => ({
	findPaneLocation: vi.fn(() => ({
		workspaceId: "ws-1",
		tabId: "tab-1",
	})),
	isPaneVisible: vi.fn(() => false),
}));

const focusMock = vi.hoisted(() => ({ blurredMs: 10_000 as number | null }));
vi.mock("../../lib/windowFocus", () => ({
	isAppWindowFocused: () => document.hasFocus(),
	getWindowBlurredMs: () => (document.hasFocus() ? null : focusMock.blurredMs),
	addWindowFocusListener: () => () => {},
	NOTIFICATION_BLUR_THRESHOLD_MS: 3000,
}));

function resetStore() {
	usePtyActivityStore.setState({
		activities: {},
		titles: {},
		panePtyMap: {},
		openedWorkspaceIds: new Set(),
		agentPtyIds: new Set(),
	});
}

function seedWorkspace(id: string, name: string) {
	const ws: WorkspaceWithTabs = {
		id,
		name,
		rootFolder: `/tmp/${id}`,
		agentPresetsJson: "{}",
		fileTabsJson: "[]",
		baseBranch: null,
		lastBranch: null,
		position: 0,
		profileId: "p-default",
		createdAt: 0,
		updatedAt: 0,
		worktreeSetupCommands: "",
		tabs: [],
	};
	useWorkspaceStore.setState({ workspaces: [ws] });
}

beforeEach(() => {
	resetStore();
	useWorkspaceStore.setState({ workspaces: [] });
});

describe("store actions", () => {
	describe("Cancel check without Rust (ADR-0069)", () => {
		afterEach(() => {
			vi.useRealTimers();
		});
		const start = (state: "active" | "waiting") => {
			vi.setSystemTime(10_000);
			const st = usePtyActivityStore.getState();
			st.initPty("pty-c", "agent");
			st.applyHookEvent("pty-c", state);
			st.cancelKey("pty-c");
		};
		const stateOf = () =>
			usePtyActivityStore.getState().activities["pty-c"].state;

		it("a Cancel key keeps the pane as it was", () => {
			start("active");
			expect(stateOf()).toBe("active");
		});

		it("output 3 s+ after the key lifts a Waiting pane to Working", () => {
			start("waiting");
			noteCancelCheckOutput("pty-c", 10_500);
			expect(stateOf()).toBe("waiting");
			noteCancelCheckOutput("pty-c", 13_500);
			expect(stateOf()).toBe("active");
		});

		it("does nothing without a running check", () => {
			vi.setSystemTime(10_000);
			const st = usePtyActivityStore.getState();
			st.initPty("pty-c", "agent");
			st.applyHookEvent("pty-c", "waiting");
			noteCancelCheckOutput("pty-c", 20_000);
			expect(stateOf()).toBe("waiting");
		});
	});

	it("initPty creates an idle entry", () => {
		usePtyActivityStore.getState().initPty("pty-1");
		const entry = usePtyActivityStore.getState().activities["pty-1"];
		expect(entry.state).toBe("idle");
		expect(entry.hasEverReceivedOutput).toBe(true);
		expect(entry.lastOutputAt).toBeNull();
	});

	it("initPty is idempotent", () => {
		const { initPty, recordOutput } = usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		initPty("pty-1");
		// Should still be active, not reset to idle
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"active",
		);
	});

	it("recordOutput transitions to active", () => {
		const { initPty, recordOutput } = usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		const entry = usePtyActivityStore.getState().activities["pty-1"];
		expect(entry.state).toBe("active");
		expect(entry.lastOutputAt).not.toBeNull();
	});

	it("recordOutput when already active updates lastOutputAt in external map", () => {
		const { initPty, recordOutput } = usePtyActivityStore.getState();
		initPty("pty-1");
		vi.setSystemTime(1000);
		recordOutput("pty-1");
		vi.setSystemTime(2000);
		recordOutput("pty-1");
		// Hot-path: lastOutputAt is stored in module-level Map (not Zustand state)
		// to avoid re-renders. Zustand state retains the value from the initial transition.
		const entry = usePtyActivityStore.getState().activities["pty-1"];
		expect(entry.lastOutputAt).toBe(1000);
		// The external map has the updated value
		expect(getLastOutputAt("pty-1")).toBe(2000);
	});

	it("markIdle transitions to idle", () => {
		const { initPty, recordOutput, markIdle } = usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		markIdle("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"idle",
		);
	});

	it("markIdle is no-op when already idle", () => {
		const { initPty, markIdle } = usePtyActivityStore.getState();
		initPty("pty-1");
		markIdle("pty-1"); // should not throw
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"idle",
		);
	});

	it("recordError transitions to error", () => {
		const { initPty, recordError } = usePtyActivityStore.getState();
		initPty("pty-1");
		recordError("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"error",
		);
	});

	it("markIdle does not override error state", () => {
		const { initPty, recordError, markIdle } = usePtyActivityStore.getState();
		initPty("pty-1");
		recordError("pty-1");
		markIdle("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"error",
		);
	});

	it("markIdle does not override active state in agent mode", () => {
		const { initPty, recordOutput, setAgentPty, markIdle } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		setAgentPty("pty-1");
		recordOutput("pty-1");
		// Simulates a workspace switch / focus change while the agent is still
		// streaming — must NOT clear the in-progress active state.
		markIdle("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"active",
		);
	});

	it("markIdle does not override active state while a shell command is running", () => {
		const { initPty, recordOutput, markIdle, setShellCommandRunning } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		setShellCommandRunning("pty-1", true);
		// Workspace-switch focus reassertion / mousedown / keystroke must not
		// flip a long-running shell command's dot back to idle.
		markIdle("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"active",
		);
		// And once the command actually finishes, markIdle works again.
		setShellCommandRunning("pty-1", false);
		markIdle("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"idle",
		);
	});

	it("keeps shellCommandRunning on the entry across events that project an otherwise-identical entry", () => {
		// The projection skips the set() when the entry is unchanged. If
		// `shellCommandRunning` were left out of that comparison — or out of the
		// projection — the store's copy would go stale while the reducer's stayed
		// fresh, and the close confirmations would stop seeing a busy terminal
		// even as the pane still drew cyan. That drift is what moving the field
		// onto the entry exists to remove (ADR-0034).
		const { initPty, recordOutput, setShellCommandRunning } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		setShellCommandRunning("pty-1", true);

		// Working → Working: nothing else about the entry moves.
		recordOutput("pty-1");
		const entry = usePtyActivityStore.getState().activities["pty-1"];
		expect(entry.state).toBe("active");
		expect(entry.shellCommandRunning).toBe(true);
	});

	it("clears shellCommandRunning when the PTY is detected as an agent", () => {
		// Agent mode never emits shell-integration command_end, so a flag left
		// set here would pin the pane Working forever.
		const { initPty, recordOutput, setShellCommandRunning, setAgentPty } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		setShellCommandRunning("pty-1", true);
		setAgentPty("pty-1", "claude");
		expect(
			usePtyActivityStore.getState().activities["pty-1"].shellCommandRunning,
		).toBe(false);
	});

	it("markIdle still clears ready state in agent mode", () => {
		const { initPty, setAgentPty, recordExitSuccess, markIdle } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		setAgentPty("pty-1");
		recordExitSuccess("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"ready",
		);
		markIdle("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"idle",
		);
	});

	it("clearError transitions error to idle", () => {
		const { initPty, recordError, clearError } = usePtyActivityStore.getState();
		initPty("pty-1");
		recordError("pty-1");
		clearError("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"idle",
		);
	});

	it("clearError is no-op when not in error state", () => {
		const { initPty, recordOutput, clearError } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		clearError("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"active",
		);
	});

	it("registerPane / removePane", () => {
		const { registerPane, removePane, setTitle } =
			usePtyActivityStore.getState();
		registerPane("pane-1", "pty-1");
		setTitle("pane-1", "bash");
		expect(usePtyActivityStore.getState().panePtyMap["pane-1"]).toBe("pty-1");
		expect(usePtyActivityStore.getState().titles["pane-1"]).toBe("bash");

		removePane("pane-1");
		expect(usePtyActivityStore.getState().panePtyMap["pane-1"]).toBeUndefined();
		expect(usePtyActivityStore.getState().titles["pane-1"]).toBeUndefined();
	});

	it("setTitle skips update for same title", () => {
		const { setTitle } = usePtyActivityStore.getState();
		setTitle("pane-1", "bash");
		const stateBefore = usePtyActivityStore.getState();
		setTitle("pane-1", "bash");
		// No new state object should have been created
		expect(usePtyActivityStore.getState().titles).toBe(stateBefore.titles);
	});

	it("markWorkspaceOpened remembers a Workspace only when it is new to the set (ADR-0052)", async () => {
		const { workspaces } = await import("../../lib/ipc");
		const spy = vi
			.spyOn(workspaces, "setRestoreOpened")
			.mockResolvedValue(undefined);
		usePtyActivityStore.getState().markWorkspaceOpened("r1");
		usePtyActivityStore.getState().markWorkspaceOpened("r1");
		// Writes are queued per row, so they start a microtask later.
		await vi.waitFor(() => expect(spy).toHaveBeenCalled());
		await new Promise((r) => setTimeout(r, 0));
		expect(spy).toHaveBeenCalledTimes(1);
		expect(spy).toHaveBeenCalledWith("r1", true);
		spy.mockRestore();
	});

	it("markWorkspaceOpened refuses a Missing folder, but keeps one already Opened (ADR-0053)", () => {
		const before = useWorkspaceStore.getState().missingFolderIds;
		useWorkspaceStore.setState({ missingFolderIds: new Set(["gone"]) });
		usePtyActivityStore.getState().markWorkspaceOpened("gone");
		expect(usePtyActivityStore.getState().openedWorkspaceIds.has("gone")).toBe(
			false,
		);
		useWorkspaceStore.setState({ missingFolderIds: before });
	});

	it("markWorkspaceOpened adds to set", () => {
		usePtyActivityStore.getState().markWorkspaceOpened("s1");
		expect(usePtyActivityStore.getState().openedWorkspaceIds.has("s1")).toBe(
			true,
		);
	});

	it("removePty removes activity entry", () => {
		const { initPty, removePty } = usePtyActivityStore.getState();
		initPty("pty-1");
		removePty("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"]).toBeUndefined();
	});
});

describe("collectPtyIds", () => {
	it("collects ptyId from terminal node", () => {
		const node: PaneNode = { type: "terminal", id: "p1", ptyId: "pty-1" };
		expect(collectPtyIds(node)).toEqual(["pty-1"]);
	});

	it("returns empty for terminal with no ptyId", () => {
		const node: PaneNode = { type: "terminal", id: "p1", ptyId: "" };
		expect(collectPtyIds(node)).toEqual([]);
	});

	it("uses panePtyMap fallback", () => {
		const node: PaneNode = { type: "terminal", id: "p1", ptyId: "" };
		expect(collectPtyIds(node, { p1: "pty-mapped" })).toEqual(["pty-mapped"]);
	});

	it("collects from split nodes", () => {
		const node: PaneNode = {
			type: "split",
			id: "s1",
			direction: "horizontal",
			ratio: 0.5,
			first: { type: "terminal", id: "p1", ptyId: "pty-1" },
			second: { type: "terminal", id: "p2", ptyId: "pty-2" },
		};
		expect(collectPtyIds(node)).toEqual(["pty-1", "pty-2"]);
	});
});

// Tab and Workspace carry an Agent rollup and a Terminal rollup, never one
// mixed icon — see ADR-0032 and the "Agent rollup" entry in GLOSSARY.md.
const rollupEntry = (
	state: PtyActivityEntry["state"],
	mode: "agent" | "shell",
): PtyActivityEntry => ({
	state,
	lastOutputAt: 0,
	hasEverReceivedOutput: true,
	detectionMode: mode,
	hookDriven: false,
	shellCommandRunning: false,
});

const pane = (id: string): PaneNode => ({
	type: "terminal",
	id: `p-${id}`,
	ptyId: id,
});

const splitOf = (a: PaneNode, b: PaneNode): PaneNode => ({
	type: "split",
	id: `s-${a.id}-${b.id}`,
	direction: "horizontal",
	ratio: 0.5,
	first: a,
	second: b,
});

const counts = (partial: Partial<StatusCounts>): StatusCounts => ({
	error: 0,
	waiting: 0,
	ready: 0,
	working: 0,
	idle: 0,
	...partial,
});

describe("computeWorkspaceRollups", () => {
	const opened = new Set(["s1"]);

	it("is 'Not opened' for a never-opened workspace with no PTYs", () => {
		expect(computeWorkspaceRollups("s1", [], {}, new Set())).toEqual({
			agent: null,
			terminal: null,
			notOpened: true,
		});
	});

	it("shows no icon at all for an opened workspace with no PTYs", () => {
		expect(computeWorkspaceRollups("s1", [], {}, opened)).toEqual({
			agent: null,
			terminal: null,
			notOpened: false,
		});
	});

	it("splits agent-mode and shell-mode PTYs into their own rollups", () => {
		const r = computeWorkspaceRollups(
			"s1",
			[splitOf(pane("a"), pane("b"))],
			{
				a: rollupEntry("waiting", "agent"),
				b: rollupEntry("active", "shell"),
			},
			opened,
		);
		expect(r.agent).toEqual({
			status: "skyblue",
			counts: counts({ waiting: 1 }),
		});
		expect(r.terminal).toEqual({
			status: "cyan",
			counts: counts({ working: 1 }),
		});
	});

	it("rolls a shell's Working up as cyan (no longer suppressed, ADR-0032)", () => {
		const r = computeWorkspaceRollups(
			"s1",
			[pane("a")],
			{ a: rollupEntry("active", "shell") },
			opened,
		);
		expect(r.terminal?.status).toBe("cyan");
		expect(r.agent).toBeNull();
	});

	it("keeps a shell's Error out of the Agent rollup", () => {
		const r = computeWorkspaceRollups(
			"s1",
			[splitOf(pane("a"), pane("b"))],
			{
				a: rollupEntry("error", "shell"),
				b: rollupEntry("active", "agent"),
			},
			opened,
		);
		expect(r.agent?.status).toBe("amber");
		expect(r.terminal?.status).toBe("red");
	});

	it("ranks agent states error > waiting > ready > working > idle", () => {
		const status = (...states: PtyActivityEntry["state"][]) => {
			const activities: Record<string, PtyActivityEntry> = {};
			const layouts = states.map((state, i) => {
				activities[`pty-${i}`] = rollupEntry(state, "agent");
				return pane(`pty-${i}`);
			});
			return computeWorkspaceRollups("s1", layouts, activities, opened).agent
				?.status;
		};
		expect(status("idle", "active")).toBe("amber");
		expect(status("active", "ready")).toBe("purple");
		expect(status("ready", "waiting")).toBe("skyblue");
		expect(status("waiting", "error")).toBe("red");
		expect(status("idle")).toBe("green");
	});

	it("counts every state across tabs", () => {
		const r = computeWorkspaceRollups(
			"s1",
			[splitOf(pane("a"), pane("b")), splitOf(pane("c"), pane("d"))],
			{
				a: rollupEntry("waiting", "agent"),
				b: rollupEntry("waiting", "agent"),
				c: rollupEntry("idle", "agent"),
				d: rollupEntry("idle", "shell"),
			},
			opened,
		);
		expect(r.agent?.counts).toEqual(counts({ waiting: 2, idle: 1 }));
		expect(r.terminal?.counts).toEqual(counts({ idle: 1 }));
	});

	it("skips panes whose PTY has no activity entry", () => {
		const r = computeWorkspaceRollups(
			"s1",
			[splitOf(pane("a"), pane("ghost"))],
			{ a: rollupEntry("idle", "shell") },
			opened,
		);
		expect(r.agent).toBeNull();
		expect(r.terminal?.counts).toEqual(counts({ idle: 1 }));
	});

	it("reads 'Not opened' when unopened and everything is idle", () => {
		expect(
			computeWorkspaceRollups(
				"s1",
				[pane("a")],
				{ a: rollupEntry("idle", "agent") },
				new Set(),
			),
		).toEqual({ agent: null, terminal: null, notOpened: true });
	});

	it("still reports an unopened workspace's PTY that has something to say", () => {
		const r = computeWorkspaceRollups(
			"s1",
			[pane("a")],
			{ a: rollupEntry("error", "shell") },
			new Set(),
		);
		expect(r.notOpened).toBe(false);
		expect(r.terminal?.status).toBe("red");
	});

	it("uses panePtyMap for panes whose layout ptyId is still empty", () => {
		const r = computeWorkspaceRollups(
			"s1",
			[{ type: "terminal", id: "p1", ptyId: "" }],
			{ mapped: rollupEntry("active", "agent") },
			opened,
			{ p1: "mapped" },
		);
		expect(r.agent?.status).toBe("amber");
	});
});

describe("computeTabRollups", () => {
	const makeTab = (layoutJson: string): Tab => ({
		id: "t1",
		workspaceId: "s1",
		name: "Tab 1",
		layoutJson,
		position: 0,
		createdAt: 0,
		updatedAt: 0,
	});

	it("has no rollups for invalid JSON", () => {
		expect(computeTabRollups(makeTab("invalid"), {})).toEqual({
			agent: null,
			terminal: null,
		});
	});

	it("splits a tab's panes by mode", () => {
		const layout = splitOf(pane("a"), pane("b"));
		const r = computeTabRollups(makeTab(JSON.stringify(layout)), {
			a: rollupEntry("ready", "agent"),
			b: rollupEntry("error", "shell"),
		});
		expect(r.agent?.status).toBe("purple");
		expect(r.terminal?.status).toBe("red");
	});

	it("sums its Agents' Subagents into the Agent rollup", () => {
		const layout = splitOf(splitOf(pane("a"), pane("b")), pane("c"));
		const r = computeTabRollups(
			makeTab(JSON.stringify(layout)),
			{
				a: rollupEntry("active", "agent"),
				b: rollupEntry("waiting", "agent"),
				c: rollupEntry("active", "shell"),
			},
			undefined,
			{
				a: { count: 2, held: false },
				b: { count: 3, held: true },
				other: { count: 9, held: false },
			},
		);
		expect(r.agent?.subagents).toBe(5);
		expect(r.terminal?.subagents).toBeUndefined();
		expect(decodeRollups(encodeRollups(r)).agent).toEqual(r.agent);
		expect(mergeRollups([r, r]).agent?.subagents).toBe(10);
		expect(rollupTooltip("agent", r.agent?.counts as StatusCounts, 5)).toBe(
			"Agents: 1 Waiting · 1 Working · 5 subagents running",
		);
	});

	it("has only a Terminal rollup when no Agent runs in the tab", () => {
		const r = computeTabRollups(makeTab(JSON.stringify(pane("a"))), {
			a: rollupEntry("idle", "shell"),
		});
		expect(r.agent).toBeNull();
		expect(r.terminal?.status).toBe("green");
	});
});

describe("rollupTooltip", () => {
	it("lists every non-zero count, most urgent first", () => {
		expect(
			rollupTooltip("agent", counts({ idle: 3, waiting: 2, working: 1 })),
		).toBe("Agents: 2 Waiting · 1 Working · 3 Idle");
	});

	it("names terminals for the Terminal rollup", () => {
		expect(rollupTooltip("terminal", counts({ working: 1, idle: 4 }))).toBe(
			"Terminals: 1 Working · 4 Idle",
		);
	});
});

describe("mergeRollups", () => {
	it("sums counts across members and re-derives each status", () => {
		const a = computeWorkspaceRollups(
			"a",
			[pane("a1")],
			{ a1: rollupEntry("waiting", "agent") },
			new Set(["a"]),
		);
		const b = computeWorkspaceRollups(
			"b",
			[splitOf(pane("b1"), pane("b2"))],
			{
				b1: rollupEntry("active", "agent"),
				b2: rollupEntry("active", "shell"),
			},
			new Set(["b"]),
		);
		const merged = mergeRollups([a, b]);
		expect(merged.agent).toEqual({
			status: "skyblue",
			counts: counts({ waiting: 1, working: 1 }),
		});
		expect(merged.terminal).toEqual({
			status: "cyan",
			counts: counts({ working: 1 }),
		});
	});

	it("leaves a rollup absent when no member has that kind", () => {
		expect(mergeRollups([{ agent: null, terminal: null }])).toEqual({
			agent: null,
			terminal: null,
		});
	});
});

describe("encodeRollups / decodeRollups", () => {
	it.each([
		{ agent: null, terminal: null, notOpened: true },
		{ agent: null, terminal: null, notOpened: false },
		{
			agent: {
				status: "skyblue" as const,
				counts: counts({ waiting: 2, working: 1, idle: 3 }),
			},
			terminal: null,
			notOpened: false,
		},
		{
			agent: {
				status: "red" as const,
				counts: counts({ error: 12, ready: 4 }),
			},
			terminal: {
				status: "cyan" as const,
				counts: counts({ working: 1, idle: 40 }),
			},
			notOpened: false,
		},
	])("round-trips %j exactly", (rollups) => {
		expect(decodeRollups(encodeRollups(rollups))).toEqual(rollups);
	});

	it("encodes a Tab's rollups (no notOpened) as opened", () => {
		expect(
			decodeRollups(encodeRollups({ agent: null, terminal: null })),
		).toEqual({ agent: null, terminal: null, notOpened: false });
	});

	it("gives different keys to rollups that differ only in a count", () => {
		const a = {
			agent: null,
			terminal: { status: "green" as const, counts: counts({ idle: 1 }) },
		};
		const b = {
			agent: null,
			terminal: { status: "green" as const, counts: counts({ idle: 2 }) },
		};
		expect(encodeRollups(a)).not.toBe(encodeRollups(b));
	});
});

describe("mostUrgentStatus", () => {
	it("picks the more urgent of the two rollups", () => {
		expect(
			mostUrgentStatus({
				agent: { status: "amber", counts: counts({ working: 1 }) },
				terminal: { status: "red", counts: counts({ error: 1 }) },
			}),
		).toBe("red");
	});

	it("is grey when there is nothing to report", () => {
		expect(mostUrgentStatus({ agent: null, terminal: null })).toBe("grey");
	});
});

describe("computePtyDotStatus", () => {
	const makeEntry = (
		state: string,
		mode: "agent" | "shell" = "shell",
	): PtyActivityEntry => ({
		state: state as PtyActivityEntry["state"],
		lastOutputAt: 0,
		hasEverReceivedOutput: true,
		detectionMode: mode,
		hookDriven: false,
		shellCommandRunning: false,
	});

	it("returns green for unknown ptyId", () => {
		expect(computePtyDotStatus("unknown", {})).toBe("green");
	});

	it("returns amber for an agent-mode active PTY (mid-turn)", () => {
		expect(
			computePtyDotStatus("pty-1", {
				"pty-1": makeEntry("active", "agent"),
			}),
		).toBe("amber");
	});

	it("returns cyan for a shell-mode active PTY (running a command) — ADR-0009", () => {
		expect(
			computePtyDotStatus("pty-1", {
				"pty-1": makeEntry("active", "shell"),
			}),
		).toBe("cyan");
	});

	it("returns purple for ready", () => {
		expect(computePtyDotStatus("pty-1", { "pty-1": makeEntry("ready") })).toBe(
			"purple",
		);
	});

	it("returns red for error", () => {
		expect(computePtyDotStatus("pty-1", { "pty-1": makeEntry("error") })).toBe(
			"red",
		);
	});

	it("returns green for idle", () => {
		expect(computePtyDotStatus("pty-1", { "pty-1": makeEntry("idle") })).toBe(
			"green",
		);
	});
});

describe("detection mode", () => {
	it("initPty defaults to shell mode", () => {
		usePtyActivityStore.getState().initPty("pty-1");
		const entry = usePtyActivityStore.getState().activities["pty-1"];
		expect(entry.detectionMode).toBe("shell");
	});

	it("initPty accepts explicit agent mode", () => {
		usePtyActivityStore.getState().initPty("pty-1", "agent");
		const entry = usePtyActivityStore.getState().activities["pty-1"];
		expect(entry.detectionMode).toBe("agent");
	});

	it("setAgentPty marks a PTY as agent mode", () => {
		usePtyActivityStore.getState().initPty("pty-1");
		usePtyActivityStore.getState().setAgentPty("pty-1");
		const state = usePtyActivityStore.getState();
		expect(state.agentPtyIds.has("pty-1")).toBe(true);
		expect(state.activities["pty-1"].detectionMode).toBe("agent");
	});

	it("setAgentPty is idempotent", () => {
		usePtyActivityStore.getState().initPty("pty-1");
		usePtyActivityStore.getState().setAgentPty("pty-1");
		usePtyActivityStore.getState().setAgentPty("pty-1");
		expect(usePtyActivityStore.getState().agentPtyIds.size).toBe(1);
	});

	it("recordExitSuccess transitions an agent-mode PTY to ready", () => {
		usePtyActivityStore.getState().initPty("pty-1");
		usePtyActivityStore.getState().setAgentPty("pty-1");
		usePtyActivityStore.getState().recordOutput("pty-1");
		usePtyActivityStore.getState().recordExitSuccess("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"ready",
		);
	});

	it("recordExitSuccess transitions a shell-mode PTY straight to idle (skips ready)", () => {
		// Shells skip the Ready hop entirely — a clean command exit is silent.
		// See ADR-0009.
		usePtyActivityStore.getState().initPty("pty-1");
		usePtyActivityStore.getState().recordOutput("pty-1");
		usePtyActivityStore.getState().recordExitSuccess("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"idle",
		);
	});

	it("recordOutput preserves detectionMode", () => {
		usePtyActivityStore.getState().initPty("pty-1", "agent");
		usePtyActivityStore.getState().recordOutput("pty-1");
		expect(
			usePtyActivityStore.getState().activities["pty-1"].detectionMode,
		).toBe("agent");
	});

	it("recordOutput does not stomp an agent-mode waiting dot", () => {
		// A permission prompt's own render output flows through recordOutput; it
		// must NOT pull the sky-blue Waiting dot back to active. Cleared only by
		// a keystroke or the next hook. See ADR-0015.
		usePtyActivityStore.getState().initPty("pty-1", "agent");
		usePtyActivityStore.getState().applyHookEvent("pty-1", "waiting");
		vi.setSystemTime(5000);
		usePtyActivityStore.getState().recordOutput("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"waiting",
		);
		// The guard must still bump the out-of-band timestamp so the idle-scanner
		// backstop won't eventually time the Waiting dot out — guards against a
		// regression that drops the lastOutputTimestamps.set(...) line.
		expect(getLastOutputAt("pty-1")).toBe(5000);
	});

	it("recordOutput still clears a waiting dot in shell mode (guard is agent-only)", () => {
		// A stale "waiting" on a terminal-mode pane falls through to normal
		// output handling — the guard only protects agent-mode panes.
		usePtyActivityStore.getState().initPty("pty-1", "shell");
		usePtyActivityStore.getState().applyHookEvent("pty-1", "waiting");
		usePtyActivityStore.getState().recordOutput("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"active",
		);
	});

	it("recordError preserves detectionMode", () => {
		usePtyActivityStore.getState().initPty("pty-1", "agent");
		usePtyActivityStore.getState().recordError("pty-1");
		expect(
			usePtyActivityStore.getState().activities["pty-1"].detectionMode,
		).toBe("agent");
	});

	it("clearAgentPty reverts agent mode to shell", () => {
		usePtyActivityStore.getState().initPty("pty-1");
		usePtyActivityStore.getState().setAgentPty("pty-1");
		usePtyActivityStore.getState().clearAgentPty("pty-1");
		const state = usePtyActivityStore.getState();
		expect(state.agentPtyIds.has("pty-1")).toBe(false);
		expect(state.activities["pty-1"].detectionMode).toBe("shell");
	});

	it("clearAgentPty is no-op for shell-mode PTY", () => {
		usePtyActivityStore.getState().initPty("pty-1");
		const before = usePtyActivityStore.getState();
		usePtyActivityStore.getState().clearAgentPty("pty-1");
		const after = usePtyActivityStore.getState();
		expect(after.agentPtyIds).toBe(before.agentPtyIds);
	});

	it("clearAgentPty handles missing activity entry", () => {
		usePtyActivityStore.setState({
			agentPtyIds: new Set(["pty-orphan"]),
		});
		usePtyActivityStore.getState().clearAgentPty("pty-orphan");
		expect(usePtyActivityStore.getState().agentPtyIds.has("pty-orphan")).toBe(
			false,
		);
	});

	it("removePty cleans up agentPtyIds", () => {
		usePtyActivityStore.getState().initPty("pty-1");
		usePtyActivityStore.getState().setAgentPty("pty-1");
		usePtyActivityStore.getState().removePty("pty-1");
		expect(usePtyActivityStore.getState().agentPtyIds.has("pty-1")).toBe(false);
	});
});

// The Overview bar counts are derived live by iterating activities/agentPtyIds.
// teardownTerminal's store effect is removePty(ptyId) + removePane(paneId); these
// tests lock that closing a pane drops its count and never underflows. See ADR-0020.
describe("Overview bar counts drop when a pane is torn down", () => {
	function seedFourPanes() {
		const s = usePtyActivityStore.getState();
		// agent working
		s.initPty("a1", "agent");
		s.setAgentPty("a1");
		s.recordOutput("a1");
		s.registerPane("pane-a1", "a1");
		// agent idle
		s.initPty("a2", "agent");
		s.setAgentPty("a2");
		s.registerPane("pane-a2", "a2");
		// shell working
		s.initPty("s1");
		s.recordOutput("s1");
		s.registerPane("pane-s1", "s1");
		// shell error
		s.initPty("s2");
		s.recordError("s2");
		s.registerPane("pane-s2", "s2");
	}

	it("dropping an agent and a shell pane decrements only their tiles", () => {
		seedFourPanes();
		expect(selectWorkingAgentCount(usePtyActivityStore.getState())).toBe(1);
		expect(selectIdleAgentCount(usePtyActivityStore.getState())).toBe(1);
		expect(selectWorkingShellCount(usePtyActivityStore.getState())).toBe(1);
		expect(selectErrorShellCount(usePtyActivityStore.getState())).toBe(1);

		// Simulate teardownTerminal's store effect for the working agent + shell.
		const s = usePtyActivityStore.getState();
		s.removePty("a1");
		s.removePane("pane-a1");
		s.removePty("s1");
		s.removePane("pane-s1");

		const after = usePtyActivityStore.getState();
		expect(selectWorkingAgentCount(after)).toBe(0);
		expect(selectIdleAgentCount(after)).toBe(1); // a2 survives
		expect(selectWorkingShellCount(after)).toBe(0);
		expect(selectErrorShellCount(after)).toBe(1); // s2 survives
		expect(after.panePtyMap["pane-a1"]).toBeUndefined();
		expect(after.panePtyMap["pane-s1"]).toBeUndefined();
		expect(after.agentPtyIds.has("a1")).toBe(false);
	});

	it("is idempotent — a redundant teardown pass can't underflow the counts", () => {
		seedFourPanes();
		const s = usePtyActivityStore.getState();
		s.removePty("a1");
		s.removePane("pane-a1");
		// Second pass (the closePaneNow→closeTab cascade) is a no-op.
		s.removePty("a1");
		s.removePane("pane-a1");

		const after = usePtyActivityStore.getState();
		expect(selectWorkingAgentCount(after)).toBe(0);
		expect(selectIdleAgentCount(after)).toBe(1);
		expect(selectWorkingShellCount(after)).toBe(1);
	});
});

describe("notifications on state transitions", () => {
	const mockSendNotification = vi.mocked(sendNotification);

	beforeEach(() => {
		mockSendNotification.mockClear();
	});

	it("sends notification when transitioning to error while app is unfocused", () => {
		vi.spyOn(document, "hasFocus").mockReturnValue(false);
		seedWorkspace("ws-1", "my-project");
		const { initPty, recordOutput, recordError, registerPane, setTitle } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		registerPane("pane-1", "pty-1");
		setTitle("pane-1", "bash");
		recordOutput("pty-1");
		mockSendNotification.mockClear();

		recordError("pty-1");

		// Title now uses profile-qualified format (ADR-0007 follow-up); since
		// no profile is loaded in this test, currentNotificationTitle falls
		// back to plain "Abundio". The workspace name moved into the body so
		// the context isn't lost.
		expect(mockSendNotification).toHaveBeenCalledWith({
			title: "Abundio",
			body: "my-project: bash encountered an error",
			extra: {
				type: "pty",
				paneId: "pane-1",
				workspaceId: "ws-1",
				tabId: "tab-1",
			},
		});
		vi.restoreAllMocks();
	});

	it("sends notification when an agent transitions to ready while app is unfocused", () => {
		// Shells skip Ready entirely (ADR-0009), so only agents reach this
		// notification path. Set the PTY to agent-mode so recordExitSuccess
		// routes through "ready" instead of "idle".
		vi.spyOn(document, "hasFocus").mockReturnValue(false);
		seedWorkspace("ws-1", "my-project");
		const {
			initPty,
			setAgentPty,
			recordOutput,
			recordExitSuccess,
			registerPane,
			setTitle,
		} = usePtyActivityStore.getState();
		initPty("pty-1");
		setAgentPty("pty-1");
		registerPane("pane-1", "pty-1");
		setTitle("pane-1", "claude");
		recordOutput("pty-1");
		mockSendNotification.mockClear();

		recordExitSuccess("pty-1");

		expect(mockSendNotification).toHaveBeenCalledWith({
			title: "Abundio",
			body: "my-project: claude is ready",
			extra: {
				type: "pty",
				paneId: "pane-1",
				workspaceId: "ws-1",
				tabId: "tab-1",
			},
		});
		vi.restoreAllMocks();
	});

	it("does not send notification when a shell-mode PTY exits cleanly (success is silent)", () => {
		// ADR-0009: shell-mode recordExitSuccess routes to "idle", which is
		// not a notification state. No notification should fire.
		vi.spyOn(document, "hasFocus").mockReturnValue(false);
		seedWorkspace("ws-1", "my-project");
		const { initPty, recordOutput, recordExitSuccess, registerPane, setTitle } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		registerPane("pane-1", "pty-1");
		setTitle("pane-1", "zsh");
		recordOutput("pty-1");
		mockSendNotification.mockClear();

		recordExitSuccess("pty-1");

		expect(mockSendNotification).not.toHaveBeenCalled();
		vi.restoreAllMocks();
	});

	it("falls back to 'Abundio' when the originating workspace cannot be resolved", () => {
		vi.spyOn(document, "hasFocus").mockReturnValue(false);
		// workspaces store is empty — findPaneLocation returns ws-1 but lookup misses
		const { initPty, recordOutput, recordError, registerPane, setTitle } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		registerPane("pane-1", "pty-1");
		setTitle("pane-1", "bash");
		recordOutput("pty-1");
		mockSendNotification.mockClear();

		recordError("pty-1");

		expect(mockSendNotification).toHaveBeenCalledWith(
			expect.objectContaining({ title: "Abundio" }),
		);
		vi.restoreAllMocks();
	});

	it("does not send notification when app is focused", () => {
		vi.spyOn(document, "hasFocus").mockReturnValue(true);
		const { initPty, recordOutput, recordError } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		mockSendNotification.mockClear();

		recordError("pty-1");

		expect(mockSendNotification).not.toHaveBeenCalled();
		vi.restoreAllMocks();
	});

	it("does not send notification when state does not change", () => {
		vi.spyOn(document, "hasFocus").mockReturnValue(false);
		const { initPty, recordError } = usePtyActivityStore.getState();
		initPty("pty-1");
		recordError("pty-1");
		mockSendNotification.mockClear();

		// Record error again — state is already "error", no transition
		recordError("pty-1");

		expect(mockSendNotification).not.toHaveBeenCalled();
		vi.restoreAllMocks();
	});

	it("uses agent label when no title is available", () => {
		vi.spyOn(document, "hasFocus").mockReturnValue(false);
		const { initPty, setAgentPty, recordOutput, recordExitSuccess } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		setAgentPty("pty-1");
		recordOutput("pty-1");
		mockSendNotification.mockClear();

		recordExitSuccess("pty-1");

		expect(mockSendNotification).toHaveBeenCalledWith({
			title: "Abundio",
			body: "Agent is ready",
			extra: { type: "pty" },
		});
		vi.restoreAllMocks();
	});

	it("does not send notification when blurred for less than the threshold", () => {
		focusMock.blurredMs = 1500;
		const { initPty, recordOutput, recordError } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		mockSendNotification.mockClear();

		recordError("pty-1");

		expect(mockSendNotification).not.toHaveBeenCalled();
		focusMock.blurredMs = 10_000;
	});

	it("sends notification when blurred for more than the threshold", () => {
		focusMock.blurredMs = 4000;
		const { initPty, recordOutput, recordError } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		mockSendNotification.mockClear();

		recordError("pty-1");

		expect(mockSendNotification).toHaveBeenCalled();
		focusMock.blurredMs = 10_000;
	});
});

describe("touchLastOutput", () => {
	it("updates getLastOutputAt without changing Zustand state", () => {
		usePtyActivityStore.getState().initPty("pty-1");
		usePtyActivityStore.getState().recordOutput("pty-1");
		const stateBefore = usePtyActivityStore.getState().activities["pty-1"];

		touchLastOutput("pty-1", 9999);

		// External map is updated
		expect(getLastOutputAt("pty-1")).toBe(9999);
		// Zustand state object is unchanged (no re-render)
		expect(usePtyActivityStore.getState().activities["pty-1"]).toBe(
			stateBefore,
		);
	});

	it("defaults to Date.now() when no timestamp provided", () => {
		const before = Date.now();
		touchLastOutput("pty-1");
		const after = Date.now();
		const ts = getLastOutputAt("pty-1");
		expect(ts).toBeGreaterThanOrEqual(before);
		expect(ts).toBeLessThanOrEqual(after);
	});
});

describe("hook-driven status", () => {
	// Hook-driven states (Waiting, Ready) only originate from Agent hooks, so
	// fixtures default to agent-mode — that's the realistic detectionMode at
	// the point a hook event lands. Tests that exercise the shell path
	// override mode explicitly.
	const makeEntry = (
		state: string,
		mode: "agent" | "shell" = "agent",
	): PtyActivityEntry => ({
		state: state as PtyActivityEntry["state"],
		lastOutputAt: 0,
		hasEverReceivedOutput: true,
		detectionMode: mode,
		hookDriven: false,
		shellCommandRunning: false,
	});

	const split = (): PaneNode => ({
		type: "split",
		id: "s",
		direction: "horizontal",
		ratio: 0.5,
		first: { type: "terminal", id: "p1", ptyId: "pty-1" },
		second: { type: "terminal", id: "p2", ptyId: "pty-2" },
	});

	it("a Title status drives Working → Waiting → Idle with no turn-finished hook (ADR-0047)", () => {
		const { initPty, applyTitleStatus, titleTurnEnded } =
			usePtyActivityStore.getState();
		initPty("pty-1", "agent");
		applyTitleStatus("pty-1", "working", true);
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"active",
		);
		applyTitleStatus("pty-1", "waiting", false);
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"waiting",
		);
		applyTitleStatus("pty-1", "none", false);
		titleTurnEnded("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"idle",
		);
	});

	it("a turn-finished hook inside the grace window keeps Ready (ADR-0047)", () => {
		const { initPty, applyTitleStatus, applyHookEvent, titleTurnEnded } =
			usePtyActivityStore.getState();
		initPty("pty-1", "agent");
		applyTitleStatus("pty-1", "working", true);
		applyTitleStatus("pty-1", "none", false);
		applyHookEvent("pty-1", "ready");
		titleTurnEnded("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"ready",
		);
	});

	it("applyHookEvent waiting sets waiting state and hookDriven", () => {
		const { initPty, applyHookEvent } = usePtyActivityStore.getState();
		initPty("pty-1");
		applyHookEvent("pty-1", "waiting");
		const entry = usePtyActivityStore.getState().activities["pty-1"];
		expect(entry.state).toBe("waiting");
		expect(entry.hookDriven).toBe(true);
	});

	it("markIdle does not clear waiting for an agent-mode pane", () => {
		const { initPty, setAgentPty, applyHookEvent, markIdle } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		setAgentPty("pty-1");
		applyHookEvent("pty-1", "waiting");
		markIdle("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"waiting",
		);
	});

	it("markIdle clears a stale waiting on a terminal-mode pane", () => {
		// A pane left "waiting" after its agent exited (clearAgentPty reverts
		// detectionMode to "shell") must behave like a normal terminal again.
		const { initPty, applyHookEvent, markIdle } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		applyHookEvent("pty-1", "waiting"); // shell mode — no setAgentPty
		markIdle("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"idle",
		);
	});

	it("applyHookEvent active clears waiting (user responded)", () => {
		const { initPty, applyHookEvent } = usePtyActivityStore.getState();
		initPty("pty-1");
		applyHookEvent("pty-1", "waiting");
		applyHookEvent("pty-1", "active");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"active",
		);
	});

	it("clearWaiting drops a waiting agent to idle, not active", () => {
		const { initPty, setAgentPty, applyHookEvent, clearWaiting } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		setAgentPty("pty-1");
		applyHookEvent("pty-1", "waiting");
		clearWaiting("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"idle",
		);
	});

	it("clearWaiting is a no-op when the pane is not waiting", () => {
		const { initPty, recordOutput, clearWaiting } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		recordOutput("pty-1");
		clearWaiting("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"active",
		);
	});

	it("clearActive transitions an active agent to idle", () => {
		const { initPty, setAgentPty, applyHookEvent, clearActive } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		setAgentPty("pty-1");
		applyHookEvent("pty-1", "active");
		clearActive("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"idle",
		);
	});

	it("clearActive is a no-op for a shell-mode active PTY", () => {
		const { initPty, recordOutput, clearActive } =
			usePtyActivityStore.getState();
		initPty("pty-1"); // defaults to detectionMode: "shell"
		recordOutput("pty-1");
		clearActive("pty-1");
		// Shell-mode active state must not be cancellable by the agent cancel
		// path — only markIdle (focus/click) clears it.
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"active",
		);
	});

	it("clearActive is a no-op when the agent is not active", () => {
		const { initPty, setAgentPty, applyHookEvent, clearActive } =
			usePtyActivityStore.getState();
		initPty("pty-1");
		setAgentPty("pty-1");
		applyHookEvent("pty-1", "waiting");
		clearActive("pty-1");
		expect(usePtyActivityStore.getState().activities["pty-1"].state).toBe(
			"waiting",
		);
	});

	it("applyHookEvent is a no-op for an unknown ptyId", () => {
		usePtyActivityStore.getState().applyHookEvent("ghost", "ready");
		expect(usePtyActivityStore.getState().activities.ghost).toBeUndefined();
	});

	it("computePtyDotStatus maps waiting to skyblue", () => {
		expect(
			computePtyDotStatus("pty-1", { "pty-1": makeEntry("waiting") }),
		).toBe("skyblue");
	});

	it("waiting takes priority over ready in the Agent rollup", () => {
		expect(
			computeWorkspaceRollups(
				"s1",
				[split()],
				{
					"pty-1": makeEntry("waiting"),
					"pty-2": makeEntry("ready"),
				},
				new Set(),
			).agent?.status,
		).toBe("skyblue");
	});

	it("error takes priority over waiting in the Agent rollup", () => {
		expect(
			computeWorkspaceRollups(
				"s1",
				[split()],
				{
					"pty-1": makeEntry("error"),
					"pty-2": makeEntry("waiting"),
				},
				new Set(),
			).agent?.status,
		).toBe("red");
	});

	describe("Agent count selectors", () => {
		it("count only agent-mode PTYs (shell PTYs are ignored)", () => {
			const state = {
				agentPtyIds: new Set(["pty-1", "pty-2"]),
				activities: {
					"pty-1": makeEntry("active"),
					"pty-2": makeEntry("waiting"),
					// Shell PTY in active state — must NOT be counted as a Working agent
					"pty-shell": makeEntry("active"),
				},
			};
			expect(selectWorkingAgentCount(state)).toBe(1);
			expect(selectWaitingAgentCount(state)).toBe(1);
		});

		it("returns zero for states with no matching agents", () => {
			const state = {
				agentPtyIds: new Set(["pty-1"]),
				activities: { "pty-1": makeEntry("idle") },
			};
			expect(selectErrorAgentCount(state)).toBe(0);
			expect(selectReadyAgentCount(state)).toBe(0);
			expect(selectWaitingAgentCount(state)).toBe(0);
			expect(selectIdleAgentCount(state)).toBe(1);
		});

		it("buckets a mix of agent states", () => {
			const state = {
				agentPtyIds: new Set(["a", "b", "c", "d", "e", "f", "g"]),
				activities: {
					a: makeEntry("idle"),
					b: makeEntry("idle"),
					c: makeEntry("active"),
					d: makeEntry("waiting"),
					e: makeEntry("ready"),
					f: makeEntry("ready"),
					g: makeEntry("error"),
				},
			};
			expect(selectIdleAgentCount(state)).toBe(2);
			expect(selectWorkingAgentCount(state)).toBe(1);
			expect(selectWaitingAgentCount(state)).toBe(1);
			expect(selectReadyAgentCount(state)).toBe(2);
			expect(selectErrorAgentCount(state)).toBe(1);
		});

		it("ignores agent ids whose activity entry is missing", () => {
			// agentPtyIds can momentarily list a pty that hasn't been initPty'd yet
			const state = {
				agentPtyIds: new Set(["pty-1", "ghost"]),
				activities: { "pty-1": makeEntry("active") },
			};
			expect(selectWorkingAgentCount(state)).toBe(1);
		});
	});

	describe("Shell count selectors", () => {
		it("count only shell-mode PTYs (agent PTYs are ignored)", () => {
			const state = {
				agentPtyIds: new Set(["pty-agent"]),
				activities: {
					"pty-agent": makeEntry("active"),
					"pty-shell-1": makeEntry("active"),
					"pty-shell-2": makeEntry("idle"),
				},
			};
			// Agent in active state must NOT count as a Working shell
			expect(selectWorkingShellCount(state)).toBe(1);
			expect(selectIdleShellCount(state)).toBe(1);
		});

		it("buckets a mix of shell states (no Ready selector — shells skip Ready per ADR-0009)", () => {
			const state = {
				agentPtyIds: new Set<string>(),
				activities: {
					a: makeEntry("idle"),
					b: makeEntry("active"),
					c: makeEntry("active"),
					e: makeEntry("error"),
				},
			};
			expect(selectIdleShellCount(state)).toBe(1);
			expect(selectWorkingShellCount(state)).toBe(2);
			expect(selectErrorShellCount(state)).toBe(1);
		});

		it("returns zero when all PTYs are agent-mode", () => {
			const state = {
				agentPtyIds: new Set(["a", "b"]),
				activities: {
					a: makeEntry("active"),
					b: makeEntry("idle"),
				},
			};
			expect(selectIdleShellCount(state)).toBe(0);
			expect(selectWorkingShellCount(state)).toBe(0);
		});
	});
});

describe("mid-turn failure (ADR-0026)", () => {
	const mockSendNotification = vi.mocked(sendNotification);

	beforeEach(() => {
		mockSendNotification.mockClear();
	});

	it("survives the dispatch round-trip and restores Working", () => {
		// The regression that matters: `preErrorState` lives outside the Zustand
		// entry, so without the hydrate/applyStatusEvent mirroring the reducer
		// change is a silent no-op — each dispatch rebuilds StatusState from
		// scratch and the memory would be gone by the time clearError runs.
		const s = usePtyActivityStore.getState();
		s.initPty("pty-mt", "agent");
		s.setAgentPty("pty-mt", "copilot");
		s.applyHookEvent("pty-mt", "active");
		s.applyHookEvent("pty-mt", "errorMidTurn");
		expect(usePtyActivityStore.getState().activities["pty-mt"].state).toBe(
			"error",
		);
		expect(peekPreErrorState("pty-mt")).toBe("working");

		s.clearError("pty-mt");
		expect(usePtyActivityStore.getState().activities["pty-mt"].state).toBe(
			"active",
		);
		expect(peekPreErrorState("pty-mt")).toBeNull();
	});

	it("a Turn failure still acknowledges to idle", () => {
		const s = usePtyActivityStore.getState();
		s.initPty("pty-tf", "agent");
		s.setAgentPty("pty-tf", "claude");
		s.applyHookEvent("pty-tf", "active");
		s.applyHookEvent("pty-tf", "error");
		expect(peekPreErrorState("pty-tf")).toBeNull();
		s.clearError("pty-tf");
		expect(usePtyActivityStore.getState().activities["pty-tf"].state).toBe(
			"idle",
		);
	});

	it("a second mid-turn failure keeps the memory despite emitting no StatusChange", () => {
		// The asymmetry worth pinning: the projected entry is identical across the
		// second failure (error → error, same mode/hookDriven), so `changed` is
		// false and no StatusChange fires — but the out-of-band preErrorStates map
		// syncs *before* that check, so a regression here is invisible at the
		// entry layer and only shows up when the user acknowledges.
		const s = usePtyActivityStore.getState();
		s.initPty("pty-2mt", "agent");
		s.setAgentPty("pty-2mt", "copilot");
		s.applyHookEvent("pty-2mt", "active");
		s.applyHookEvent("pty-2mt", "errorMidTurn");
		s.applyHookEvent("pty-2mt", "errorMidTurn");
		expect(peekPreErrorState("pty-2mt")).toBe("working");

		s.clearError("pty-2mt");
		expect(usePtyActivityStore.getState().activities["pty-2mt"].state).toBe(
			"active",
		);
	});

	it("removePty and a re-init drop the memory", () => {
		const s = usePtyActivityStore.getState();
		s.initPty("pty-rm", "agent");
		s.setAgentPty("pty-rm", "copilot");
		s.applyHookEvent("pty-rm", "active");
		s.applyHookEvent("pty-rm", "errorMidTurn");
		expect(peekPreErrorState("pty-rm")).toBe("working");

		usePtyActivityStore.getState().removePty("pty-rm");
		expect(peekPreErrorState("pty-rm")).toBeNull();

		// A reused ptyId must not inherit it either.
		usePtyActivityStore.getState().initPty("pty-rm", "agent");
		expect(peekPreErrorState("pty-rm")).toBeNull();
	});

	it("does not notify — the Agent is still working and agentStop will follow", () => {
		vi.spyOn(document, "hasFocus").mockReturnValue(false);
		seedWorkspace("ws-1", "my-project");
		const s = usePtyActivityStore.getState();
		s.initPty("pty-nt", "agent");
		s.setAgentPty("pty-nt", "copilot");
		s.registerPane("pane-nt", "pty-nt");
		s.applyHookEvent("pty-nt", "active");
		mockSendNotification.mockClear();

		usePtyActivityStore.getState().applyHookEvent("pty-nt", "errorMidTurn");
		expect(mockSendNotification).not.toHaveBeenCalled();

		// …but a Turn failure on the same pane still pings. (Acknowledge first:
		// error → error is not a transition, so it would emit nothing at all.)
		usePtyActivityStore.getState().clearError("pty-nt");
		expect(mockSendNotification).not.toHaveBeenCalled();
		usePtyActivityStore.getState().applyHookEvent("pty-nt", "error");
		expect(mockSendNotification).toHaveBeenCalledTimes(1);
	});
});

describe("backstopRule (ADR-0027)", () => {
	it("calls a silent pane's backstop a presumed end", () => {
		expect(backstopRule({ activeSubagents: [] })).toBe("idle_backstop");
	});

	it("calls a pane with live Subagents a drain", () => {
		// There a turn-finished hook WAS observed and merely held (ADR-0022), so
		// the boundary is not presumed — only its timing is fuzzy.
		expect(
			backstopRule({
				activeSubagents: [
					{
						id: "sa-1",
						startedAt: 0,
						lastSeenAt: 0,
						list: "none",
						failing: false,
					},
				],
			}),
		).toBe("subagent_drain");
	});
});

describe("the click action", () => {
	it("leaves a Waiting restored from a Mid-turn failure waiting", () => {
		// THE regression. A click used to be three dispatches from two different
		// handlers — terminalManager's native mousedown listener (clearError then
		// markIdle) fired before TerminalSlot's React onMouseDown (clearWaiting),
		// because a listener on a descendant beats React's root-delegated handler.
		// That inverted the reducer's clearWaiting-first order: clearError restored
		// Waiting and the trailing clearWaiting immediately wiped it to Idle. So a
		// Mid-turn failure raised while the pane was Working acknowledged correctly,
		// but one raised while it was Waiting silently dropped to Idle mid-Turn.
		const s = usePtyActivityStore.getState();
		s.initPty("pty-cw", "agent");
		s.setAgentPty("pty-cw", "copilot");
		s.applyHookEvent("pty-cw", "active");
		s.applyHookEvent("pty-cw", "waiting");
		s.applyHookEvent("pty-cw", "errorMidTurn");
		expect(peekPreErrorState("pty-cw")).toBe("waiting");

		usePtyActivityStore.getState().click("pty-cw");
		expect(usePtyActivityStore.getState().activities["pty-cw"].state).toBe(
			"waiting",
		);
		expect(peekPreErrorState("pty-cw")).toBeNull();
	});

	it("restores Working from a Mid-turn failure raised while Working", () => {
		const s = usePtyActivityStore.getState();
		s.initPty("pty-cwk", "agent");
		s.setAgentPty("pty-cwk", "copilot");
		s.applyHookEvent("pty-cwk", "active");
		s.applyHookEvent("pty-cwk", "errorMidTurn");

		usePtyActivityStore.getState().click("pty-cwk");
		expect(usePtyActivityStore.getState().activities["pty-cwk"].state).toBe(
			"active",
		);
	});

	it("leaves a plain Waiting pane Waiting — a click is not an answer", () => {
		// Regression: clicking into a Claude permission prompt dismissed it to
		// idle, and once answered the pane read idle for the rest of the Turn.
		const s = usePtyActivityStore.getState();
		s.initPty("pty-cpw", "agent");
		s.setAgentPty("pty-cpw", "claude");
		s.applyHookEvent("pty-cpw", "active");
		s.applyHookEvent("pty-cpw", "waiting");

		usePtyActivityStore.getState().click("pty-cpw");
		expect(usePtyActivityStore.getState().activities["pty-cpw"].state).toBe(
			"waiting",
		);
	});

	it("dismisses Ready, and rests a Turn failure at idle", () => {
		const s = usePtyActivityStore.getState();
		s.initPty("pty-cr", "agent");
		s.setAgentPty("pty-cr", "claude");
		s.applyHookEvent("pty-cr", "ready");
		usePtyActivityStore.getState().click("pty-cr");
		expect(usePtyActivityStore.getState().activities["pty-cr"].state).toBe(
			"idle",
		);

		s.applyHookEvent("pty-cr", "active");
		s.applyHookEvent("pty-cr", "error");
		usePtyActivityStore.getState().click("pty-cr");
		expect(usePtyActivityStore.getState().activities["pty-cr"].state).toBe(
			"idle",
		);
	});

	it("never cancels a Working agent", () => {
		const s = usePtyActivityStore.getState();
		s.initPty("pty-cwork", "agent");
		s.setAgentPty("pty-cwork", "copilot");
		s.applyHookEvent("pty-cwork", "active");

		usePtyActivityStore.getState().click("pty-cwork");
		expect(usePtyActivityStore.getState().activities["pty-cwork"].state).toBe(
			"active",
		);
	});
});

// Collapses statuses where there is room for one icon only — the narrow
// sidebar's Hidden-rollup badge. See the "Hidden rollup" entry in GLOSSARY.md.
describe("rollupDotStatus", () => {
	it("returns grey for no members", () => {
		expect(rollupDotStatus([])).toBe("grey");
	});

	it("passes a single member's status through unchanged", () => {
		for (const status of [
			"red",
			"skyblue",
			"purple",
			"amber",
			"cyan",
			"green",
			"grey",
		] as const) {
			expect(rollupDotStatus([status])).toBe(status);
		}
	});

	it("picks the highest-attention status", () => {
		expect(rollupDotStatus(["green", "amber", "grey"])).toBe("amber");
		expect(rollupDotStatus(["amber", "purple"])).toBe("purple");
		expect(rollupDotStatus(["purple", "skyblue"])).toBe("skyblue");
		expect(rollupDotStatus(["skyblue", "red"])).toBe("red");
		expect(rollupDotStatus(["grey", "green"])).toBe("green");
	});
});

describe("dotStatusLabel", () => {
	it("labels every status", () => {
		expect(dotStatusLabel("red")).toBe("Error");
		expect(dotStatusLabel("skyblue")).toBe("Waiting");
		expect(dotStatusLabel("purple")).toBe("Ready");
		expect(dotStatusLabel("amber")).toBe("Working");
		expect(dotStatusLabel("cyan")).toBe("Shell running");
		expect(dotStatusLabel("green")).toBe("Idle");
		expect(dotStatusLabel("grey")).toBe("Not opened");
	});
});

describe("selectSubagentsByState", () => {
	it("sums Subagents by their Agent's state", () => {
		const key = selectSubagentsByState({
			agentPtyIds: new Set(["a", "b", "c"]),
			activities: {
				a: rollupEntry("active", "agent"),
				b: rollupEntry("active", "agent"),
				c: rollupEntry("waiting", "agent"),
			},
			subagentCounts: {
				a: { count: 2, held: false },
				b: { count: 1, held: true },
				c: { count: 4, held: false },
				gone: { count: 7, held: false },
			},
		});
		expect(decodeSubagentsByState(key)).toEqual({
			error: 0,
			waiting: 4,
			ready: 0,
			working: 3,
			idle: 0,
		});
	});
});

import { describe, expect, it, vi } from "vitest";

vi.mock("../../stores/workspaceStore", () => ({
	useWorkspaceStore: {
		getState: vi.fn(() => ({ workspaces: [], closeWorkspace: vi.fn() })),
	},
}));

vi.mock("../../stores/ptyActivityStore", async () => {
	const actual = await vi.importActual<
		typeof import("../../stores/ptyActivityStore")
	>("../../stores/ptyActivityStore");
	return {
		collectPtyIds: actual.collectPtyIds,
		usePtyActivityStore: {
			getState: vi.fn(() => ({ activities: {}, panePtyMap: {} })),
		},
	};
});

vi.mock("../../lib/hostPtyStatus", async () => {
	const actual = await vi.importActual<
		typeof import("../../lib/hostPtyStatus")
	>("../../lib/hostPtyStatus");
	return { ...actual, checkClose: vi.fn() };
});

vi.mock("../../lib/workspaceReach", () => ({
	workspaceUnreachable: vi.fn(() => null),
}));

import { checkClose } from "../../lib/hostPtyStatus";
import type { WorkspaceCloseCheck } from "../../lib/ipc";
import type { PaneNode } from "../../lib/types";
import type { PtyActivityEntry } from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import {
	buildCloseWorkspaceMessage,
	CLOSE_WORKSPACE_KEEPS,
	closeFailedMessage,
	closeUnlessBusy,
	detectWorkForWorkspace,
	detectWorkInLayout,
} from "../useConfirmCloseWorkspace";

function layoutJson(node: PaneNode): string {
	return JSON.stringify(node);
}

const terminal = (id: string, ptyId: string): PaneNode => ({
	type: "terminal",
	id,
	ptyId,
});

const NONE = { hasWorkingAgent: false, hasRunningCommand: false };

describe("detectWorkInLayout", () => {
	it("returns no signals for an idle terminal", () => {
		const signals = detectWorkInLayout(
			layoutJson(terminal("pane-1", "pty-1")),
			() => false,
			() => false,
			{},
		);
		expect(signals).toEqual(NONE);
	});

	it("detects a Working agent", () => {
		const signals = detectWorkInLayout(
			layoutJson(terminal("pane-1", "pty-1")),
			(id) => id === "pty-1",
			() => false,
			{},
		);
		expect(signals).toEqual({
			hasWorkingAgent: true,
			hasRunningCommand: false,
		});
	});

	it("does NOT treat a non-working (e.g. Waiting) agent as work", () => {
		// The Working predicate is the only agent gate — a Waiting agent yields
		// false here, mirroring how detectWorkForWorkspace builds it.
		const signals = detectWorkInLayout(
			layoutJson(terminal("pane-1", "pty-1")),
			() => false,
			() => false,
			{},
		);
		expect(signals).toEqual(NONE);
	});

	it("detects a running shell command", () => {
		const signals = detectWorkInLayout(
			layoutJson(terminal("pane-1", "pty-1")),
			() => false,
			(id) => id === "pty-1",
			{},
		);
		expect(signals).toEqual({
			hasWorkingAgent: false,
			hasRunningCommand: true,
		});
	});

	it("detects both when a split has a Working agent and a running command", () => {
		const layout: PaneNode = {
			type: "split",
			id: "split-1",
			direction: "horizontal",
			ratio: 0.5,
			first: terminal("pane-1", "pty-agent"),
			second: terminal("pane-2", "pty-busy"),
		};
		const signals = detectWorkInLayout(
			layoutJson(layout),
			(id) => id === "pty-agent",
			(id) => id === "pty-busy",
			{},
		);
		expect(signals).toEqual({ hasWorkingAgent: true, hasRunningCommand: true });
	});

	it("falls back to panePtyMap when node.ptyId is empty", () => {
		const signals = detectWorkInLayout(
			layoutJson(terminal("pane-1", "")),
			(id) => id === "pty-from-map",
			() => false,
			{ "pane-1": "pty-from-map" },
		);
		expect(signals).toEqual({
			hasWorkingAgent: true,
			hasRunningCommand: false,
		});
	});

	it("returns no signals on malformed layoutJson", () => {
		const signals = detectWorkInLayout(
			"not-json",
			() => true,
			() => true,
			{},
		);
		expect(signals).toEqual(NONE);
	});
});

describe("detectWorkForWorkspace", () => {
	const entry = (
		state: PtyActivityEntry["state"],
		mode: PtyActivityEntry["detectionMode"],
	): PtyActivityEntry => ({
		state,
		lastOutputAt: null,
		hasEverReceivedOutput: true,
		detectionMode: mode,
		hookDriven: false,
		shellCommandRunning: false,
	});

	it("returns no signals for a missing workspace id", async () => {
		const { useWorkspaceStore } = await import("../../stores/workspaceStore");
		vi.mocked(useWorkspaceStore.getState).mockReturnValue({
			workspaces: [],
			closeWorkspace: vi.fn(),
		} as never);
		expect(detectWorkForWorkspace("nope")).toEqual(NONE);
	});

	it("only counts an agent in the Working ('active' + agent) state", async () => {
		const { usePtyActivityStore } = await import(
			"../../stores/ptyActivityStore"
		);
		vi.mocked(useWorkspaceStore.getState).mockReturnValue({
			workspaces: [
				{
					id: "ws-1",
					tabs: [{ layoutJson: layoutJson(terminal("p", "pty-a")) }],
				},
			],
			closeWorkspace: vi.fn(),
		} as never);

		// Waiting agent → no signal.
		vi.mocked(usePtyActivityStore.getState).mockReturnValue({
			activities: { "pty-a": entry("waiting", "agent") },
			panePtyMap: {},
		} as never);
		expect(detectWorkForWorkspace("ws-1")).toEqual(NONE);

		// Working agent → signal.
		vi.mocked(usePtyActivityStore.getState).mockReturnValue({
			activities: { "pty-a": entry("active", "agent") },
			panePtyMap: {},
		} as never);
		expect(detectWorkForWorkspace("ws-1")).toEqual({
			hasWorkingAgent: true,
			hasRunningCommand: false,
		});

		// 'active' but shell-mode → not an agent, no signal.
		vi.mocked(usePtyActivityStore.getState).mockReturnValue({
			activities: { "pty-a": entry("active", "shell") },
			panePtyMap: {},
		} as never);
		expect(detectWorkForWorkspace("ws-1")).toEqual(NONE);
	});

	it("ORs Working signals across tabs (agent in one tab, command in another)", async () => {
		const { usePtyActivityStore } = await import(
			"../../stores/ptyActivityStore"
		);
		vi.mocked(useWorkspaceStore.getState).mockReturnValue({
			workspaces: [
				{
					id: "ws-1",
					tabs: [
						{ layoutJson: layoutJson(terminal("p1", "pty-agent")) },
						{ layoutJson: layoutJson(terminal("p2", "pty-busy")) },
					],
				},
			],
			closeWorkspace: vi.fn(),
		} as never);
		// Both signals now come off the same `activities` map — the shell's
		// busyness is a field on its status entry, not a separate module map
		// (ADR-0034).
		vi.mocked(usePtyActivityStore.getState).mockReturnValue({
			activities: {
				"pty-agent": entry("active", "agent"),
				"pty-busy": { ...entry("active", "shell"), shellCommandRunning: true },
			},
			panePtyMap: {},
		} as never);

		expect(detectWorkForWorkspace("ws-1")).toEqual({
			hasWorkingAgent: true,
			hasRunningCommand: true,
		});
	});
});

describe("detectWorkForWorkspace with its backend's statuses (ADR-0097)", () => {
	const quiet: PtyActivityEntry = {
		state: "idle",
		lastOutputAt: null,
		hasEverReceivedOutput: true,
		detectionMode: "agent",
		hookDriven: false,
		shellCommandRunning: false,
	};

	it("sees a busy terminal in a Tab this Window never showed", async () => {
		const { usePtyActivityStore } = await import(
			"../../stores/ptyActivityStore"
		);
		// The never-shown Tab's pane has its PTY in the layout only, and the
		// Window has no status for it.
		vi.mocked(useWorkspaceStore.getState).mockReturnValue({
			workspaces: [
				{
					id: "ws-1",
					tabs: [
						{ layoutJson: layoutJson(terminal("p1", "pty-shown")) },
						{ layoutJson: layoutJson(terminal("p2", "pty-hidden")) },
					],
				},
			],
		} as never);
		vi.mocked(usePtyActivityStore.getState).mockReturnValue({
			activities: { "pty-shown": quiet },
			panePtyMap: {},
		} as never);
		expect(detectWorkForWorkspace("ws-1")).toEqual(NONE);
		expect(
			detectWorkForWorkspace("ws-1", {
				openElsewhere: false,
				ptys: [
					{
						ptyId: "pty-hidden",
						state: "working",
						mode: "agent",
						shellCommandRunning: false,
					},
				],
			}),
		).toEqual({ hasWorkingAgent: true, hasRunningCommand: false });
	});

	it("takes the backend's status over the Window's", async () => {
		const { usePtyActivityStore } = await import(
			"../../stores/ptyActivityStore"
		);
		vi.mocked(useWorkspaceStore.getState).mockReturnValue({
			workspaces: [
				{ id: "ws-1", tabs: [{ layoutJson: layoutJson(terminal("p", "x")) }] },
			],
		} as never);
		vi.mocked(usePtyActivityStore.getState).mockReturnValue({
			activities: { x: quiet },
			panePtyMap: {},
		} as never);
		expect(
			detectWorkForWorkspace("ws-1", {
				openElsewhere: false,
				ptys: [
					{
						ptyId: "x",
						state: "idle",
						mode: "shell",
						shellCommandRunning: true,
					},
				],
			}),
		).toEqual({ hasWorkingAgent: false, hasRunningCommand: true });
	});
});

/** ABUNDIO-55 review: the check said another Window has it open, so the
 *  warning was skipped; the close must not end busy terminals if that
 *  Window went before the close arrived. */
describe("closeUnlessBusy", () => {
	const busyCheck = (openElsewhere: boolean): WorkspaceCloseCheck => ({
		openElsewhere,
		ptys: [
			{
				ptyId: "x",
				state: "working",
				mode: "agent",
				shellCommandRunning: false,
			},
		],
	});
	const quietCheck: WorkspaceCloseCheck = {
		openElsewhere: false,
		ptys: [
			{ ptyId: "x", state: "idle", mode: "agent", shellCommandRunning: false },
		],
	};

	async function setup(answers: string[]) {
		const { usePtyActivityStore } = await import(
			"../../stores/ptyActivityStore"
		);
		const closeWorkspace = vi.fn(async () => answers.shift() ?? "ended");
		vi.mocked(useWorkspaceStore.getState).mockReturnValue({
			workspaces: [
				{ id: "ws-1", tabs: [{ layoutJson: layoutJson(terminal("p", "x")) }] },
			],
			closeWorkspace,
		} as never);
		vi.mocked(usePtyActivityStore.getState).mockReturnValue({
			activities: {},
			panePtyMap: {},
		} as never);
		return closeWorkspace;
	}

	it("warns, closing nothing, when busy terminals would end", async () => {
		const closeWorkspace = await setup([]);
		expect(await closeUnlessBusy("ws-1", busyCheck(false))).toEqual({
			hasWorkingAgent: true,
			hasRunningCommand: false,
		});
		expect(closeWorkspace).not.toHaveBeenCalled();
	});

	it("closes a quiet Workspace plainly", async () => {
		const closeWorkspace = await setup(["ended"]);
		expect(await closeUnlessBusy("ws-1", quietCheck)).toBeNull();
		expect(closeWorkspace).toHaveBeenCalledWith("ws-1", { onlyIfKept: false });
	});

	it("closes busy terminals kept by another Window only if they are still kept", async () => {
		const closeWorkspace = await setup(["kept"]);
		expect(await closeUnlessBusy("ws-1", busyCheck(true))).toBeNull();
		expect(closeWorkspace).toHaveBeenCalledTimes(1);
		expect(closeWorkspace).toHaveBeenCalledWith("ws-1", { onlyIfKept: true });
	});

	it("warns after all when the other Window went before the close landed", async () => {
		const closeWorkspace = await setup(["wouldEnd"]);
		vi.mocked(checkClose).mockResolvedValueOnce(busyCheck(false));
		expect(await closeUnlessBusy("ws-1", busyCheck(true))).toEqual({
			hasWorkingAgent: true,
			hasRunningCommand: false,
		});
		expect(closeWorkspace).toHaveBeenCalledTimes(1);
	});

	it("closes after all when the terminals went quiet meanwhile", async () => {
		const closeWorkspace = await setup(["wouldEnd", "ended"]);
		vi.mocked(checkClose).mockResolvedValueOnce(quietCheck);
		expect(await closeUnlessBusy("ws-1", busyCheck(true))).toBeNull();
		expect(closeWorkspace).toHaveBeenLastCalledWith("ws-1");
	});
});

describe("closeFailedMessage", () => {
	it("says the Workspace is still open, and why", () => {
		expect(closeFailedMessage("api", new Error("Not connected to box"))).toBe(
			"api is still open: Not connected to box.",
		);
	});
});

describe("buildCloseWorkspaceMessage", () => {
	it("mentions only the agent when only an agent is working", () => {
		expect(
			buildCloseWorkspaceMessage({
				hasWorkingAgent: true,
				hasRunningCommand: false,
			}),
		).toBe(
			`An agent is still working in this workspace. ${CLOSE_WORKSPACE_KEEPS}`,
		);
	});

	it("mentions only the command when only a command is in progress", () => {
		expect(
			buildCloseWorkspaceMessage({
				hasWorkingAgent: false,
				hasRunningCommand: true,
			}),
		).toBe(
			`A command is still in progress in this workspace. ${CLOSE_WORKSPACE_KEEPS}`,
		);
	});

	it("mentions both when both are present", () => {
		expect(
			buildCloseWorkspaceMessage({
				hasWorkingAgent: true,
				hasRunningCommand: true,
			}),
		).toBe(
			`An agent is still working and a command is in progress in this workspace. ${CLOSE_WORKSPACE_KEEPS}`,
		);
	});

	it("says that closing deletes nothing", () => {
		expect(CLOSE_WORKSPACE_KEEPS).toContain("stays in your list");
		expect(CLOSE_WORKSPACE_KEEPS).toContain("no files or folders are deleted");
	});
});

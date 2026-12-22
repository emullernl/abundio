// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const dirtyWindows = vi.fn();
vi.mock("../../ipc", () => ({
	agentControl: {},
	agentSignals: {},
	fileWindows: { dirty: (ids: string[]) => dirtyWindows(ids) },
	workspaces: { setRestoreOpened: async () => {} },
	tabs: { update: async () => {} },
}));
const openFileFor = vi.fn();
vi.mock("../fileOpen", () => ({
	openFileFor: (...a: unknown[]) => openFileFor(...a),
}));
const revealed: string[] = [];
vi.mock("../../paneLocation", async (original) => ({
	...(await original<object>()),
	revealPane: (paneId: string) => revealed.push(paneId),
}));

const terminals = new Map<string, unknown>();
vi.mock("../../terminalManager", () => ({
	getTerminal: (id: string) => terminals.get(id),
	noteControlInput: vi.fn(),
}));

import {
	BADGE_MIN_VISIBLE_MS,
	useControlBadgeStore,
} from "../../../stores/controlBadgeStore";
import { useExplorerStore } from "../../../stores/explorerStore";
import { usePtyActivityStore } from "../../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import { noteControlInput } from "../../terminalManager";
import type { WorkspaceWithTabs } from "../../types";
import {
	applyControlEffect,
	runRequest,
	toReply,
} from "../handleControlRequest";
import { ControlError } from "../types";

const caller = { ptyId: "pty-a", paneId: "a", workspaceId: "ws" };

const layout = {
	type: "split",
	id: "s",
	direction: "horizontal",
	ratio: 0.5,
	first: { type: "terminal", id: "a", ptyId: "pty-a" },
	second: {
		type: "terminal",
		id: "b",
		ptyId: "pty-b",
		agentId: "claude",
		agentHandle: "rev",
	},
};

beforeEach(() => {
	terminals.clear();
	revealed.length = 0;
	openFileFor.mockReset().mockResolvedValue({ opened: "tab" });
	dirtyWindows.mockReset().mockResolvedValue([]);
	useExplorerStore.setState({ filePanes: {} });
	useWorkspaceStore.setState({
		workspaces: [
			{
				id: "ws",
				tabs: [
					{
						id: "t",
						workspaceId: "ws",
						name: "Main",
						layoutJson: JSON.stringify(layout),
						position: 0,
						createdAt: 0,
						updatedAt: 0,
					},
				],
			} as unknown as WorkspaceWithTabs,
		],
		ptyStatuses: {},
	});
	const s = usePtyActivityStore.getState();
	usePtyActivityStore.setState({
		activities: {
			...s.activities,
			"pty-b": {
				state: "ready",
				detectionMode: "agent",
				lastOutputAt: null,
				hasEverReceivedOutput: true,
				hookDriven: true,
				shellCommandRunning: false,
			} as never,
		},
	});
});

const fileOpen = {
	op: "file.open" as const,
	path: "/w/a.ts",
	rel: "a.ts",
	window: false,
	focus: false,
	line: null,
	diff: false,
	preview: false,
	commit: null,
};

describe("file open", () => {
	it("shows the file in the target Workspace", async () => {
		expect(await runRequest(caller, fileOpen)).toEqual({ opened: "tab" });
		expect(openFileFor.mock.calls[0][2]).toBe("ws");
	});

	it("waits for a Workspace the Host has just made", async () => {
		const answer = runRequest(caller, fileOpen, undefined, {
			workspaceId: "new",
		});
		await Promise.resolve();
		expect(openFileFor).not.toHaveBeenCalled();
		useWorkspaceStore.setState((s) => ({
			workspaces: [
				...s.workspaces,
				{ ...s.workspaces[0], id: "new", tabs: [] },
			],
		}));
		await answer;
		expect(openFileFor.mock.calls[0][2]).toBe("new");
	});

	it("shows nothing once the Host stopped waiting", async () => {
		const abort = new AbortController();
		const answer = runRequest(caller, fileOpen, abort.signal, {
			workspaceId: "never",
		});
		abort.abort();
		await expect(answer).rejects.toMatchObject({ code: "cancelled" });
		expect(openFileFor).not.toHaveBeenCalled();
	});
});

describe("unsaved.check", () => {
	it("names the Workspace's unsaved files, in panes and File windows", async () => {
		const [ws] = useWorkspaceStore.getState().workspaces;
		const withFile = {
			...layout,
			second: { type: "file", id: "f", filePath: "/w/b.ts" },
		};
		useWorkspaceStore.setState({
			workspaces: [
				{
					...ws,
					tabs: [{ ...ws.tabs[0], layoutJson: JSON.stringify(withFile) }],
				},
			],
		});
		useExplorerStore.setState({
			filePanes: {
				f: { filePath: "/w/b.ts", fileName: "b.ts", isDirty: true } as never,
				elsewhere: { fileName: "x.ts", isDirty: true } as never,
			},
		});
		dirtyWindows.mockResolvedValue([{ label: "md-1", filePath: "/w/a.md" }]);
		expect(
			await runRequest(caller, { op: "unsaved.check", workspaceIds: ["ws"] }),
		).toEqual({ unsaved: ["a.md", "b.ts"] });
	});

	it("says so when it cannot tell", async () => {
		dirtyWindows.mockRejectedValue(new Error("no"));
		await expect(
			runRequest(caller, { op: "unsaved.check", workspaceIds: ["ws"] }),
		).rejects.toMatchObject({ code: "state_unknown" });
	});
});

describe("--focus", () => {
	it("shows the pane, once it is here", async () => {
		applyControlEffect({
			type: "focus",
			workspaceId: "ws",
			tabId: "t",
			paneId: "b",
		});
		await vi.waitFor(() => expect(revealed).toEqual(["b"]));
	});
});

describe("a call Rust answers", () => {
	it("shows the target's badge from begin to end", () => {
		applyControlEffect({
			type: "begin",
			id: "e1",
			callerPaneId: "a",
			targetPaneId: "b",
			by: "p1",
			kind: "read",
		});
		expect(useControlBadgeStore.getState().badges.b).toMatchObject({
			by: "p1",
		});
		vi.useFakeTimers();
		applyControlEffect({ type: "end", id: "e1" });
		applyControlEffect({ type: "end", id: "e1" });
		vi.advanceTimersByTime(BADGE_MIN_VISIBLE_MS);
		vi.useRealTimers();
		expect(useControlBadgeStore.getState().badges.b).toBeUndefined();
	});
});

describe("toReply", () => {
	it("wraps results and errors", () => {
		expect(toReply({ status: "fulfilled", value: { a: 1 } })).toEqual({
			result: { a: 1 },
		});
		expect(
			toReply({
				status: "rejected",
				reason: new ControlError("not_a_file", "no"),
			}),
		).toEqual({ error: { code: "not_a_file", message: "no" } });
		expect(toReply({ status: "rejected", reason: new Error("boom") })).toEqual({
			error: { code: "internal", message: "boom" },
		});
	});
});

describe("input Rust typed", () => {
	it("is kept as keystrokes in the pane", () => {
		applyControlEffect({ type: "input", paneId: "b", data: "\r" });
		expect(noteControlInput).toHaveBeenCalledWith("b", "\r");
	});
});

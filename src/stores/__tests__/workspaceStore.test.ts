// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../lib/ipc", () => ({
	fileWindows: {
		close: vi.fn(() => Promise.resolve()),
		dirty: vi.fn(() => Promise.resolve([])),
		restore: vi.fn(() => Promise.resolve()),
	},
	workspaces: {
		list: vi.fn(() => Promise.resolve([])),
		create: vi.fn(),
		delete: vi.fn(() => Promise.resolve()),
		reorder: vi.fn(() => Promise.resolve()),
		restoreSet: vi.fn(() => Promise.resolve({ opened: [], active: null })),
		missingFolders: vi.fn(() => Promise.resolve([])),
		setRestoreOpened: vi.fn(() => Promise.resolve()),
		setRestoreActive: vi.fn(() => Promise.resolve()),
		close: vi.fn(() => Promise.resolve("ended")),
		closeCheck: vi.fn(() =>
			Promise.resolve({ openElsewhere: false, ptys: [] }),
		),
	},
	tabs: {
		create: vi.fn(),
		delete: vi.fn(() => Promise.resolve()),
		update: vi.fn(() => Promise.resolve()),
		list: vi.fn(() => Promise.reject(new Error("offline"))),
		reorder: vi.fn((_workspaceId: string, ids: string[]) =>
			Promise.resolve(ids),
		),
	},
	pty: {
		deleteLog: vi.fn(() => Promise.resolve()),
		cleanupStaleLogs: vi.fn(() => Promise.resolve()),
		alive: vi.fn(() => Promise.resolve([])),
	},
}));

vi.mock("../explorerStore", () => ({
	persistFileTabs: vi.fn(),
	useExplorerStore: {
		getState: vi.fn(() => ({
			activeFileTabId: null,
			activeFileTabByWorkspace: {},
			fileTabs: [],
			unregisterFilePane: vi.fn(),
			clearWorkspaceFilePanes: vi.fn(),
		})),
		setState: vi.fn(),
	},
}));

const markWorkspaceOpened = vi.fn();
const unmarkWorkspaceOpened = vi.fn();
// Referenced eagerly in the terminalManager mock factory (not deferred inside a
// closure like the others), so it must be hoisted alongside the vi.mock call.
const { teardownTerminal, detachTerminal } = vi.hoisted(() => ({
	teardownTerminal: vi.fn(),
	detachTerminal: vi.fn(),
}));
let mockOpenedWorkspaceIds = new Set<string>();
vi.mock("../ptyActivityStore", () => ({
	usePtyActivityStore: {
		getState: vi.fn(() => ({
			markWorkspaceOpened,
			unmarkWorkspaceOpened,
			openedWorkspaceIds: mockOpenedWorkspaceIds,
			panePtyMap: {},
		})),
	},
}));

vi.mock("../../lib/terminalManager", () => ({
	destroyTerminal: vi.fn(),
	teardownTerminal,
	detachTerminal,
}));

import { joinedHostOfWorkspace } from "../../lib/hostRouting";
import { fileWindows, tabs, workspaces } from "../../lib/ipc";
import { collectAgentPanes } from "../../lib/paneTree";
import {
	takePendingAgent,
	takePendingTask,
} from "../../lib/pendingAgentRegistry";
import type {
	CodingAgent,
	PaneNode,
	Tab,
	WorkspaceWithTabs,
	WorktreeEntry,
} from "../../lib/types";
import {
	buildWorkspaceRows,
	flattenRowsToIds,
} from "../../lib/worktreeGrouping";
import { useSettingsStore } from "../settingsStore";
import {
	beginOpenedRestore,
	findMutatedTabLayout,
	mergeRemoteWorkspaces,
	restoreTabFocus,
	useWorkspaceStore,
} from "../workspaceStore";

function makeTab(overrides: Partial<Tab> = {}): Tab {
	const layout: PaneNode = { type: "terminal", id: "pane-1", ptyId: "" };
	return {
		id: "tab-1",
		workspaceId: "workspace-1",
		name: "Terminal 1",
		layoutJson: JSON.stringify(layout),
		position: 0,
		createdAt: 0,
		updatedAt: 0,
		...overrides,
	};
}

function makeWorkspace(
	overrides: Partial<WorkspaceWithTabs> = {},
): WorkspaceWithTabs {
	return {
		id: "workspace-1",
		name: "Test Workspace",
		rootFolder: "/tmp",
		agentPresetsJson: "{}",
		fileTabsJson: "{}",
		baseBranch: null,
		lastBranch: null,
		position: 0,
		profileId: "p-default",
		createdAt: 0,
		updatedAt: 0,
		worktreeSetupCommands: "",
		tabs: [makeTab()],
		...overrides,
	};
}

beforeEach(() => {
	markWorkspaceOpened.mockClear();
	unmarkWorkspaceOpened.mockClear();
	teardownTerminal.mockClear();
	detachTerminal.mockClear();
	mockOpenedWorkspaceIds = new Set();
	useWorkspaceStore.setState({
		workspaces: [],
		activeWorkspaceId: null,
		switchingWorkspaceId: null,
		missingFolderIds: new Set(),
		activeTabByWorkspace: {},
		focusedPaneId: null,
		focusedPaneByTab: {},
		ptyStatuses: {},
		searchPaneId: null,
		workspacesInitialized: false,
	});
});

describe("workspaceStore", () => {
	describe("createWorkspace in a Joined profile (phase 10e)", () => {
		it("makes it in that Profile, marked and routed to its Host", async () => {
			const { workspaces } = await import("../../lib/ipc");
			vi.mocked(workspaces.create).mockResolvedValueOnce(
				makeWorkspace({ id: "made-there", profileId: "remote-p", tabs: [] }),
			);
			const ws = await useWorkspaceStore
				.getState()
				.createWorkspace("app", "/home/dev/app", undefined, {
					hostId: "box",
					profileId: "remote-p",
				});
			// On its Host, named: a Profile id alone may be this Window's own.
			expect(workspaces.create).toHaveBeenCalledWith(
				"app",
				"/home/dev/app",
				"remote-p",
				"box",
			);
			expect(ws.joined).toEqual({ hostId: "box" });
			expect(joinedHostOfWorkspace("made-there")).toBe("box");
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("made-there");
		});
	});

	describe("mergeRemoteWorkspaces (phase 9: another app's Workspace changes)", () => {
		it("keeps this Window's Tabs, adds new Workspaces without PTYs, drops deleted ones", () => {
			const liveTab = makeTab({
				layoutJson: JSON.stringify({
					type: "terminal",
					id: "pane-1",
					ptyId: "running",
				}),
			});
			const mine = makeWorkspace({
				id: "a",
				name: "Old name",
				tabs: [liveTab],
			});
			const gone = makeWorkspace({ id: "gone" });
			const fresh = [
				makeWorkspace({
					id: "b",
					name: "New",
					tabs: [
						makeTab({
							id: "t-b",
							layoutJson: JSON.stringify({
								type: "terminal",
								id: "pb",
								ptyId: "elsewhere",
							}),
						}),
					],
				}),
				makeWorkspace({
					id: "a",
					name: "Renamed",
					tabs: [makeTab({ id: "stale-copy" })],
				}),
			];
			const out = mergeRemoteWorkspaces(
				{ workspaces: [mine, gone], activeWorkspaceId: "gone" },
				fresh,
			);
			expect(out.workspaces.map((w) => w.id)).toEqual(["b", "a"]);
			expect(out.workspaces[1].name).toBe("Renamed");
			expect(out.workspaces[1].tabs).toEqual([liveTab]);
			expect(JSON.parse(out.workspaces[0].tabs[0].layoutJson).ptyId).toBe("");
			expect(out.removedIds).toEqual(["gone"]);
			expect(out.activeWorkspaceId).toBeNull();
		});

		it("back on a Host, takes each pane's Agent into the Tabs it keeps, and only that", () => {
			const term = (id: string, more: object) => ({
				type: "terminal",
				id,
				...more,
			});
			const tab = (first: object, second: object) =>
				makeTab({
					layoutJson: JSON.stringify({
						type: "split",
						id: "s",
						direction: "vertical",
						ratio: 0.3,
						first,
						second,
					}),
				});
			const mine = makeWorkspace({
				id: "a",
				tabs: [
					tab(
						term("p1", {
							ptyId: "one",
							agentId: "claude",
							agentSessionId: "s1",
							agentHandle: "Claude",
						}),
						term("p2", { ptyId: "two", agentId: "codex", cwd: "/mine" }),
					),
				],
			});
			const fresh = makeWorkspace({
				id: "a",
				tabs: [
					tab(
						term("p1", {
							ptyId: "",
							agentId: "claude",
							agentSessionId: "s2",
							agentHandle: "Claude",
						}),
						term("p2", { ptyId: "", cwd: "/theirs" }),
					),
				],
			});
			const state = { workspaces: [mine], activeWorkspaceId: "a" };
			const kept = mergeRemoteWorkspaces(state, [fresh], true);
			expect(kept.workspaces[0].tabs).toEqual(mine.tabs);
			// One whose layout came in since the list was read has newer.
			const newer = mergeRemoteWorkspaces(state, [fresh], true, () => false);
			expect(newer.workspaces[0].tabs).toEqual(mine.tabs);
			const out = mergeRemoteWorkspaces(state, [fresh], true, () => true);
			const layout = JSON.parse(out.workspaces[0].tabs[0].layoutJson);
			expect(layout.first).toEqual(
				term("p1", {
					ptyId: "one",
					agentId: "claude",
					agentSessionId: "s2",
					agentHandle: "Claude",
				}),
			);
			expect(layout.second).toEqual(term("p2", { ptyId: "two", cwd: "/mine" }));
		});
	});

	it("mergeRemoteWorkspaces: back on a Host, takes over the order Tabs got meanwhile", () => {
		const list = (...ids: string[]) =>
			ids.map((id, position) => makeTab({ id, position }));
		const mine = makeWorkspace({ id: "a", tabs: list("x", "y", "z") });
		const fresh = makeWorkspace({ id: "a", tabs: list("z", "x", "y") });
		const state = { workspaces: [mine], activeWorkspaceId: "a" };
		const back = mergeRemoteWorkspaces(state, [fresh], true, () => false);
		expect(back.workspaces[0].tabs.map((t) => [t.id, t.position])).toEqual([
			["z", 0],
			["x", 1],
			["y", 2],
		]);
	});

	describe("loadWorkspaces", () => {
		it("sets workspacesInitialized to true after loading", async () => {
			const { workspaces } = await import("../../lib/ipc");
			vi.mocked(workspaces.list).mockResolvedValueOnce([]);

			expect(useWorkspaceStore.getState().workspacesInitialized).toBe(false);
			await useWorkspaceStore.getState().loadWorkspaces();
			expect(useWorkspaceStore.getState().workspacesInitialized).toBe(true);
		});

		describe("Session resume (ADR-0050, ADR-0060)", () => {
			const agentPane = (id: string, extra: Partial<PaneNode> = {}) =>
				({
					type: "terminal",
					id,
					ptyId: "stale",
					agentId: "claude",
					...extra,
				}) as PaneNode;
			const split = (first: PaneNode, second: PaneNode): PaneNode => ({
				type: "split",
				id: "split",
				direction: "horizontal",
				ratio: 0.5,
				first,
				second,
			});
			const load = async (layout: PaneNode) => {
				const { workspaces } = await import("../../lib/ipc");
				vi.mocked(workspaces.list).mockResolvedValueOnce([
					makeWorkspace({
						tabs: [makeTab({ layoutJson: JSON.stringify(layout) })],
					}),
				]);
				await useWorkspaceStore.getState().loadWorkspaces();
			};

			beforeEach(() => {
				useSettingsStore.setState({ resumeAgentSessions: true });
			});

			it("reattaches a pane whose PTY still runs, and never relaunches its Agent (phase 9)", async () => {
				const { pty } = await import("../../lib/ipc");
				vi.mocked(pty.alive).mockResolvedValueOnce(["live-pty"]);
				await load(
					split(
						agentPane("p1", { ptyId: "live-pty", agentSessionId: "sid-1" }),
						agentPane("p2", { ptyId: "dead-pty", agentSessionId: "sid-2" }),
					),
				);
				const layout = JSON.parse(
					useWorkspaceStore.getState().workspaces[0].tabs[0].layoutJson,
				);
				expect(layout.first.ptyId).toBe("live-pty");
				expect(layout.second.ptyId).toBe("");
				expect(takePendingAgent("p1")).toBeUndefined();
				expect(takePendingAgent("p2")).toEqual({
					commands: ["claude --resume sid-2"],
				});
			});

			it("resumes a pane's remembered session by id", async () => {
				await load(agentPane("p1", { agentSessionId: "sid-1" }));
				expect(takePendingAgent("p1")).toEqual({
					commands: ["claude --resume sid-1"],
				});
			});

			it("starts fresh with no id, even when the pane is alone in its folder", async () => {
				await load(agentPane("p1"));
				expect(takePendingAgent("p1")).toEqual({ commands: ["claude"] });
			});

			it("resumes each pane by its own id when they share a folder", async () => {
				await load(
					split(
						agentPane("p1", { agentSessionId: "sid-1" }),
						agentPane("p2", { agentSessionId: "sid-2" }),
					),
				);
				expect(takePendingAgent("p1")?.commands[0]).toBe(
					"claude --resume sid-1",
				);
				expect(takePendingAgent("p2")?.commands[0]).toBe(
					"claude --resume sid-2",
				);
			});

			it("starts fresh when the setting is off", async () => {
				useSettingsStore.setState({ resumeAgentSessions: false });
				await load(agentPane("p1", { agentSessionId: "sid-1" }));
				expect(takePendingAgent("p1")).toEqual({ commands: ["claude"] });
			});
		});

		it("does not auto-select any workspace on load", async () => {
			const { workspaces } = await import("../../lib/ipc");
			vi.mocked(workspaces.list).mockResolvedValueOnce([makeWorkspace()]);

			await useWorkspaceStore.getState().loadWorkspaces();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBeNull();
		});
	});

	describe("setActiveWorkspace", () => {
		it("sets activeWorkspaceId", () => {
			useWorkspaceStore.getState().setActiveWorkspace("s1");
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("s1");
		});

		it("falls back to first terminal when no saved focus exists", () => {
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({
				workspaces: [workspace],
				activeTabByWorkspace: { "workspace-1": "tab-1" },
			});

			useWorkspaceStore.getState().setActiveWorkspace("workspace-1");
			expect(useWorkspaceStore.getState().focusedPaneId).toBe("pane-1");
		});

		it("saves and restores focused pane per tab", () => {
			const workspace = makeWorkspace();
			const tab2 = makeTab({ id: "tab-2" });
			const workspace2 = makeWorkspace({ id: "workspace-2", tabs: [tab2] });

			useWorkspaceStore.setState({
				workspaces: [workspace, workspace2],
				activeWorkspaceId: "workspace-1",
				activeTabByWorkspace: {
					"workspace-1": "tab-1",
					"workspace-2": "tab-2",
				},
				focusedPaneId: "pane-focused",
			});

			// Switch to workspace-2 — should save pane-focused for tab-1
			useWorkspaceStore.getState().setActiveWorkspace("workspace-2");
			expect(useWorkspaceStore.getState().focusedPaneByTab["tab-1"]).toBe(
				"pane-focused",
			);
		});
	});

	describe("beginWorkspaceSwitch", () => {
		it("slow path: shows overlay and switches after double rAF for fresh workspaces", () => {
			vi.useFakeTimers();

			// s2 is NOT in openedWorkspaceIds → slow path
			useWorkspaceStore.setState({ activeWorkspaceId: "s1" });
			useWorkspaceStore.getState().beginWorkspaceSwitch("s2");

			expect(useWorkspaceStore.getState().switchingWorkspaceId).toBe("s2");
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("s1");

			// First rAF: nothing changes yet
			vi.advanceTimersToNextTimer();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("s1");
			expect(useWorkspaceStore.getState().switchingWorkspaceId).toBe("s2");

			// Second rAF: switches and clears overlay in one step
			vi.advanceTimersToNextTimer();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("s2");
			expect(useWorkspaceStore.getState().switchingWorkspaceId).toBeNull();

			vi.useRealTimers();
		});

		it("fast path: switches instantly with no overlay for already-opened workspaces", () => {
			mockOpenedWorkspaceIds = new Set(["s2"]);

			useWorkspaceStore.setState({ activeWorkspaceId: "s1" });
			useWorkspaceStore.getState().beginWorkspaceSwitch("s2");

			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("s2");
			expect(useWorkspaceStore.getState().switchingWorkspaceId).toBeNull();
		});

		it("a fast switch supersedes a slow switch still waiting on its frames", () => {
			vi.useFakeTimers();
			mockOpenedWorkspaceIds = new Set(["s3"]);

			useWorkspaceStore.setState({ activeWorkspaceId: "s1" });
			useWorkspaceStore.getState().beginWorkspaceSwitch("s2"); // slow
			useWorkspaceStore.getState().beginWorkspaceSwitch("s3"); // fast
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("s3");
			expect(useWorkspaceStore.getState().switchingWorkspaceId).toBeNull();

			// The slow switch's frames land — and must not undo the fast one.
			vi.runAllTimers();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("s3");

			vi.useRealTimers();
		});

		it("switching back to the active workspace cancels a pending slow switch", () => {
			vi.useFakeTimers();

			useWorkspaceStore.setState({ activeWorkspaceId: "s1" });
			useWorkspaceStore.getState().beginWorkspaceSwitch("s2"); // slow
			useWorkspaceStore.getState().beginWorkspaceSwitch("s1");
			expect(useWorkspaceStore.getState().switchingWorkspaceId).toBeNull();

			vi.runAllTimers();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("s1");

			vi.useRealTimers();
		});

		it("is a no-op when target equals current active workspace", () => {
			vi.useFakeTimers();
			const rafSpy = vi.spyOn(globalThis, "requestAnimationFrame");

			useWorkspaceStore.setState({ activeWorkspaceId: "s1" });
			useWorkspaceStore.getState().beginWorkspaceSwitch("s1");

			expect(useWorkspaceStore.getState().switchingWorkspaceId).toBeNull();
			expect(rafSpy).not.toHaveBeenCalled();

			rafSpy.mockRestore();
			vi.useRealTimers();
		});
	});

	describe("setActiveTab", () => {
		it("sets active tab for workspace", () => {
			const tab1 = makeTab({ id: "tab-1" });
			const tab2 = makeTab({ id: "tab-2" });
			const workspace = makeWorkspace({ tabs: [tab1, tab2] });

			useWorkspaceStore.setState({
				workspaces: [workspace],
				activeWorkspaceId: "workspace-1",
				activeTabByWorkspace: { "workspace-1": "tab-1" },
			});

			useWorkspaceStore.getState().setActiveTab("workspace-1", "tab-2");
			expect(
				useWorkspaceStore.getState().activeTabByWorkspace["workspace-1"],
			).toBe("tab-2");
		});
	});

	describe("reorderTabs", () => {
		const three = () => {
			const list = ["a", "b", "c"].map((id, position) =>
				makeTab({ id, position }),
			);
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace({ id: "w", tabs: list })],
				activeWorkspaceId: "w",
				activeTabByWorkspace: { w: "b" },
				focusedPaneId: "pane",
			});
			return list;
		};
		const shown = () =>
			useWorkspaceStore
				.getState()
				.workspaces[0].tabs.map((t) => [t.id, t.position]);

		it("changes list order and positions alike, and nothing else", async () => {
			vi.mocked(tabs.update).mockClear();
			const [a, , c] = three();
			useWorkspaceStore.getState().reorderTabs("w", ["b", "a", "c"]);
			expect(shown()).toEqual([
				["b", 0],
				["a", 1],
				["c", 2],
			]);
			await vi.waitFor(() =>
				expect(tabs.reorder).toHaveBeenLastCalledWith("w", ["b", "a", "c"]),
			);
			const state = useWorkspaceStore.getState();
			// One that keeps its place is not drawn again; the layouts stay.
			expect(state.workspaces[0].tabs[2]).toBe(c);
			expect(state.workspaces[0].tabs[1].layoutJson).toBe(a.layoutJson);
			expect(state.activeTabByWorkspace.w).toBe("b");
			expect(state.focusedPaneId).toBe("pane");
			expect(tabs.update).not.toHaveBeenCalled();
		});

		it("goes back to the old order when it could not be saved", async () => {
			const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
			vi.mocked(tabs.reorder).mockRejectedValueOnce(new Error("offline"));
			three();
			useWorkspaceStore.getState().reorderTabs("w", ["c", "b", "a"]);
			expect(shown()[0]).toEqual(["c", 0]);
			await vi.waitFor(() =>
				expect(shown()).toEqual([
					["a", 0],
					["b", 1],
					["c", 2],
				]),
			);
			expect(warn).toHaveBeenCalled();
			warn.mockRestore();
		});
	});

	describe("reorderWorkspaces", () => {
		it("reorders workspaces by ids", () => {
			const s1 = makeWorkspace({ id: "s1", name: "First" });
			const s2 = makeWorkspace({ id: "s2", name: "Second" });
			useWorkspaceStore.setState({ workspaces: [s1, s2] });

			useWorkspaceStore.getState().reorderWorkspaces(["s2", "s1"]);
			const ids = useWorkspaceStore.getState().workspaces.map((s) => s.id);
			expect(ids).toEqual(["s2", "s1"]);
		});

		it("restamps position to the new index", () => {
			const s1 = makeWorkspace({ id: "s1", name: "First", position: 0 });
			const s2 = makeWorkspace({ id: "s2", name: "Second", position: 1 });
			const s3 = makeWorkspace({ id: "s3", name: "Third", position: 2 });
			useWorkspaceStore.setState({ workspaces: [s1, s2, s3] });

			useWorkspaceStore.getState().reorderWorkspaces(["s3", "s1", "s2"]);

			// The sidebar sorts rows by `position`, so it must follow the new order.
			expect(
				useWorkspaceStore
					.getState()
					.workspaces.map((s) => [s.id, s.position] as const),
			).toEqual([
				["s3", 0],
				["s1", 1],
				["s2", 2],
			]);
		});

		// Asserts the symptom, not the mechanism: whatever the sidebar derives its
		// row order from, it has to follow the drop.
		it("produces sidebar rows in the dropped order", () => {
			const s1 = makeWorkspace({ id: "s1", name: "First", position: 0 });
			const s2 = makeWorkspace({ id: "s2", name: "Second", position: 1 });
			const s3 = makeWorkspace({ id: "s3", name: "Third", position: 2 });
			useWorkspaceStore.setState({ workspaces: [s1, s2, s3] });

			useWorkspaceStore.getState().reorderWorkspaces(["s3", "s1", "s2"]);

			const rows = buildWorkspaceRows(
				useWorkspaceStore.getState().workspaces,
				{},
			);
			expect(flattenRowsToIds(rows)).toEqual(["s3", "s1", "s2"]);
		});

		// Deletes leave gaps and (historically) duplicate positions behind; the
		// restamp has to normalise them rather than preserve the collision.
		it("normalises sparse and duplicated starting positions", () => {
			const s1 = makeWorkspace({ id: "s1", name: "First", position: 0 });
			const s2 = makeWorkspace({ id: "s2", name: "Second", position: 5 });
			const s3 = makeWorkspace({ id: "s3", name: "Third", position: 5 });
			useWorkspaceStore.setState({ workspaces: [s1, s2, s3] });

			useWorkspaceStore.getState().reorderWorkspaces(["s2", "s3", "s1"]);

			expect(
				useWorkspaceStore
					.getState()
					.workspaces.map((s) => [s.id, s.position] as const),
			).toEqual([
				["s2", 0],
				["s3", 1],
				["s1", 2],
			]);
			const rows = buildWorkspaceRows(
				useWorkspaceStore.getState().workspaces,
				{},
			);
			expect(flattenRowsToIds(rows)).toEqual(["s2", "s3", "s1"]);
		});

		it("keeps workspaces missing from ids instead of dropping them", () => {
			const s1 = makeWorkspace({ id: "s1", name: "First", position: 0 });
			const s2 = makeWorkspace({ id: "s2", name: "Second", position: 1 });
			const s3 = makeWorkspace({ id: "s3", name: "Third", position: 2 });
			useWorkspaceStore.setState({ workspaces: [s1, s2, s3] });

			useWorkspaceStore.getState().reorderWorkspaces(["s3", "s1"]);

			expect(
				useWorkspaceStore
					.getState()
					.workspaces.map((s) => [s.id, s.position] as const),
			).toEqual([
				["s3", 0],
				["s1", 1],
				["s2", 2],
			]);
			// The leftover is persisted too, so the DB can't keep a stale position.
			expect(workspaces.reorder).toHaveBeenCalledWith(["s3", "s1", "s2"]);
		});

		it("rolls back the local order when the persist fails", async () => {
			const s1 = makeWorkspace({ id: "s1", name: "First", position: 0 });
			const s2 = makeWorkspace({ id: "s2", name: "Second", position: 1 });
			useWorkspaceStore.setState({ workspaces: [s1, s2] });
			vi.mocked(workspaces.reorder).mockRejectedValueOnce(new Error("db"));

			useWorkspaceStore.getState().reorderWorkspaces(["s2", "s1"]);
			await vi.waitFor(() =>
				expect(
					useWorkspaceStore.getState().workspaces.map((s) => s.id),
				).toEqual(["s1", "s2"]),
			);
			expect(
				useWorkspaceStore.getState().workspaces.map((s) => s.position),
			).toEqual([0, 1]);
		});
	});

	describe("createTab", () => {
		it("focuses the first terminal pane in the new tab", async () => {
			const { tabs } = await import("../../lib/ipc");
			const layout: PaneNode = {
				type: "terminal",
				id: "new-pane-1",
				ptyId: "",
			};
			const newTab = makeTab({
				id: "tab-new",
				layoutJson: JSON.stringify(layout),
			});
			vi.mocked(tabs.create).mockResolvedValueOnce(newTab);

			const workspace = makeWorkspace();
			useWorkspaceStore.setState({
				workspaces: [workspace],
				activeWorkspaceId: "workspace-1",
				activeTabByWorkspace: { "workspace-1": "tab-1" },
			});

			await useWorkspaceStore.getState().createTab("workspace-1");
			expect(useWorkspaceStore.getState().focusedPaneId).toBe("new-pane-1");
		});

		// The Fleet Console's New agent must not rearrange the Workspace view
		// (ADR-0040).
		it("with activate: false leaves the active Tab and focus alone", async () => {
			const { tabs } = await import("../../lib/ipc");
			const layout: PaneNode = {
				type: "terminal",
				id: "new-pane-2",
				ptyId: "",
			};
			vi.mocked(tabs.create).mockResolvedValueOnce(
				makeTab({ id: "tab-bg", layoutJson: JSON.stringify(layout) }),
			);
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace()],
				activeWorkspaceId: "workspace-1",
				activeTabByWorkspace: { "workspace-1": "tab-1" },
				focusedPaneId: "pane-1",
			});

			const tab = await useWorkspaceStore
				.getState()
				.createTab("workspace-1", undefined, undefined, { activate: false });

			const s = useWorkspaceStore.getState();
			expect(tab.id).toBe("tab-bg");
			expect(s.activeTabByWorkspace["workspace-1"]).toBe("tab-1");
			expect(s.focusedPaneId).toBe("pane-1");
			expect(s.workspaces[0].tabs.map((t) => t.id)).toContain("tab-bg");
		});

		// New task: the prompt rides the spawn (ADR-0042), never the typed path.
		it("with a task seeds a pending task, not a typed command, and names the Tab", async () => {
			const { tabs } = await import("../../lib/ipc");
			vi.mocked(tabs.create).mockResolvedValueOnce(
				makeTab({
					id: "tab-task",
					layoutJson: JSON.stringify({
						type: "terminal",
						id: "task-pane",
						ptyId: "",
					}),
				}),
			);
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace()],
				activeWorkspaceId: "workspace-1",
				activeTabByWorkspace: { "workspace-1": "tab-1" },
			});
			const claude = {
				id: "claude",
				name: "Claude Code",
				command: "claude",
				builtin: true,
				enabled: true,
			};

			await useWorkspaceStore
				.getState()
				.createTab("workspace-1", claude, undefined, {
					task: {
						argv: ["claude", "fix it"],
						agentId: "claude",
						tabName: "#1 Fix it",
					},
				});

			expect(vi.mocked(tabs.create)).toHaveBeenLastCalledWith(
				"workspace-1",
				"#1 Fix it",
			);
			expect(takePendingAgent("task-pane")).toBeUndefined();
			expect(takePendingTask("task-pane")).toEqual({
				argv: ["claude", "fix it"],
				agentId: "claude",
			});
		});
	});

	describe("setFocusedPane", () => {
		it("sets focusedPaneId", () => {
			useWorkspaceStore.getState().setFocusedPane("pane-1");
			expect(useWorkspaceStore.getState().focusedPaneId).toBe("pane-1");
		});

		it("does not update state when paneId is already focused", () => {
			useWorkspaceStore.setState({ focusedPaneId: "pane-1" });
			const before = useWorkspaceStore.getState();
			useWorkspaceStore.getState().setFocusedPane("pane-1");
			// Zustand `set` creates a new object, so referential equality verifies no update was made
			expect(useWorkspaceStore.getState()).toBe(before);
		});
	});

	describe("stampAgentOnPane", () => {
		it("persists an agentId onto the matching terminal pane", () => {
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({ workspaces: [workspace] });

			useWorkspaceStore.getState().stampAgentOnPane("pane-1", "claude");

			const tab = useWorkspaceStore.getState().workspaces[0].tabs[0];
			expect(collectAgentPanes(JSON.parse(tab.layoutJson))).toEqual([
				{ paneId: "pane-1", agentId: "claude" },
			]);
			expect(tabs.update).toHaveBeenCalledWith("tab-1", {
				layoutJson: tab.layoutJson,
			});
		});

		it("clears a persisted agentId when undefined is passed (manual exit)", () => {
			const layout: PaneNode = {
				type: "terminal",
				id: "pane-1",
				ptyId: "",
				agentId: "claude",
			};
			const workspace = makeWorkspace({
				tabs: [makeTab({ layoutJson: JSON.stringify(layout) })],
			});
			useWorkspaceStore.setState({ workspaces: [workspace] });

			useWorkspaceStore.getState().stampAgentOnPane("pane-1", undefined);

			const tab = useWorkspaceStore.getState().workspaces[0].tabs[0];
			// No agent remains, so a restart's seedPendingAgentsForLayout is a no-op.
			expect(collectAgentPanes(JSON.parse(tab.layoutJson))).toEqual([]);
		});

		it("does nothing when no layout contains the pane", () => {
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({ workspaces: [workspace] });
			vi.mocked(tabs.update).mockClear();

			useWorkspaceStore.getState().stampAgentOnPane("missing-pane", "claude");

			expect(tabs.update).not.toHaveBeenCalled();
		});
	});

	describe("stampAgentSessionOnPane", () => {
		const running: PaneNode = {
			type: "terminal",
			id: "pane-1",
			ptyId: "",
			agentId: "claude",
		};

		it("persists the id onto a pane running that Agent", () => {
			const workspace = makeWorkspace({
				tabs: [makeTab({ layoutJson: JSON.stringify(running) })],
			});
			useWorkspaceStore.setState({ workspaces: [workspace] });
			vi.mocked(tabs.update).mockClear();

			useWorkspaceStore
				.getState()
				.stampAgentSessionOnPane("pane-1", "claude", "sid");

			const tab = useWorkspaceStore.getState().workspaces[0].tabs[0];
			expect(JSON.parse(tab.layoutJson).agentSessionId).toBe("sid");
			expect(tabs.update).toHaveBeenCalledWith("tab-1", {
				layoutJson: tab.layoutJson,
			});
		});

		it("writes nothing when the id is unchanged or the Agent differs", () => {
			const workspace = makeWorkspace({
				tabs: [
					makeTab({
						layoutJson: JSON.stringify({ ...running, agentSessionId: "sid" }),
					}),
				],
			});
			useWorkspaceStore.setState({ workspaces: [workspace] });
			vi.mocked(tabs.update).mockClear();

			const store = useWorkspaceStore.getState();
			store.stampAgentSessionOnPane("pane-1", "claude", "sid");
			store.stampAgentSessionOnPane("pane-1", "codex", "other");

			expect(tabs.update).not.toHaveBeenCalled();
		});
	});

	describe("stampCwdOnPane", () => {
		it("persists a cwd onto the matching terminal pane", () => {
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({ workspaces: [workspace] });

			useWorkspaceStore.getState().stampCwdOnPane("pane-1", "/tmp/project");

			const tab = useWorkspaceStore.getState().workspaces[0].tabs[0];
			expect(JSON.parse(tab.layoutJson)).toMatchObject({
				id: "pane-1",
				cwd: "/tmp/project",
			});
			expect(tabs.update).toHaveBeenCalledWith("tab-1", {
				layoutJson: tab.layoutJson,
			});
		});

		it("clears a persisted cwd when an empty string is passed", () => {
			const layout: PaneNode = {
				type: "terminal",
				id: "pane-1",
				ptyId: "",
				cwd: "/tmp/project",
			};
			const workspace = makeWorkspace({
				tabs: [makeTab({ layoutJson: JSON.stringify(layout) })],
			});
			useWorkspaceStore.setState({ workspaces: [workspace] });

			useWorkspaceStore.getState().stampCwdOnPane("pane-1", "");

			const tab = useWorkspaceStore.getState().workspaces[0].tabs[0];
			expect(JSON.parse(tab.layoutJson)).not.toHaveProperty("cwd");
		});

		it("does nothing when no layout contains the pane", () => {
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({ workspaces: [workspace] });
			vi.mocked(tabs.update).mockClear();

			useWorkspaceStore.getState().stampCwdOnPane("missing-pane", "/tmp");

			expect(tabs.update).not.toHaveBeenCalled();
		});
	});

	describe("findMutatedTabLayout", () => {
		it("returns the tab whose layout the mutator actually changes", () => {
			const workspaceA = makeWorkspace({
				id: "workspace-a",
				tabs: [
					makeTab({
						id: "tab-a",
						layoutJson: JSON.stringify({
							type: "terminal",
							id: "pane-a",
							ptyId: "",
						} satisfies PaneNode),
					}),
				],
			});
			const workspaceB = makeWorkspace({
				id: "workspace-b",
				tabs: [
					makeTab({
						id: "tab-b",
						layoutJson: JSON.stringify({
							type: "terminal",
							id: "pane-b",
							ptyId: "",
						} satisfies PaneNode),
					}),
				],
			});

			const result = findMutatedTabLayout([workspaceA, workspaceB], (layout) =>
				layout.type === "terminal" && layout.id === "pane-b"
					? { ...layout, agentId: "claude" }
					: layout,
			);

			expect(result).not.toBeNull();
			expect(result?.tabId).toBe("tab-b");
			expect(JSON.parse(result?.layoutJson ?? "")).toMatchObject({
				id: "pane-b",
				agentId: "claude",
			});
		});

		it("returns null when the mutator never returns a changed reference", () => {
			const workspace = makeWorkspace();

			const result = findMutatedTabLayout([workspace], (layout) => layout);

			expect(result).toBeNull();
		});

		it("skips tabs with malformed layoutJson", () => {
			const workspace = makeWorkspace({
				tabs: [makeTab({ layoutJson: "{not json" })],
			});

			const result = findMutatedTabLayout([workspace], (layout) => ({
				...layout,
			}));

			expect(result).toBeNull();
		});
	});

	describe("updateLayoutLocal", () => {
		it("updates layout in state without IPC", () => {
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({ workspaces: [workspace] });

			const newLayout: PaneNode = {
				type: "terminal",
				id: "new-pane",
				ptyId: "new-pty",
			};
			useWorkspaceStore.getState().updateLayoutLocal("tab-1", newLayout);

			const tab = useWorkspaceStore.getState().workspaces[0].tabs[0];
			expect(JSON.parse(tab.layoutJson)).toEqual(newLayout);
		});
	});

	describe("setPtyStatus", () => {
		it("updates ptyStatuses record", () => {
			useWorkspaceStore.getState().setPtyStatus("pty-1", { type: "running" });
			expect(useWorkspaceStore.getState().ptyStatuses["pty-1"]).toEqual({
				type: "running",
			});
		});
	});

	describe("toggleSearch", () => {
		it("opens search for focused pane", () => {
			useWorkspaceStore.setState({ focusedPaneId: "p1", searchPaneId: null });
			useWorkspaceStore.getState().toggleSearch();
			expect(useWorkspaceStore.getState().searchPaneId).toBe("p1");
		});

		it("closes search when already open for focused pane", () => {
			useWorkspaceStore.setState({ focusedPaneId: "p1", searchPaneId: "p1" });
			useWorkspaceStore.getState().toggleSearch();
			expect(useWorkspaceStore.getState().searchPaneId).toBeNull();
		});
	});

	describe("setWorkspaceBaseBranch", () => {
		it("updates baseBranch in-memory for the target workspace", () => {
			const s1 = makeWorkspace({ id: "s1", baseBranch: null });
			const s2 = makeWorkspace({ id: "s2", baseBranch: null });
			useWorkspaceStore.setState({ workspaces: [s1, s2] });

			useWorkspaceStore.getState().setWorkspaceBaseBranch("s1", "develop");

			expect(
				useWorkspaceStore.getState().workspaces.find((s) => s.id === "s1")
					?.baseBranch,
			).toBe("develop");
			expect(
				useWorkspaceStore.getState().workspaces.find((s) => s.id === "s2")
					?.baseBranch,
			).toBeNull();
		});

		it("clears baseBranch when set to null", () => {
			const workspace = makeWorkspace({ id: "s1", baseBranch: "feature/foo" });
			useWorkspaceStore.setState({ workspaces: [workspace] });

			useWorkspaceStore.getState().setWorkspaceBaseBranch("s1", null);

			expect(
				useWorkspaceStore.getState().workspaces.find((s) => s.id === "s1")
					?.baseBranch,
			).toBeNull();
		});
	});

	describe("derived getters", () => {
		it("getActiveWorkspace returns the active workspace", () => {
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({
				workspaces: [workspace],
				activeWorkspaceId: "workspace-1",
			});
			expect(useWorkspaceStore.getState().getActiveWorkspace()?.id).toBe(
				"workspace-1",
			);
		});

		it("getActiveWorkspace returns undefined when no active workspace", () => {
			expect(useWorkspaceStore.getState().getActiveWorkspace()).toBeUndefined();
		});

		it("getActiveTab returns active tab for active workspace", () => {
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({
				workspaces: [workspace],
				activeWorkspaceId: "workspace-1",
				activeTabByWorkspace: { "workspace-1": "tab-1" },
			});
			expect(useWorkspaceStore.getState().getActiveTab()?.id).toBe("tab-1");
		});

		it("getActiveLayout parses layoutJson", () => {
			const layout: PaneNode = { type: "terminal", id: "p1", ptyId: "" };
			const workspace = makeWorkspace({
				tabs: [makeTab({ layoutJson: JSON.stringify(layout) })],
			});
			useWorkspaceStore.setState({
				workspaces: [workspace],
				activeWorkspaceId: "workspace-1",
				activeTabByWorkspace: { "workspace-1": "tab-1" },
			});
			expect(useWorkspaceStore.getState().getActiveLayout()).toEqual(layout);
		});

		it("getTabsForWorkspace returns tabs", () => {
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({ workspaces: [workspace] });
			expect(
				useWorkspaceStore.getState().getTabsForWorkspace("workspace-1"),
			).toHaveLength(1);
		});

		it("getTabsForWorkspace returns empty for unknown workspace", () => {
			expect(
				useWorkspaceStore.getState().getTabsForWorkspace("unknown"),
			).toEqual([]);
		});
	});

	describe("deleteWorkspace", () => {
		it("unmarks the workspace as opened so its fs watcher stops", async () => {
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({ workspaces: [workspace] });

			await useWorkspaceStore.getState().deleteWorkspace("workspace-1");

			expect(unmarkWorkspaceOpened).toHaveBeenCalledWith("workspace-1");
			expect(useWorkspaceStore.getState().workspaces).toHaveLength(0);
		});

		it("tears down every pane so Overview counts drop on a direct delete", async () => {
			// Direct delete (sidebar bulk-delete) skips closeWorkspace, so
			// deleteWorkspace must tear down its own panes. See ADR-0020.
			const workspace = makeWorkspace();
			useWorkspaceStore.setState({ workspaces: [workspace] });

			await useWorkspaceStore.getState().deleteWorkspace("workspace-1");

			expect(teardownTerminal).toHaveBeenCalledWith("pane-1", undefined);
		});

		it("ends a terminal this Window never attached to, by its layout's ptyId (ADR-0097)", async () => {
			const workspace = makeWorkspace({
				tabs: [
					makeTab({
						layoutJson: JSON.stringify({
							type: "terminal",
							id: "pane-1",
							ptyId: "pty-never-shown",
						}),
					}),
				],
			});
			useWorkspaceStore.setState({ workspaces: [workspace] });

			await useWorkspaceStore.getState().deleteWorkspace("workspace-1");

			expect(teardownTerminal).toHaveBeenCalledWith(
				"pane-1",
				"pty-never-shown",
			);
		});
	});

	describe("closeTab", () => {
		it("tears down the closed tab's panes but not other tabs'", async () => {
			const tabA = makeTab({
				id: "tab-1",
				layoutJson: JSON.stringify({
					type: "terminal",
					id: "pane-a",
					ptyId: "",
				}),
			});
			const tabB = makeTab({
				id: "tab-2",
				layoutJson: JSON.stringify({
					type: "terminal",
					id: "pane-b",
					ptyId: "",
				}),
			});
			const workspace = makeWorkspace({ tabs: [tabA, tabB] });
			useWorkspaceStore.setState({
				workspaces: [workspace],
				activeTabByWorkspace: { "workspace-1": "tab-2" },
			});

			await useWorkspaceStore.getState().closeTab("tab-2");

			expect(teardownTerminal).toHaveBeenCalledWith("pane-b", undefined);
			expect(teardownTerminal).not.toHaveBeenCalledWith(
				"pane-a",
				expect.anything(),
			);
			expect(teardownTerminal).not.toHaveBeenCalledWith("pane-a", undefined);
			expect(
				useWorkspaceStore.getState().workspaces[0].tabs.map((t) => t.id),
			).toEqual(["tab-1"]);
		});
	});

	describe("closeWorkspace", () => {
		it("tears down every pane and unmarks the workspace as opened", async () => {
			const splitTab = makeTab({
				id: "tab-1",
				layoutJson: JSON.stringify({
					type: "split",
					id: "split-1",
					direction: "horizontal",
					ratio: 0.5,
					first: { type: "terminal", id: "pane-a", ptyId: "" },
					second: { type: "terminal", id: "pane-b", ptyId: "" },
				}),
			});
			const workspace = makeWorkspace({ tabs: [splitTab] });
			useWorkspaceStore.setState({
				workspaces: [workspace],
				activeWorkspaceId: "workspace-1",
			});

			await useWorkspaceStore.getState().closeWorkspace("workspace-1");

			expect(teardownTerminal).toHaveBeenCalledWith("pane-a", undefined);
			expect(teardownTerminal).toHaveBeenCalledWith("pane-b", undefined);
			expect(unmarkWorkspaceOpened).toHaveBeenCalledWith("workspace-1");
			// Its File windows close with it and are remembered (ADR-0046).
			expect(fileWindows.close).toHaveBeenCalledWith(["workspace-1"]);
			// Closed, not deleted — the workspace stays in the list.
			expect(useWorkspaceStore.getState().workspaces).toHaveLength(1);
		});

		const hostTab = () =>
			makeTab({
				id: "tab-1",
				layoutJson: JSON.stringify({
					type: "split",
					id: "split-1",
					direction: "horizontal",
					ratio: 0.5,
					first: { type: "terminal", id: "pane-a", ptyId: "pty-a" },
					// A pane in a Tab never shown in this Window: its PTY runs on
					// the Host, and the Window never attached to it.
					second: { type: "terminal", id: "pane-b", ptyId: "pty-b" },
				}),
			});

		it("asks its backend to end its terminals, then ends every pane here, also one never attached (ADR-0097)", async () => {
			vi.mocked(workspaces.close).mockClear();
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace({ tabs: [hostTab()] })],
				activeWorkspaceId: "workspace-1",
			});

			await expect(
				useWorkspaceStore.getState().closeWorkspace("workspace-1"),
			).resolves.toBe("ended");

			expect(workspaces.close).toHaveBeenCalledWith("workspace-1", true, false);
			expect(teardownTerminal).toHaveBeenCalledWith("pane-b", "pty-b");
			expect(detachTerminal).not.toHaveBeenCalled();
		});

		it("keeps the terminals when another window has it open: panes detach, ptyIds stay, a notice says so", async () => {
			const { useCloseNoticeStore } = await import("../closeNoticeStore");
			useCloseNoticeStore.setState({ notices: [] });
			vi.mocked(workspaces.close).mockResolvedValueOnce("kept");
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace({ tabs: [hostTab()] })],
				activeWorkspaceId: "workspace-1",
			});

			await expect(
				useWorkspaceStore.getState().closeWorkspace("workspace-1"),
			).resolves.toBe("kept");

			expect(teardownTerminal).not.toHaveBeenCalled();
			expect(detachTerminal).toHaveBeenCalledWith("pane-a");
			expect(detachTerminal).toHaveBeenCalledWith("pane-b");
			expect(unmarkWorkspaceOpened).toHaveBeenCalledWith("workspace-1");
			const layout = JSON.parse(
				useWorkspaceStore.getState().workspaces[0].tabs[0].layoutJson,
			);
			expect(layout.second.ptyId).toBe("pty-b");
			expect(useCloseNoticeStore.getState().notices.map((n) => n.text)).toEqual(
				[
					"Terminals keep running: Test Workspace is also open in another Abundio window.",
				],
			);
			const { takeKept } = await import("../../lib/keptWorkspaces");
			expect(takeKept("workspace-1")).toBe(true);
		});

		it("lets no exit of its terminals show while the close is on its way", async () => {
			let answer: (v: "ended") => void = () => {};
			vi.mocked(workspaces.close).mockReturnValueOnce(
				new Promise((r) => {
					answer = r;
				}),
			);
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace({ tabs: [hostTab()] })],
				ptyStatuses: {},
			});
			const closing = useWorkspaceStore
				.getState()
				.closeWorkspace("workspace-1");
			await vi.waitFor(() => expect(workspaces.close).toHaveBeenCalled());
			useWorkspaceStore
				.getState()
				.setPtyStatus("pty-b", { type: "exited", code: 1 });
			expect(useWorkspaceStore.getState().ptyStatuses["pty-b"]).toBeUndefined();
			answer("ended");
			await closing;
		});

		it("changes nothing here when a close counting on another window answers wouldEnd", async () => {
			vi.mocked(workspaces.close).mockClear();
			vi.mocked(workspaces.close).mockResolvedValueOnce("wouldEnd");
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace({ tabs: [hostTab()] })],
				activeWorkspaceId: "workspace-1",
			});

			await expect(
				useWorkspaceStore
					.getState()
					.closeWorkspace("workspace-1", { onlyIfKept: true }),
			).resolves.toBe("wouldEnd");

			expect(workspaces.close).toHaveBeenCalledWith("workspace-1", true, true);
			expect(teardownTerminal).not.toHaveBeenCalled();
			expect(detachTerminal).not.toHaveBeenCalled();
			expect(unmarkWorkspaceOpened).not.toHaveBeenCalled();
			const { isClosingWorkspace } = await import("../workspaceStore");
			expect(isClosingWorkspace("workspace-1")).toBe(false);
		});

		it("keeps a Workspace closing until the last of two quick closes is answered", async () => {
			const { isClosingWorkspace } = await import("../workspaceStore");
			const answers: ((v: "ended") => void)[] = [];
			const pending = () =>
				new Promise<"ended">((r) => {
					answers.push(r);
				});
			vi.mocked(workspaces.close)
				.mockReturnValueOnce(pending())
				.mockReturnValueOnce(pending());
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace({ tabs: [hostTab()] })],
				ptyStatuses: {},
			});
			const first = useWorkspaceStore.getState().closeWorkspace("workspace-1");
			const second = useWorkspaceStore.getState().closeWorkspace("workspace-1");
			await vi.waitFor(() => expect(answers).toHaveLength(2));
			answers[0]("ended");
			await first;
			expect(isClosingWorkspace("workspace-1")).toBe(true);
			answers[1]("ended");
			await second;
			expect(isClosingWorkspace("workspace-1")).toBe(false);
		});

		it("stays open when its backend refuses the close", async () => {
			vi.mocked(workspaces.close).mockRejectedValueOnce(new Error("lost"));
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace({ tabs: [hostTab()] })],
				activeWorkspaceId: "workspace-1",
			});

			await expect(
				useWorkspaceStore.getState().closeWorkspace("workspace-1"),
			).rejects.toThrow("lost");

			expect(teardownTerminal).not.toHaveBeenCalled();
			expect(unmarkWorkspaceOpened).not.toHaveBeenCalled();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe(
				"workspace-1",
			);
		});

		it("is refused, sending nothing, while its Host is not connected", async () => {
			const { useProfileStore } = await import("../profileStore");
			const { useHostLinkStore } = await import("../hostLinkStore");
			const remoteBefore = useProfileStore.getState().remote;
			const linkBefore = useHostLinkStore.getState().link;
			vi.mocked(workspaces.close).mockClear();
			useProfileStore.setState({
				remote: { hostId: "box", hostName: "box" } as never,
			});
			useHostLinkStore.setState({
				link: { state: "offline", reason: "", signIn: false, retryAt: null },
			} as never);
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace({ tabs: [hostTab()] })],
			});
			try {
				await expect(
					useWorkspaceStore.getState().closeWorkspace("workspace-1"),
				).rejects.toThrow("Not connected to box");
				await expect(
					useWorkspaceStore.getState().deleteWorkspace("workspace-1"),
				).rejects.toThrow("Not connected to box");
				await expect(
					useWorkspaceStore.getState().closeTab("tab-1"),
				).rejects.toThrow("Not connected to box");
				expect(workspaces.close).not.toHaveBeenCalled();
				expect(teardownTerminal).not.toHaveBeenCalled();
				expect(useWorkspaceStore.getState().workspaces).toHaveLength(1);
			} finally {
				useProfileStore.setState({ remote: remoteBefore });
				useHostLinkStore.setState({ link: linkBefore });
			}
		});

		it("after a worktree removal, drops the Workspace here even when its Host has just gone out of reach", async () => {
			const { useProfileStore } = await import("../profileStore");
			const { useHostLinkStore } = await import("../hostLinkStore");
			const remoteBefore = useProfileStore.getState().remote;
			const linkBefore = useHostLinkStore.getState().link;
			vi.mocked(workspaces.close).mockClear();
			vi.mocked(workspaces.delete).mockRejectedValueOnce(
				new Error("connection lost"),
			);
			useProfileStore.setState({
				remote: { hostId: "box", hostName: "box" } as never,
			});
			useHostLinkStore.setState({
				link: { state: "offline", reason: "", signIn: false, retryAt: null },
			} as never);
			useWorkspaceStore.setState({
				workspaces: [makeWorkspace({ tabs: [hostTab()] })],
			});
			try {
				await expect(
					useWorkspaceStore
						.getState()
						.closeWorkspace("workspace-1", { afterRemoval: true }),
				).resolves.toBe("ended");
				await useWorkspaceStore
					.getState()
					.deleteWorkspace("workspace-1", { afterRemoval: true });
				// The Host already deleted it and ended its PTYs.
				expect(workspaces.close).not.toHaveBeenCalled();
				expect(teardownTerminal).toHaveBeenCalledWith("pane-b", "pty-b");
				expect(useWorkspaceStore.getState().workspaces).toHaveLength(0);
			} finally {
				useProfileStore.setState({ remote: remoteBefore });
				useHostLinkStore.setState({ link: linkBefore });
			}
		});
	});

	describe("Workspace restore (ADR-0052)", () => {
		const three = () => [
			makeWorkspace({
				id: "a",
				tabs: [makeTab({ id: "ta", workspaceId: "a" })],
			}),
			makeWorkspace({
				id: "b",
				tabs: [makeTab({ id: "tb", workspaceId: "b" })],
			}),
			makeWorkspace({
				id: "c",
				tabs: [makeTab({ id: "tc", workspaceId: "c" })],
			}),
		];

		beforeEach(() => {
			useSettingsStore.setState({ reopenWorkspacesOnOpen: true });
			vi.mocked(workspaces.restoreSet).mockClear();
			vi.mocked(workspaces.setRestoreOpened).mockClear();
			vi.mocked(workspaces.setRestoreActive).mockClear();
		});

		it("reopens the remembered Workspaces and makes the Active one Active", async () => {
			vi.mocked(workspaces.list).mockResolvedValueOnce(three());
			vi.mocked(workspaces.restoreSet).mockResolvedValueOnce({
				opened: ["a", "c"],
				active: "c",
			});
			await useWorkspaceStore.getState().loadWorkspaces();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("c");
			const marked = markWorkspaceOpened.mock.calls.map((c) => c[0]);
			expect(new Set(marked)).toEqual(new Set(["a", "c"]));
			// The Active one is opened first, so its terminals spawn first.
			expect(marked[0]).toBe("c");
		});

		it("falls back to the first restored Workspace when the Active one did not come back", async () => {
			vi.mocked(workspaces.list).mockResolvedValueOnce(three());
			vi.mocked(workspaces.restoreSet).mockResolvedValueOnce({
				opened: ["b", "c"],
				active: null,
			});
			await useWorkspaceStore.getState().loadWorkspaces();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("b");
		});

		it("ignores ids the loaded list does not contain", async () => {
			vi.mocked(workspaces.list).mockResolvedValueOnce(three());
			vi.mocked(workspaces.restoreSet).mockResolvedValueOnce({
				opened: ["gone"],
				active: "gone",
			});
			await useWorkspaceStore.getState().loadWorkspaces();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBeNull();
			expect(markWorkspaceOpened).not.toHaveBeenCalled();
		});

		it("restores nothing when the setting is off", async () => {
			useSettingsStore.setState({ reopenWorkspacesOnOpen: false });
			vi.mocked(workspaces.list).mockResolvedValueOnce(three());
			await useWorkspaceStore.getState().loadWorkspaces();
			expect(workspaces.restoreSet).not.toHaveBeenCalled();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBeNull();
		});

		it("does not override a Workspace that is already Active", async () => {
			useWorkspaceStore.setState({ activeWorkspaceId: "a" });
			vi.mocked(workspaces.list).mockResolvedValueOnce(three());
			await useWorkspaceStore.getState().loadWorkspaces();
			expect(workspaces.restoreSet).not.toHaveBeenCalled();
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("a");
		});

		it("gives way to a Workspace the user picked while the read was in flight", async () => {
			let resolve: (v: { opened: string[]; active: string | null }) => void =
				() => {};
			vi.mocked(workspaces.list).mockResolvedValueOnce(three());
			vi.mocked(workspaces.restoreSet).mockReturnValueOnce(
				new Promise((r) => {
					resolve = r;
				}),
			);
			const loading = useWorkspaceStore.getState().loadWorkspaces();
			await vi.waitFor(() => expect(workspaces.restoreSet).toHaveBeenCalled());
			useWorkspaceStore.getState().setActiveWorkspace("b");
			markWorkspaceOpened.mockClear();
			resolve({ opened: ["a", "c"], active: "c" });
			await loading;
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("b");
			expect(markWorkspaceOpened).not.toHaveBeenCalled();
		});

		it("says so until the Opened workspaces are back, also after a failed read", async () => {
			const seen: boolean[] = [];
			const restoring = () => useWorkspaceStore.getState().restoringOpened;
			for (const answer of [
				() => Promise.resolve({ opened: ["a"], active: "a" }),
				() => Promise.reject(new Error("read failed")),
			]) {
				useWorkspaceStore.setState({ activeWorkspaceId: null });
				vi.mocked(workspaces.list).mockResolvedValueOnce(three());
				vi.mocked(workspaces.restoreSet).mockImplementationOnce(() => {
					seen.push(restoring());
					return answer();
				});
				await useWorkspaceStore.getState().loadWorkspaces();
				seen.push(restoring());
			}
			expect(seen).toEqual([true, false, true, false]);
		});

		it("lets no older load end a newer restore", () => {
			const restoring = () => useWorkspaceStore.getState().restoringOpened;
			const endOld = beginOpenedRestore();
			const endNew = beginOpenedRestore();
			endOld();
			expect(restoring()).toBe(true);
			endNew();
			expect(restoring()).toBe(false);
		});

		it("gives way when the Profile changed while the read was in flight", async () => {
			const { useProfileStore } = await import("../profileStore");
			const before = useProfileStore.getState().activeProfileId;
			let resolve: (v: { opened: string[]; active: string | null }) => void =
				() => {};
			vi.mocked(workspaces.list).mockResolvedValueOnce(three());
			vi.mocked(workspaces.restoreSet).mockReturnValueOnce(
				new Promise((r) => {
					resolve = r;
				}),
			);
			const loading = useWorkspaceStore.getState().loadWorkspaces();
			await vi.waitFor(() => expect(workspaces.restoreSet).toHaveBeenCalled());
			useProfileStore.setState({ activeProfileId: "p-other" });
			resolve({ opened: ["a"], active: "a" });
			await loading;
			useProfileStore.setState({ activeProfileId: before });
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBeNull();
			expect(markWorkspaceOpened).not.toHaveBeenCalled();
		});

		it("remembers the Active workspace", async () => {
			useWorkspaceStore.setState({ workspaces: three() });
			useWorkspaceStore.getState().setActiveWorkspace("b");
			// Writes are queued per row, so they start a microtask later.
			await vi.waitFor(() =>
				expect(workspaces.setRestoreActive).toHaveBeenCalledWith(
					expect.any(String),
					"b",
				),
			);
		});

		it("closing forgets by default, and keeps with { forget: false }", async () => {
			useWorkspaceStore.setState({ workspaces: three() });
			vi.mocked(workspaces.close).mockClear();
			await useWorkspaceStore.getState().closeWorkspace("a");
			// One call does both, on its backend (ADR-0097).
			expect(workspaces.close).toHaveBeenCalledWith("a", true, false);
			await useWorkspaceStore.getState().closeWorkspace("b", { forget: false });
			expect(workspaces.close).toHaveBeenCalledWith("b", false, false);
			await new Promise((r) => setTimeout(r, 0));
			expect(workspaces.setRestoreOpened).not.toHaveBeenCalled();
		});
	});

	describe("Missing folder (ADR-0053)", () => {
		const two = () => [
			makeWorkspace({
				id: "a",
				tabs: [makeTab({ id: "ta", workspaceId: "a" })],
			}),
			makeWorkspace({
				id: "m",
				tabs: [makeTab({ id: "tm", workspaceId: "m" })],
			}),
		];

		beforeEach(() => {
			useSettingsStore.setState({ reopenWorkspacesOnOpen: true });
			vi.mocked(workspaces.missingFolders).mockReset();
			vi.mocked(workspaces.missingFolders).mockResolvedValue([]);
			vi.mocked(workspaces.restoreSet).mockReset();
			vi.mocked(workspaces.restoreSet).mockResolvedValue({
				opened: [],
				active: null,
			});
			vi.mocked(workspaces.setRestoreActive).mockClear();
		});

		it("loadWorkspaces records which folders are missing", async () => {
			vi.mocked(workspaces.list).mockResolvedValueOnce(two());
			vi.mocked(workspaces.missingFolders).mockResolvedValueOnce(["m"]);
			await useWorkspaceStore.getState().loadWorkspaces();
			expect(useWorkspaceStore.getState().missingFolderIds).toEqual(
				new Set(["m"]),
			);
		});

		it("selecting a Missing folder makes it Active without opening or remembering it", async () => {
			useWorkspaceStore.setState({
				workspaces: two(),
				missingFolderIds: new Set(["m"]),
			});
			useWorkspaceStore.getState().beginWorkspaceSwitch("m");
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("m");
			expect(useWorkspaceStore.getState().switchingWorkspaceId).toBeNull();
			expect(markWorkspaceOpened).not.toHaveBeenCalled();
			await new Promise((r) => setTimeout(r, 0));
			expect(workspaces.setRestoreActive).not.toHaveBeenCalled();
		});

		it("a folder that comes back while its panel is shown opens in place", async () => {
			useWorkspaceStore.setState({
				workspaces: two(),
				missingFolderIds: new Set(["m"]),
				activeWorkspaceId: "m",
			});
			await useWorkspaceStore.getState().refreshMissingFolders();
			expect(useWorkspaceStore.getState().missingFolderIds.size).toBe(0);
			expect(markWorkspaceOpened).toHaveBeenCalledWith("m");
		});

		it("a folder that comes back reopens in the background when it is on the restore list", async () => {
			useWorkspaceStore.setState({
				workspaces: two(),
				missingFolderIds: new Set(["m"]),
				activeWorkspaceId: "a",
			});
			mockOpenedWorkspaceIds.add("a");
			vi.mocked(workspaces.restoreSet).mockResolvedValueOnce({
				opened: ["a", "m"],
				active: "a",
			});
			await useWorkspaceStore.getState().refreshMissingFolders();
			expect(markWorkspaceOpened).toHaveBeenCalledWith("m");
			expect(markWorkspaceOpened).not.toHaveBeenCalledWith("a");
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("a");
		});

		it("a folder that comes back stays closed when it is not on the restore list", async () => {
			useWorkspaceStore.setState({
				workspaces: two(),
				missingFolderIds: new Set(["m"]),
			});
			await useWorkspaceStore.getState().refreshMissingFolders();
			expect(markWorkspaceOpened).not.toHaveBeenCalled();
		});

		it("switching back to an Opened Workspace whose folder vanished remembers it as Active", async () => {
			useWorkspaceStore.setState({
				workspaces: two(),
				missingFolderIds: new Set(["m"]),
			});
			mockOpenedWorkspaceIds.add("m");
			useWorkspaceStore.getState().setActiveWorkspace("m");
			await vi.waitFor(() =>
				expect(workspaces.setRestoreActive).toHaveBeenCalledWith(
					expect.any(String),
					"m",
				),
			);
		});

		it("runs one check at a time", async () => {
			let release: (ids: string[]) => void = () => {};
			vi.mocked(workspaces.missingFolders).mockReturnValueOnce(
				new Promise((r) => {
					release = r;
				}),
			);
			const first = useWorkspaceStore.getState().refreshMissingFolders();
			const second = useWorkspaceStore.getState().refreshMissingFolders();
			expect(second).toBe(first);
			release([]);
			await first;
			expect(workspaces.missingFolders).toHaveBeenCalledTimes(1);
		});

		it("a failed check leaves the marks alone", async () => {
			useWorkspaceStore.setState({ missingFolderIds: new Set(["m"]) });
			vi.mocked(workspaces.missingFolders).mockRejectedValueOnce(
				new Error("boom"),
			);
			await useWorkspaceStore.getState().refreshMissingFolders();
			expect(useWorkspaceStore.getState().missingFolderIds).toEqual(
				new Set(["m"]),
			);
		});
	});

	describe("addDiscoveredWorktree", () => {
		it("records the active tab so switching later renders the first tab", async () => {
			const { workspaces } = await import("../../lib/ipc");
			const discovered = makeWorkspace({
				id: "wt-1",
				rootFolder: "/repo/feature",
				tabs: [makeTab({ id: "wt-tab-1", workspaceId: "wt-1" })],
			});
			vi.mocked(workspaces.create).mockResolvedValueOnce(discovered);

			await useWorkspaceStore
				.getState()
				.addDiscoveredWorktree("feature", "/repo/feature");

			// The invariant that loadWorkspaces establishes for every workspace:
			// activeTabByWorkspace[id] points at the first tab. Without it,
			// setActiveWorkspace can't resolve a tab and no content renders.
			expect(useWorkspaceStore.getState().activeTabByWorkspace["wt-1"]).toBe(
				"wt-tab-1",
			);
			// Still unopened: not activated, not marked opened.
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBeNull();
			expect(markWorkspaceOpened).not.toHaveBeenCalled();
		});

		it("activates the first tab when the discovered worktree is switched to", async () => {
			const { workspaces } = await import("../../lib/ipc");
			const discovered = makeWorkspace({
				id: "wt-1",
				rootFolder: "/repo/feature",
				tabs: [makeTab({ id: "wt-tab-1", workspaceId: "wt-1" })],
			});
			vi.mocked(workspaces.create).mockResolvedValueOnce(discovered);

			await useWorkspaceStore
				.getState()
				.addDiscoveredWorktree("feature", "/repo/feature");
			useWorkspaceStore.getState().setActiveWorkspace("wt-1");

			expect(useWorkspaceStore.getState().focusedPaneId).toBe("pane-1");
		});

		it("dedups against an existing workspace for the same folder", async () => {
			const existing = makeWorkspace({ rootFolder: "/repo/feature" });
			useWorkspaceStore.setState({ workspaces: [existing] });

			const result = await useWorkspaceStore
				.getState()
				.addDiscoveredWorktree("feature", "/repo/feature");

			expect(result).toBeNull();
			expect(useWorkspaceStore.getState().workspaces).toHaveLength(1);
		});
	});

	describe("addWorktreeWorkspace", () => {
		const agent: CodingAgent = {
			id: "claude",
			name: "Claude Code",
			command: "claude",
			args: [],
			builtin: true,
			enabled: true,
		};
		const entry: WorktreeEntry = {
			path: "/repo/feature",
			branch: "feature",
			isPrimary: false,
			exists: true,
		};

		it("seeds setup commands onto a worktree the watcher raced in first", async () => {
			// Watcher won the race and registered the worktree as an unopened
			// Workspace (no setup commands seeded). Its focal pane has no PTY yet.
			const raced = makeWorkspace({
				id: "wt-1",
				rootFolder: "/repo/feature",
				tabs: [makeTab({ id: "wt-tab-1", workspaceId: "wt-1" })],
			});
			useWorkspaceStore.setState({ workspaces: [raced] });

			const result = await useWorkspaceStore
				.getState()
				.addWorktreeWorkspace(entry, "npm install\nnpm run dev", undefined);

			// Reuses the raced-in entry — no duplicate workspace.
			expect(result).toBe(raced);
			expect(useWorkspaceStore.getState().workspaces).toHaveLength(1);
			// Its focal pane carries the configured setup commands so they run once
			// its PTY spawns — the bug was this being silently skipped.
			expect(takePendingAgent("pane-1")).toEqual({
				commands: ["npm install", "npm run dev"],
				noAgent: true,
			});
		});

		it("queues each setup command, then the agent, as a line of its own", async () => {
			useWorkspaceStore.setState({
				workspaces: [
					makeWorkspace({
						id: "wt-1",
						rootFolder: "/repo/feature",
						tabs: [makeTab({ id: "wt-tab-1", workspaceId: "wt-1" })],
					}),
				],
			});

			await useWorkspaceStore
				.getState()
				.addWorktreeWorkspace(
					entry,
					"  npm install\r\n\n   \ncp '../a b/.env' .env  \n",
					{ ...agent, args: ["--verbose"] },
				);

			expect(takePendingAgent("pane-1")).toEqual({
				commands: ["npm install", "cp '../a b/.env' .env", "claude --verbose"],
			});
		});

		it("queues nothing with no setup commands and no agent", async () => {
			useWorkspaceStore.setState({
				workspaces: [
					makeWorkspace({
						id: "wt-1",
						rootFolder: "/repo/feature",
						tabs: [makeTab({ id: "wt-tab-1", workspaceId: "wt-1" })],
					}),
				],
			});

			await useWorkspaceStore
				.getState()
				.addWorktreeWorkspace(entry, " \n", undefined);

			expect(takePendingAgent("pane-1")).toBeUndefined();
		});

		it("seeds the chosen agent when the watcher already raced the entry in", async () => {
			// addDiscoveredWorktree created a bare unopened entry during the slow
			// `git worktree add` — the regression: the agent must not be dropped.
			const discovered = makeWorkspace({
				id: "wt-1",
				rootFolder: "/repo/feature",
				tabs: [
					makeTab({
						id: "wt-tab-1",
						workspaceId: "wt-1",
						layoutJson: JSON.stringify({
							type: "terminal",
							id: "wt-pane-1",
							ptyId: "",
						}),
					}),
				],
			});
			useWorkspaceStore.setState({ workspaces: [discovered] });

			const result = await useWorkspaceStore
				.getState()
				.addWorktreeWorkspace(entry, "", agent);

			expect(result).toBe(discovered);
			// No duplicate workspace created for the same folder.
			expect(useWorkspaceStore.getState().workspaces).toHaveLength(1);
			expect(takePendingAgent("wt-pane-1")).toEqual({ commands: ["claude"] });
		});

		it("does not re-seed an entry that is already open", async () => {
			mockOpenedWorkspaceIds = new Set(["wt-1"]);
			const discovered = makeWorkspace({
				id: "wt-1",
				rootFolder: "/repo/feature",
				tabs: [
					makeTab({
						id: "wt-tab-1",
						workspaceId: "wt-1",
						layoutJson: JSON.stringify({
							type: "terminal",
							id: "open-pane-1",
							ptyId: "pty-live",
						}),
					}),
				],
			});
			useWorkspaceStore.setState({ workspaces: [discovered] });

			await useWorkspaceStore.getState().addWorktreeWorkspace(entry, "", agent);

			expect(takePendingAgent("open-pane-1")).toBeUndefined();
		});

		it("seeds the agent when it creates the entry itself (no race)", async () => {
			const { workspaces } = await import("../../lib/ipc");
			const created = makeWorkspace({
				id: "wt-2",
				rootFolder: "/repo/feature",
				tabs: [
					makeTab({
						id: "wt-tab-2",
						workspaceId: "wt-2",
						layoutJson: JSON.stringify({
							type: "terminal",
							id: "new-pane-1",
							ptyId: "",
						}),
					}),
				],
			});
			vi.mocked(workspaces.create).mockResolvedValueOnce(created);

			const result = await useWorkspaceStore
				.getState()
				.addWorktreeWorkspace(entry, "", agent);

			expect(result).toBe(created);
			expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("wt-2");
			expect(takePendingAgent("new-pane-1")).toEqual({ commands: ["claude"] });
		});

		// Its focal pane already runs, so a seed would never be consumed and the
		// task would vanish; it starts in a new Tab of that Workspace instead.
		it("with a task on an already-open raced-in worktree starts it in a new Tab", async () => {
			mockOpenedWorkspaceIds = new Set(["wt-1"]);
			const { tabs } = await import("../../lib/ipc");
			const open = makeWorkspace({
				id: "wt-1",
				rootFolder: "/repo/feature",
				tabs: [makeTab({ id: "wt-tab-1", workspaceId: "wt-1" })],
			});
			useWorkspaceStore.setState({ workspaces: [open] });
			vi.mocked(tabs.create).mockResolvedValueOnce(
				makeTab({
					id: "wt-tab-2",
					workspaceId: "wt-1",
					name: "do it",
					layoutJson: JSON.stringify({
						type: "terminal",
						id: "wt-task-pane",
						ptyId: "",
					}),
				}),
			);
			const seeded: string[] = [];

			await useWorkspaceStore
				.getState()
				.addWorktreeWorkspace(entry, "", agent, {
					background: true,
					task: {
						argv: ["claude", "do it"],
						agentId: "claude",
						tabName: "do it",
						onSeeded: (id) => seeded.push(id),
					},
				});

			expect(vi.mocked(tabs.create)).toHaveBeenLastCalledWith("wt-1", "do it");
			expect(takePendingTask("wt-task-pane")).toEqual({
				argv: ["claude", "do it"],
				agentId: "claude",
			});
			expect(seeded).toEqual(["wt-task-pane"]);
			expect(takePendingTask("pane-1")).toBeUndefined();
		});

		it("with a task renames a raced-in Tab through the store, not in place", async () => {
			const tab = makeTab({ id: "wt-tab-1", workspaceId: "wt-1" });
			const raced = makeWorkspace({
				id: "wt-1",
				rootFolder: "/repo/feature",
				tabs: [tab],
			});
			useWorkspaceStore.setState({ workspaces: [raced] });

			await useWorkspaceStore
				.getState()
				.addWorktreeWorkspace(entry, "", agent, {
					task: { argv: ["claude", "x"], agentId: "claude", tabName: "x task" },
				});

			expect(tab.name).toBe("Terminal 1");
			const after = useWorkspaceStore.getState().workspaces[0];
			expect(after).not.toBe(raced);
			expect(after.tabs[0].name).toBe("x task");
			takePendingTask("pane-1");
		});

		it("with a task runs setup commands inside the task, not typed", async () => {
			const { workspaces, tabs } = await import("../../lib/ipc");
			const created = makeWorkspace({
				id: "wt-3",
				rootFolder: "/repo/feature",
				tabs: [
					makeTab({
						id: "wt-tab-3",
						workspaceId: "wt-3",
						layoutJson: JSON.stringify({
							type: "terminal",
							id: "task-wt-pane",
							ptyId: "",
						}),
					}),
				],
			});
			vi.mocked(workspaces.create).mockResolvedValueOnce(created);

			await useWorkspaceStore
				.getState()
				.addWorktreeWorkspace(entry, "npm install\n\n  npm run dev ", agent, {
					task: {
						argv: ["claude", "do it"],
						agentId: "claude",
						tabName: "do it",
					},
				});

			expect(takePendingAgent("task-wt-pane")).toBeUndefined();
			expect(takePendingTask("task-wt-pane")).toEqual({
				argv: ["claude", "do it"],
				agentId: "claude",
				setup: "npm install\nnpm run dev",
			});
			expect(vi.mocked(tabs.update)).toHaveBeenCalledWith("wt-tab-3", {
				name: "do it",
			});
		});
	});
});

// A Tab's remembered focus can name a pane closed from a Fleet tile while the
// Tab was not active; restoring it would focus nothing.
describe("restoreTabFocus", () => {
	const layout: PaneNode = {
		type: "split",
		id: "s",
		direction: "vertical",
		ratio: 0.5,
		first: { type: "terminal", id: "p1", ptyId: "" },
		second: { type: "terminal", id: "p2", ptyId: "" },
	} as PaneNode;
	const list = [
		{
			id: "w",
			tabs: [{ id: "t", layoutJson: JSON.stringify(layout) }],
		},
	] as unknown as Parameters<typeof restoreTabFocus>[0];

	it("restores the remembered pane while it still exists", () => {
		expect(restoreTabFocus(list, "w", "t", { t: "p2" })).toBe("p2");
	});

	it("falls back to the first pane when the remembered one is gone", () => {
		expect(restoreTabFocus(list, "w", "t", { t: "closed" })).toBe("p1");
		expect(restoreTabFocus(list, "w", "t", {})).toBe("p1");
	});

	it("gives nothing for an unknown Tab", () => {
		expect(restoreTabFocus(list, "w", "nope", {})).toBeNull();
	});
});

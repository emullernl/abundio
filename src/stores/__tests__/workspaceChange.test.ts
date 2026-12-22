// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
	list: [] as unknown[],
	alive: [] as string[],
	detached: [] as string[],
	killed: [] as string[],
	handedOver: [] as string[][],
}));
vi.mock("../../lib/appWindow", async (original) => ({
	...(await original<object>()),
	appWindow: () => ({ label: "main" }),
}));
vi.mock("../../lib/terminalManager", async (original) => ({
	...(await original<object>()),
	detachTerminal: (id: string) => h.detached.push(id),
	teardownTerminal: (id: string) => h.killed.push(id),
}));

import { fileWindows, pty, workspaces } from "../../lib/ipc";
import { hasPendingAgent } from "../../lib/pendingAgentRegistry";
import { useExplorerStore } from "../explorerStore";
import { fallbackProfileId } from "../profileStore";
import { usePtyActivityStore } from "../ptyActivityStore";
import { useUnsavedTextStore } from "../unsavedTextStore";
import { takeWorkspaceChange, useWorkspaceStore } from "../workspaceStore";

vi.spyOn(workspaces, "list").mockImplementation(async () => h.list as never);
vi.spyOn(workspaces, "setRestoreOpened").mockResolvedValue(undefined);
vi.spyOn(pty, "alive").mockImplementation(async () => h.alive);
vi.spyOn(fileWindows, "handOver").mockImplementation(async (ids) => {
	h.handedOver.push(ids);
});

const ws = (id: string, panes: object) => ({
	id,
	name: id,
	rootFolder: `/${id}`,
	tabs: [
		{
			id: `t-${id}`,
			workspaceId: id,
			name: "1",
			layoutJson: JSON.stringify(panes),
			position: 0,
		},
	],
});
const terminal = (id: string, ptyId: string, agentId?: string) => ({
	type: "terminal",
	id,
	ptyId,
	...(agentId ? { agentId } : {}),
});
const change = (what: object) =>
	takeWorkspaceChange({ profileId: fallbackProfileId(), ...what });
const opened = () => usePtyActivityStore.getState().openedWorkspaceIds;

beforeEach(() => {
	h.alive = [];
	h.detached.length = 0;
	h.killed.length = 0;
	h.handedOver.length = 0;
	const a = ws("a", { type: "file", id: "fa", filePath: "/a/x.ts" });
	h.list = [a];
	useUnsavedTextStore.setState({ entries: [], open: false });
	usePtyActivityStore.setState({ openedWorkspaceIds: new Set(["a"]) });
	useWorkspaceStore.setState({
		workspaces: [a] as never,
		activeWorkspaceId: "a",
		focusedPaneId: "fa",
		missingFolderIds: new Set(),
	});
	useExplorerStore.setState({
		filePanes: {
			fa: {
				filePath: "/a/x.ts",
				fileName: "x.ts",
				content: "mine",
				isDirty: true,
			},
		} as never,
	});
});

describe("Workspaces an Agent opened (ADR-0100)", () => {
	it("open here in the background, with the terminals already running in them", async () => {
		h.list = [
			...h.list,
			ws("new", {
				type: "split",
				id: "s",
				direction: "horizontal",
				ratio: 0.5,
				first: terminal("p1", "live", "claude"),
				second: terminal("p2", "dead"),
			}),
		];
		h.alive = ["live"];
		await change({ opened: ["new"] });
		expect(opened().has("new")).toBe(true);
		const s = useWorkspaceStore.getState();
		expect(s.activeWorkspaceId).toBe("a");
		expect(s.focusedPaneId).toBe("fa");
		const layout = s.workspaces.find((w) => w.id === "new")?.tabs[0].layoutJson;
		expect(layout).toContain('"ptyId":"live"');
		expect(layout).not.toContain("dead");
		// Its Agent runs: nothing is queued to start it a second time.
		expect(hasPendingAgent("p1")).toBe(false);
	});

	it("one only added is listed, not opened", async () => {
		h.list = [...h.list, ws("new", terminal("p1", ""))];
		await change({});
		expect(opened().has("new")).toBe(false);
		expect(useWorkspaceStore.getState().workspaces).toHaveLength(2);
	});
});

describe("Workspaces an Agent closed or removed", () => {
	it("a closed one shows closed, and its unsaved text is kept", async () => {
		await change({ closed: ["a"] });
		expect(opened().has("a")).toBe(false);
		expect(useWorkspaceStore.getState().workspaces).toHaveLength(1);
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBeNull();
		expect(useUnsavedTextStore.getState().entries).toMatchObject([
			{ filePath: "/a/x.ts", content: "mine" },
		]);
		expect(useExplorerStore.getState().filePanes).toEqual({});
		expect(h.handedOver).toEqual([["a"]]);
		// Its terminals ended on the Host: nothing is killed from here.
		expect(h.killed).toEqual([]);
		expect(h.detached).toEqual(["fa"]);
	});

	it("removing the one on screen goes to another open one", async () => {
		h.list = [ws("a", terminal("pa", "x")), ws("b", terminal("pb", "y"))];
		h.alive = ["y"];
		await change({ opened: ["b"] });
		useWorkspaceStore.setState({
			activeWorkspaceId: "a",
			focusedPaneId: "pa",
		});
		h.list = h.list.slice(1);
		await change({});
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("b");
		expect(useWorkspaceStore.getState().focusedPaneId).not.toBe("pa");
		h.list = [];
		await change({});
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBeNull();
	});

	it("a removed one goes, and its unsaved text is kept", async () => {
		h.list = [];
		await change({});
		expect(useWorkspaceStore.getState().workspaces).toEqual([]);
		expect(useUnsavedTextStore.getState().entries).toHaveLength(1);
	});
});

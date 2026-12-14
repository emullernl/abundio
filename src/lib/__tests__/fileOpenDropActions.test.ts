// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const pathKinds = vi.fn();
const addDroppedTab = vi.fn();
vi.mock("../ipc", async (orig) => {
	const real = await orig<typeof import("../ipc")>();
	return {
		...real,
		fs: { ...real.fs, pathKinds: (p: string[]) => pathKinds(p) },
		orchestrator: {
			...real.orchestrator,
			addDroppedTab: (...a: unknown[]) => addDroppedTab(...a),
			selectTab: () => Promise.resolve(),
		},
	};
});

const { openDroppedFiles } = await import("../fileOpenDropActions");
const { useFileDropStore } = await import("../fileDropStore");
const { useWorkspaceStore } = await import("../../stores/workspaceStore");
const { useExplorerStore } = await import("../../stores/explorerStore");
const { useOrchestratorStore } = await import("../../stores/orchestratorStore");
const { parseTabLayout } = await import("../paneTree");

const terminal = { type: "terminal", id: "term", ptyId: "" };
const openFile = vi.fn(() => Promise.resolve());
const updateLayout = vi.fn(() => Promise.resolve());
const setActiveTab = vi.fn();
const setFocusedPane = vi.fn();

function seed(tabs: Array<{ id: string; layout: unknown }>) {
	useWorkspaceStore.setState({
		workspaces: [
			{
				id: "w1",
				rootFolder: "/p/app",
				tabs: tabs.map((t) => ({
					id: t.id,
					layoutJson: JSON.stringify(t.layout),
				})),
			},
			{ id: "orch", kind: "orchestrator", rootFolder: "/o", tabs: [] },
		] as never,
		updateLayout,
		setActiveTab,
		setFocusedPane,
	} as never);
}

describe("openDroppedFiles", () => {
	beforeEach(() => {
		vi.clearAllMocks();
		useExplorerStore.setState({ openFile } as never);
		useFileDropStore.setState({ note: null, confirm: null });
		useOrchestratorStore.setState({ fileTabs: [], selectedTabId: null });
		seed([{ id: "t1", layout: terminal }]);
	});

	it("opens each file in its own Tab, in drop order, and skips folders", async () => {
		pathKinds.mockResolvedValue(["file", "dir", "file"]);
		await openDroppedFiles(
			{ kind: "tabs", workspaceId: "w1", fromEdge: false },
			["/dl/a.txt", "/dl/folder", "/p/app/b.ts"],
		);
		expect(openFile.mock.calls).toEqual([
			["w1", "/dl/a.txt"],
			["w1", "/p/app/b.ts"],
		]);
		expect(useFileDropStore.getState().note).toBe(
			"Skipped 1 folder: only files open",
		);
	});

	it("splits the target pane with the file beside it and focuses it", async () => {
		pathKinds.mockResolvedValue(["file"]);
		await openDroppedFiles(
			{
				kind: "beside",
				workspaceId: "w1",
				tabId: "t1",
				paneId: "term",
				edge: "right",
			},
			["/dl/notes.txt"],
		);
		expect(updateLayout).toHaveBeenCalledTimes(1);
		const [tabId, layout] = updateLayout.mock.calls[0] as unknown as [
			string,
			{
				type: string;
				direction: string;
				first: { id: string };
				second: { type: string; id: string; filePath: string };
			},
		];
		expect(tabId).toBe("t1");
		expect(layout).toMatchObject({
			type: "split",
			direction: "vertical",
			first: { id: "term" },
			second: { type: "file", filePath: "/dl/notes.txt" },
		});
		expect(setFocusedPane).toHaveBeenCalledWith(layout.second.id);
		// The outside path survives the layout's save and reload.
		expect(parseTabLayout(JSON.stringify(layout))).toEqual(layout);
	});

	it("brings forward a file already open instead of splitting", async () => {
		seed([
			{ id: "t1", layout: terminal },
			{
				id: "t2",
				layout: { type: "file", id: "fp", filePath: "/dl/notes.txt" },
			},
		]);
		pathKinds.mockResolvedValue(["file"]);
		await openDroppedFiles(
			{
				kind: "beside",
				workspaceId: "w1",
				tabId: "t1",
				paneId: "term",
				edge: "left",
			},
			["/dl/notes.txt"],
		);
		expect(updateLayout).not.toHaveBeenCalled();
		expect(setActiveTab).toHaveBeenCalledWith("w1", "t2");
		expect(setFocusedPane).toHaveBeenCalledWith("fp");
	});

	it("asks before opening more than ten files, and stops on no", async () => {
		const paths = Array.from({ length: 11 }, (_, i) => `/dl/${i}.txt`);
		pathKinds.mockResolvedValue(paths.map(() => "file"));
		const done = openDroppedFiles(
			{ kind: "tabs", workspaceId: "w1", fromEdge: false },
			paths,
		);
		await vi.waitFor(() =>
			expect(useFileDropStore.getState().confirm).not.toBeNull(),
		);
		expect(useFileDropStore.getState().confirm?.count).toBe(11);
		useFileDropStore.getState().confirm?.resolve(false);
		await done;
		expect(openFile).not.toHaveBeenCalled();
	});

	it("opens Orchestrator tabs under the Workspace holding the file, else the Orchestrator's", async () => {
		pathKinds.mockResolvedValue(["file", "file"]);
		addDroppedTab.mockImplementation((_p, workspaceId, path) =>
			Promise.resolve({
				id: `tab-${path}`,
				workspaceId,
				kind: "file",
				path,
				commitOid: null,
				view: null,
			}),
		);
		await openDroppedFiles({ kind: "orchestrator" }, [
			"/p/app/a.ts",
			"/dl/n.txt",
		]);
		expect(addDroppedTab.mock.calls.map((c) => [c[1], c[2]])).toEqual([
			["w1", "/p/app/a.ts"],
			["orch", "/dl/n.txt"],
		]);
		const orch = useOrchestratorStore.getState();
		expect(orch.fileTabs).toHaveLength(2);
		expect(orch.selectedTabId).toBe("tab-/dl/n.txt");
		expect(orch.fileTabFocused).toBe(true);
	});
});

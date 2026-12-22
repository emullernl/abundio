// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
	disk: {} as Record<string, string>,
	folders: new Set<string>(),
	written: [] as unknown[],
	handedOver: [] as unknown[],
}));
vi.mock("../appWindow", () => ({
	appWindow: () => ({ label: "main" }),
	appWebview: () => null,
	currentWindowLabel: () => "main",
}));

import { useExplorerStore } from "../../stores/explorerStore";
import { useOrchestratorStore } from "../../stores/orchestratorStore";
import { useUnsavedTextStore } from "../../stores/unsavedTextStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { fileWindows, machineFiles } from "../ipc";
import type { WorkspaceWithTabs } from "../types";
import {
	folderOf,
	keepUnsavedText,
	saveAllUnsavedText,
	saveUnsavedText,
} from "../unsavedText";

vi.spyOn(machineFiles, "kinds").mockImplementation(async (_host, paths) =>
	paths.map((p) =>
		h.folders.has(p) ? "dir" : p in h.disk ? "file" : "missing",
	),
);
vi.spyOn(machineFiles, "read").mockImplementation(
	async (_host, path) => ({ fileType: "text", content: h.disk[path] }) as never,
);
vi.spyOn(machineFiles, "write").mockImplementation(
	async (host, path, content) => {
		h.written.push([host, path, content]);
	},
);
vi.spyOn(fileWindows, "handOver").mockImplementation(async (ids, from) => {
	h.handedOver.push([ids, from]);
});

const pane = (filePath: string, isDirty = true) => ({
	filePath,
	fileName: filePath.split("/").pop(),
	content: "mine",
	baseContent: "disk",
	isDirty,
});

beforeEach(() => {
	h.disk = { "/w/a.ts": "disk", "/w/tab.md": "disk" };
	h.folders = new Set(["/w"]);
	h.written.length = 0;
	h.handedOver.length = 0;
	useUnsavedTextStore.setState({ entries: [], open: false });
	useWorkspaceStore.setState({
		workspaces: [
			{
				id: "ws",
				name: "Work",
				rootFolder: "/w",
				joined: { hostId: "h1" },
				tabs: [
					{
						id: "t",
						layoutJson: JSON.stringify({
							type: "split",
							id: "s",
							direction: "horizontal",
							ratio: 0.5,
							first: { type: "file", id: "f1", filePath: "/w/a.ts" },
							second: { type: "file", id: "f2", filePath: "/w/clean.ts" },
						}),
					},
				],
			} as unknown as WorkspaceWithTabs,
		],
	});
	useOrchestratorStore.setState({
		fileTabs: [{ id: "o1", workspaceId: "ws", path: "/w/tab.md" } as never],
	});
	useExplorerStore.setState({
		filePanes: {
			f1: pane("/w/a.ts"),
			f2: pane("/w/clean.ts", false),
			"orch-tab:o1": pane("/w/tab.md"),
			other: pane("/x/other.ts"),
		} as never,
	});
});

const kept = () => useUnsavedTextStore.getState();

describe("keepUnsavedText", () => {
	it("keeps the unsaved files of a closed Workspace and has its File windows hand over", () => {
		keepUnsavedText(["ws"], { removed: false });
		expect(kept().open).toBe(true);
		expect(kept().entries).toMatchObject([
			{
				filePath: "/w/a.ts",
				workspaceName: "Work",
				hostId: "h1",
				content: "mine",
				base: "disk",
			},
		]);
		expect(h.handedOver).toEqual([[["ws"], "main"]]);
	});

	it("takes an Orchestrator tab's text along only when the Workspace is removed", () => {
		keepUnsavedText(["ws"], { removed: true });
		expect(kept().entries.map((e) => e.filePath)).toEqual([
			"/w/a.ts",
			"/w/tab.md",
		]);
	});

	it("keeps the same text of one file once", () => {
		keepUnsavedText(["ws"], { removed: false });
		keepUnsavedText(["ws"], { removed: false });
		expect(kept().entries).toHaveLength(1);
	});
});

describe("saving kept text", () => {
	beforeEach(() => keepUnsavedText(["ws"], { removed: false }));

	it("writes to the file's own machine and lets go of it", async () => {
		expect(await saveUnsavedText(kept().entries[0])).toEqual({
			state: "saved",
		});
		expect(h.written).toEqual([["h1", "/w/a.ts", "mine"]]);
		expect(kept()).toMatchObject({ entries: [], open: false });
	});

	it("asks before writing over a file that changed on disk", async () => {
		h.disk["/w/a.ts"] = "changed by someone";
		const [t] = kept().entries;
		expect(await saveUnsavedText(t)).toEqual({ state: "changed" });
		expect(h.written).toEqual([]);
		await saveUnsavedText(t, { overwrite: true });
		expect(h.written).toHaveLength(1);
	});

	it("does not save where the folder is gone, and keeps the text", async () => {
		h.folders.clear();
		expect((await saveUnsavedText(kept().entries[0])).state).toBe("failed");
		expect(h.written).toEqual([]);
		expect(kept().entries).toHaveLength(1);
	});

	it("saving all shows what is left to decide", async () => {
		h.disk["/w/a.ts"] = "changed by someone";
		kept().setOpen(false);
		expect(await saveAllUnsavedText()).toBe(false);
		expect(kept().open).toBe(true);
	});
});

describe("folderOf", () => {
	it("knows both kinds of path", () => {
		expect(folderOf("/a/b.ts")).toBe("/a");
		expect(folderOf("/b.ts")).toBe("/");
		expect(folderOf("C:\\x\\b.ts")).toBe("C:\\x");
		expect(folderOf("C:\\b.ts")).toBe("C:\\");
	});
});

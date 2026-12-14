// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import {
	computeDesiredRoots,
	computeOutsideFiles,
	diffRoots,
	orchestratorPaneIdsFor,
	routeFsChange,
} from "../useFileReloadWatcher";

describe("routeFsChange", () => {
	it("forwards parent dirs to refresh and flags reload on file changes", () => {
		const result = routeFsChange({
			paths: ["/a/src"],
			changedFiles: ["/a/src/main.ts"],
			removedFiles: [],
		});
		expect(result).toEqual({ refreshPaths: ["/a/src"], reload: true });
	});

	it("flags reload on removals", () => {
		const result = routeFsChange({
			paths: ["/a/src"],
			changedFiles: [],
			removedFiles: ["/a/src/old.ts"],
		});
		expect(result.reload).toBe(true);
	});

	it("refreshes dirs without reload for metadata-only changes", () => {
		// A metadata-only touch yields a parent dir but no changed/removed files.
		const result = routeFsChange({
			paths: ["/a/src"],
			changedFiles: [],
			removedFiles: [],
		});
		expect(result).toEqual({ refreshPaths: ["/a/src"], reload: false });
	});

	it("is inert when the payload is empty", () => {
		const result = routeFsChange({
			paths: [],
			changedFiles: [],
			removedFiles: [],
		});
		expect(result).toEqual({ refreshPaths: [], reload: false });
	});
});

describe("computeDesiredRoots", () => {
	it("includes only opened workspaces with a rootFolder", () => {
		const workspaces = [
			{ id: "a", rootFolder: "/a" },
			{ id: "b", rootFolder: "/b" },
			{ id: "c", rootFolder: "" },
		];
		const desired = computeDesiredRoots(workspaces, new Set(["a", "c"]));
		expect(desired.size).toBe(1);
		expect(desired.get("/a")).toBe("a");
	});

	it("is empty when nothing is opened", () => {
		const workspaces = [{ id: "a", rootFolder: "/a" }];
		const desired = computeDesiredRoots(workspaces, new Set());
		expect(desired.size).toBe(0);
	});

	it("keys by rootFolder so duplicate roots collapse", () => {
		const workspaces = [
			{ id: "a", rootFolder: "/shared" },
			{ id: "b", rootFolder: "/shared" },
		];
		const desired = computeDesiredRoots(workspaces, new Set(["a", "b"]));
		expect(desired.size).toBe(1);
	});
});

describe("diffRoots", () => {
	it("returns empty diff when active matches desired", () => {
		const active = new Set(["/a", "/b"]);
		const desired = new Map([
			["/a", "w1"],
			["/b", "w2"],
		]);
		expect(diffRoots(active, desired)).toEqual({ toStart: [], toStop: [] });
	});

	it("identifies additions", () => {
		const active = new Set<string>();
		const desired = new Map([["/a", "w1"]]);
		expect(diffRoots(active, desired)).toEqual({
			toStart: ["/a"],
			toStop: [],
		});
	});

	it("identifies removals", () => {
		const active = new Set(["/a"]);
		const desired = new Map<string, string>();
		expect(diffRoots(active, desired)).toEqual({
			toStart: [],
			toStop: ["/a"],
		});
	});

	it("handles simultaneous add and remove", () => {
		const active = new Set(["/a"]);
		const desired = new Map([["/b", "w2"]]);
		const { toStart, toStop } = diffRoots(active, desired);
		expect(toStart).toEqual(["/b"]);
		expect(toStop).toEqual(["/a"]);
	});
});

describe("computeOutsideFiles", () => {
	const layout = (...paths: string[]) =>
		JSON.stringify(
			paths.length === 1
				? { type: "file", id: "f0", filePath: paths[0] }
				: {
						type: "split",
						id: "s",
						direction: "vertical",
						ratio: 0.5,
						first: { type: "file", id: "f1", filePath: paths[0] },
						second: { type: "file", id: "f2", filePath: paths[1] },
					},
		);
	const workspaces = [
		{
			id: "w1",
			rootFolder: "/p/app",
			tabs: [{ layoutJson: layout("/p/app/a.ts", "/dl/notes.txt") }],
		},
		{
			id: "w2",
			rootFolder: "/p/other",
			tabs: [{ layoutJson: layout("/dl/notes.txt") }],
		},
	];

	it("lists outside files of watched Workspaces with who shows them", () => {
		const out = computeOutsideFiles(workspaces, new Set(["w1", "w2"]), []);
		expect([...out.keys()]).toEqual(["/dl/notes.txt"]);
		expect([...(out.get("/dl/notes.txt") ?? [])]).toEqual(["w1", "w2"]);
	});

	it("skips Workspaces that are not watched and diff keys", () => {
		const out = computeOutsideFiles(
			[
				...workspaces,
				{
					id: "w3",
					rootFolder: "/p/x",
					tabs: [{ layoutJson: layout("diff:src/a.ts") }],
				},
			],
			new Set(["w2", "w3"]),
			[],
		);
		expect([...(out.get("/dl/notes.txt") ?? [])]).toEqual(["w2"]);
		expect(out.size).toBe(1);
	});

	it("includes outside Orchestrator file tabs", () => {
		const tab = {
			id: "t",
			workspaceId: "w1",
			kind: "file" as const,
			path: "/tmp/log.txt",
			commitOid: null,
			view: null,
		};
		const out = computeOutsideFiles(workspaces, new Set(), [tab]);
		expect([...(out.get("/tmp/log.txt") ?? [])]).toEqual(["w1"]);
		expect(orchestratorPaneIdsFor([tab], "w1")).toEqual(["orch-tab:t"]);
		expect(orchestratorPaneIdsFor([tab], "w2")).toEqual([]);
	});
});

import { describe, expect, it } from "vitest";
import {
	CONFIRM_ABOVE,
	type DropProbe,
	decideDropTarget,
	edgeInBand,
	planDroppedFiles,
	skippedNote,
	targetLabel,
} from "../fileOpenDrop";

const ws = (
	pane: {
		kind: "terminal" | "file";
		relX: number;
		relY: number;
	} | null,
): DropProbe => ({
	region: "workspace",
	workspaceId: "w1",
	pane: pane ? { id: "p1", tabId: "t1", ...pane } : null,
});

describe("edgeInBand", () => {
	it("finds each side inside the band", () => {
		expect(edgeInBand(0.1, 0.5, 0.25)).toBe("left");
		expect(edgeInBand(0.9, 0.5, 0.25)).toBe("right");
		expect(edgeInBand(0.5, 0.1, 0.25)).toBe("top");
		expect(edgeInBand(0.5, 0.9, 0.25)).toBe("bottom");
	});

	it("is the middle outside every band", () => {
		expect(edgeInBand(0.5, 0.5, 0.25)).toBeNull();
		expect(edgeInBand(0.2, 0.5, 0.15)).toBeNull();
	});

	it("takes the nearest edge in a corner", () => {
		expect(edgeInBand(0.05, 0.2, 0.25)).toBe("left");
		expect(edgeInBand(0.2, 0.05, 0.25)).toBe("top");
	});
});

describe("decideDropTarget", () => {
	it("ignores the sidebar and empty drops", () => {
		expect(decideDropTarget({ region: "ignore" }, 1, null)).toBeNull();
		expect(decideDropTarget(ws(null), 0, null)).toBeNull();
	});

	it("types the paths of a folder-only drop into a terminal, edge band too", () => {
		expect(
			decideDropTarget(
				ws({ kind: "terminal", relX: 0.05, relY: 0.5 }),
				0,
				null,
			),
		).toEqual({ kind: "insert", paneId: "p1" });
		expect(
			decideDropTarget({ region: "fleet", terminalPaneId: "p9" }, 0, null),
		).toEqual({ kind: "insert", paneId: "p9" });
		expect(
			decideDropTarget(ws({ kind: "file", relX: 0.05, relY: 0.5 }), 0, null),
		).toBeNull();
		expect(
			decideDropTarget(
				{ region: "orchestrator", terminalPaneId: null },
				0,
				null,
			),
		).toBeNull();
	});

	it("opens a new Tab from the tab bar, empty space and side panels", () => {
		expect(decideDropTarget(ws(null), 1, null)).toEqual({
			kind: "tabs",
			workspaceId: "w1",
			fromEdge: false,
		});
	});

	it("opens a new Tab from the middle of a File pane", () => {
		expect(
			decideDropTarget(ws({ kind: "file", relX: 0.5, relY: 0.5 }), 1, null),
		).toMatchObject({ kind: "tabs", fromEdge: false });
	});

	it("opens one file beside a File pane from its edge band", () => {
		expect(
			decideDropTarget(ws({ kind: "file", relX: 0.8, relY: 0.5 }), 1, null),
		).toEqual({
			kind: "beside",
			workspaceId: "w1",
			tabId: "t1",
			paneId: "p1",
			edge: "right",
		});
	});

	it("keeps the middle of a terminal a path insert", () => {
		expect(
			decideDropTarget(ws({ kind: "terminal", relX: 0.8, relY: 0.5 }), 1, null),
		).toEqual({ kind: "insert", paneId: "p1" });
		expect(
			decideDropTarget(ws({ kind: "terminal", relX: 0.5, relY: 0.5 }), 3, null),
		).toEqual({ kind: "insert", paneId: "p1" });
	});

	it("opens beside a terminal from its narrower band", () => {
		expect(
			decideDropTarget(ws({ kind: "terminal", relX: 0.1, relY: 0.5 }), 1, null),
		).toMatchObject({ kind: "beside", edge: "left" });
	});

	it("opens several files on an edge band as Tabs", () => {
		for (const kind of ["terminal", "file"] as const) {
			expect(
				decideDropTarget(ws({ kind, relX: 0.05, relY: 0.5 }), 2, null),
			).toEqual({ kind: "tabs", workspaceId: "w1", fromEdge: true });
		}
	});

	it("keeps the Fleet Console to path inserts", () => {
		expect(
			decideDropTarget({ region: "fleet", terminalPaneId: "p9" }, 1, null),
		).toEqual({ kind: "insert", paneId: "p9" });
		expect(
			decideDropTarget({ region: "fleet", terminalPaneId: null }, 1, null),
		).toBeNull();
	});

	it("opens Orchestrator tabs outside its terminals", () => {
		expect(
			decideDropTarget(
				{ region: "orchestrator", terminalPaneId: null },
				2,
				null,
			),
		).toEqual({ kind: "orchestrator" });
		expect(
			decideDropTarget(
				{ region: "orchestrator", terminalPaneId: "peek" },
				1,
				null,
			),
		).toEqual({ kind: "insert", paneId: "peek" });
	});

	it("opens nothing in a remote Workspace, but a terminal still takes the path", () => {
		const remote = { name: "build-box" };
		expect(decideDropTarget(ws(null), 1, remote)).toEqual({
			kind: "blocked",
			message: "Local files can't be opened in a Workspace on build-box",
		});
		expect(
			decideDropTarget(ws({ kind: "file", relX: 0.9, relY: 0.5 }), 1, remote),
		).toMatchObject({ kind: "blocked" });
		expect(
			decideDropTarget(
				ws({ kind: "terminal", relX: 0.5, relY: 0.5 }),
				1,
				remote,
			),
		).toEqual({ kind: "insert", paneId: "p1" });
		expect(
			decideDropTarget({ region: "orchestrator", terminalPaneId: null }, 1, {
				name: null,
			}),
		).toEqual({
			kind: "blocked",
			message: "Local files can't be opened in a Workspace on another computer",
		});
	});
});

describe("targetLabel", () => {
	it("says what will happen", () => {
		expect(targetLabel({ kind: "insert", paneId: "p" }, 1)).toBe("");
		expect(
			targetLabel({ kind: "tabs", workspaceId: "w", fromEdge: false }, 1),
		).toBe("Opens in a new Tab");
		expect(
			targetLabel({ kind: "tabs", workspaceId: "w", fromEdge: true }, 3),
		).toBe("Opens as 3 Tabs");
		expect(targetLabel({ kind: "orchestrator" }, 1)).toBe(
			"Opens as an Orchestrator tab",
		);
	});
});

describe("planDroppedFiles", () => {
	it("keeps files in drop order, once each, and counts what it skips", () => {
		const plan = planDroppedFiles(
			["/a", "/dir", "/b", "/a", "/gone"],
			["file", "dir", "file", "file", "missing"],
		);
		expect(plan).toEqual({
			files: ["/a", "/b"],
			folders: 1,
			missing: 1,
			needsConfirm: false,
		});
		expect(skippedNote(plan)).toBe("Skipped 1 folder and 1 missing file");
	});

	it("asks above the limit, not at it", () => {
		const at = Array.from({ length: CONFIRM_ABOVE }, (_, i) => `/f${i}`);
		const kinds = at.map(() => "file" as const);
		expect(planDroppedFiles(at, kinds).needsConfirm).toBe(false);
		expect(
			planDroppedFiles([...at, "/x"], [...kinds, "file"]).needsConfirm,
		).toBe(true);
	});

	it("says nothing when nothing was skipped, and why folders were", () => {
		expect(skippedNote(planDroppedFiles(["/a"], ["file"]))).toBeNull();
		expect(skippedNote(planDroppedFiles(["/d", "/e"], ["dir", "dir"]))).toBe(
			"Skipped 2 folders: only files open",
		);
	});
});

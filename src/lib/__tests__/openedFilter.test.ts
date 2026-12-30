import { describe, expect, it } from "vitest";
import {
	filterOpenedRows,
	orderAfterDrop,
	shownWorkspaceIds,
} from "../openedFilter";
import type { WorkspaceWithTabs } from "../types";
import { rowId, rowWorkspaces, type WorkspaceRow } from "../worktreeGrouping";

const ws = (id: string) => ({ id, name: id }) as WorkspaceWithTabs;
const solo = (id: string): WorkspaceRow => ({
	kind: "standalone",
	workspace: ws(id),
});
const set = (primary: string, ...linked: string[]): WorkspaceRow => ({
	kind: "set",
	groupKey: primary,
	primary: ws(primary),
	linked: linked.map(ws),
});
const ids = (rows: WorkspaceRow[]) =>
	rows.map((r) => rowWorkspaces(r).map((w) => w.id));

describe("shownWorkspaceIds", () => {
	it("is the Opened ones, the Active one and the one being switched to", () => {
		expect([...shownWorkspaceIds(new Set(["a"]), "b", "c")].sort()).toEqual([
			"a",
			"b",
			"c",
		]);
		expect(shownWorkspaceIds(new Set(), null, null).size).toBe(0);
	});
});

describe("filterOpenedRows", () => {
	const rows = [solo("a"), set("m", "l1", "l2"), solo("b")];

	it("keeps only the shown standalone Workspaces", () => {
		expect(ids(filterOpenedRows(rows, new Set(["b"])))).toEqual([["b"]]);
	});

	it("keeps a closed main worktree above its open Linked one", () => {
		expect(ids(filterOpenedRows(rows, new Set(["l2"])))).toEqual([["m", "l2"]]);
	});

	it("keeps a set's identity when only its main worktree is open", () => {
		const [row] = filterOpenedRows(rows, new Set(["m"]));
		expect(ids([row])).toEqual([["m"]]);
		expect(rowId(row)).toBe("set:m");
	});

	it("draws nothing when nothing is open", () => {
		expect(filterOpenedRows(rows, new Set())).toEqual([]);
	});

	it("keeps the Active Workspace that is not Opened", () => {
		const shown = shownWorkspaceIds(new Set(["a"]), "b", null);
		expect(ids(filterOpenedRows(rows, shown))).toEqual([["a"], ["b"]]);
	});

	it("leaves the complete rows as they were", () => {
		filterOpenedRows(rows, new Set(["l1"]));
		expect(ids(rows)).toEqual([["a"], ["m", "l1", "l2"], ["b"]]);
	});
});

describe("orderAfterDrop", () => {
	// h1–h3 are hidden; l2 is a hidden member of the set.
	const rows = [
		solo("h1"),
		solo("a"),
		solo("h2"),
		set("m", "l1", "l2"),
		solo("b"),
		solo("h3"),
	];
	const visible = filterOpenedRows(rows, new Set(["a", "l1", "b"]));
	const drop = (id: string, slot: number) =>
		orderAfterDrop(rows, visible, id, slot)?.join(" ") ?? null;

	it("puts the block directly before the row it was dropped above", () => {
		expect(drop("ws:b", 0)).toBe("h1 b a h2 m l1 l2 h3");
		expect(drop("ws:b", 1)).toBe("h1 a h2 b m l1 l2 h3");
	});

	it("puts it directly after the last visible row at the end", () => {
		expect(drop("ws:a", 3)).toBe("h1 h2 m l1 l2 b a h3");
	});

	it("moves a set's hidden members with it", () => {
		expect(drop("set:m", 0)).toBe("h1 m l1 l2 a h2 b h3");
		expect(drop("set:m", 3)).toBe("h1 a h2 b m l1 l2 h3");
	});

	it("saves nothing when nothing changes on screen, or the row is gone", () => {
		expect(drop("ws:a", 0)).toBeNull();
		expect(drop("ws:a", 1)).toBeNull();
		expect(drop("ws:b", 3)).toBeNull();
		expect(drop("ws:h1", 2)).toBeNull();
	});

	it("is the plain reorder when every row is visible", () => {
		const all = [solo("a"), solo("b"), solo("c")];
		expect(orderAfterDrop(all, all, "ws:a", 2)).toEqual(["b", "a", "c"]);
		expect(orderAfterDrop(all, all, "ws:c", 0)).toEqual(["c", "a", "b"]);
	});
});

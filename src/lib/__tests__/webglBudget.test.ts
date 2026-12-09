import { describe, expect, it, vi } from "vitest";
import {
	budgetInputsChanged,
	createTabPaneIdsCache,
	MAX_WEBGL_CONTEXTS,
	mayRetryWebgl,
	noteContextLoss,
	noteViewedTab,
	panesToFreeFor,
	pickWebglBudget,
	pickWebglPanes,
	sameBudgetTabs,
	type WebglBudgetInput,
	webglLoadStep,
	webglReconcilePlan,
} from "../webglBudget";

/** A workspace with `tabs` tabs of `panesPerTab` panes, ids like `ws1-t0-p1`. */
function workspace(id: string, tabs: number, panesPerTab: number) {
	return {
		id,
		tabs: Array.from({ length: tabs }, (_, t) => ({
			id: `${id}-t${t}`,
			paneIds: Array.from(
				{ length: panesPerTab },
				(_, p) => `${id}-t${t}-p${p}`,
			),
		})),
	};
}

function pick(overrides: Partial<WebglBudgetInput> = {}) {
	return pickWebglPanes({
		workspaces: [],
		openedWorkspaceIds: new Set(),
		activeWorkspaceId: null,
		activeTabByWorkspace: {},
		...overrides,
	});
}

// The visible Tab, then recently viewed Tabs up to the cap — see ADR-0080.
describe("pickWebglPanes", () => {
	const two = [workspace("ws1", 3, 2), workspace("ws2", 2, 2)];
	const opened = new Set(["ws1", "ws2"]);
	const ref = (workspaceId: string, tabId: string) => ({ workspaceId, tabId });

	it("gives contexts to the visible Tab", () => {
		const picked = pick({
			workspaces: two,
			openedWorkspaceIds: opened,
			activeWorkspaceId: "ws1",
			activeTabByWorkspace: { ws1: "ws1-t1" },
		});
		expect([...picked]).toEqual(["ws1-t1-p0", "ws1-t1-p1"]);
	});

	it("then recent Tabs in recency order, across Workspaces", () => {
		const picked = pick({
			workspaces: two,
			openedWorkspaceIds: opened,
			activeWorkspaceId: "ws2",
			activeTabByWorkspace: { ws1: "ws1-t1", ws2: "ws2-t0" },
			recentTabs: [
				ref("ws2", "ws2-t0"), // the visible one: not repeated
				ref("ws1", "ws1-t2"),
				ref("ws1", "ws1-t0"),
			],
		});
		expect([...picked]).toEqual([
			"ws2-t0-p0",
			"ws2-t0-p1",
			"ws1-t2-p0",
			"ws1-t2-p1",
			"ws1-t0-p0",
			"ws1-t0-p1",
		]);
	});

	it("cuts at the cap, dropping the least recently viewed", () => {
		const picked = pick({
			workspaces: two,
			openedWorkspaceIds: opened,
			activeWorkspaceId: "ws1",
			activeTabByWorkspace: { ws1: "ws1-t0" },
			recentTabs: [ref("ws2", "ws2-t1"), ref("ws1", "ws1-t2")],
			cap: 5,
		});
		expect([...picked]).toEqual([
			"ws1-t0-p0",
			"ws1-t0-p1",
			"ws2-t1-p0",
			"ws2-t1-p1",
			"ws1-t2-p0",
		]);
	});

	it("skips recent Tabs of closed Workspaces and Tabs that are gone", () => {
		const picked = pick({
			workspaces: two,
			openedWorkspaceIds: new Set(["ws1"]),
			activeWorkspaceId: "ws1",
			activeTabByWorkspace: { ws1: "ws1-t0" },
			recentTabs: [
				ref("ws2", "ws2-t0"),
				ref("ws1", "ws1-t9-gone"),
				ref("ws1", "ws1-t1"),
			],
		});
		expect([...picked]).toEqual([
			"ws1-t0-p0",
			"ws1-t0-p1",
			"ws1-t1-p0",
			"ws1-t1-p1",
		]);
	});

	it("falls back to the first Tab when the active tab id is stale", () => {
		const picked = pick({
			workspaces: [workspace("ws1", 2, 2)],
			openedWorkspaceIds: new Set(["ws1"]),
			activeWorkspaceId: "ws1",
			activeTabByWorkspace: { ws1: "ws1-t9-gone" },
		});
		expect([...picked]).toEqual(["ws1-t0-p0", "ws1-t0-p1"]);
	});

	it("gives nothing when no opened Workspace is on screen and none was viewed", () => {
		expect(
			pick({
				workspaces: two,
				openedWorkspaceIds: opened,
				activeWorkspaceId: null,
			}).size,
		).toBe(0);
		expect(
			pick({
				workspaces: two,
				openedWorkspaceIds: new Set(["ws2"]),
				activeWorkspaceId: "ws1",
			}).size,
		).toBe(0);
	});

	it("still caps a Tab with more panes than the budget", () => {
		const picked = pick({
			workspaces: [workspace("ws1", 1, 20)],
			openedWorkspaceIds: new Set(["ws1"]),
			activeWorkspaceId: "ws1",
		});
		expect(picked.size).toBe(MAX_WEBGL_CONTEXTS);
	});

	it("in the Fleet Console: the spotlight, then the Tab behind it, then recent Tabs, without tiles", () => {
		const picked = pick({
			workspaces: two,
			openedWorkspaceIds: opened,
			activeWorkspaceId: "ws1",
			activeTabByWorkspace: { ws1: "ws1-t0" },
			recentTabs: [ref("ws2", "ws2-t0")],
			fleetConsole: {
				spotlightPaneId: "ws2-t1-p1",
				tilePaneIds: new Set(["ws2-t1-p1", "ws1-t0-p1", "ws2-t0-p0"]),
			},
		});
		expect([...picked]).toEqual(["ws2-t1-p1", "ws1-t0-p0", "ws2-t0-p1"]);
	});

	it("in the Fleet Console with no spotlight, no tile at all", () => {
		const picked = pick({
			workspaces: two,
			openedWorkspaceIds: opened,
			activeWorkspaceId: "ws1",
			activeTabByWorkspace: { ws1: "ws1-t0" },
			fleetConsole: {
				spotlightPaneId: null,
				tilePaneIds: new Set(["ws1-t0-p0"]),
			},
		});
		expect([...picked]).toEqual(["ws1-t0-p1"]);
	});

	it("in the Orchestrator view, the Peek first", () => {
		const picked = pick({
			workspaces: two,
			openedWorkspaceIds: opened,
			activeWorkspaceId: "ws1",
			activeTabByWorkspace: { ws1: "ws1-t0" },
			recentTabs: [ref("ws2", "ws2-t1")],
			peekPaneId: "ws2-t1-p1",
		});
		expect([...picked]).toEqual([
			"ws2-t1-p1",
			"ws1-t0-p0",
			"ws1-t0-p1",
			"ws2-t1-p0",
		]);
	});

	it("tolerates a tab with no panes", () => {
		const picked = pick({
			workspaces: [{ id: "ws1", tabs: [{ id: "ws1-t0", paneIds: [] }] }],
			openedWorkspaceIds: new Set(["ws1"]),
			activeWorkspaceId: "ws1",
		});
		expect(picked.size).toBe(0);
	});
});

describe("pickWebglBudget onScreen", () => {
	const two = [workspace("ws1", 2, 2), workspace("ws2", 1, 2)];
	const opened = new Set(["ws1", "ws2"]);
	const base = {
		workspaces: two,
		openedWorkspaceIds: opened,
		activeWorkspaceId: "ws1",
		activeTabByWorkspace: { ws1: "ws1-t0" },
		recentTabs: [{ workspaceId: "ws2", tabId: "ws2-t0" }],
	};

	it("is the visible Tab, not the Warm Tabs", () => {
		const { panes, onScreen } = pickWebglBudget(base);
		expect([...onScreen]).toEqual(["ws1-t0-p0", "ws1-t0-p1"]);
		expect(panes.size).toBe(4);
	});

	it("is the Peek and the visible Tab in the Orchestrator view", () => {
		const { onScreen } = pickWebglBudget({ ...base, peekPaneId: "ws2-t0-p1" });
		expect([...onScreen]).toEqual(["ws2-t0-p1", "ws1-t0-p0", "ws1-t0-p1"]);
	});

	it("is only the spotlight in the Fleet Console", () => {
		const { onScreen } = pickWebglBudget({
			...base,
			fleetConsole: { spotlightPaneId: "ws2-t0-p0", tilePaneIds: new Set() },
		});
		expect([...onScreen]).toEqual(["ws2-t0-p0"]);
	});

	it("is empty when no Workspace is on screen", () => {
		const { onScreen } = pickWebglBudget({ ...base, activeWorkspaceId: null });
		expect(onScreen.size).toBe(0);
	});
});

describe("noteViewedTab", () => {
	const a = { workspaceId: "w", tabId: "a" };
	const b = { workspaceId: "w", tabId: "b" };
	const c = { workspaceId: "v", tabId: "c" };

	it("moves the viewed Tab to the front", () => {
		expect(noteViewedTab([a, b, c], c)).toEqual([c, a, b]);
		expect(noteViewedTab([], a)).toEqual([a]);
	});

	it("returns the same list when the Tab is already first", () => {
		const list = [a, b];
		expect(noteViewedTab(list, { ...a })).toBe(list);
	});

	it("keeps a bounded list", () => {
		expect(noteViewedTab([a, b], c, 2)).toEqual([c, a]);
	});
});

describe("panesToFreeFor", () => {
	it("frees the panes outside the budget when the cap is full", () => {
		const loaded = new Set(["old1", "old2", "keep"]);
		const budget = new Set(["new", "keep"]);
		expect(panesToFreeFor("new", loaded, budget, 3)).toEqual(["old1", "old2"]);
	});

	it("frees nothing while there is room", () => {
		expect(
			panesToFreeFor("new", new Set(["old"]), new Set(["new"]), 3),
		).toEqual([]);
	});

	it("frees nothing for a pane outside the budget, or already loaded", () => {
		const loaded = new Set(["a", "b"]);
		expect(panesToFreeFor("x", loaded, new Set(["a"]), 2)).toEqual([]);
		expect(panesToFreeFor("a", loaded, new Set(["a"]), 2)).toEqual([]);
	});

	// The budget puts visible panes first, so at a full cap the panes it no
	// longer covers are always ones nobody is looking at.
	it("never frees a pane the budget covers", () => {
		const loaded = new Set(["visible", "recent", "stale"]);
		const budget = new Set(["visible", "new", "recent"]);
		expect(panesToFreeFor("new", loaded, budget, 3)).toEqual(["stale"]);
	});
});

describe("webglReconcilePlan", () => {
	const ids = (prefix: string, n: number) =>
		Array.from({ length: n }, (_, i) => `${prefix}${i}`);

	// The failure this function exists for: every slot is held by workspace A,
	// the user switches to workspace B, and B's panes must end up on the GPU. A
	// caller that interleaves load and unload refuses all of B (the cap is still
	// saturated when each is asked) and then frees all of A — zero contexts, the
	// visible workspace on the DOM renderer, nothing scheduled to fix it.
	it("frees every slot and refills it when the budget moves wholesale", () => {
		const loaded = new Set(ids("a", 12));
		const budget = new Set(ids("b", 12));
		const plan = webglReconcilePlan(loaded, budget);
		expect(plan.toUnload).toHaveLength(12);
		expect(plan.toLoad).toHaveLength(12);
	});

	it("keeps panes that are in both, and touches nothing else", () => {
		const plan = webglReconcilePlan(new Set(["a", "b"]), new Set(["a", "b"]));
		expect(plan).toEqual({ toUnload: [], toLoad: [] });
	});

	it("loads in the budget's priority order", () => {
		const plan = webglReconcilePlan(
			new Set(),
			new Set(["hot", "warm", "cold"]),
		);
		expect(plan.toLoad).toEqual(["hot", "warm", "cold"]);
	});

	it("unloads panes that fell out of the budget", () => {
		const plan = webglReconcilePlan(
			new Set(["stale", "keep"]),
			new Set(["keep"]),
		);
		expect(plan.toUnload).toEqual(["stale"]);
		expect(plan.toLoad).toEqual([]);
	});

	// Defence in depth: pickWebglPanes already caps the budget, but the plan must
	// not be the thing that overshoots if a caller passes a larger one.
	it("never loads past the cap", () => {
		const plan = webglReconcilePlan(new Set(), new Set(ids("p", 20)), 12);
		expect(plan.toLoad).toHaveLength(12);
	});

	it("counts contexts it is keeping against the cap", () => {
		const loaded = new Set(ids("keep", 10));
		const budget = new Set([...ids("keep", 10), ...ids("new", 5)]);
		const plan = webglReconcilePlan(loaded, budget, 12);
		expect(plan.toUnload).toEqual([]);
		expect(plan.toLoad).toEqual(["new0", "new1"]);
	});

	// How the reconciler expresses "GPU acceleration off".
	it("unloads everything for an empty budget", () => {
		const plan = webglReconcilePlan(new Set(["a", "b"]), new Set());
		expect(plan.toUnload).toEqual(["a", "b"]);
		expect(plan.toLoad).toEqual([]);
	});
});

describe("webglLoadStep", () => {
	const terminals = new Set(["t1", "t2", "t3"]);
	const canLoad = (id: string) => terminals.has(id);

	it("skips panes that cannot take a context, so the step is never empty", () => {
		// A File pane first in the tab used to stall the stepper: the step tried
		// nothing, reported more to do, and the terminal behind it never loaded.
		expect(webglLoadStep(["file", "t1"], canLoad, 1)).toEqual({
			now: ["t1"],
			more: false,
		});
	});

	it("reports more only while loadable panes remain", () => {
		expect(webglLoadStep(["t1", "file", "t2", "t3"], canLoad, 1)).toEqual({
			now: ["t1"],
			more: true,
		});
		expect(webglLoadStep(["t3"], canLoad, 1)).toEqual({
			now: ["t3"],
			more: false,
		});
	});

	it("has nothing to do when nothing is loadable", () => {
		expect(webglLoadStep(["file", "not-created"], canLoad, 1)).toEqual({
			now: [],
			more: false,
		});
	});

	it("loads every pane on screen at once, and limits only the rest", () => {
		expect(
			webglLoadStep(["t1", "t2", "t3"], canLoad, 1, new Set(["t1", "t2"])),
		).toEqual({ now: ["t1", "t2", "t3"], more: false });
		expect(
			webglLoadStep(["t1", "t2", "t3"], canLoad, 0, new Set(["t3"])),
		).toEqual({ now: ["t3"], more: true });
	});

	it("loads everything loadable with no limit", () => {
		expect(
			webglLoadStep(["t1", "file", "t2"], canLoad, Number.POSITIVE_INFINITY),
		).toEqual({ now: ["t1", "t2"], more: false });
	});
});

describe("createTabPaneIdsCache", () => {
	it("parses a Tab's layout once while its text is unchanged", () => {
		const parse = vi.fn((json: string) => JSON.parse(json) as string[]);
		const cache = createTabPaneIdsCache(parse);
		expect(cache.get("t1", '["a","b"]')).toEqual(["a", "b"]);
		expect(cache.get("t1", '["a","b"]')).toEqual(["a", "b"]);
		expect(parse).toHaveBeenCalledTimes(1);
	});

	it("parses again when the layout text changes", () => {
		const parse = vi.fn((json: string) => JSON.parse(json) as string[]);
		const cache = createTabPaneIdsCache(parse);
		cache.get("t1", '["a"]');
		expect(cache.get("t1", '["a","c"]')).toEqual(["a", "c"]);
		expect(parse).toHaveBeenCalledTimes(2);
	});

	it("keeps Tabs apart and forgets those not retained", () => {
		const parse = vi.fn((json: string) => JSON.parse(json) as string[]);
		const cache = createTabPaneIdsCache(parse);
		cache.get("t1", '["a"]');
		cache.get("t2", '["b"]');
		cache.retain(new Set(["t2"]));
		cache.get("t2", '["b"]');
		expect(parse).toHaveBeenCalledTimes(2);
		cache.get("t1", '["a"]');
		expect(parse).toHaveBeenCalledTimes(3);
	});
});

describe("budgetInputsChanged", () => {
	const base = {
		workspaces: [],
		activeWorkspaceId: "w1",
		activeTabByWorkspace: {},
	};

	it("ignores changes to anything the budget does not read", () => {
		expect(budgetInputsChanged({ ...base }, base)).toBe(false);
	});

	it("sees a new Workspace list, Active workspace or active Tab map", () => {
		expect(budgetInputsChanged({ ...base, workspaces: [] }, base)).toBe(true);
		expect(
			budgetInputsChanged({ ...base, activeWorkspaceId: "w2" }, base),
		).toBe(true);
		expect(
			budgetInputsChanged({ ...base, activeTabByWorkspace: {} }, base),
		).toBe(true);
	});
});

describe("noteContextLoss", () => {
	it("gives up on the third loss within the window", () => {
		let losses: number[] = [];
		const steps = [0, 10_000, 20_000].map((t) => {
			const r = noteContextLoss(losses, t);
			losses = r.losses;
			return r.giveUp;
		});
		expect(steps).toEqual([false, false, true]);
	});

	it("forgets losses older than the window", () => {
		const r = noteContextLoss([0, 10_000], 70_001);
		expect(r.losses).toEqual([70_001]);
		expect(r.giveUp).toBe(false);
	});
});

describe("createTabPaneIdsCache keeps arrays stable", () => {
	it("returns the same array when only a ratio changed", () => {
		const cache = createTabPaneIdsCache(() => ["a", "b"]);
		const first = cache.get("t1", '{"ratio":0.5}');
		expect(cache.get("t1", '{"ratio":0.6}')).toBe(first);
	});

	it("returns a new array when the pane ids changed", () => {
		let ids = ["a"];
		const cache = createTabPaneIdsCache(() => ids);
		const first = cache.get("t1", "1");
		ids = ["a", "b"];
		expect(cache.get("t1", "2")).not.toBe(first);
	});
});

describe("sameBudgetTabs", () => {
	const ids = ["a", "b"];
	const ws = [{ id: "w1", tabs: [{ id: "t1", paneIds: ids }] }];

	it("is true for a new list with the same Tabs and pane-id arrays", () => {
		expect(
			sameBudgetTabs([{ id: "w1", tabs: [{ id: "t1", paneIds: ids }] }], ws),
		).toBe(true);
	});

	it("is false when a Tab, a Workspace or a pane-id array differs", () => {
		expect(
			sameBudgetTabs(
				[{ id: "w1", tabs: [{ id: "t1", paneIds: ["a", "b"] }] }],
				ws,
			),
		).toBe(false);
		expect(
			sameBudgetTabs([{ id: "w1", tabs: [{ id: "t2", paneIds: ids }] }], ws),
		).toBe(false);
		expect(sameBudgetTabs([...ws, { id: "w2", tabs: [] }], ws)).toBe(false);
	});
});

describe("mayRetryWebgl", () => {
	it("waits a full loss window after the last loss", () => {
		expect(mayRetryWebgl([0, 10_000], 69_999)).toBe(false);
		expect(mayRetryWebgl([0, 10_000], 70_000)).toBe(true);
		expect(mayRetryWebgl([], 0)).toBe(true);
	});
});

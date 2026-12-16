import { beforeEach, describe, expect, it, vi } from "vitest";

const calls = vi.hoisted(() => ({
	buckets: [] as unknown[][],
	totals: [] as unknown[][],
	models: [] as unknown[][],
	listTurns: [] as unknown[][],
	dimensions: [] as unknown[][],
}));

vi.mock("../../lib/ipc", () => ({
	telemetry: {
		buckets: vi.fn(async (...args: unknown[]) => {
			calls.buckets.push(args);
			return [];
		}),
		totals: vi.fn(async (...args: unknown[]) => {
			calls.totals.push(args);
			return { turnCount: 0 };
		}),
		models: vi.fn(async (...args: unknown[]) => {
			calls.models.push(args);
			return [];
		}),
		listTurns: vi.fn(async (...args: unknown[]) => {
			calls.listTurns.push(args);
			return [];
		}),
		dimensions: vi.fn(async (...args: unknown[]) => {
			calls.dimensions.push(args);
			return {
				agents: ["claude"],
				workspaces: [{ id: "w1", name: "One", path: "/p/one" }],
			};
		}),
	},
}));

import { useTelemetryStore } from "../telemetryStore";

const store = () => useTelemetryStore.getState();

/** The filter argument (last) of the buckets call grouped by `groupBy`. */
function bucketsFilter(groupBy: string) {
	const call = calls.buckets.find((c) => c[4] === groupBy);
	return call?.[6];
}

/** The filter argument of the latest totals call. */
function lastTotalsFilter() {
	return calls.totals[calls.totals.length - 1]?.[4];
}

beforeEach(() => {
	for (const list of Object.values(calls)) list.length = 0;
	store().clear();
});

describe("telemetryStore filter", () => {
	it("passes each query the right filter; each breakdown skips its own", async () => {
		await store().load("p1", 0, 10, "day", null);
		store().setAgentIds(["claude"]);
		store().setWorkspaceIds(["w1"]);
		for (const list of Object.values(calls)) list.length = 0;
		await store().load("p1", 0, 10, "day", null);

		const both = { agentIds: ["claude"], workspaceIds: ["w1"] };
		expect(bucketsFilter("none")).toEqual(both);
		expect(bucketsFilter("agent")).toEqual({ workspaceIds: ["w1"] });
		expect(bucketsFilter("workspace")).toEqual({ agentIds: ["claude"] });
		expect(calls.totals[0][4]).toEqual(both);
		expect(calls.listTurns[0][4]).toEqual(both);
		expect(calls.models[0][4]).toEqual(both);
		// The menus are never filtered.
		expect(store().data?.dimensions.agents).toEqual(["claude"]);
	});

	it("reads everything again on reload, with the same range and filter", async () => {
		store().reload();
		expect(calls.totals).toHaveLength(0);
		await store().load("p1", 0, 10, "day", "box", "scope-a");
		store().setAgentIds(["claude"]);
		for (const list of Object.values(calls)) list.length = 0;
		store().reload();
		await vi.waitFor(() => expect(store().loading).toBe(false));
		expect(calls.totals).toEqual([
			["p1", 0, 10, "box", { agentIds: ["claude"], workspaceIds: [] }],
		]);
		expect(calls.dimensions).toHaveLength(1);
		store().clear();
		store().reload();
		expect(calls.totals).toHaveLength(1);
	});

	it("keeps the filter when only the range changes", async () => {
		await store().load("p1", 0, 10, "day", null, "scope-a");
		store().setAgentIds(["claude"]);
		await store().load("p1", 10, 20, "month", null, "scope-a");
		expect(store().agentIds).toEqual(["claude"]);
		expect(lastTotalsFilter()).toEqual({
			agentIds: ["claude"],
			workspaceIds: [],
		});
	});

	it("clears the filter when the scope changes (another Profile or Host)", async () => {
		await store().load("p1", 0, 10, "day", null, "scope-a");
		store().setAgentIds(["claude"]);
		store().setWorkspaceIds(["w1"]);
		await store().load("p2", 0, 10, "day", "host-1", "scope-b");
		expect(store().agentIds).toEqual([]);
		expect(store().workspaceIds).toEqual([]);
		expect(lastTotalsFilter()).toEqual({
			agentIds: [],
			workspaceIds: [],
		});
	});

	it("defaults the scope to the Host and Profile", async () => {
		await store().load("p1", 0, 10, "day", null);
		store().setAgentIds(["claude"]);
		await store().load("p1", 0, 10, "day", "host-1");
		expect(store().agentIds).toEqual([]);
	});

	it("clears the filter on close", async () => {
		await store().load("p1", 0, 10, "day", null, "scope-a");
		store().setAgentIds(["claude"]);
		store().clear();
		expect(store().agentIds).toEqual([]);
		expect(store().knownWorkspaces).toEqual({});
	});

	it("reads the menus once per range, not again for a filter change", async () => {
		await store().load("p1", 0, 10, "day", null, "scope-a");
		store().setAgentIds(["claude"]);
		await store().load("p1", 0, 10, "day", null, "scope-a");
		expect(calls.dimensions).toEqual([["p1", 0, 10, null]]);
		expect(store().data?.dimensions.agents).toEqual(["claude"]);

		await store().load("p1", 10, 20, "day", null, "scope-a");
		expect(calls.dimensions).toHaveLength(2);
		store().clear();
		await store().load("p1", 10, 20, "day", null, "scope-a");
		expect(calls.dimensions).toHaveLength(3);
	});

	it("does not send a request again while the same one runs", async () => {
		const first = store().load("p1", 0, 10, "day", null, "scope-a");
		await store().load("p1", 0, 10, "day", null, "scope-a");
		await first;
		expect(calls.totals).toHaveLength(1);
		expect(store().loading).toBe(false);
		// Once it is done, the same request is a refresh.
		await store().load("p1", 0, 10, "day", null, "scope-a");
		expect(calls.totals).toHaveLength(2);
	});

	it("drops a load still running when the overlay closes", async () => {
		const pending = store().load("p1", 0, 10, "day", null, "scope-a");
		store().clear();
		await pending;
		expect(store().data).toBeNull();
		expect(store().knownWorkspaces).toEqual({});
	});

	it("remembers the Workspaces the menus listed, for picks without Turns", async () => {
		await store().load("p1", 0, 10, "day", null, "scope-a");
		expect(store().knownWorkspaces.w1?.name).toBe("One");
	});

	it("clearFilters unticks both menus", () => {
		store().setAgentIds(["claude"]);
		store().setWorkspaceIds(["w1"]);
		store().clearFilters();
		expect(store().agentIds).toEqual([]);
		expect(store().workspaceIds).toEqual([]);
	});
});

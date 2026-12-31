import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { inOrder } from "../tabOrder";
import { createTabOrderSaver } from "../tabOrderSaver";

describe("createTabOrderSaver", () => {
	let tabs: string[];
	let saves: { ids: string[]; ok: (ids: string[]) => void; fail: () => void }[];
	let move: (key: string, ids: string[]) => void;
	let changedElsewhere: (key: string) => void;
	const load = vi.fn();
	const flush = () => new Promise((r) => setTimeout(r, 0));

	beforeEach(() => {
		vi.spyOn(console, "warn").mockImplementation(() => {});
		tabs = ["a", "b", "c"];
		saves = [];
		load.mockReset().mockRejectedValue(new Error("offline"));
		({ move, changedElsewhere } = createTabOrderSaver({
			load,
			read: (key) => (key === "ws" ? tabs : null),
			show: (_key, ids) => {
				tabs = inOrder(
					tabs.map((id) => ({ id })),
					ids,
				).map((t) => t.id);
			},
			save: (_key, ids) =>
				new Promise((ok, fail) =>
					saves.push({ ids, ok, fail: () => fail(new Error("no")) }),
				),
		}));
	});
	afterEach(() => vi.restoreAllMocks());

	it("shows the move at once and saves the whole order", () => {
		move("ws", ["c", "a"]);
		expect(tabs).toEqual(["c", "a", "b"]);
		expect(saves[0].ids).toEqual(["c", "a", "b"]);
		move("elsewhere", ["a"]);
		expect(saves).toHaveLength(1);
	});

	it("takes over the order the backend answers", async () => {
		move("ws", ["c", "a", "b"]);
		// Another Window's Tab: made there, arrived here before the answer.
		tabs = ["new", ...tabs];
		saves[0].ok(["c", "a", "b", "unknown", "new"]);
		await flush();
		expect(tabs).toEqual(["c", "a", "b", "new"]);
	});

	it("goes back when the save fails, keeping a Tab added meanwhile", async () => {
		move("ws", ["c", "a", "b"]);
		tabs = [...tabs, "new"];
		saves[0].fail();
		await flush();
		expect(tabs).toEqual(["a", "b", "c", "new"]);
	});

	it("leaves a newer order alone when the save fails", async () => {
		move("ws", ["c", "a", "b"]);
		tabs = ["b", "c", "a"];
		saves[0].fail();
		await flush();
		expect(tabs).toEqual(["b", "c", "a"]);
	});

	it("saves one move at a time, and only the latest of those that waited", async () => {
		move("ws", ["c", "a", "b"]);
		move("ws", ["c", "b", "a"]);
		move("ws", ["b", "c", "a"]);
		expect(saves).toHaveLength(1);
		saves[0].ok(["c", "a", "b"]);
		await flush();
		expect(tabs).toEqual(["b", "c", "a"]);
		expect(saves.map((s) => s.ids)).toEqual([
			["c", "a", "b"],
			["b", "c", "a"],
		]);
		// Back to what was saved last, not to the start.
		saves[1].fail();
		await flush();
		expect(tabs).toEqual(["c", "a", "b"]);
		expect(saves).toHaveLength(2);
	});

	it("takes the order the backend has when a failed save arrived all the same", async () => {
		load.mockResolvedValue(["c", "a", "b"]);
		move("ws", ["c", "a", "b"]);
		saves[0].fail();
		await flush();
		expect(tabs).toEqual(["c", "a", "b"]);
	});

	it("reads the order again when another Window changed it meanwhile", async () => {
		load.mockResolvedValue(["b", "a", "c"]);
		move("ws", ["c", "a", "b"]);
		tabs = ["b", "a", "c"];
		changedElsewhere("ws");
		saves[0].ok(["c", "a", "b"]);
		await flush();
		expect(tabs).toEqual(["b", "a", "c"]);
		// Settled: the next change elsewhere is not this one's.
		changedElsewhere("ws");
		load.mockClear();
		move("ws", ["a", "b", "c"]);
		saves[1].ok(["a", "b", "c"]);
		await flush();
		expect(load).not.toHaveBeenCalled();
	});
});

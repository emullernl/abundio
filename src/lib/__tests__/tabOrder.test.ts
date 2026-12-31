import { describe, expect, it } from "vitest";
import {
	EDGE_SCROLL_ZONE,
	edgeScrollSpeed,
	inFixedOrder,
	inOrder,
	isOnBar,
	keepsOrder,
	nearestSlot,
	orderAfterStep,
	orderAfterTabDrop,
	TAB_BAR_SLACK,
} from "../tabOrder";

const items = (...ids: string[]) => ids.map((id) => ({ id }));
const idsOf = (list: { id: string }[]) => list.map((t) => t.id);

describe("inOrder", () => {
	it("follows the ids, skips unknown and repeated ones, keeps the rest at the end", () => {
		const tabs = items("a", "b", "c", "d");
		expect(idsOf(inOrder(tabs, ["c", "x", "a", "c"]))).toEqual([
			"c",
			"a",
			"b",
			"d",
		]);
		expect(inOrder(tabs, ["c"])[0]).toBe(tabs[2]);
	});
});

describe("inFixedOrder", () => {
	it("is the same whatever the order of the tabs", () => {
		expect(idsOf(inFixedOrder(items("b", "c", "a")))).toEqual(
			idsOf(inFixedOrder(items("c", "a", "b"))),
		);
	});
});

describe("keepsOrder", () => {
	it("looks only at the tabs both have", () => {
		expect(keepsOrder(["b", "new", "a"], ["b", "gone", "a"])).toBe(true);
		expect(keepsOrder(["a", "b"], ["b", "a"])).toBe(false);
	});
});

describe("nearestSlot", () => {
	const tabs = [
		{ left: 0, right: 100 },
		{ left: 101, right: 151 },
		{ left: 152, right: 352 },
	];
	it("finds the closest boundary, also past the ends", () => {
		expect(nearestSlot(tabs, -50)).toBe(0);
		expect(nearestSlot(tabs, 49)).toBe(0);
		expect(nearestSlot(tabs, 60)).toBe(1);
		expect(nearestSlot(tabs, 140)).toBe(2);
		expect(nearestSlot(tabs, 300)).toBe(3);
		expect(nearestSlot(tabs, 900)).toBe(3);
	});
});

describe("orderAfterTabDrop", () => {
	const ids = ["a", "b", "c", "d"];
	it("moves to the first, a middle and the last place", () => {
		expect(orderAfterTabDrop(ids, "c", 0)).toEqual(["c", "a", "b", "d"]);
		expect(orderAfterTabDrop(ids, "a", 2)).toEqual(["b", "a", "c", "d"]);
		expect(orderAfterTabDrop(ids, "a", 4)).toEqual(["b", "c", "d", "a"]);
	});
	it("is no change in its own place or for an unknown id", () => {
		expect(orderAfterTabDrop(ids, "b", 1)).toBeNull();
		expect(orderAfterTabDrop(ids, "b", 2)).toBeNull();
		expect(orderAfterTabDrop(ids, "x", 0)).toBeNull();
	});
});

describe("orderAfterStep", () => {
	it("moves one place, and nowhere past the ends", () => {
		expect(orderAfterStep(["a", "b", "c"], "b", -1)).toEqual(["b", "a", "c"]);
		expect(orderAfterStep(["a", "b", "c"], "b", 1)).toEqual(["a", "c", "b"]);
		expect(orderAfterStep(["a", "b"], "a", -1)).toBeNull();
		expect(orderAfterStep(["a", "b"], "b", 1)).toBeNull();
		expect(orderAfterStep(["a", "b"], "x", 1)).toBeNull();
	});
});

describe("edgeScrollSpeed", () => {
	const strip = { left: 100, right: 500 };
	it("scrolls only near an edge, faster closer to it", () => {
		expect(edgeScrollSpeed(300, strip)).toBe(0);
		expect(edgeScrollSpeed(100 + EDGE_SCROLL_ZONE, strip)).toBe(0);
		expect(edgeScrollSpeed(120, strip)).toBeLessThan(0);
		expect(edgeScrollSpeed(105, strip)).toBeLessThan(
			edgeScrollSpeed(120, strip),
		);
		expect(edgeScrollSpeed(495, strip)).toBeGreaterThan(
			edgeScrollSpeed(480, strip),
		);
		// Past the edge is as fast as at it.
		expect(edgeScrollSpeed(520, strip)).toBe(edgeScrollSpeed(500, strip));
	});
});

describe("isOnBar", () => {
	const bar = { left: 0, right: 400, top: 40, bottom: 78 };
	it("allows a little room around the bar", () => {
		expect(isOnBar(bar, 200, 40 - TAB_BAR_SLACK)).toBe(true);
		expect(isOnBar(bar, 200, 78 + TAB_BAR_SLACK)).toBe(true);
		expect(isOnBar(bar, 200, 79 + TAB_BAR_SLACK)).toBe(false);
		expect(isOnBar({ left: 0, right: 0, top: 0, bottom: 0 }, 0, 0)).toBe(false);
	});
});

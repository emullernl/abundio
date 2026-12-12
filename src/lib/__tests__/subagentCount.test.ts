import { describe, expect, it } from "vitest";
import { subagentCountLabel, subagentTooltip } from "../subagentCount";

describe("subagent count texts", () => {
	it("shows one digit, then 9+", () => {
		expect([1, 9, 10, 42].map(subagentCountLabel)).toEqual([
			"1",
			"9",
			"9+",
			"9+",
		]);
	});

	it("names the state and the exact count", () => {
		expect(subagentTooltip("Working", { count: 2, held: false })).toBe(
			"Working · 2 subagents running",
		);
		expect(subagentTooltip("Waiting", { count: 1, held: false })).toBe(
			"Waiting · 1 subagent running",
		);
		expect(subagentTooltip("Working", { count: 12, held: false })).toContain(
			"12 subagents",
		);
	});

	it("says what a held pane waits on", () => {
		expect(subagentTooltip("Working", { count: 1, held: true })).toBe(
			"Waiting on 1 subagent",
		);
		expect(subagentTooltip("Working", { count: 3, held: true })).toBe(
			"Waiting on 3 subagents",
		);
	});

	it("is empty with no subagents", () => {
		expect(subagentTooltip("Working", { count: 0, held: false })).toBe("");
	});
});

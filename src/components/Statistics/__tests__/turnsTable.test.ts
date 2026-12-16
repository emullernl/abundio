import { describe, expect, it } from "vitest";
import type { AgentTurnRecord } from "../../../lib/ipc";
import {
	DEFAULT_TURNS_SORT,
	nextSort,
	pageOf,
	sortTurns,
	startedLabel,
	type TurnsSort,
} from "../turnsTable";

const turn = (id: string, over: Partial<AgentTurnRecord>) =>
	({
		id,
		agentId: "claude",
		workspaceName: "w",
		startedAt: 0,
		durationMs: 0,
		workingMs: 0,
		linesAdded: 0,
		linesDeleted: 0,
		...over,
	}) as AgentTurnRecord;

const ids = (turns: AgentTurnRecord[], sort: TurnsSort) =>
	sortTurns(turns, sort).map((t) => t.id);

describe("nextSort", () => {
	it("starts text at A and the rest at the highest, then reverses", () => {
		const agent = nextSort(DEFAULT_TURNS_SORT, "agent");
		expect(agent).toEqual({ column: "agent", descending: false });
		expect(nextSort(agent, "agent").descending).toBe(true);
		expect(nextSort(agent, "wall")).toEqual({
			column: "wall",
			descending: true,
		});
		expect(nextSort(DEFAULT_TURNS_SORT, "started").descending).toBe(false);
	});
});

describe("sortTurns", () => {
	it("is newest first by default and leaves its input alone", () => {
		const turns = [
			turn("old", { startedAt: 1 }),
			turn("new", { startedAt: 2 }),
		];
		expect(ids(turns, DEFAULT_TURNS_SORT)).toEqual(["new", "old"]);
		expect(turns[0].id).toBe("old");
	});

	it("sorts tokens by in and out, with unmeasured Turns last both ways", () => {
		const used = (input: number, cacheRead: number) => [
			{ model: "m", input, cacheWrite: 0, cacheRead, output: 1 },
		];
		const turns = [
			turn("unmeasured", { tokens: null, startedAt: 9 }),
			turn("cached", { tokens: used(1, 1_000_000) }),
			turn("large", { tokens: used(500, 0) }),
		];
		const by = (descending: boolean) =>
			ids(turns, { column: "tokens", descending });
		expect(by(true)).toEqual(["large", "cached", "unmeasured"]);
		expect(by(false)).toEqual(["cached", "large", "unmeasured"]);
	});

	it("sorts by each Turn's largest model, unmeasured last both ways", () => {
		const used = (model: string, input: number) => ({
			model,
			input,
			cacheWrite: 0,
			cacheRead: 0,
			output: 1,
		});
		const turns = [
			turn("none", { tokens: null }),
			turn("opus", { tokens: [used("haiku", 1), used("opus", 9)] }),
			turn("gpt", { tokens: [used("gpt", 1)] }),
		];
		const first = nextSort(DEFAULT_TURNS_SORT, "model");
		expect(ids(turns, first)).toEqual(["gpt", "opus", "none"]);
		expect(ids(turns, nextSort(first, "model"))).toEqual([
			"opus",
			"gpt",
			"none",
		]);
	});

	it("sorts Agents by the name shown, equal ones newest first", () => {
		const turns = [
			turn("gemini", { agentId: "gemini", startedAt: 9 }),
			turn("claude-old", { startedAt: 1 }),
			turn("claude-new", { startedAt: 2 }),
		];
		expect(ids(turns, { column: "agent", descending: false })).toEqual([
			"claude-new",
			"claude-old",
			"gemini",
		]);
	});

	it("sorts Lines by added plus deleted, unmeasured last either way", () => {
		const turns = [
			turn("none", { linesAdded: null, linesDeleted: null }),
			turn("small", { linesAdded: 3, linesDeleted: 1 }),
			turn("big", { linesAdded: 1, linesDeleted: 9 }),
		];
		expect(ids(turns, { column: "lines", descending: true })).toEqual([
			"big",
			"small",
			"none",
		]);
		expect(ids(turns, { column: "lines", descending: false })).toEqual([
			"small",
			"big",
			"none",
		]);
	});
});

describe("pageOf", () => {
	it("gives the rows of a page, the last one short", () => {
		expect(pageOf(60, 0, 25)).toEqual({
			page: 0,
			lastPage: 2,
			start: 0,
			end: 25,
		});
		expect(pageOf(60, 2, 25)).toEqual({
			page: 2,
			lastPage: 2,
			start: 50,
			end: 60,
		});
	});
	it("has one page for a full page or nothing, and never runs past the end", () => {
		expect(pageOf(25, 0, 25).lastPage).toBe(0);
		expect(pageOf(0, 3, 25)).toEqual({
			page: 0,
			lastPage: 0,
			start: 0,
			end: 0,
		});
		expect(pageOf(30, 9, 25).page).toBe(1);
	});
});

describe("startedLabel", () => {
	it("shows the year only when it is another one", () => {
		const now = new Date(2026, 11, 15).getTime();
		expect(startedLabel(new Date(2026, 2, 1).getTime(), now)).not.toContain(
			"2026",
		);
		expect(startedLabel(new Date(2025, 2, 1).getTime(), now)).toContain("2025");
	});
});

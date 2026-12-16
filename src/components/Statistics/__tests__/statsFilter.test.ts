import { describe, expect, it } from "vitest";
import { UNKNOWN_WORKSPACE_KEY } from "../../../lib/telemetryFilter";
import type { KeyAggregate } from "../statsCompute";
import {
	agentOptions,
	emptyState,
	isDimmed,
	menuLabel,
	pickedOnly,
	shortPath,
	toggleKey,
	UNKNOWN_WORKSPACE_LABEL,
	workspaceOptions,
	workspaceRows,
} from "../statsFilter";

const agg = (key: string, workingMs = 0): KeyAggregate => ({
	key,
	name: key,
	turnCount: 1,
	workingMs,
	durationMs: workingMs,
	linesAdded: 0,
	linesDeleted: 0,
	tokens: 0,
	tokenTurnCount: 0,
});

describe("toggleKey", () => {
	it("ticks a key that is not picked and unticks one that is", () => {
		expect(toggleKey([], "claude")).toEqual(["claude"]);
		expect(toggleKey(["claude", "codex"], "claude")).toEqual(["codex"]);
	});
});

describe("isDimmed", () => {
	it("dims nothing while the filter is off", () => {
		expect(isDimmed("claude", [])).toBe(false);
	});
	it("dims only the unpicked rows while it is on", () => {
		expect(isDimmed("claude", ["claude"])).toBe(false);
		expect(isDimmed("codex", ["claude"])).toBe(true);
	});
});

describe("agentOptions", () => {
	it("lists the active Agents plus picked ones without Turns, by label", () => {
		const options = agentOptions(["gemini", "claude"], ["codex", "claude"]);
		expect(options.map((o) => o.key)).toEqual(["claude", "codex", "gemini"]);
		expect(options[0].label).toBe("Claude Code");
	});
});

describe("workspaceOptions", () => {
	const ws = (id: string | null, name: string, path = `/p/${name}`) => ({
		id,
		name,
		path,
	});

	it("lists active Workspaces, Unknown workspace last", () => {
		const options = workspaceOptions(
			[ws(null, "x"), ws("b", "Beta"), ws("a", "alpha")],
			[],
			{},
		);
		expect(options.map((o) => o.label)).toEqual([
			"alpha",
			"Beta",
			UNKNOWN_WORKSPACE_LABEL,
		]);
		expect(options[2].key).toBe(UNKNOWN_WORKSPACE_KEY);
	});

	it("keeps a picked Workspace with no Turns, named from what was known", () => {
		const options = workspaceOptions([ws("a", "alpha")], ["gone", "lost"], {
			gone: ws("gone", "Deleted one"),
		});
		expect(options.map((o) => [o.key, o.label])).toEqual([
			["a", "alpha"],
			["gone", "Deleted one"],
			["lost", "lost"],
		]);
	});

	it("shows the folder only for Workspaces sharing a name", () => {
		const options = workspaceOptions(
			[
				ws("1", "app", "/Users/me/dev/app"),
				ws("2", "app", "/Users/me/old/app"),
				ws("3", "site", "/Users/me/dev/site"),
			],
			[],
			{},
		);
		expect(options.map((o) => o.hint)).toEqual([
			"…/dev/app",
			"…/old/app",
			undefined,
		]);
	});
});

describe("shortPath", () => {
	it("keeps the last two parts", () => {
		expect(shortPath("/Users/me/dev/abundio")).toBe("…/dev/abundio");
		expect(shortPath("C:\\Users\\me\\proj")).toBe("…/me/proj");
		expect(shortPath("/tmp/x")).toBe("/tmp/x");
	});
});

describe("workspaceRows", () => {
	const all = ["a", "b", "c", "d"].map((k) => agg(k));
	it("shows the top rows and then each picked one below them", () => {
		expect(workspaceRows(all, [], 2).map((w) => w.key)).toEqual(["a", "b"]);
		expect(workspaceRows(all, ["d", "a"], 2).map((w) => w.key)).toEqual([
			"a",
			"b",
			"d",
		]);
	});
});

describe("pickedOnly", () => {
	it("narrows a breakdown to its picks, or keeps it all", () => {
		const rows = [agg("claude", 3), agg("codex", 2)];
		expect(pickedOnly(rows, []).map((r) => r.key)).toEqual(["claude", "codex"]);
		expect(pickedOnly(rows, ["codex"]).map((r) => r.key)).toEqual(["codex"]);
	});
});

describe("emptyState", () => {
	it("tells no activity at all from nothing matching the filter", () => {
		expect(emptyState(3, true)).toBe("none");
		expect(emptyState(0, false)).toBe("no-activity");
		expect(emptyState(0, true)).toBe("no-match");
	});
});

describe("menuLabel", () => {
	it("says what is shown: all, the one by name, or how many", () => {
		const options = agentOptions(["claude", "codex"], []);
		expect(menuLabel("agents", options, [])).toBe("All agents");
		expect(menuLabel("agents", options, ["claude"])).toBe("Claude Code");
		expect(menuLabel("agents", options, ["claude", "codex"])).toBe("2 agents");
	});
});

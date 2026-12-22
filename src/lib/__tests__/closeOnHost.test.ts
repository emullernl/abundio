// The pure rules of a close on a Host (ADR-0097): who can be reached, what
// the backend's statuses say, and what a Window back after time away does.
import { describe, expect, it, vi } from "vitest";

vi.mock("../ipc", () => ({ workspaces: {} }));
vi.mock("../../stores/ptyActivityStore", () => ({}));
vi.mock("../../stores/workspaceStore", () => ({}));
vi.mock("../workspaceRestore", () => ({}));

import { keptNoticeText } from "../../stores/closeNoticeStore";
import { entryFromHost, livePtyIds, mergedActivities } from "../hostPtyStatus";
import { clearKept, noteKept, takeKept } from "../keptWorkspaces";
import { planFromHost, reconnectPlan } from "../reconnectPlan";

describe("entryFromHost", () => {
	it("reads the Host's status as the entry the busy tests read", () => {
		expect(
			entryFromHost({
				ptyId: "a",
				state: "working",
				mode: "agent",
				shellCommandRunning: false,
			}),
		).toMatchObject({ state: "active", detectionMode: "agent" });
	});

	it("has nothing for a terminal the Host has no status for", () => {
		expect(
			entryFromHost({
				ptyId: "a",
				state: null,
				mode: null,
				shellCommandRunning: false,
			}),
		).toBeUndefined();
		expect(entryFromHost(undefined)).toBeUndefined();
	});
});

describe("mergedActivities", () => {
	const own = {
		a: {
			state: "idle",
			detectionMode: "shell",
			shellCommandRunning: false,
			hookDriven: false,
			hasEverReceivedOutput: true,
			lastOutputAt: null,
		},
	} as const;

	it("takes the Host's status first and keeps the Window's for the rest", () => {
		const merged = mergedActivities(
			{ ...own, b: own.a },
			{
				openElsewhere: false,
				ptys: [
					{
						ptyId: "a",
						state: "idle",
						mode: "shell",
						shellCommandRunning: true,
					},
					{
						ptyId: "c",
						state: "waiting",
						mode: "agent",
						shellCommandRunning: false,
					},
					{ ptyId: "b", state: null, mode: null, shellCommandRunning: false },
				],
			},
		);
		expect(merged.a.shellCommandRunning).toBe(true);
		expect(merged.b).toEqual(own.a);
		expect(merged.c.state).toBe("waiting");
	});

	it("is the Window's own when the Host could not say", () => {
		expect(mergedActivities({ ...own }, null)).toEqual(own);
		expect(livePtyIds(null)).toEqual([]);
	});
});

describe("reconnectPlan", () => {
	it("shows closed what is no longer on the Host's list, and holds the rest again", () => {
		expect(reconnectPlan(["a", "b"], ["b", "c"])).toEqual({
			closedElsewhere: ["a"],
			stillOpen: ["b"],
			// Opened there meanwhile, by an Agent or another app (ADR-0100).
			openedElsewhere: ["c"],
			recover: true,
		});
	});

	it("closes nothing and restarts nothing when the list cannot be read, but holds them all again", () => {
		expect(reconnectPlan(["a", "b"], null)).toEqual({
			closedElsewhere: [],
			stillOpen: ["a", "b"],
			openedElsewhere: [],
			recover: false,
		});
	});

	it("never takes a Workspace the list cannot speak for as closed elsewhere", () => {
		expect(reconnectPlan(["a", "o", "m"], [], new Set(["o", "m"]))).toEqual({
			closedElsewhere: ["a"],
			stillOpen: ["o", "m"],
			openedElsewhere: [],
			recover: true,
		});
	});

	it("leaves out the Orchestrator workspace and Missing folders, and needs both lists", () => {
		const ws = (id: string, kind?: string) => ({ id, kind }) as never;
		const here = [ws("a"), ws("orch", "orchestrator"), ws("m")];
		expect(planFromHost(here, [], ["m"]).closedElsewhere).toEqual(["a"]);
		expect(planFromHost(here, [], null)).toEqual({
			closedElsewhere: [],
			stillOpen: ["a", "orch", "m"],
			openedElsewhere: [],
			recover: false,
		});
	});

	it("still recovers after a Host restart, whose list survived it", () => {
		expect(reconnectPlan(["a"], ["a"]).recover).toBe(true);
	});
});

describe("kept Workspaces", () => {
	it("are checked once, on the first open after the close", () => {
		clearKept();
		noteKept("w");
		expect(takeKept("w")).toBe(true);
		expect(takeKept("w")).toBe(false);
	});
});

describe("keptNoticeText", () => {
	it("says the terminals keep running, and why", () => {
		expect(keptNoticeText("api")).toBe(
			"Terminals keep running: api is also open in another Abundio window.",
		);
	});
});

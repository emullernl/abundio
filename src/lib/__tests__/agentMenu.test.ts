import { describe, expect, it } from "vitest";
import {
	agentMenuEntries,
	restartProblemText,
	stoppedOrchestratorMenuEntries,
} from "../agentMenu";

const ids = (opts: Parameters<typeof agentMenuEntries>[0]) =>
	agentMenuEntries(opts).map((e) => ("separator" in e ? "---" : e.id));

describe("agentMenuEntries", () => {
	it("offers everything for a named, flagged Agent", () => {
		expect(
			ids({ handle: "Agent Two", flagged: true, subagents: true }),
		).toEqual([
			"switch-to",
			"open-in-fleet",
			"---",
			"rename",
			"copy-handle",
			"clear-flag",
			"forget-subagents",
			"---",
			"restart",
			"close",
		]);
	});

	it("keeps Close Pane listed but off while its Host is not connected, saying why (ADR-0097)", () => {
		const close = agentMenuEntries({
			handle: undefined,
			flagged: false,
			subagents: false,
			closeOff: "Not connected to box",
		}).find((e) => !("separator" in e) && e.id === "close");
		expect(close).toEqual({
			id: "close",
			label: "Close Pane (Not connected to box)",
			disabled: true,
		});
	});

	it("hides Clear Attention Flag when no flag is set", () => {
		expect(
			ids({ handle: "Agent Two", flagged: false, subagents: false }),
		).not.toContain("clear-flag");
	});

	it("hides Forget Running Subagents when there are none", () => {
		expect(
			ids({ handle: "Agent Two", flagged: true, subagents: false }),
		).not.toContain("forget-subagents");
	});

	it("hides Copy Handle and says Name for an Agent with no handle yet", () => {
		const entries = agentMenuEntries({
			handle: undefined,
			flagged: false,
			subagents: false,
		});
		expect(
			ids({ handle: undefined, flagged: false, subagents: false }),
		).not.toContain("copy-handle");
		expect(entries).toContainEqual({ id: "rename", label: "Name Agent…" });
	});
});

describe("restartProblemText", () => {
	it("says nothing when the restart ran", () => {
		expect(restartProblemText("restarted", "Agent Two")).toBeNull();
	});

	it("explains a pane with no running terminal, and a failed restart", () => {
		expect(restartProblemText("no-pty", "Agent Two")).toContain(
			"no running terminal",
		);
		expect(restartProblemText("failed", "Agent Two")).toContain(
			"could not be restarted",
		);
	});
});

describe("agentMenuEntries for the Orchestrator workspace (ADR-0106)", () => {
	const opts = { handle: "Orchestrator", flagged: false, subagents: false };

	it("offers its view instead of the Fleet Console, and no rename for itself", () => {
		expect(ids({ ...opts, orchestrator: "self" })).toEqual([
			"switch-to",
			"open-orchestrator",
			"---",
			"copy-handle",
			"---",
			"restart",
			"close",
		]);
	});

	it("lets a helper be renamed", () => {
		const helper = ids({
			...opts,
			handle: "Claude 4",
			orchestrator: "helper",
		});
		expect(helper).toContain("rename");
		expect(helper).toContain("open-orchestrator");
		expect(helper).not.toContain("open-in-fleet");
	});

	it("leaves an ordinary Agent's menu alone", () => {
		expect(ids(opts)).toContain("open-in-fleet");
		expect(ids(opts)).not.toContain("open-orchestrator");
	});
});

describe("stoppedOrchestratorMenuEntries", () => {
	const shown = (starting: boolean, noAgent: boolean) =>
		stoppedOrchestratorMenuEntries({ starting, noAgent }).map((e) => [
			e.label,
			!!e.disabled,
		]);

	it("offers to start it and to open its view", () => {
		expect(shown(false, false)).toEqual([
			["Start Orchestrator", false],
			["Open Orchestrator View", false],
		]);
	});

	it("greys out the start while it is starting", () => {
		expect(shown(true, false)).toEqual([
			["Start Orchestrator", true],
			["Open Orchestrator View", false],
		]);
	});

	it("offers only the view while no Agent was chosen", () => {
		expect(shown(false, true)).toEqual([["Open Orchestrator View", false]]);
		expect(shown(true, true)).toEqual([["Open Orchestrator View", false]]);
	});
});

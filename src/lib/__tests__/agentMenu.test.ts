import { describe, expect, it } from "vitest";
import { agentMenuEntries, restartProblemText } from "../agentMenu";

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

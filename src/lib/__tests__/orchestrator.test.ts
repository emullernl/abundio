import { describe, expect, it } from "vitest";
import {
	agentLeftPane,
	findOrchestratorWorkspace,
	isOrchestratorPane,
	launchCommand,
	ORCHESTRATOR_HANDLE,
	orchestratorPane,
	orchestratorSessionOf,
	paneRunsAgent,
	pickerAgents,
	stampOrchestrator,
	startPane,
} from "../orchestrator";
import { findNode } from "../paneTree";
import type { CodingAgent, PaneNode, Tab } from "../types";

function term(id: string, extra: Partial<PaneNode> = {}): PaneNode {
	return { type: "terminal", id, ptyId: "", ...extra } as PaneNode;
}

function tab(id: string, position: number, layout: PaneNode): Tab {
	return {
		id,
		workspaceId: "o",
		name: id,
		layoutJson: JSON.stringify(layout),
		position,
		createdAt: 0,
		updatedAt: 0,
	};
}

const split = (a: PaneNode, b: PaneNode): PaneNode => ({
	type: "split",
	id: "s",
	direction: "vertical",
	ratio: 0.5,
	first: a,
	second: b,
});

describe("orchestrator helpers", () => {
	it("finds the Profile's Orchestrator workspace only", () => {
		const list = [
			{ id: "a", profileId: "p" },
			{ id: "x", profileId: "q", kind: "orchestrator" },
			{ id: "o", profileId: "p", kind: "orchestrator" },
		];
		expect(findOrchestratorWorkspace(list, "p")?.id).toBe("o");
		expect(findOrchestratorWorkspace(list, "r")).toBeUndefined();
	});

	it("finds the pane carrying the handle, ignoring case", () => {
		const tabs = [
			tab("t1", 0, term("a")),
			tab(
				"t2",
				1,
				split(term("b"), term("c", { agentHandle: "orchestrator" })),
			),
		];
		expect(orchestratorPane(tabs)).toEqual({ tabId: "t2", paneId: "c" });
	});

	it("starts in the handle's pane, else the first terminal of the first Tab", () => {
		expect(
			startPane([tab("t2", 1, term("b")), tab("t1", 0, term("a"))]),
		).toEqual({ tabId: "t1", paneId: "a" });
		expect(
			startPane([
				tab("t1", 0, term("a")),
				tab("t2", 1, term("b", { agentHandle: ORCHESTRATOR_HANDLE })),
			]),
		).toEqual({ tabId: "t2", paneId: "b" });
		expect(
			startPane([tab("t1", 0, { type: "file", id: "f", filePath: "/x" })]),
		).toBeNull();
	});
	it("goes back to the pane it last ran in, and leaves busy ones alone", () => {
		const tabs = [tab("t1", 0, term("a")), tab("t2", 1, term("b"))];
		expect(startPane(tabs, { lastPaneId: "b" })?.paneId).toBe("b");
		expect(startPane(tabs, { busy: (id) => id === "a" })?.paneId).toBe("b");
		expect(startPane(tabs, { busy: () => true })).toBeNull();
	});
	it("never takes the pane a helper is remembered in, running or not", () => {
		const helper = term("a", { agentId: "claude", agentSessionId: "s" });
		const named = term("b", { agentHandle: "Reviewer" });
		expect(startPane([tab("t1", 0, split(helper, named))])).toBeNull();
		expect(startPane([tab("t1", 0, split(helper, term("c")))])?.paneId).toBe(
			"c",
		);
	});

	it("stamps the Agent and the handle; a new Agent drops the old session", () => {
		const before = term("a", {
			agentId: "codex",
			agentSessionId: "s1",
			agentHandle: ORCHESTRATOR_HANDLE,
		});
		const after = stampOrchestrator(before, "a", "claude");
		const node = findNode(after, "a");
		expect(node).toMatchObject({
			agentId: "claude",
			agentHandle: ORCHESTRATOR_HANDLE,
		});
		expect(node && "agentSessionId" in node).toBe(false);
		expect(paneRunsAgent(after, "a", "claude")).toBe(true);
		expect(paneRunsAgent(after, "a", "codex")).toBe(false);
	});

	it("forgets a remembered folder, so it starts in its own", () => {
		const before = term("a", { cwd: "/old/place" });
		const node = findNode(stampOrchestrator(before, "a", "claude"), "a");
		expect(node && "cwd" in node).toBe(false);
	});

	it("keeps the session when the same Agent is stamped again", () => {
		const before = term("a", {
			agentId: "claude",
			agentSessionId: "s1",
			agentHandle: ORCHESTRATOR_HANDLE,
		});
		expect(stampOrchestrator(before, "a", "claude")).toBe(before);
	});

	it("offers switched-on Agents, Claude Code first", () => {
		const agents = [
			{ id: "codex", name: "Codex", command: "codex", enabled: true },
			{ id: "gemini", name: "Gemini", command: "gemini", enabled: false },
			{ id: "claude", name: "Claude Code", command: "claude", enabled: true },
		] as CodingAgent[];
		expect(pickerAgents(agents).map((a) => a.id)).toEqual(["claude", "codex"]);
		expect(
			launchCommand({ ...agents[0], args: ["--yolo"] } as CodingAgent),
		).toBe("codex --yolo");
	});

	it("tells the Orchestrator's own pane from its helpers' and the rest", () => {
		const list = [
			{ id: "a", tabs: [tab("ta", 0, term("pa"))] },
			{
				id: "o",
				kind: "orchestrator" as const,
				tabs: [
					tab("to", 0, {
						...term("po"),
						agentHandle: "Orchestrator",
					} as PaneNode),
					tab("th", 1, term("helper")),
				],
			},
		];
		expect(isOrchestratorPane(list, "po")).toBe(true);
		// A helper in its Workspace is an ordinary coding Agent.
		expect(isOrchestratorPane(list, "helper")).toBe(false);
		expect(isOrchestratorPane(list, "pa")).toBe(false);
		expect(isOrchestratorPane(list, "nope")).toBe(false);
	});
});

describe("after an exit", () => {
	it("sees an exit only while the pane is still there", () => {
		const exited = [tab("t", 0, term("p", { agentId: undefined }))];
		const running = [
			tab(
				"t",
				0,
				term("p", { agentId: "claude", agentHandle: "Orchestrator" }),
			),
		];
		const closed = [tab("t", 0, term("other"))];
		expect(agentLeftPane(exited, "p")).toBe(true);
		expect(agentLeftPane(running, "p")).toBe(false);
		expect(agentLeftPane(closed, "p")).toBe(false);
		expect(agentLeftPane(exited, null)).toBe(false);
	});
});

describe("orchestratorSessionOf", () => {
	it("reads the Orchestrator pane's Agent and session id", () => {
		const tabs = [
			tab("a", 0, term("helper", { agentId: "codex", agentSessionId: "x" })),
			tab(
				"b",
				1,
				term("p", {
					agentId: "claude",
					agentHandle: "Orchestrator",
					agentSessionId: "sid-1",
				}),
			),
		];
		const own = orchestratorPane(tabs);
		expect(own).not.toBeNull();
		expect(own && orchestratorSessionOf(tabs, own)).toEqual({
			agentId: "claude",
			sessionId: "sid-1",
		});
	});

	it("is null while the pane has no id yet", () => {
		const noId = [
			tab(
				"t",
				0,
				term("p", { agentId: "claude", agentHandle: "Orchestrator" }),
			),
		];
		expect(orchestratorSessionOf(noId, { tabId: "t", paneId: "p" })).toBeNull();
	});
});

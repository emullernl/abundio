// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../terminalManager", () => ({
	killUnmountedPanePty: vi.fn(),
	// "p-dead" is on screen, attached to a terminal that ended meanwhile.
	livePtyIdByPane: vi.fn(() => ({ "p-dead": "dead-pty" })),
	restartPanePty: vi.fn(() => Promise.resolve()),
}));

import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { recoverKeptWorkspace } from "../paneRestart";
import { hasPendingAgent, takePendingAgent } from "../pendingAgentRegistry";
import { restartPanePty } from "../terminalManager";

const node = (id: string, ptyId: string, extra = {}) => ({
	type: "terminal",
	id,
	ptyId,
	...extra,
});

describe("recoverKeptWorkspace (ADR-0097: reopening a Workspace whose terminals were kept)", () => {
	beforeEach(() => {
		vi.clearAllMocks();
		takePendingAgent("p-gone");
		const layout = {
			type: "split",
			id: "s1",
			direction: "horizontal",
			ratio: 0.5,
			first: node("p-live", "live-pty", { agentId: "claude" }),
			second: {
				type: "split",
				id: "s2",
				direction: "vertical",
				ratio: 0.5,
				first: node("p-dead", "dead-pty"),
				second: node("p-gone", "gone-pty", {
					agentId: "claude",
					agentSessionId: "sid-7",
				}),
			},
		};
		usePtyActivityStore.setState({ panePtyMap: {} });
		useWorkspaceStore.setState({
			workspaces: [
				{
					id: "ws",
					name: "app",
					rootFolder: "/src/app",
					tabs: [
						{
							id: "t",
							workspaceId: "ws",
							name: "Tab",
							layoutJson: JSON.stringify(layout),
						},
					],
				},
			] as never,
		});
	});

	it("leaves running terminals attached and starts again the ones that ended", async () => {
		const out = await recoverKeptWorkspace("ws", {
			alive: () => Promise.resolve(["live-pty"]),
		});
		expect(out).toEqual({ restarted: 2 });
		expect(restartPanePty).toHaveBeenCalledTimes(1);
		expect(restartPanePty).toHaveBeenCalledWith(
			"p-dead",
			expect.objectContaining({ cwd: "/src/app" }),
		);
		// Not on screen: its ptyId goes, so it starts when shown, its Agent
		// resuming its session.
		const layout = JSON.parse(
			useWorkspaceStore.getState().workspaces[0].tabs[0].layoutJson,
		);
		expect(layout.second.second.ptyId).toBe("");
		expect(layout.first.ptyId).toBe("live-pty");
		expect(takePendingAgent("p-gone")?.commands[0]).toMatch(/^claude\b.*sid-7/);
	});

	it("touches nothing when its backend cannot say which still run", async () => {
		const out = await recoverKeptWorkspace("ws", {
			alive: () => Promise.reject(new Error("lost")),
		});
		expect(out).toEqual({ restarted: 0 });
		expect(restartPanePty).not.toHaveBeenCalled();
		expect(hasPendingAgent("p-gone")).toBe(false);
	});
});

// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { activityAction, applyAgentExit } from "../agentModeEvents";

vi.mock("@tauri-apps/plugin-notification", () => ({
	sendNotification: vi.fn(),
}));

const PTY = "pty-1";
const PANE = "pane-1";

function entry() {
	return usePtyActivityStore.getState().activities[PTY];
}

function startAgent(agentId = "copilot") {
	const s = usePtyActivityStore.getState();
	s.initPty(PTY);
	s.setAgentPty(PTY, agentId);
	s.applyHookEvent(PTY, "active", true);
}

describe("applyAgentExit", () => {
	const stampAgentOnPane = vi.fn();

	beforeEach(() => {
		stampAgentOnPane.mockClear();
		useWorkspaceStore.setState({ stampAgentOnPane });
		usePtyActivityStore.setState({
			activities: {},
			agentPtyIds: new Set(),
			detectedAgentIds: {},
		});
	});

	it("drops agent mode and forgets the Agent so it does not relaunch", () => {
		startAgent();

		applyAgentExit(PTY, PANE);

		expect(entry().detectionMode).toBe("shell");
		expect(usePtyActivityStore.getState().agentPtyIds.has(PTY)).toBe(false);
		expect(stampAgentOnPane).toHaveBeenCalledWith(PANE, undefined);
	});

	it("clears the saved Agent of one learnt from Rust on a reconnect", () => {
		const s = usePtyActivityStore.getState();
		s.initPty(PTY);
		s.noteAgentFromHost(PTY, "copilot");

		applyAgentExit(PTY, PANE, true);

		expect(usePtyActivityStore.getState().detectedAgentIds[PTY]).toBe(
			undefined,
		);
		expect(stampAgentOnPane).toHaveBeenCalledWith(PANE, undefined);
	});

	it("is a no-op for a shell-mode PTY", () => {
		usePtyActivityStore.getState().initPty(PTY);

		applyAgentExit(PTY, PANE);

		expect(entry().detectionMode).toBe("shell");
		expect(stampAgentOnPane).not.toHaveBeenCalled();
	});
});

describe("activityAction", () => {
	it("treats an agent-mode commandFinished as the Agent exiting, even while suppressed", () => {
		// An unfocused pane may never clear suppressActivity, so gating the exit
		// on it would strand the pane in agent mode.
		expect(activityAction("commandFinished", "agent", true)).toBe("agentExit");
		expect(activityAction("commandFinished", "agent", false)).toBe("agentExit");
	});

	it("ignores an agent-mode commandStarted (the Agent's own launch)", () => {
		expect(activityAction("commandStarted", "agent", false)).toBe("ignore");
	});

	it("does shell bookkeeping in shell mode unless suppressed", () => {
		expect(activityAction("commandStarted", "shell", false)).toBe("shell");
		expect(activityAction("commandFinished", "shell", false)).toBe("shell");
		expect(activityAction("commandFinished", "shell", true)).toBe("ignore");
		expect(activityAction("commandFinished", undefined, false)).toBe("ignore");
	});
});

import { describe, expect, it, vi } from "vitest";

vi.mock("../../lib/ipc", () => ({ workspaces: {} }));
vi.mock("../../lib/workspaceReach", () => ({ paneUnreachable: () => null }));
vi.mock("../explorerStore", () => ({}));
vi.mock("../ptyActivityStore", () => ({}));
vi.mock("../workspaceStore", () => ({}));

import { paneBusyText } from "../paneCloseConfirmStore";

const entry = (over: object) =>
	({
		state: "idle",
		detectionMode: "shell",
		shellCommandRunning: false,
		hookDriven: false,
		hasEverReceivedOutput: true,
		lastOutputAt: null,
		...over,
	}) as never;

describe("paneBusyText (ADR-0097)", () => {
	it("says what is still running in the pane", () => {
		expect(paneBusyText(entry({ shellCommandRunning: true }))).toBe(
			"A command is still running in it.",
		);
		expect(
			paneBusyText(entry({ detectionMode: "agent", state: "active" })),
		).toBe("An agent is still working in it.");
	});

	it("says nothing for a quiet or unknown terminal", () => {
		expect(paneBusyText(entry({}))).toBeNull();
		expect(paneBusyText(undefined)).toBeNull();
	});
});

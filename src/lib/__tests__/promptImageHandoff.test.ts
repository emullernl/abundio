// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const target = vi.fn();
vi.mock("../imageHandoff", () => ({
	handoffTargetForPane: (paneId: string) => target(paneId),
}));
const handoff = vi.fn();
vi.mock("../ipc", async (orig) => ({
	...(await orig<typeof import("../ipc")>()),
	pastedImages: { handoff: (...a: unknown[]) => handoff(...a) },
}));

import { usePasteTrayStore } from "../../stores/pasteTrayStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { addHandedOffToTray, promptHandoff } from "../promptImageHandoff";

const P = { thumb: "t", full: "f", width: 1, height: 1 };

function setMode(detectionMode: "agent" | "shell") {
	usePtyActivityStore.setState({
		panePtyMap: { pane: "pty" },
		activities: { pty: { detectionMode } as never },
	});
}

beforeEach(() => {
	target.mockReset();
	handoff.mockReset();
	usePasteTrayStore.setState({ trays: {} });
	useSettingsStore.setState({ pasteTray: true });
	setMode("agent");
});

describe("promptHandoff", () => {
	it("is the local route (none) for a local Workspace outside a container", () => {
		target.mockReturnValue(null);
		expect(promptHandoff("pane")).toBeUndefined();
	});
	it("sends the clipboard image to the Workspace's backend", async () => {
		target.mockReturnValue({ workspaceId: "w", host: "h" });
		handoff.mockResolvedValue({ path: "/x.png", preview: P });
		const run = promptHandoff("pane");
		expect(await run?.({ source: "clipboard" })).toEqual({
			path: "/x.png",
			preview: P,
		});
		expect(handoff).toHaveBeenCalledWith("w", "h", { source: "clipboard" });
	});
});

describe("addHandedOffToTray", () => {
	it("adds each preview when the action fired", () => {
		addHandedOffToTray("pane", { "/a.png": P, "/b.png": P });
		expect(usePasteTrayStore.getState().trays.pty).toHaveLength(2);
	});
	it("adds nothing with the tray off, out of agent mode, or with none", () => {
		useSettingsStore.setState({ pasteTray: false });
		addHandedOffToTray("pane", { "/a.png": P });
		useSettingsStore.setState({ pasteTray: true });
		setMode("shell");
		addHandedOffToTray("pane", { "/a.png": P });
		setMode("agent");
		addHandedOffToTray("pane", {});
		expect(usePasteTrayStore.getState().trays.pty).toBeUndefined();
	});
});

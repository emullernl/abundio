import { beforeEach, describe, expect, it, vi } from "vitest";

const info = (phase: string, enabled = true) => ({
	workspaceId: "ws-new",
	enabled,
	phase,
	container: null,
	source: null,
	image: null,
	newerImage: false,
	message: null,
	copySkills: true,
	forwards: [],
});

const prepare = vi.fn(() => Promise.resolve(info("preparing")));
const get = vi.fn(() => Promise.resolve(info("stopped")));

vi.mock("../ipc", () => ({
	containersApi: {
		get: (...a: unknown[]) => get(...(a as [])),
		prepare: (...a: unknown[]) => prepare(...(a as [])),
		onChanged: () => Promise.resolve(() => {}),
		onLog: () => Promise.resolve(() => {}),
		onPortAsk: () => Promise.resolve(() => {}),
		onPortAnswered: () => Promise.resolve(() => {}),
		onSkillsOffer: () => Promise.resolve(() => {}),
	},
}));

vi.mock("../terminalManager", () => ({
	retryContainerRefusedPanes: vi.fn(() => Promise.resolve()),
}));

import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { startContainerSync } from "../containerSync";

describe("containerSync", () => {
	beforeEach(() => {
		prepare.mockClear();
		get.mockClear();
		useWorkspaceStore.setState({ workspaces: [] });
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set() });
	});

	it("prepares a Workspace opened before it reaches the store's list", async () => {
		const stop = startContainerSync();
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set(["ws-new"]) });
		await vi.waitFor(() => expect(prepare).toHaveBeenCalledWith("ws-new"));
		stop();
	});

	it("leaves an ordinary Workspace alone", async () => {
		get.mockImplementationOnce(() => Promise.resolve(info("off", false)));
		const stop = startContainerSync();
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set(["ws-new"]) });
		await vi.waitFor(() => expect(get).toHaveBeenCalled());
		await new Promise((r) => setTimeout(r, 10));
		expect(prepare).not.toHaveBeenCalled();
		stop();
	});
});

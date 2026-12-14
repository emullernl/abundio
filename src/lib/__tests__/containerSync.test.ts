// @vitest-environment jsdom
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
	profileContainersApi: {
		get: vi.fn(async (profileId: string) => ({
			profileId,
			profileName: "Default",
			enabled: false,
			members: [],
			phase: null,
			dockerContext: null,
		})),
		list: vi.fn(async () => []),
		plan: vi.fn(async () => ({ moves: [], leftOut: [] })),
		enable: vi.fn(async () => ({ moves: [], leftOut: [] })),
		disable: vi.fn(async () => []),
		onChanged: vi.fn(async () => () => {}),
		onMoved: vi.fn(async () => () => {}),
	},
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

const restartWorkspacePtys = vi.fn((..._a: unknown[]) =>
	Promise.resolve({ restarted: 1, failed: 0 }),
);
vi.mock("../paneRestart", async (importOriginal) => ({
	...(await importOriginal<typeof import("../paneRestart")>()),
	collectLivePanes: (id: string) =>
		id === "ws-new" ? [{ paneId: "p", ptyId: "t" }] : [],
	restartWorkspacePtys: (...a: unknown[]) => restartWorkspacePtys(...a),
}));

import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { startContainerSync, takeProfileMove } from "../containerSync";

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

	it("restarts the open terminals the Profile's switch moved, fresh (ADR-0086)", async () => {
		restartWorkspacePtys.mockClear();
		useWorkspaceStore.setState({
			workspaces: [
				{ id: "ws-new", name: "new" },
				{ id: "ws-closed", name: "closed" },
			] as never,
		});
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set(["ws-new"]) });
		await takeProfileMove({
			workspaceIds: ["ws-new", "ws-closed", "ws-elsewhere"],
			into: true,
		});
		expect(restartWorkspacePtys).toHaveBeenCalledTimes(1);
		expect(restartWorkspacePtys).toHaveBeenCalledWith("ws-new", {
			fresh: true,
		});
		// Another Window's Workspace is that Window's to restart.
		expect(get).not.toHaveBeenCalledWith("ws-elsewhere");
	});
});

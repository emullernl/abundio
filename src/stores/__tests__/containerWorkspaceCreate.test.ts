// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const order: string[] = [];

vi.mock("../../lib/ipc", () => ({
	fileWindows: { close: vi.fn(() => Promise.resolve()) },
	workspaces: { create: vi.fn(), delete: vi.fn(() => Promise.resolve()) },
	worktrees: { list: vi.fn(() => Promise.resolve([])) },
	containersApi: {
		setEnabled: vi.fn((workspaceId: string, enabled: boolean) => {
			order.push("setEnabled");
			return Promise.resolve({
				workspaceId,
				enabled,
				phase: "off",
				container: null,
				source: null,
				image: null,
				newerImage: false,
				message: null,
				copySkills: true,
				forwards: [],
			});
		}),
		stop: vi.fn(() => Promise.resolve()),
	},
}));

vi.mock("../ptyActivityStore", () => ({
	usePtyActivityStore: {
		getState: vi.fn(() => ({
			markWorkspaceOpened: () => order.push("opened"),
			unmarkWorkspaceOpened: vi.fn(),
			openedWorkspaceIds: new Set(),
		})),
	},
}));

vi.mock("../../lib/terminalManager", () => ({
	destroyTerminal: vi.fn(),
	teardownTerminal: vi.fn(),
	detachTerminal: vi.fn(),
}));

import { containersApi, workspaces } from "../../lib/ipc";
import type { WorkspaceWithTabs } from "../../lib/types";
import { useContainerStore } from "../containerStore";
import { useWorkspaceStore } from "../workspaceStore";

const made = {
	id: "new-ws",
	name: "app",
	rootFolder: "/home/dev/app",
	tabs: [],
} as unknown as WorkspaceWithTabs;

beforeEach(() => {
	order.length = 0;
	vi.mocked(containersApi.setEnabled).mockClear();
	vi.mocked(workspaces.delete).mockClear();
	vi.mocked(workspaces.create).mockResolvedValue(made);
	useContainerStore.setState({ byWorkspace: {} });
	useWorkspaceStore.setState({ workspaces: [], activeWorkspaceId: null });
});

describe("createWorkspace as a Container workspace (ABIO-16)", () => {
	it("turns the container on before the Workspace opens and its first pane spawns", async () => {
		await useWorkspaceStore
			.getState()
			.createWorkspace("app", "/home/dev/app", undefined, undefined, {
				container: true,
			});
		expect(containersApi.setEnabled).toHaveBeenCalledWith("new-ws", true);
		expect(order).toEqual(["setEnabled", "opened"]);
		// Known here at once, so its panes wait for the container.
		expect(useContainerStore.getState().byWorkspace["new-ws"]?.enabled).toBe(
			true,
		);
	});

	it("is not made, and never opened on the Host, when its container cannot be turned on", async () => {
		vi.mocked(containersApi.setEnabled).mockRejectedValueOnce(
			new Error("unknown command"),
		);
		await expect(
			useWorkspaceStore
				.getState()
				.createWorkspace("app", "/home/dev/app", undefined, undefined, {
					container: true,
				}),
		).rejects.toThrow(/could not be turned on/);
		expect(workspaces.delete).toHaveBeenCalledWith("new-ws");
		expect(order).not.toContain("opened");
		expect(useWorkspaceStore.getState().workspaces).toEqual([]);
	});

	it("leaves an ordinary Workspace alone", async () => {
		await useWorkspaceStore
			.getState()
			.createWorkspace("app", "/home/dev/app", undefined, undefined);
		expect(containersApi.setEnabled).not.toHaveBeenCalled();
	});
});

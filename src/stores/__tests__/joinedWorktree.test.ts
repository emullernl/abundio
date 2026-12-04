import { beforeEach, describe, expect, it, vi } from "vitest";

const add = vi.fn();
const remove = vi.fn((..._a: unknown[]) => Promise.resolve());
const create = vi.fn();
const del = vi.fn((..._a: unknown[]) => Promise.resolve());
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../../lib/ipc", () => ({
	containersApi: {
		inherit: vi.fn(() => Promise.resolve(false)),
		get: vi.fn(),
	},
	fileWindows: {
		close: vi.fn(() => Promise.resolve()),
		dirty: vi.fn(() => Promise.resolve([])),
		restore: vi.fn(() => Promise.resolve()),
	},
	listen: vi.fn(() => Promise.resolve(() => {})),
	workspaces: {
		create: (...a: unknown[]) => create(...a),
		delete: (...a: unknown[]) => del(...a),
	},
	worktrees: {
		add: (...a: unknown[]) => add(...a),
		remove: (...a: unknown[]) => remove(...a),
		removals: vi.fn(() => Promise.resolve([])),
	},
}));

import { containersApi } from "../../lib/ipc";
import type { WorkspaceWithTabs } from "../../lib/types";
import { EMPTY_REMOVALS } from "../../lib/worktreeRemoval";
import { useWorkspaceStore } from "../workspaceStore";
import { useWorktreeRemovalStore } from "../worktreeRemovalStore";

function workspace(
	id: string,
	rootFolder: string,
	joined?: { hostId: string },
): WorkspaceWithTabs {
	return {
		id,
		name: id,
		rootFolder,
		agentPresetsJson: "{}",
		fileTabsJson: "[]",
		baseBranch: null,
		lastBranch: null,
		position: 0,
		profileId: joined ? "remote-profile" : "local-profile",
		createdAt: 0,
		updatedAt: 0,
		worktreeSetupCommands: "",
		tabs: [],
		...(joined ? { joined } : {}),
	};
}

describe("a Joined profile's worktrees", () => {
	beforeEach(() => {
		add.mockReset();
		remove.mockClear();
		create.mockReset();
		useWorktreeRemovalStore.setState({ view: EMPTY_REMOVALS, failure: null });
		// The same folder here and on the Host: only the id tells them apart.
		useWorkspaceStore.setState({
			workspaces: [
				workspace("local", "/home/me/app"),
				workspace("remote", "/home/me/app", { hostId: "box" }),
			],
			activeWorkspaceId: "remote",
			switchingWorkspaceId: null,
		});
	});

	it("are made on the primary's Host, in its Profile", async () => {
		add.mockResolvedValue({ path: "/home/me/app.wt", branch: "b" });
		create.mockImplementation((_name: string, rootFolder: string) =>
			Promise.resolve(workspace("new", rootFolder)),
		);
		const ws = await useWorkspaceStore
			.getState()
			.createWorktreeWorkspace(
				"/home/me/app",
				"b",
				"/home/me/app.wt",
				"",
				undefined,
				{ primaryId: "remote", background: true },
			);
		expect(add).toHaveBeenCalledWith(
			"/home/me/app",
			"b",
			"/home/me/app.wt",
			"box",
		);
		expect(create).toHaveBeenCalledWith(
			"app.wt",
			"/home/me/app.wt",
			"remote-profile",
			"box",
		);
		expect(ws.joined).toEqual({ hostId: "box" });
	});

	it("stay this computer's without a joined primary", async () => {
		add.mockResolvedValue({ path: "/home/me/app.wt", branch: "b" });
		create.mockImplementation((_name: string, rootFolder: string) =>
			Promise.resolve(workspace("new", rootFolder)),
		);
		const ws = await useWorkspaceStore
			.getState()
			.createWorktreeWorkspace(
				"/home/me/app",
				"b",
				"/home/me/app.wt",
				"",
				undefined,
				{ background: true },
			);
		expect(add).toHaveBeenCalledWith(
			"/home/me/app",
			"b",
			"/home/me/app.wt",
			null,
		);
		expect(ws.joined).toBeUndefined();
	});

	it("are removed on their Host", async () => {
		useWorkspaceStore.setState({
			workspaces: [
				workspace("remote", "/home/me/app", { hostId: "box" }),
				workspace("wt", "/home/me/app.wt", { hostId: "box" }),
			],
			activeWorkspaceId: null,
			closeWorkspace: vi.fn().mockResolvedValue(undefined),
			deleteWorkspace: vi.fn().mockResolvedValue(undefined),
		});
		await useWorkspaceStore
			.getState()
			.removeWorktreeWorkspace("wt", "/home/me/app", "/home/me/app.wt");
		expect(remove).toHaveBeenCalledWith(
			"/home/me/app",
			"/home/me/app.wt",
			"wt",
			"box",
		);
	});
});

describe("a worktree an Agent in a container makes (ABIO-16)", () => {
	beforeEach(() => {
		add.mockReset();
		create.mockReset();
		del.mockClear();
		useWorkspaceStore.setState({
			workspaces: [workspace("local", "/home/me/app")],
			activeWorkspaceId: "local",
			switchingWorkspaceId: null,
		});
	});

	it("is refused, never opened, when the Host refuses its container", async () => {
		add.mockResolvedValue({ path: "/home/me/app.wt", branch: "b" });
		create.mockImplementation((_name: string, rootFolder: string) =>
			Promise.resolve(workspace("new", rootFolder)),
		);
		vi.mocked(containersApi.inherit).mockRejectedValueOnce(
			new Error("an Agent in a container cannot start there"),
		);
		await expect(
			useWorkspaceStore
				.getState()
				.createWorktreeWorkspace(
					"/home/me/app",
					"b",
					"/home/me/app.wt",
					"",
					undefined,
					{ background: true, inheritFrom: "local", madeBy: "boxed" },
				),
		).rejects.toThrow("cannot start there");
		expect(
			useWorkspaceStore.getState().workspaces.some((w) => w.id === "new"),
		).toBe(false);
		// Its record is deleted too, so no orphan shows as "Folder not found".
		expect(del).toHaveBeenCalledWith("new");
	});

	it("is refused for a user's worktree of a Container workspace too", async () => {
		add.mockResolvedValue({ path: "/home/me/app.wt", branch: "b" });
		create.mockImplementation((_name: string, rootFolder: string) =>
			Promise.resolve(workspace("new", rootFolder)),
		);
		vi.mocked(containersApi.inherit).mockRejectedValueOnce(
			new Error("no network"),
		);
		await expect(
			useWorkspaceStore
				.getState()
				.createWorktreeWorkspace(
					"/home/me/app",
					"b",
					"/home/me/app.wt",
					"",
					undefined,
					{ background: true, inheritFrom: "local" },
				),
		).rejects.toThrow("could not be made a container");
		expect(del).toHaveBeenCalledWith("new");
	});
});

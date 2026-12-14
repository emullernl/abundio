// @vitest-environment jsdom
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
		prepare: vi.fn(),
	},
	fileWindows: {
		close: vi.fn(() => Promise.resolve()),
		dirty: vi.fn(() => Promise.resolve([])),
		restore: vi.fn(() => Promise.resolve()),
	},
	listen: vi.fn(() => Promise.resolve(() => {})),
	tabs: { update: vi.fn(() => Promise.resolve()) },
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
import { useContainerStore } from "../containerStore";
import { usePtyActivityStore } from "../ptyActivityStore";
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

describe("worktrees and their container (ABIO-16 review)", () => {
	const info = (workspaceId: string, enabled: boolean, phase = "stopped") =>
		({
			workspaceId,
			enabled,
			phase,
			container: null,
			source: null,
			image: null,
			newerImage: false,
			message: null,
			copySkills: true,
			forwards: [],
			ports: [],
		}) as never;
	beforeEach(() => {
		add.mockReset();
		create.mockReset();
		del.mockClear();
		vi.mocked(containersApi.inherit).mockReset();
		vi.mocked(containersApi.inherit).mockResolvedValue(false);
		vi.mocked(containersApi.get).mockReset();
		vi.mocked(containersApi.prepare).mockReset();
		useWorkspaceStore.setState({
			workspaces: [
				workspace("main", "/home/me/app"),
				workspace("wt", "/home/me/app.wt"),
			],
			activeWorkspaceId: "main",
			switchingWorkspaceId: null,
		});
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set(["wt"]) });
	});

	it("keeps a user's worktree of an ordinary Workspace when the check fails", async () => {
		add.mockResolvedValue({ path: "/home/me/app.b", branch: "b" });
		create.mockImplementation((_name: string, rootFolder: string) =>
			Promise.resolve(workspace("new", rootFolder)),
		);
		vi.mocked(containersApi.inherit).mockRejectedValueOnce(new Error("locked"));
		vi.mocked(containersApi.get).mockResolvedValue(info("main", false));
		const ws = await useWorkspaceStore
			.getState()
			.createWorktreeWorkspace(
				"/home/me/app",
				"b",
				"/home/me/app.b",
				"",
				undefined,
				{ background: true, inheritFrom: "main" },
			);
		expect(ws.id).toBe("new");
		expect(del).not.toHaveBeenCalled();
	});

	it("refuses an Agent's task in an open Workspace that runs on the Host", async () => {
		vi.mocked(containersApi.get).mockImplementation(async (id: string) =>
			info(id, id === "boxed"),
		);
		await expect(
			useWorkspaceStore
				.getState()
				.addWorktreeWorkspace(
					{ path: "/home/me/app.wt", branch: "b" } as never,
					"",
					undefined,
					{ background: true, inheritFrom: "main", madeBy: "boxed" } as never,
				),
		).rejects.toThrow("runs on this computer");
		expect(containersApi.inherit).not.toHaveBeenCalled();
	});

	it("starts an open Container workspace's container for an Agent's task", async () => {
		vi.mocked(containersApi.get).mockImplementation(async (id: string) =>
			info(id, true),
		);
		vi.mocked(containersApi.inherit).mockResolvedValue(true);
		vi.mocked(containersApi.prepare).mockResolvedValue(
			info("wt", true, "preparing"),
		);
		useContainerStore.getState().apply(info("wt", true, "stopped"));
		await useWorkspaceStore
			.getState()
			.addWorktreeWorkspace(
				{ path: "/home/me/app.wt", branch: "b" } as never,
				"",
				undefined,
				{ background: true, inheritFrom: "main", madeBy: "boxed" } as never,
			);
		await vi.waitFor(() =>
			expect(containersApi.prepare).toHaveBeenCalledWith("wt"),
		);
	});

	it("makes a worktree found on disk its primary's container, or drops it", async () => {
		create.mockImplementation((_name: string, rootFolder: string) =>
			Promise.resolve(workspace("found", rootFolder)),
		);
		vi.mocked(containersApi.inherit).mockRejectedValueOnce(
			new Error("no Docker"),
		);
		vi.mocked(containersApi.get).mockResolvedValue(info("main", true));
		const ws = await useWorkspaceStore
			.getState()
			.addDiscoveredWorktree("app.c", "/home/me/app.c", "main");
		expect(containersApi.inherit).toHaveBeenCalledWith("found", "main", null);
		expect(ws).toBeNull();
		expect(del).toHaveBeenCalledWith("found");
		expect(
			useWorkspaceStore.getState().workspaces.some((w) => w.id === "found"),
		).toBe(false);
	});
});

describe("leaving an Agent's session behind (ABIO-16 review)", () => {
	it("forgets every pane's session in the Workspace's layouts", () => {
		const ws = workspace("w", "/home/me/app");
		const layout = {
			type: "terminal",
			id: "p",
			ptyId: "",
			agentId: "claude",
			agentSessionId: "s1",
		};
		ws.tabs = [
			{
				id: "t",
				workspaceId: "w",
				name: "t",
				layoutJson: JSON.stringify(layout),
				position: 0,
				createdAt: 0,
				updatedAt: 0,
			},
		];
		useWorkspaceStore.setState({ workspaces: [ws] });
		useWorkspaceStore.getState().forgetAgentSessions("w");
		const saved = useWorkspaceStore.getState().workspaces[0].tabs[0].layoutJson;
		expect(saved).not.toContain("agentSessionId");
		expect(saved).toContain("claude");
	});
});

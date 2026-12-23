// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
	add: vi.fn(),
	remove: vi.fn(),
	list: vi.fn(),
	create: vi.fn(),
	del: vi.fn(),
	update: vi.fn(),
	inherit: vi.fn(),
	schedulerStart: vi.fn(),
	schedulerStop: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../../lib/ipc", () => ({
	containersApi: {
		inherit: api.inherit,
		get: vi.fn(() => Promise.resolve({ enabled: true })),
		prepare: vi.fn(),
	},
	fileWindows: {
		close: vi.fn(() => Promise.resolve()),
		dirty: vi.fn(() => Promise.resolve([])),
		restore: vi.fn(() => Promise.resolve()),
	},
	git: {
		schedulerStart: api.schedulerStart,
		schedulerStop: api.schedulerStop,
	},
	listen: vi.fn(() => Promise.resolve(() => {})),
	tabs: { update: vi.fn(() => Promise.resolve()) },
	workspaces: {
		create: api.create,
		delete: api.del,
		update: api.update,
		setRestoreOpened: vi.fn(() => Promise.resolve()),
		setRestoreActive: vi.fn(() => Promise.resolve()),
	},
	worktrees: {
		add: api.add,
		remove: api.remove,
		list: api.list,
		removals: vi.fn(() => Promise.resolve([])),
	},
}));

import { joinedHostOfWorkspace } from "../../lib/hostRouting";
import type { WorkspaceWithTabs } from "../../lib/types";
import { fallbackProfileId } from "../profileStore";
import { usePtyActivityStore } from "../ptyActivityStore";
import { useWorkspaceGitStore } from "../workspaceGitStore";
import { useWorkspaceStore } from "../workspaceStore";

const MAIN = "/code/app";
const LINKED = "/code/app.worktrees/fix";
const OTHER = "/code/app.worktrees/other";

function workspace(
	id: string,
	rootFolder: string,
	over: Partial<WorkspaceWithTabs> = {},
): WorkspaceWithTabs {
	return {
		id,
		name: id,
		rootFolder,
		agentPresetsJson: "{}",
		fileTabsJson: "{}",
		baseBranch: null,
		lastBranch: null,
		position: 0,
		profileId: fallbackProfileId(),
		createdAt: 0,
		updatedAt: 0,
		worktreeSetupCommands: "",
		tabs: [],
		...over,
	};
}

const entry = (path: string, isPrimary = false) => ({
	path,
	branch: "b",
	isPrimary,
	exists: true,
});
const store = () => useWorkspaceStore.getState();
const baseOf = (rootFolder: string) =>
	store().workspaces.find((w) => w.rootFolder === rootFolder)?.baseBranch;
const fetchGit = vi.fn();

function show(...workspaces: WorkspaceWithTabs[]) {
	useWorkspaceStore.setState({
		workspaces,
		activeWorkspaceId: null,
		switchingWorkspaceId: null,
	});
}

const addWorktree = (primaryId = "main") =>
	store().createWorktreeWorkspace(MAIN, "b", LINKED, "", undefined, {
		primaryId,
		background: true,
	});

beforeEach(() => {
	for (const fn of Object.values(api)) fn.mockReset().mockResolvedValue(null);
	api.inherit.mockResolvedValue(false);
	api.add.mockResolvedValue(entry(LINKED));
	api.create.mockImplementation(
		async (_name: string, folder: string, profileId: string) =>
			workspace(`new:${folder}`, folder, { profileId }),
	);
	fetchGit.mockReset().mockResolvedValue(undefined);
	useWorkspaceGitStore.setState({ fetch: fetchGit, worktreeFacts: {} });
	usePtyActivityStore.setState({ openedWorkspaceIds: new Set() });
});

describe("a worktree made in Abundio", () => {
	it("copies the main Workspace's base branch, not the active linked one's", async () => {
		show(
			workspace("main", MAIN, { baseBranch: "develop" }),
			workspace("other", OTHER, { baseBranch: "release" }),
		);
		useWorkspaceStore.setState({ activeWorkspaceId: "other" });
		const made = await addWorktree();
		expect(api.update.mock.calls).toEqual([
			[`new:${LINKED}`, { baseBranch: "develop" }],
		]);
		expect(made.baseBranch).toBe("develop");
		expect(baseOf(LINKED)).toBe("develop");
		expect(fetchGit).toHaveBeenCalledWith(made.id, LINKED, "develop");
	});

	it.each([null, ""])("stays on Auto-detect with it (%j)", async (base) => {
		show(workspace("main", MAIN, { baseBranch: base }));
		await addWorktree();
		expect(api.update).not.toHaveBeenCalled();
		expect(baseOf(LINKED)).toBeNull();
		expect(fetchGit).toHaveBeenCalledWith(`new:${LINKED}`, LINKED, null);
	});

	it("is kept, on Auto-detect, when the base branch cannot be saved", async () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		show(workspace("main", MAIN, { baseBranch: "develop" }));
		api.update.mockRejectedValue(new Error("busy"));
		await addWorktree();
		expect(baseOf(LINKED)).toBeNull();
		expect(warn).toHaveBeenCalled();
		expect(api.remove).not.toHaveBeenCalled();
		expect(api.del).not.toHaveBeenCalled();
		expect(
			usePtyActivityStore.getState().openedWorkspaceIds.has(`new:${LINKED}`),
		).toBe(true);
		warn.mockRestore();
	});

	it("is not updated when its container fails and it is taken back", async () => {
		show(workspace("main", MAIN, { baseBranch: "develop" }));
		api.inherit.mockRejectedValue(new Error("no docker"));
		await expect(addWorktree()).rejects.toThrow("container");
		expect(api.update).not.toHaveBeenCalled();
	});

	it("keeps its own when the main one changes later", async () => {
		show(workspace("main", MAIN, { baseBranch: "develop" }));
		await addWorktree();
		store().setWorkspaceBaseBranch("main", "release");
		expect(baseOf(LINKED)).toBe("develop");
	});

	it("of a Joined profile is saved on its Host", async () => {
		show(
			workspace("local", MAIN, { baseBranch: "here" }),
			workspace("main", MAIN, {
				baseBranch: "develop",
				profileId: "remote-profile",
				joined: { hostId: "box" },
			}),
		);
		let routedTo: string | null | undefined;
		api.update.mockImplementation(async (id: string) => {
			routedTo = joinedHostOfWorkspace(id);
		});
		const made = await addWorktree();
		expect(routedTo).toBe("box");
		expect(made.baseBranch).toBe("develop");
	});
});

describe("a worktree the watcher added first", () => {
	it("gets the base branch, before it opens", async () => {
		show(
			workspace("main", MAIN, { baseBranch: "develop" }),
			workspace("raced", LINKED),
		);
		const got = await addWorktree();
		expect(api.create).not.toHaveBeenCalled();
		expect(api.update).toHaveBeenCalledWith("raced", {
			baseBranch: "develop",
		});
		expect(got.baseBranch).toBe("develop");
		expect(baseOf(LINKED)).toBe("develop");
		expect(fetchGit).toHaveBeenCalledWith("raced", LINKED, "develop");
		expect(api.schedulerStart).not.toHaveBeenCalled();
	});

	it("is used, not made again, while it is still being added", async () => {
		show(workspace("main", MAIN, { baseBranch: "develop" }));
		let saved: () => void = () => {};
		api.update.mockReturnValueOnce(
			new Promise<void>((done) => {
				saved = done;
			}),
		);
		const discovered = store().addDiscoveredWorktree("fix", LINKED, "main");
		await vi.waitFor(() => expect(api.update).toHaveBeenCalled());
		const made = addWorktree();
		await vi.waitFor(() => expect(api.add).toHaveBeenCalled());
		saved();
		await discovered;
		expect((await made).baseBranch).toBe("develop");
		expect(api.create).toHaveBeenCalledTimes(1);
		expect(api.remove).not.toHaveBeenCalled();
		expect(store().workspaces).toHaveLength(2);
	});

	it("is in the list once when a reload brought it first", async () => {
		show(workspace("main", MAIN, { baseBranch: "develop" }));
		api.update.mockImplementation(async (id: string) => {
			useWorkspaceStore.setState({
				workspaces: [...store().workspaces, workspace(id, LINKED)],
			});
		});
		await store().addDiscoveredWorktree("fix", LINKED, "main");
		expect(store().workspaces.map((w) => w.id)).toEqual([
			"main",
			`new:${LINKED}`,
		]);
		expect(baseOf(LINKED)).toBe("develop");
	});

	it("keeps a base branch of its own", async () => {
		show(
			workspace("main", MAIN, { baseBranch: "develop" }),
			workspace("raced", LINKED, { baseBranch: "release" }),
		);
		await addWorktree();
		expect(api.update).not.toHaveBeenCalled();
		expect(baseOf(LINKED)).toBe("release");
	});

	it("restarts its git scheduler when it is open already", async () => {
		show(
			workspace("main", MAIN, { baseBranch: "develop" }),
			workspace("raced", LINKED),
		);
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set(["raced"]) });
		await addWorktree();
		expect(api.schedulerStop).toHaveBeenCalledWith("raced");
		expect(api.schedulerStart).toHaveBeenCalledWith("raced", LINKED, "develop");
		expect(api.schedulerStop.mock.invocationCallOrder[0]).toBeLessThan(
			api.schedulerStart.mock.invocationCallOrder[0],
		);
	});
});

describe("a discovered worktree", () => {
	it("copies the base branch of the Workspace it is attached to", async () => {
		show(workspace("main", MAIN, { baseBranch: "develop" }));
		await store().addDiscoveredWorktree("fix", LINKED, "main");
		expect(baseOf(LINKED)).toBe("develop");
		expect(fetchGit).toHaveBeenCalledWith(`new:${LINKED}`, LINKED, "develop");
	});

	it("copies none when told there is no main Workspace", async () => {
		show(workspace("other", OTHER, { baseBranch: "release" }));
		await store().addDiscoveredWorktree("fix", LINKED, "other", null);
		expect(api.inherit).toHaveBeenCalled();
		expect(api.update).not.toHaveBeenCalled();
		expect(baseOf(LINKED)).toBeNull();
	});
});

describe("a worktree added with New Workspace", () => {
	beforeEach(() => {
		api.list.mockResolvedValue([
			entry(MAIN, true),
			entry(LINKED),
			entry(OTHER),
		]);
	});
	const addFolder = () => store().createWorkspace("fix", LINKED);

	it("copies the main Workspace's base branch, and so do its siblings", async () => {
		show(workspace("main", MAIN, { baseBranch: "develop" }));
		const made = await addFolder();
		expect(made.baseBranch).toBe("develop");
		expect(baseOf(LINKED)).toBe("develop");
		expect(baseOf(OTHER)).toBe("develop");
		expect(fetchGit).toHaveBeenCalledWith(made.id, LINKED, "develop");
	});

	it("finds the main Workspace by its git root when its folder is spelled otherwise", async () => {
		show(workspace("main", "/link/app", { baseBranch: "develop" }));
		useWorkspaceGitStore.setState({
			worktreeFacts: {
				main: {
					worktreeGroupKey: `${MAIN}/.git`,
					isMainWorktree: true,
					worktreeRoot: MAIN,
				},
			},
		});
		await addFolder();
		expect(baseOf(LINKED)).toBe("develop");
	});

	it("stays on Auto-detect without a main Workspace of this Profile", async () => {
		show(
			workspace("elsewhere", MAIN, {
				baseBranch: "develop",
				profileId: "remote-profile",
				joined: { hostId: "box" },
			}),
		);
		await addFolder();
		expect(api.update).not.toHaveBeenCalled();
		expect(baseOf(LINKED)).toBeNull();
		expect(baseOf(OTHER)).toBeNull();
	});
});

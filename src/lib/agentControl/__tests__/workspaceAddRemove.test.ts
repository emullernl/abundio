// @vitest-environment jsdom
// `abundio workspace add` / `workspace remove` in the Window (ADR-0079).
// Rust has checked the folder, found the set and refused the caller's own
// Workspace before these run; what is tested here is what the Window does
// with the call: the Workspace list, the Active workspace and the reply.

import { beforeEach, describe, expect, it, vi } from "vitest";

const dirtyFileWindows = vi.fn(
	async (_ids: string[]): Promise<{ filePath: string; label: string }[]> => [],
);
const joinProfile = vi.fn(async (..._a: unknown[]) => {
	throw new Error(
		"Invalid operation: this Workspace's folder is missing or its path cannot be mounted in a container",
	);
});
const createWorkspace = vi.fn();
const deleteWorkspace = vi.fn(async (_id: string) => {});
const listWorktrees = vi.fn(async (_folder: string): Promise<unknown[]> => []);
const removeWorktree = vi.fn(async (..._a: unknown[]) => {});
vi.mock("../../ipc", () => ({
	agentControl: {
		paneNumbers: async (_ws: string, ids: string[]) =>
			ids.map((id, i) => [id, i + 1]),
		handleCheck: async () => ({ ok: true }),
		handleDefault: async () => "Agent Two",
		paneClosed: async () => {},
	},
	fileWindows: {
		dirty: (ids: string[]) => dirtyFileWindows(ids),
		close: async () => {},
	},
	workspaces: {
		setRestoreOpened: async () => {},
		create: (...a: unknown[]) => createWorkspace(...a),
		delete: (id: string) => deleteWorkspace(id),
	},
	worktrees: {
		list: (f: string) => listWorktrees(f),
		remove: (...a: unknown[]) => removeWorktree(...a),
		removals: async () => [],
	},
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
		joinProfile: (...a: unknown[]) => joinProfile(...a),
		inherit: async () => false,
		get: async () => ({ enabled: false }),
		stop: async () => {},
	},
	tabs: { update: async () => {} },
	pty: { write: async () => {} },
	agentHooks: { ensure: async () => {} },
	shells: { default: async () => "/bin/zsh" },
}));
vi.mock("../../terminalManager", () => ({
	getTerminal: () => undefined,
	startPtyUnlessShown: () => () => {},
	teardownTerminal: () => {},
	destroyTerminal: () => {},
	detachTerminal: () => {},
}));
vi.mock("../../paneLocation", () => ({ revealPane: () => {} }));

import { useExplorerStore } from "../../../stores/explorerStore";
import type { PtyActivityEntry } from "../../../stores/ptyActivityStore";
import { usePtyActivityStore } from "../../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import {
	isRemovingWorkspace,
	useWorktreeRemovalStore,
} from "../../../stores/worktreeRemovalStore";
import type { PaneNode, WorkspaceWithTabs } from "../../types";
import { EMPTY_REMOVALS, startPending } from "../../worktreeRemoval";
import { addError, runRequest } from "../handleControlRequest";

const caller = { ptyId: "pty-a", paneId: "a", workspaceId: "home" };
const outside = {
	ptyId: "outside:c:p",
	paneId: "outside:c:p",
	workspaceId: "home",
	label: "Agent One@laptop",
};
const home = { workspaceId: "home", open: false };

function ws(id: string, layout: PaneNode, folder = `/src/${id}`) {
	return {
		id,
		name: id,
		rootFolder: folder,
		profileId: "p1",
		tabs: [
			{
				id: `t-${id}`,
				workspaceId: id,
				name: "Main",
				layoutJson: JSON.stringify(layout),
				position: 0,
				createdAt: 0,
				updatedAt: 0,
			},
		],
	} as unknown as WorkspaceWithTabs;
}

const term = (id: string, more: Partial<PaneNode> = {}) =>
	({ type: "terminal", id, ptyId: `pty-${id}`, ...more }) as PaneNode;

function setActivity(ptyId: string, e: Partial<PtyActivityEntry>) {
	usePtyActivityStore.setState((s) => ({
		activities: {
			...s.activities,
			[ptyId]: {
				state: "ready",
				detectionMode: "agent",
				lastOutputAt: null,
				hasEverReceivedOutput: true,
				hookDriven: true,
				shellCommandRunning: false,
				...e,
			} as PtyActivityEntry,
		},
	}));
}

const ids = () => useWorkspaceStore.getState().workspaces.map((w) => w.id);

beforeEach(() => {
	dirtyFileWindows.mockReset();
	dirtyFileWindows.mockResolvedValue([]);
	deleteWorkspace.mockClear();
	removeWorktree.mockReset();
	removeWorktree.mockResolvedValue(undefined);
	useWorktreeRemovalStore.setState({ view: EMPTY_REMOVALS, failure: null });
	listWorktrees.mockReset();
	listWorktrees.mockResolvedValue([]);
	createWorkspace.mockReset();
	createWorkspace.mockImplementation(
		async (name: string, folder: string) =>
			({
				id: `new-${name}`,
				name,
				rootFolder: folder,
				profileId: "p1",
				tabs: [],
			}) as unknown as WorkspaceWithTabs,
	);
	useWorkspaceStore.setState({
		workspaces: [
			ws("home", term("a", { agentId: "claude" } as Partial<PaneNode>)),
			ws(
				"main",
				term("r", {
					agentId: "codex",
					agentHandle: "Reviewer",
				} as Partial<PaneNode>),
			),
			ws("wt", term("sh")),
			ws("idle", term("i", { ptyId: "" } as Partial<PaneNode>)),
		],
		ptyStatuses: {},
		activeWorkspaceId: "home",
		focusedPaneId: "a",
		missingFolderIds: new Set(),
	});
	usePtyActivityStore.setState({
		openedWorkspaceIds: new Set(["home", "main", "wt"]),
		activities: {},
		panePtyMap: {},
	});
	setActivity("pty-a", {});
	setActivity("pty-r", {});
	setActivity("pty-sh", { detectionMode: "shell", state: "idle" });
	useExplorerStore.setState({ filePanes: {} });
});

describe("workspace add", () => {
	const add = (folder: string, name: string | null = null) =>
		({
			op: "workspace.add",
			folder,
			name,
			otherProfiles: [] as string[],
		}) as const;

	it("adds and opens the Workspace in the background, keeping the user where they are", async () => {
		const r = await runRequest(caller, add("/src/docs"), undefined, home);
		expect(r).toEqual({ workspace: "docs", folder: "/src/docs" });
		const s = useWorkspaceStore.getState();
		expect(s.workspaces.some((w) => w.id === "new-docs")).toBe(true);
		expect(s.activeWorkspaceId).toBe("home");
		expect(s.focusedPaneId).toBe("a");
		expect(
			usePtyActivityStore.getState().openedWorkspaceIds.has("new-docs"),
		).toBe(true);
	});

	it("uses the given name, and says which other Profiles share the folder", async () => {
		const r = await runRequest(
			caller,
			{ ...add("/src/docs", "Docs"), otherProfiles: ["Work"] },
			undefined,
			home,
		);
		expect(r).toEqual({
			workspace: "Docs",
			folder: "/src/docs",
			otherProfiles: ["Work"],
		});
	});

	it("snaps to the worktree's top folder, names it from there and lists the others", async () => {
		listWorktrees.mockResolvedValue([
			{ path: "/r/app", branch: "main", isPrimary: true, exists: true },
			{ path: "/r/app-fix", branch: "fix", isPrimary: false, exists: true },
		]);
		const r = await runRequest(caller, add("/r/app/src"), undefined, home);
		expect(r).toEqual({
			workspace: "app",
			folder: "/r/app",
			worktrees: ["app-fix"],
		});
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("home");
	});

	it("refuses a folder name taken after the snap, before anything is made", async () => {
		listWorktrees.mockResolvedValue([
			{ path: "/r/Home", branch: "main", isPrimary: true, exists: true },
			{ path: "/r/other", branch: "x", isPrimary: false, exists: true },
		]);
		await expect(
			runRequest(caller, add("/r/Home/src"), undefined, home),
		).rejects.toMatchObject({ code: "name_taken" });
		expect(createWorkspace).not.toHaveBeenCalled();
	});

	it("checks a folder's name only against the caller's own Profile", async () => {
		useWorkspaceStore.setState((st) => ({
			workspaces: [
				...st.workspaces,
				{
					...ws("joined-docs", term("j")),
					name: "docs",
					profileId: "remote-p",
					joined: { hostId: "h1" },
				} as unknown as WorkspaceWithTabs,
			],
		}));
		await expect(
			runRequest(caller, add("/src/docs"), undefined, home),
		).resolves.toMatchObject({ workspace: "docs" });
	});

	it("passes a refusal from the Host on to the Agent", async () => {
		createWorkspace.mockRejectedValueOnce(
			new Error(
				"Invalid operation: E_FOLDER_TAKEN:ws-9: api already uses this folder",
			),
		);
		await expect(
			runRequest(caller, add("/src/api"), undefined, home),
		).rejects.toMatchObject({
			code: "folder_taken",
			message: expect.stringContaining("api already uses this folder"),
		});
		expect(ids()).toEqual(["home", "main", "wt", "idle"]);
		expect(
			addError(new Error("Invalid operation: E_FOLDER_TAKEN:x: y already")),
		).toMatchObject({ code: "folder_taken" });
	});

	it("keeps a folder the Profile container refuses on the host, and says why (ADR-0086)", async () => {
		const { profileContainersApi } = await import("../../ipc");
		vi.mocked(profileContainersApi.get).mockResolvedValueOnce({
			profileId: "p",
			profileName: "Default",
			enabled: true,
			members: [],
			phase: null,
			dockerContext: null,
		});
		const r = await runRequest(caller, add("/src/docs"), undefined, home);
		expect(joinProfile).toHaveBeenCalledWith("new-docs", false);
		expect(r).toEqual({
			workspace: "docs",
			folder: "/src/docs",
			note: expect.stringContaining(
				"it runs on the host, not in the Profile container: ",
			),
		});
		expect(
			useWorkspaceStore.getState().workspaces.some((w) => w.id === "new-docs"),
		).toBe(true);
	});

	it("reads the Host's refusals by their codes", () => {
		expect(addError(new Error("Folder not found: /x")).code).toBe(
			"folder_missing",
		);
		expect(
			addError(new Error("This is the Orchestrator's folder; choose another"))
				.code,
		).toBe("orchestrator_folder");
		expect(addError(new Error("boom")).code).toBe("internal");
	});
});

describe("workspace remove", () => {
	const remove = (
		wsIds: string[],
		force = false,
		containerIds: string[] = [],
	) =>
		({
			op: "workspace.remove",
			name: wsIds[0],
			force,
			ids: wsIds,
			containerIds,
		}) as const;

	it("removes a quiet Workspace, never touching the Active workspace", async () => {
		setActivity("pty-r", { state: "ready" });
		const r = await runRequest(caller, remove(["main"]));
		expect(r).toEqual({ removed: ["main"] });
		expect(ids()).toEqual(["home", "wt", "idle"]);
		expect(deleteWorkspace).toHaveBeenCalledWith("main");
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("home");
	});

	it("moves the user to another Opened workspace when it removes the Active one", async () => {
		useWorkspaceStore.setState({ activeWorkspaceId: "wt" });
		setActivity("pty-sh", { detectionMode: "shell", state: "idle" });
		await runRequest(caller, remove(["wt"]));
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("home");
	});

	it("removes a main folder together with its worktree Workspaces", async () => {
		const r = await runRequest(caller, remove(["main", "wt"]));
		expect(r).toEqual({ removed: ["main", "wt"] });
		expect(ids()).toEqual(["home", "idle"]);
	});

	it("removes a Workspace that is not Opened without opening it", async () => {
		const r = await runRequest(caller, remove(["idle"]));
		expect(r).toEqual({ removed: ["idle"] });
		expect(usePtyActivityStore.getState().openedWorkspaceIds.has("idle")).toBe(
			false,
		);
	});

	it("removes a Workspace whose folder is missing", async () => {
		useWorkspaceStore.setState({ missingFolderIds: new Set(["idle"]) });
		await expect(runRequest(caller, remove(["idle"]))).resolves.toEqual({
			removed: ["idle"],
		});
	});

	it("refuses busy work anywhere in the set unless forced", async () => {
		setActivity("pty-sh", {
			detectionMode: "shell",
			shellCommandRunning: true,
		});
		await expect(
			runRequest(caller, remove(["main", "wt"])),
		).rejects.toMatchObject({
			code: "busy",
			message: expect.stringContaining("wt: p1"),
		});
		expect(ids()).toEqual(["home", "main", "wt", "idle"]);
		await expect(
			runRequest(caller, remove(["main", "wt"], true)),
		).resolves.toEqual({ removed: ["main", "wt"] });
	});

	it("refuses unsaved edits even with --force", async () => {
		dirtyFileWindows.mockResolvedValue([
			{ filePath: "/src/wt/notes.md", label: "md-1" },
		]);
		await expect(
			runRequest(caller, remove(["main", "wt"], true)),
		).rejects.toMatchObject({
			code: "unsaved",
			message: expect.stringContaining("wt: notes.md"),
		});
		expect(dirtyFileWindows).toHaveBeenCalledWith(["main", "wt"]);
		expect(deleteWorkspace).not.toHaveBeenCalled();
	});

	it("never removes the caller's own Workspace", async () => {
		await expect(
			runRequest(caller, remove(["main", "home"], true)),
		).rejects.toMatchObject({ code: "own_workspace" });
		expect(deleteWorkspace).not.toHaveBeenCalled();
	});

	it("lets an outside caller remove the Workspace that stands in for its own", async () => {
		setActivity("pty-a", { state: "ready" });
		await expect(runRequest(outside, remove(["home"]))).resolves.toEqual({
			removed: ["home"],
		});
	});

	it("says which removed Workspaces took their container along", async () => {
		const r = await runRequest(caller, remove(["idle"], false, ["idle"]));
		expect(r).toEqual({ removed: ["idle"], containersRemoved: ["idle"] });
	});
});

describe("worktree remove", () => {
	const remove = (workspaceId = "wt", force = false) =>
		({
			op: "worktree.remove",
			name: workspaceId,
			force,
			workspaceId,
			primaryCwd: "/src/main",
			folder: `/src/${workspaceId}`,
			branch: "feature",
		}) as const;

	it("deletes the worktree and names the branch that stays", async () => {
		await expect(runRequest(caller, remove())).resolves.toEqual({
			workspace: "wt",
			folder: "/src/wt",
			branch: "feature",
		});
		expect(removeWorktree).toHaveBeenCalledWith(
			"/src/main",
			"/src/wt",
			"wt",
			null,
		);
		expect(ids()).toEqual(["home", "main", "idle"]);
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("home");
	});

	it("shows it as removing, and answers only when it has ended", async () => {
		let end = () => {};
		removeWorktree.mockReturnValue(
			new Promise<void>((r) => {
				end = r;
			}),
		);
		const answered = vi.fn();
		const call = runRequest(caller, remove()).then(answered);
		await vi.waitFor(() => expect(isRemovingWorkspace("wt")).toBe(true));
		expect(answered).not.toHaveBeenCalled();
		end();
		await call;
		expect(answered).toHaveBeenCalled();
	});

	it("refuses busy work unless forced", async () => {
		setActivity("pty-sh", {
			detectionMode: "shell",
			shellCommandRunning: true,
		});
		await expect(runRequest(caller, remove())).rejects.toMatchObject({
			code: "busy",
		});
		expect(removeWorktree).not.toHaveBeenCalled();
		await runRequest(caller, remove("wt", true));
		expect(removeWorktree).toHaveBeenCalled();
	});

	it("refuses unsaved edits, its own and one already being removed, forced or not", async () => {
		const refused = async (id: string, code: string) => {
			for (const force of [false, true]) {
				await expect(
					runRequest(caller, remove(id, force)),
				).rejects.toMatchObject({ code });
			}
		};
		await refused("home", "own_workspace");
		dirtyFileWindows.mockResolvedValue([
			{ filePath: "/src/wt/notes.md", label: "md-1" },
		]);
		await refused("wt", "unsaved");
		dirtyFileWindows.mockResolvedValue([]);
		useWorktreeRemovalStore.setState({
			view: startPending(EMPTY_REMOVALS, "wt"),
		});
		await refused("wt", "workspace_removing");
		expect(removeWorktree).not.toHaveBeenCalled();
	});

	it("tells only the caller of a failure, and leaves the Workspace", async () => {
		removeWorktree.mockRejectedValue("could not delete /src/wt: in use");
		await expect(runRequest(caller, remove())).rejects.toMatchObject({
			code: "remove_failed",
			message: expect.stringContaining("workspace close"),
		});
		expect(ids()).toContain("wt");
		expect(isRemovingWorkspace("wt")).toBe(false);
		expect(useWorktreeRemovalStore.getState().failure).toBeNull();
	});

	it("does not call a lost connection a failure", async () => {
		removeWorktree.mockRejectedValue("the connection to the Host was lost");
		await expect(runRequest(caller, remove())).rejects.toMatchObject({
			code: "connection_lost",
			message: expect.stringContaining("workspace list"),
		});
		expect(ids()).toContain("wt");
	});
});

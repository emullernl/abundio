// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const workspace = (id: string, ptyId = "") => ({
	id,
	name: id,
	rootFolder: `/home/dev/${id}`,
	agentPresetsJson: "{}",
	fileTabsJson: "{}",
	baseBranch: null,
	lastBranch: null,
	position: 0,
	profileId: "remote-p",
	createdAt: 0,
	updatedAt: 0,
	worktreeSetupCommands: "",
	tabs: [
		{
			id: `t-${id}`,
			workspaceId: id,
			name: "Tab",
			layoutJson: JSON.stringify({ type: "terminal", id: `p-${id}`, ptyId }),
			position: 0,
			createdAt: 0,
			updatedAt: 0,
		},
	],
});

vi.mock("../../lib/ipc", () => ({
	joinedApi: {
		list: vi.fn(),
		add: vi.fn(() => Promise.resolve()),
		remove: vi.fn(() => Promise.resolve()),
		seen: vi.fn(() => Promise.resolve()),
		join: vi.fn(() => Promise.resolve()),
		callOn: vi.fn(),
	},
	hostsApi: {
		list: vi.fn(() => Promise.resolve([{ id: "box", name: "Build box" }])),
	},
	listenToThisWindow: vi.fn(() => Promise.resolve(() => {})),
	metrics: { onAppMetrics: vi.fn(() => Promise.resolve(() => {})) },
	// The Host's Agent list follows its settings changes (hostAgentsStore).
	listen: vi.fn(() => Promise.resolve(() => {})),
	fileWindows: { close: vi.fn(() => Promise.resolve()) },
	workspaces: {
		list: vi.fn(() => Promise.resolve([])),
		setRestoreOpened: vi.fn(() => Promise.resolve()),
	},
	tabs: {},
	pty: {
		kill: vi.fn(() => Promise.resolve()),
		deleteLog: vi.fn(() => Promise.resolve()),
	},
}));

import { joinedHostOfWorkspace, resetRouting } from "../../lib/hostRouting";
import { joinedApi } from "../../lib/ipc";
import { LOCAL_MACHINE } from "../../lib/machineLoad";
import { needsSignIn, useJoinedStore } from "../joinedStore";
import { useMachineLoadStore } from "../machineLoadStore";
import { usePtyActivityStore } from "../ptyActivityStore";
import { useSettingsStore } from "../settingsStore";
import { useWorkspaceStore } from "../workspaceStore";

const joinedIds = () =>
	useWorkspaceStore
		.getState()
		.workspaces.filter((w) => w.joined?.hostId === "box")
		.map((w) => w.id);

describe("joinedStore (phase 10)", () => {
	beforeEach(() => {
		vi.clearAllMocks();
		resetRouting();
		useWorkspaceStore.setState({ workspaces: [], activeWorkspaceId: null });
		useJoinedStore.setState({ entries: [], links: {} });
		useSettingsStore.setState({ reopenWorkspacesOnOpen: true });
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set() });
	});

	it("shows the rows the Host last listed, then its own, reattaching to live panes", async () => {
		vi.mocked(joinedApi.list).mockResolvedValue([
			{
				hostId: "box",
				remoteProfileId: "remote-p",
				remoteProfileName: "Build",
				workspacesJson: JSON.stringify([
					workspace("old", "gone-pty"),
					workspace("app", "live-pty"),
				]),
				lastSeenMs: 1,
			},
		]);
		let answer!: (v: unknown) => void;
		vi.mocked(joinedApi.callOn).mockImplementation(((
			_h: string,
			command: string,
		) =>
			command === "workspace_list"
				? new Promise((r) => {
						answer = r as (v: unknown) => void;
					})
				: command === "workspace_restore_set"
					? Promise.resolve({ opened: ["app", "not-here"], active: "app" })
					: Promise.resolve(["live-pty"])) as typeof joinedApi.callOn);
		await useJoinedStore.getState().loadJoined();
		// Cached, while the Host has not answered: no PTY id kept.
		expect(joinedIds()).toEqual(["old", "app"]);
		const cached = useWorkspaceStore.getState().workspaces[0];
		expect(JSON.parse(cached.tabs[0].layoutJson).ptyId).toBe("");
		expect(useJoinedStore.getState().links.box).toEqual({
			state: "connecting",
		});
		answer([workspace("app", "live-pty")]);
		await vi.waitFor(() =>
			expect(useJoinedStore.getState().links.box).toEqual({ state: "online" }),
		);
		expect(joinedIds()).toEqual(["app"]);
		const live = useWorkspaceStore.getState().workspaces[0];
		expect(JSON.parse(live.tabs[0].layoutJson).ptyId).toBe("live-pty");
		expect(joinedHostOfWorkspace("app")).toBe("box");
		expect(joinedApi.seen).toHaveBeenCalled();
		// Worktrees removed there meanwhile, on every (re)connect.
		expect(joinedApi.callOn).toHaveBeenCalledWith(
			"box",
			"worktrees_drop_removed",
			{ profileId: "remote-p" },
		);
		// Its Profile's Opened workspace reopens here (ADR-0052); the Active
		// one stays the local Profile's.
		await vi.waitFor(() =>
			expect(usePtyActivityStore.getState().openedWorkspaceIds.has("app")).toBe(
				true,
			),
		);
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBeNull();
	});

	it("says Sign in needed when ssh wants the user, and Leave removes the section", async () => {
		vi.mocked(joinedApi.list).mockResolvedValue([
			{
				hostId: "box",
				remoteProfileId: "remote-p",
				remoteProfileName: "Build",
				workspacesJson: JSON.stringify([workspace("old")]),
				lastSeenMs: null,
			},
		]);
		vi.mocked(joinedApi.join).mockRejectedValue(
			"dev@box: Permission denied (publickey,password).",
		);
		await useJoinedStore.getState().loadJoined();
		await vi.waitFor(() =>
			expect(useJoinedStore.getState().links.box).toMatchObject({
				state: "offline",
				signIn: true,
			}),
		);
		const load = { cpuPercent: 10, memoryUsedBytes: 1, memoryTotalBytes: 2 };
		useMachineLoadStore.setState({
			samples: {
				[LOCAL_MACHINE]: { metrics: load, at: 1 },
				box: { metrics: load, at: 1 },
			},
		});
		await useJoinedStore.getState().leave("box");
		expect(joinedApi.remove).toHaveBeenCalledWith(expect.any(String), "box");
		expect(joinedIds()).toEqual([]);
		expect(useJoinedStore.getState().entries).toEqual([]);
		expect(joinedHostOfWorkspace("old")).toBeNull();
		// Its machine load goes with it; this computer's stays.
		expect(Object.keys(useMachineLoadStore.getState().samples)).toEqual([
			LOCAL_MACHINE,
		]);
	});

	it("knows which failures need the user", () => {
		expect(needsSignIn("Host key verification failed.")).toBe(true);
		expect(
			needsSignIn("ssh: connect to host box port 22: Operation timed out"),
		).toBe(false);
	});
});

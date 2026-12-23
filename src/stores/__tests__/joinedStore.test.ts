// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

type Node = Record<string, unknown>;
const workspace = (id: string, ptyId = "", node: Node = {}) => ({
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
			layoutJson: JSON.stringify({
				type: "terminal",
				id: `p-${id}`,
				ptyId,
				...node,
			}),
			position: 0,
			createdAt: 0,
			updatedAt: 0,
		},
	],
});

/** The Window's event handlers, by event: registered once per module. */
const handlers = vi.hoisted(
	() => new Map<string, (e: { payload: unknown }) => void>(),
);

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
	listenToThisWindow: vi.fn(
		(event: string, handler: (e: { payload: unknown }) => void) => {
			handlers.set(event, handler);
			return Promise.resolve(() => {});
		},
	),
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
import { joinedApi, workspaces as workspacesApi } from "../../lib/ipc";
import { clearKept, noteKept } from "../../lib/keptWorkspaces";
import { LOCAL_MACHINE } from "../../lib/machineLoad";
import {
	hasPendingAgent,
	takePendingAgent,
} from "../../lib/pendingAgentRegistry";
import { STAND_IN_REREAD_MS, useHostAgentsStore } from "../hostAgentsStore";
import { needsSignIn, refreshesOnChange, useJoinedStore } from "../joinedStore";
import { useMachineLoadStore } from "../machineLoadStore";
import { usePtyActivityStore } from "../ptyActivityStore";
import { useSettingsStore } from "../settingsStore";
import {
	tellJoinedWorkspacesChanged,
	useWorkspaceStore,
} from "../workspaceStore";

/** The Host's settings: its own custom Agent "mine", started its way. */
const hostSettings = {
	agentSwitches: { claude: true },
	customAgents: [
		{
			id: "mine",
			name: "Mine",
			command: "host-agent",
			builtin: false,
			enabled: true,
		},
	],
	agentHooksEnabled: true,
	agentSkillEnabled: true,
	shellPath: null,
	scrollback: null,
};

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
		useHostAgentsStore.setState({ byHost: {}, settings: {}, fallback: {} });
		for (const p of ["p-app", "p-old", "p-plain", "p-gone", "p-live"]) {
			takePendingAgent(p);
		}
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
					: command === "host_settings_get"
						? Promise.resolve(hostSettings)
						: Promise.resolve(["live-pty"])) as typeof joinedApi.callOn);
		await useJoinedStore.getState().loadJoined();
		await vi.waitFor(() => expect(answer).toBeDefined());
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

	/** A Joined profile whose Host's server restarted: its panes' PTYs are
	 *  gone, and each remembered Agent comes back from the Host's list
	 *  (ABUNDIO-53), whatever this computer's list says. */
	const restartedHost = (
		answerSettings: () => Promise<unknown>,
		rows: { workspacesJson: string }[] = [],
	) => {
		vi.mocked(joinedApi.join).mockResolvedValue(undefined as never);
		vi.mocked(joinedApi.list).mockResolvedValue([
			{
				hostId: "box",
				remoteProfileId: "remote-p",
				remoteProfileName: "Build",
				workspacesJson: rows[0]?.workspacesJson ?? "[]",
				lastSeenMs: 1,
			},
		]);
		const list = [
			workspace("app", "dead-pty", { agentId: "mine" }),
			workspace("old", "dead-pty-2", {
				agentId: "claude",
				agentSessionId: "sess-9",
			}),
			workspace("plain", "dead-pty-3"),
			workspace("gone", "dead-pty-4", { agentId: "not-there" }),
			workspace("live", "live-pty", { agentId: "claude" }),
		];
		vi.mocked(joinedApi.callOn).mockImplementation(((
			_h: string,
			command: string,
		) =>
			command === "workspace_list"
				? Promise.resolve(list)
				: command === "host_settings_get"
					? answerSettings()
					: command === "pty_alive"
						? Promise.resolve(["live-pty"])
						: Promise.resolve(null)) as typeof joinedApi.callOn);
	};

	it("relaunches a restarted Host's Agents from its own list on app start", async () => {
		// This computer has its own "mine", started another way, and no Claude.
		useSettingsStore.setState({
			resumeAgentSessions: true,
			agents: [
				{
					id: "mine",
					name: "Mine",
					command: "local-agent",
					builtin: false,
					enabled: true,
				},
			],
		});
		let answer!: (v: unknown) => void;
		restartedHost(
			() =>
				new Promise((r) => {
					answer = r;
				}),
		);
		await useJoinedStore.getState().loadJoined();
		await vi.waitFor(() =>
			expect(joinedApi.callOn).toHaveBeenCalledWith(
				"box",
				"host_settings_get",
				{},
			),
		);
		// The Workspaces wait for the Agent list.
		expect(joinedApi.callOn).not.toHaveBeenCalledWith(
			"box",
			"workspace_list",
			expect.anything(),
		);
		answer(hostSettings);
		await vi.waitFor(() =>
			expect(useJoinedStore.getState().links.box).toEqual({ state: "online" }),
		);
		expect(takePendingAgent("p-app")?.commands[0]).toBe("host-agent");
		expect(takePendingAgent("p-old")?.commands[0]).toMatch(/^claude\b.*sess-9/);
		expect(hasPendingAgent("p-plain")).toBe(false);
		expect(hasPendingAgent("p-gone")).toBe(false);
		expect(hasPendingAgent("p-live")).toBe(false);
	});

	it("uses the Host's list on a first join too", async () => {
		useSettingsStore.setState({
			agents: [
				{
					id: "mine",
					name: "Mine",
					command: "local-agent",
					builtin: false,
					enabled: true,
				},
			],
		});
		restartedHost(() => Promise.resolve(hostSettings));
		vi.mocked(joinedApi.list).mockResolvedValue([]);
		await useJoinedStore.getState().loadJoined();
		await useJoinedStore
			.getState()
			.join("box", { id: "remote-p", name: "Build" });
		expect(useJoinedStore.getState().links.box).toEqual({ state: "online" });
		expect(takePendingAgent("p-app")?.commands[0]).toBe("host-agent");
	});

	it("loads nothing of a Host whose Agent list it lost the connection over", async () => {
		restartedHost(async () => {
			useJoinedStore.setState((s) => ({
				links: {
					...s.links,
					box: { state: "offline", reason: "gone", signIn: false },
				},
			}));
			throw new Error("not connected to box");
		});
		await useJoinedStore.getState().loadJoined();
		await vi.waitFor(() =>
			expect(joinedApi.callOn).toHaveBeenCalledWith(
				"box",
				"host_settings_get",
				{},
			),
		);
		await new Promise((r) => setTimeout(r, 20));
		expect(joinedApi.callOn).not.toHaveBeenCalledWith(
			"box",
			"workspace_list",
			expect.anything(),
		);
		expect(useJoinedStore.getState().links.box.state).toBe("offline");
		expect(hasPendingAgent("p-app")).toBe(false);
	});

	it("reads a stand-in Host's list again while joined, and stops on Leave", async () => {
		vi.useFakeTimers();
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		try {
			const reads = vi.fn(() => Promise.resolve(null));
			restartedHost(reads);
			await useJoinedStore.getState().loadJoined();
			await vi.advanceTimersByTimeAsync(10_000);
			expect(useJoinedStore.getState().links.box).toEqual({ state: "online" });
			expect(useHostAgentsStore.getState().fallback.box).toBe(true);
			expect(reads).toHaveBeenCalledTimes(3);
			await vi.advanceTimersByTimeAsync(STAND_IN_REREAD_MS);
			expect(reads).toHaveBeenCalledTimes(4);
			await useJoinedStore.getState().leave("box");
			await vi.advanceTimersByTimeAsync(STAND_IN_REREAD_MS * 3);
			expect(reads).toHaveBeenCalledTimes(4);
		} finally {
			warn.mockRestore();
			vi.useRealTimers();
		}
	});

	/** Joined with "a" and "b" Opened here, then the Host went away. */
	const awayFromHost = async (
		restoreSet: () => Promise<unknown>,
		missing: () => Promise<unknown> = () => Promise.resolve([]),
		after = [workspace("a", "pa"), workspace("b", "pb")],
	) => {
		let onHost = [workspace("a", "pa"), workspace("b", "pb")];
		vi.mocked(joinedApi.join).mockResolvedValue(undefined as never);
		vi.mocked(joinedApi.list).mockResolvedValue([
			{
				hostId: "box",
				remoteProfileId: "remote-p",
				remoteProfileName: "Build",
				workspacesJson: "[]",
				lastSeenMs: 1,
			},
		]);
		let opened: () => Promise<unknown> = () =>
			Promise.resolve({ opened: ["a", "b"], active: null });
		vi.mocked(joinedApi.callOn).mockImplementation(((
			_h: string,
			command: string,
		) =>
			command === "workspace_list"
				? Promise.resolve(onHost)
				: command === "host_settings_get"
					? Promise.resolve(hostSettings)
					: command === "workspace_restore_set"
						? opened()
						: command === "workspace_missing_folders"
							? missing()
							: command === "pty_alive"
								? Promise.resolve(["pa", "pb"])
								: Promise.resolve(null)) as typeof joinedApi.callOn);
		await useJoinedStore.getState().loadJoined();
		await vi.waitFor(() =>
			expect(usePtyActivityStore.getState().openedWorkspaceIds).toEqual(
				new Set(["a", "b"]),
			),
		);
		usePtyActivityStore.setState({ panePtyMap: { "p-a": "pa", "p-b": "pb" } });
		handlers.get("host-connection-lost")?.({
			payload: { host: "box", reason: "gone" },
		});
		await vi.waitFor(() =>
			expect(useJoinedStore.getState().links.box?.state).toBe("offline"),
		);
		opened = restoreSet;
		onHost = after;
		vi.mocked(workspacesApi.setRestoreOpened).mockClear();
		handlers.get("host-connected")?.({ payload: { host: "box" } });
		await vi.waitFor(() =>
			expect(useJoinedStore.getState().links.box).toEqual({ state: "online" }),
		);
	};

	it("back on the Host, shows closed what another window closed meanwhile, and holds the rest again (ADR-0097)", async () => {
		await awayFromHost(() => Promise.resolve({ opened: ["b"], active: null }));
		await vi.waitFor(() =>
			expect(joinedApi.callOn).toHaveBeenCalledWith("box", "pty_resync", {
				ptyIds: ["pb"],
			}),
		);
		expect(usePtyActivityStore.getState().openedWorkspaceIds).toEqual(
			new Set(["b"]),
		);
		// Its panes keep their ids for a later open, and nothing was started.
		const a = useWorkspaceStore.getState().workspaces.find((w) => w.id === "a");
		expect(JSON.parse(a?.tabs[0].layoutJson ?? "{}").ptyId).toBe("pa");
		expect(hasPendingAgent("p-a")).toBe(false);
		// This Window has "b" open again, on the Host.
		await vi.waitFor(() =>
			expect(workspacesApi.setRestoreOpened).toHaveBeenCalledWith("b", true),
		);
		expect(workspacesApi.setRestoreOpened).not.toHaveBeenCalledWith(
			"a",
			expect.anything(),
		);
	});

	it("back on the Host, opens what an Agent opened there meanwhile, but not what this Window closed (ADR-0100)", async () => {
		noteKept("closed-here");
		await awayFromHost(
			() =>
				Promise.resolve({
					opened: ["a", "b", "new", "closed-here"],
					active: null,
				}),
			undefined,
			[
				workspace("a", "pa"),
				workspace("b", "pb"),
				workspace("new", "pa", { agentId: "claude" }),
				workspace("closed-here"),
			],
		);
		await vi.waitFor(() =>
			expect(usePtyActivityStore.getState().openedWorkspaceIds).toEqual(
				new Set(["a", "b", "new"]),
			),
		);
		// Its Agent runs there already.
		expect(hasPendingAgent("p-new")).toBe(false);
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBeNull();
		clearKept();
	});

	it("opens and closes with an Agent on the Host, in the background (ADR-0100)", async () => {
		await awayFromHost(
			() => Promise.resolve({ opened: ["a", "b"], active: null }),
			undefined,
			[workspace("a", "pa"), workspace("b", "pb"), workspace("new")],
		);
		const opened = () => usePtyActivityStore.getState().openedWorkspaceIds;
		await vi.waitFor(() => expect(opened()).toEqual(new Set(["a", "b"])));
		tellJoinedWorkspacesChanged("box", {
			profileId: "remote-p",
			opened: ["new"],
			closed: ["a"],
		});
		await vi.waitFor(() => expect(opened()).toEqual(new Set(["b", "new"])));
	});

	it("back on the Host, takes the Agent a pane got meanwhile, without an edit (ABUNDIO-63)", async () => {
		await awayFromHost(
			() => Promise.resolve({ opened: ["a", "b"], active: null }),
			undefined,
			[
				workspace("a", "pa", { agentId: "claude", agentSessionId: "s2" }),
				workspace("b", "pb"),
			],
		);
		const pane = (id: string) =>
			JSON.parse(
				useWorkspaceStore.getState().workspaces.find((w) => w.id === id)
					?.tabs[0].layoutJson ?? "{}",
			);
		expect(pane("a")).toMatchObject({
			ptyId: "pa",
			agentId: "claude",
			agentSessionId: "s2",
		});
		expect(pane("b").agentId).toBeUndefined();
		expect(joinedApi.callOn).not.toHaveBeenCalledWith(
			"box",
			"layout_apply",
			expect.anything(),
		);
	});

	it("back on the Host, restarts nothing and closes nothing when its list cannot be read, but holds them all again", async () => {
		await awayFromHost(() => Promise.reject(new Error("no")));
		await vi.waitFor(() =>
			expect(workspacesApi.setRestoreOpened).toHaveBeenCalledWith("a", true),
		);
		expect(workspacesApi.setRestoreOpened).toHaveBeenCalledWith("b", true);
		expect(usePtyActivityStore.getState().openedWorkspaceIds).toEqual(
			new Set(["a", "b"]),
		);
		expect(joinedApi.callOn).not.toHaveBeenCalledWith(
			"box",
			"pty_resync",
			expect.anything(),
		);
	});

	it("back on the Host, never takes a Workspace whose folder is missing there for closed elsewhere", async () => {
		// Its folder is missing on the Host, so its restore list leaves it out.
		await awayFromHost(
			() => Promise.resolve({ opened: ["b"], active: null }),
			() => Promise.resolve(["a"]),
		);
		await vi.waitFor(() =>
			expect(workspacesApi.setRestoreOpened).toHaveBeenCalledWith("a", true),
		);
		expect(usePtyActivityStore.getState().openedWorkspaceIds).toEqual(
			new Set(["a", "b"]),
		);
	});

	it("back on the Host, closes nothing when its Missing folders cannot be read", async () => {
		await awayFromHost(
			() => Promise.resolve({ opened: ["b"], active: null }),
			() => Promise.reject(new Error("no")),
		);
		await vi.waitFor(() =>
			expect(workspacesApi.setRestoreOpened).toHaveBeenCalledWith("a", true),
		);
		expect(usePtyActivityStore.getState().openedWorkspaceIds).toEqual(
			new Set(["a", "b"]),
		);
	});

	it("a Profile switch tells each connected Host this Window has gone, stopping nothing there", async () => {
		await awayFromHost(() =>
			Promise.resolve({ opened: ["a", "b"], active: null }),
		);
		vi.mocked(joinedApi.list).mockResolvedValue([]);
		await useJoinedStore.getState().loadJoined();
		expect(joinedApi.callOn).toHaveBeenCalledWith(
			"box",
			"control_owner_gone",
			{},
		);
		expect(joinedApi.callOn).not.toHaveBeenCalledWith(
			"box",
			"workspace_close",
			expect.anything(),
		);
	});

	it("reads a Host's Workspace changes again, except while connecting", () => {
		expect(refreshesOnChange({ state: "connecting" })).toBe(false);
		expect(refreshesOnChange({ state: "online" })).toBe(true);
		expect(
			refreshesOnChange({ state: "offline", reason: "x", signIn: false }),
		).toBe(true);
	});

	it("knows which failures need the user", () => {
		expect(needsSignIn("Host key verification failed.")).toBe(true);
		expect(
			needsSignIn("ssh: connect to host box port 22: Operation timed out"),
		).toBe(false);
	});
});

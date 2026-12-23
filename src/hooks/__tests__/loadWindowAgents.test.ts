// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// A remote Window after its Abundio server restarted (ABUNDIO-53): every
// PTY ended, and each pane that remembers an Agent must get its relaunch
// line, built from the Host's own Agent list.

const settingsWith = (
	switches: Record<string, boolean>,
	custom: unknown[] = [],
) => ({
	agentSwitches: switches,
	customAgents: custom,
	agentHooksEnabled: true,
	agentSkillEnabled: true,
	shellPath: null,
	scrollback: null,
});

const mine = {
	id: "mine",
	name: "Mine",
	command: "host-agent",
	builtin: false,
	enabled: true,
};

const layout = {
	type: "split",
	id: "s",
	direction: "horizontal",
	ratio: 0.5,
	first: {
		type: "terminal",
		id: "p-agent",
		ptyId: "dead-pty",
		agentId: "claude",
		agentSessionId: "sess-1",
	},
	second: {
		type: "split",
		id: "s2",
		direction: "vertical",
		ratio: 0.5,
		first: { type: "terminal", id: "p-shell", ptyId: "dead-pty-2" },
		second: {
			type: "split",
			id: "s3",
			direction: "vertical",
			ratio: 0.5,
			first: {
				type: "terminal",
				id: "p-running",
				ptyId: "live-pty",
				agentId: "claude",
				agentSessionId: "sess-2",
			},
			second: {
				type: "terminal",
				id: "p-gone",
				ptyId: "dead-pty-3",
				agentId: "not-on-host",
			},
		},
	},
};

const workspace = {
	id: "ws",
	name: "ws",
	rootFolder: "/srv/ws",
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
			id: "t",
			workspaceId: "ws",
			name: "Tab",
			layoutJson: JSON.stringify(layout),
			position: 0,
			createdAt: 0,
			updatedAt: 0,
		},
	],
};

const hostSettings = vi.fn();

// Not built on the real module: importing it here would load the stores
// first, and they would hold the real one.
vi.mock("../../lib/ipc", () => ({
	joinedApi: { callOn: vi.fn() },
	listen: vi.fn(() => Promise.resolve(() => {})),
	listenToThisWindow: vi.fn(() => Promise.resolve(() => {})),
	workspaces: {
		list: vi.fn(),
		missingFolders: vi.fn(),
		restoreSet: vi.fn(),
	},
	pty: { alive: vi.fn(), cleanupStaleLogs: vi.fn() },
	worktrees: { dropRemoved: vi.fn(() => Promise.resolve([])) },
	fileWindows: {},
	tabs: {},
}));
vi.mock("../../lib/promptActionsCopy", () => ({
	copyHostPromptActionsOnce: vi.fn(() => Promise.resolve()),
}));

import { joinedApi, pty, workspaces as workspacesApi } from "../../lib/ipc";
import {
	hasPendingAgent,
	takePendingAgent,
} from "../../lib/pendingAgentRegistry";
import {
	STAND_IN_REREAD_MS,
	useHostAgentsStore,
} from "../../stores/hostAgentsStore";
import { useHostLinkStore } from "../../stores/hostLinkStore";
import { useJoinedStore } from "../../stores/joinedStore";
import { useProfileStore } from "../../stores/profileStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { loadWindow } from "../useWorkspace";

const remote = {
	hostId: "box",
	hostName: "Box",
	profileId: "remote-p",
	profileName: "Remote",
};

/** A Host settings read that answers only when told to. */
function lateAnswer() {
	let answer!: (v: unknown) => void;
	hostSettings.mockImplementationOnce(
		() =>
			new Promise((r) => {
				answer = r;
			}),
	);
	return (v: unknown) => answer(v);
}

const panes = ["p-agent", "p-shell", "p-running", "p-gone"];

describe("loadWindow in a remote Window (ABUNDIO-53)", () => {
	beforeEach(() => {
		vi.clearAllMocks();
		hostSettings.mockReset();
		vi.mocked(joinedApi.callOn).mockImplementation(((
			_host: string,
			command: string,
		) =>
			command === "host_settings_get"
				? hostSettings()
				: Promise.reject(
						new Error(`unexpected ${command}`),
					)) as typeof joinedApi.callOn);
		vi.mocked(workspacesApi.list).mockResolvedValue([workspace] as never);
		vi.mocked(workspacesApi.missingFolders).mockResolvedValue([]);
		vi.mocked(workspacesApi.restoreSet).mockResolvedValue({
			opened: [],
			active: null,
		} as never);
		vi.mocked(pty.alive).mockResolvedValue(["live-pty"]);
		vi.mocked(pty.cleanupStaleLogs).mockResolvedValue(undefined as never);
		for (const p of panes) takePendingAgent(p);
		useHostAgentsStore.setState({ byHost: {}, settings: {}, fallback: {} });
		useHostLinkStore.setState({ link: { state: "online" } });
		useJoinedStore.setState({ loadJoined: async () => {} });
		useSettingsStore.setState({
			resumeAgentSessions: true,
			reopenWorkspacesOnOpen: false,
			// This computer has no Claude: the Host's list must be the one used.
			agents: [],
		});
		useWorkspaceStore.setState({
			workspaces: [],
			workspacesInitialized: false,
		});
		useProfileStore.setState({
			remoteError: null,
			loadProfiles: async () => {
				useProfileStore.setState({ remote, remoteError: null });
			},
		});
	});
	afterEach(() => {
		useProfileStore.setState({ remote: null });
	});

	it("relaunches a dead pane's Agent, by its session id, from a Host list that answers late", async () => {
		const answer = lateAnswer();
		const loading = loadWindow();
		await vi.waitFor(() => expect(hostSettings).toHaveBeenCalled());
		// Nothing of the Host's is prepared before its Agent list is read.
		expect(workspacesApi.list).not.toHaveBeenCalled();
		answer(settingsWith({ claude: true }));
		await loading;
		const line = takePendingAgent("p-agent")?.commands[0];
		expect(line).toMatch(/^claude\b/);
		expect(line).toContain("sess-1");
		// A plain shell, a running pane and an Agent the Host does not have
		// keep today's behaviour: nothing is typed.
		expect(hasPendingAgent("p-shell")).toBe(false);
		expect(hasPendingAgent("p-running")).toBe(false);
		expect(hasPendingAgent("p-gone")).toBe(false);
		const ws = useWorkspaceStore.getState().workspaces[0];
		expect(ws.tabs[0].layoutJson).toContain('"ptyId":"live-pty"');
	});

	it("starts the Agent fresh when session resume is off", async () => {
		// The Host's own setting (ADR-0100); this computer's is on.
		hostSettings.mockResolvedValue({
			...settingsWith({ claude: true }),
			resumeAgentSessions: false,
		});
		await loadWindow();
		expect(takePendingAgent("p-agent")?.commands[0]).toBe("claude");
	});

	it("waits through failed reads, preparing nothing meanwhile, then relaunches", async () => {
		vi.useFakeTimers();
		try {
			hostSettings
				.mockRejectedValueOnce(new Error("busy"))
				.mockResolvedValueOnce(settingsWith({ claude: true }));
			const loading = loadWindow();
			await vi.advanceTimersByTimeAsync(10);
			expect(hostSettings).toHaveBeenCalledTimes(1);
			expect(workspacesApi.list).not.toHaveBeenCalled();
			expect(useWorkspaceStore.getState().workspacesInitialized).toBe(false);
			await vi.advanceTimersByTimeAsync(5_000);
			await loading;
			expect(hostSettings).toHaveBeenCalledTimes(2);
			expect(takePendingAgent("p-agent")?.commands[0]).toContain("sess-1");
			expect(useHostAgentsStore.getState().fallback.box).toBeUndefined();
		} finally {
			vi.useRealTimers();
		}
	});

	it("stops on a lost connection without leaving the loading screen up", async () => {
		vi.useFakeTimers();
		try {
			hostSettings.mockImplementation(async () => {
				useHostLinkStore.setState({
					link: {
						state: "offline",
						signIn: false,
						reason: null,
						retryAt: null,
					},
				});
				throw new Error("not connected to box");
			});
			await loadWindow();
			expect(hostSettings).toHaveBeenCalledTimes(1);
			expect(workspacesApi.list).not.toHaveBeenCalled();
			expect(useWorkspaceStore.getState().workspacesInitialized).toBe(true);
			expect(hasPendingAgent("p-agent")).toBe(false);
		} finally {
			vi.useRealTimers();
		}
	});

	it("goes on with the built-ins, switched off, after three unreadable answers", async () => {
		vi.useFakeTimers();
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		try {
			hostSettings
				.mockResolvedValueOnce(null)
				.mockResolvedValueOnce({ odd: true })
				.mockRejectedValueOnce(new Error("damaged settings"));
			const loading = loadWindow();
			await vi.advanceTimersByTimeAsync(10_000);
			await loading;
			expect(hostSettings).toHaveBeenCalledTimes(3);
			expect(warn).toHaveBeenCalled();
			const list = useHostAgentsStore.getState().byHost.box;
			expect(list.length).toBeGreaterThan(0);
			expect(list.every((a) => a.builtin && !a.enabled)).toBe(true);
			expect(useHostAgentsStore.getState().fallback.box).toBe(true);
			// A remembered built-in still relaunches.
			expect(takePendingAgent("p-agent")?.commands[0]).toContain("sess-1");
			// It is read again in the background: still unreadable, then
			// good, which replaces the stand-in and ends the re-reads.
			hostSettings
				.mockResolvedValueOnce(null)
				.mockResolvedValueOnce(settingsWith({ claude: true }, [mine]));
			await vi.advanceTimersByTimeAsync(STAND_IN_REREAD_MS);
			expect(hostSettings).toHaveBeenCalledTimes(4);
			expect(useHostAgentsStore.getState().fallback.box).toBe(true);
			await vi.advanceTimersByTimeAsync(STAND_IN_REREAD_MS);
			expect(hostSettings).toHaveBeenCalledTimes(5);
			expect(useHostAgentsStore.getState().fallback.box).toBeUndefined();
			const real = useHostAgentsStore.getState().byHost.box;
			expect(real.find((a) => a.id === "claude")?.enabled).toBe(true);
			expect(real.some((a) => a.id === "mine")).toBe(true);
			await vi.advanceTimersByTimeAsync(STAND_IN_REREAD_MS * 3);
			expect(hostSettings).toHaveBeenCalledTimes(5);
		} finally {
			warn.mockRestore();
			vi.useRealTimers();
		}
	});

	it("stops reading the stand-in's Host again once the connection is lost", async () => {
		vi.useFakeTimers();
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		try {
			hostSettings.mockResolvedValue(null);
			const loading = loadWindow();
			await vi.advanceTimersByTimeAsync(10_000);
			await loading;
			expect(useHostAgentsStore.getState().fallback.box).toBe(true);
			expect(hostSettings).toHaveBeenCalledTimes(3);
			useHostLinkStore.setState({
				link: { state: "offline", signIn: false, reason: null, retryAt: null },
			});
			await vi.advanceTimersByTimeAsync(STAND_IN_REREAD_MS * 3);
			expect(hostSettings).toHaveBeenCalledTimes(3);
		} finally {
			warn.mockRestore();
			vi.useRealTimers();
		}
	});
});

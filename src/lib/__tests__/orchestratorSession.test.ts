// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PaneNode, WorkspaceWithTabs } from "../types";

const ensure = vi.fn();
const agent = vi.fn();
const setAgent = vi.fn();
const setFolder = vi.fn();
vi.mock("../ipc", async (orig) => ({
	...(await orig<typeof import("../ipc")>()),
	orchestrator: {
		ensure: (...a: unknown[]) => ensure(...a),
		agent: (...a: unknown[]) => agent(...a),
		setAgent: (...a: unknown[]) => setAgent(...a),
		setFolder: (...a: unknown[]) => setFolder(...a),
	},
	tabs: { update: vi.fn(() => Promise.resolve()) },
	shells: { default: () => Promise.resolve("/bin/zsh") },
	workspaces: {
		setRestoreActive: vi.fn(() => Promise.resolve()),
		setRestoreOpened: vi.fn(() => Promise.resolve()),
	},
}));
const restartPanePty = vi.fn();
const startPtyUnlessShown = vi.fn();
const followHiddenPty = vi.fn();
const killUnmountedPanePty = vi.fn();
const focusWhenPlaced = vi.fn();
vi.mock("../orchestratorActions", async (orig) => ({
	...(await orig<typeof import("../orchestratorActions")>()),
	focusWhenPlaced: (...a: unknown[]) => focusWhenPlaced(...a),
}));
/** The mounted terminals, by pane. */
let terminals: Record<string, { ptyId: string }> = {};
vi.mock("../terminalManager", () => ({
	getTerminal: (id: string) => terminals[id],
	shownGrid: () => null,
	followHiddenPty: (...a: unknown[]) => followHiddenPty(...a),
	killUnmountedPanePty: (...a: unknown[]) => killUnmountedPanePty(...a),
	startPtyUnlessShown: (...a: unknown[]) => startPtyUnlessShown(...a),
	restartPanePty: (...a: unknown[]) => restartPanePty(...a),
}));
const setPendingAgent = vi.fn();
const setPendingTask = vi.fn();
vi.mock("../pendingAgentRegistry", async (orig) => ({
	...(await orig<typeof import("../pendingAgentRegistry")>()),
	setPendingAgent: (...a: unknown[]) => setPendingAgent(...a),
	setPendingTask: (...a: unknown[]) => setPendingTask(...a),
}));

const {
	EXIT_PICKER_DELAY_MS,
	LAUNCH_LIMIT_MS,
	SLOW_LAUNCH_MS,
	chooseOrchestratorFolder,
	enterOrchestratorView,
	installOrchestratorSession,
	leaveOrchestratorView,
	pickOrchestratorAgent,
	restartOrchestrator,
	startOrchestratorFromList,
} = await import("../orchestratorSession");
const { switchToPane } = await import("../paneLocation");
const { useOrchestratorStore } = await import("../../stores/orchestratorStore");
const { useWorkspaceStore } = await import("../../stores/workspaceStore");
const { useWindowUiStore } = await import("../../stores/windowUiStore");
const { usePtyActivityStore } = await import("../../stores/ptyActivityStore");
const { useSettingsStore } = await import("../../stores/settingsStore");
const { useAgentSignalsStore } = await import("../../stores/agentSignalsStore");

function ws(id: string, kind: "work" | "orchestrator", layout: PaneNode) {
	return {
		id,
		name: id,
		rootFolder: `/${id}`,
		agentPresetsJson: "{}",
		fileTabsJson: "{}",
		baseBranch: null,
		lastBranch: null,
		position: 0,
		profileId: "00000000-0000-0000-0000-000000000001",
		createdAt: 0,
		updatedAt: 0,
		worktreeSetupCommands: "",
		kind,
		tabs: [
			{
				id: `${id}-t`,
				workspaceId: id,
				name: "Tab 1",
				layoutJson: JSON.stringify(layout),
				position: 0,
				createdAt: 0,
				updatedAt: 0,
			},
		],
	} satisfies WorkspaceWithTabs;
}

const work = ws("app", "work", { type: "terminal", id: "w1", ptyId: "" });
const orch = ws("orch", "orchestrator", {
	type: "terminal",
	id: "o1",
	ptyId: "",
});

describe("orchestratorSession", () => {
	beforeEach(() => {
		vi.clearAllMocks();
		terminals = {};
		ensure.mockResolvedValue(orch);
		setAgent.mockResolvedValue(undefined);
		useWorkspaceStore.setState({
			workspaces: [work],
			activeWorkspaceId: "app",
			activeTabByWorkspace: { app: "app-t" },
		});
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set(["app"]) });
		useOrchestratorStore.setState({
			phase: "idle",
			workspaceId: null,
			agentId: null,
			returnWorkspaceId: null,
			changingAgent: false,
			lastSession: null,
		});
		// Forgets a start the test before left behind.
		useWindowUiStore.setState({ orchestratorViewOpen: false });
		installOrchestratorSession()();
		agent.mockClear();
		useWindowUiStore.setState({ orchestratorViewOpen: true });
		useSettingsStore.setState({
			agents: [
				{
					id: "claude",
					name: "Claude Code",
					command: "claude",
					enabled: true,
					resumeArgs: ["--resume", "{session}"],
				},
			],
		} as never);
	});

	it("asks for an Agent first, without taking the Active slot", async () => {
		agent.mockResolvedValue(null);
		await enterOrchestratorView();
		expect(useOrchestratorStore.getState().phase).toBe("pick");
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("app");
		expect(useWorkspaceStore.getState().workspaces.map((w) => w.id)).toContain(
			"orch",
		);
	});

	it("starts the picked Agent as the Orchestrator, then hands back on leave", async () => {
		agent.mockResolvedValue(null);
		await enterOrchestratorView();
		await pickOrchestratorAgent("claude");
		expect(setAgent).toHaveBeenCalledWith(expect.any(String), "claude");
		// A new pick starts plainly, through the spawn: nothing to resume.
		expect(setPendingTask).toHaveBeenCalledWith("o1", {
			argv: ["claude"],
			agentId: "claude",
		});
		expect(setPendingAgent).not.toHaveBeenCalled();
		const stored = useWorkspaceStore
			.getState()
			.workspaces.find((w) => w.id === "orch");
		expect(JSON.parse(stored?.tabs[0].layoutJson ?? "{}")).toMatchObject({
			agentId: "claude",
			agentHandle: "Orchestrator",
		});
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("orch");
		expect(useOrchestratorStore.getState().phase).toBe("ready");

		leaveOrchestratorView();
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("app");
		expect(useOrchestratorStore.getState().phase).toBe("idle");
	});

	it("resumes a remembered Orchestrator that is not running yet", async () => {
		const running = ws("orch", "orchestrator", {
			type: "terminal",
			id: "o1",
			ptyId: "",
			agentId: "claude",
			agentHandle: "Orchestrator",
			agentSessionId: "sid-1",
		});
		ensure.mockResolvedValue(running);
		agent.mockResolvedValue("claude");
		await enterOrchestratorView();
		// Not live yet (app start): resumed by id through the spawn, with a
		// plain start to fall back on.
		expect(setPendingTask).toHaveBeenCalledWith(
			"o1",
			expect.objectContaining({
				argv: ["claude", "--resume", "sid-1"],
				fallback: "claude",
			}),
		);
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("orch");
	});

	it("offers to choose a folder when the Orchestrator folder is missing", async () => {
		ensure.mockRejectedValueOnce("Folder not found: /Volumes/ssd/Orchestrator");
		agent.mockResolvedValue(null);
		await enterOrchestratorView();
		expect(useOrchestratorStore.getState()).toMatchObject({
			phase: "error",
			missingFolder: "/Volumes/ssd/Orchestrator",
		});

		// Using the default: Rust moves it, then the Orchestrator starts.
		setFolder.mockResolvedValue({
			path: "/data/orchestrator/P",
			isDefault: true,
		});
		await chooseOrchestratorFolder(null);
		expect(setFolder).toHaveBeenCalledWith(expect.any(String), null);
		expect(useOrchestratorStore.getState()).toMatchObject({
			phase: "pick",
			missingFolder: null,
		});
	});

	it("keeps the card up with the reason when a chosen folder is refused", async () => {
		ensure.mockRejectedValueOnce("Folder not found: /Volumes/ssd/Orchestrator");
		await enterOrchestratorView();
		setFolder.mockRejectedValue("Choose an empty folder");
		await chooseOrchestratorFolder("/Users/me/project");
		expect(useOrchestratorStore.getState()).toMatchObject({
			phase: "error",
			missingFolder: "/Volumes/ssd/Orchestrator",
			error: "Choose an empty folder",
		});
	});

	it("focuses the pane that wants the user when the view opens", async () => {
		const twoTabs = {
			...ws("orch", "orchestrator", {
				type: "terminal",
				id: "o1",
				ptyId: "p-o1",
				agentId: "claude",
				agentHandle: "Orchestrator",
			}),
		};
		twoTabs.tabs = [
			...twoTabs.tabs,
			{
				...twoTabs.tabs[0],
				id: "orch-t2",
				position: 1,
				layoutJson: JSON.stringify({
					type: "terminal",
					id: "h1",
					ptyId: "p-h1",
				}),
			},
		];
		ensure.mockResolvedValue(twoTabs);
		agent.mockResolvedValue("claude");
		const entry = (state: string) => ({ state, detectionMode: "agent" });
		usePtyActivityStore.setState({
			activities: {
				"p-o1": entry("idle"),
				"p-h1": entry("waiting"),
			} as never,
		});
		await enterOrchestratorView();
		// A helper is Waiting: its Tab comes forward and its pane takes focus.
		expect(useWorkspaceStore.getState().activeTabByWorkspace.orch).toBe(
			"orch-t2",
		);
		expect(useWorkspaceStore.getState().focusedPaneId).toBe("h1");
	});

	it("asks for an Agent again when its Agent exits, not when its pane closes", async () => {
		agent.mockResolvedValue(null);
		useWindowUiStore.setState({ orchestratorViewOpen: false });
		const stop = installOrchestratorSession();
		useWindowUiStore.setState({ orchestratorViewOpen: true });
		await enterOrchestratorView();
		await pickOrchestratorAgent("claude");
		setPendingTask.mockClear();
		const setLayout = (layout: PaneNode) =>
			useWorkspaceStore.setState((s) => ({
				workspaces: s.workspaces.map((w) =>
					w.id === "orch"
						? {
								...w,
								tabs: [{ ...w.tabs[0], layoutJson: JSON.stringify(layout) }],
							}
						: w,
				),
			}));
		vi.useFakeTimers();
		try {
			// The Agent reports its session id while it runs.
			setLayout({
				type: "terminal",
				id: "o1",
				ptyId: "",
				agentId: "claude",
				agentHandle: "Orchestrator",
				agentSessionId: "sid-9",
			});
			// The Agent exits: the pane stays, its Agent, handle and id go. The
			// picker waits, so the Agent's last output can be read.
			setLayout({ type: "terminal", id: "o1", ptyId: "" });
			expect(useOrchestratorStore.getState().exited).toBe(false);
			await vi.advanceTimersByTimeAsync(EXIT_PICKER_DELAY_MS + 10);
			expect(useOrchestratorStore.getState().exited).toBe(true);
			expect(setPendingTask).not.toHaveBeenCalled();
			// The same Agent again resumes the conversation it left, by the
			// id remembered while it ran.
			await pickOrchestratorAgent("claude");
			expect(useOrchestratorStore.getState().exited).toBe(false);
			expect(setPendingTask).toHaveBeenCalledWith(
				"o1",
				expect.objectContaining({ argv: ["claude", "--resume", "sid-9"] }),
			);
			// Closing the pane is not an exit.
			setLayout({ type: "terminal", id: "other", ptyId: "" });
			await vi.advanceTimersByTimeAsync(EXIT_PICKER_DELAY_MS + 10);
			expect(useOrchestratorStore.getState().exited).toBe(false);
		} finally {
			vi.useRealTimers();
			stop();
		}
	});

	it("resumes by a remembered id only for the Agent that reported it", async () => {
		useSettingsStore.setState({
			agents: [
				...useSettingsStore.getState().agents,
				{
					id: "codex",
					name: "Codex",
					command: "codex",
					enabled: true,
					resumeArgs: ["resume", "{session}"],
				},
			],
		} as never);
		agent.mockResolvedValue(null);
		useWindowUiStore.setState({ orchestratorViewOpen: false });
		const stop = installOrchestratorSession();
		useWindowUiStore.setState({ orchestratorViewOpen: true });
		await enterOrchestratorView();
		await pickOrchestratorAgent("claude");
		const setLayout = (layout: PaneNode) =>
			useWorkspaceStore.setState((s) => ({
				workspaces: s.workspaces.map((w) =>
					w.id === "orch"
						? {
								...w,
								tabs: [{ ...w.tabs[0], layoutJson: JSON.stringify(layout) }],
							}
						: w,
				),
			}));
		try {
			setLayout({
				type: "terminal",
				id: "o1",
				ptyId: "",
				agentId: "claude",
				agentHandle: "Orchestrator",
				agentSessionId: "sid-a",
			});
			setLayout({ type: "terminal", id: "o1", ptyId: "" });
			setPendingTask.mockClear();
			// Another Agent after the exit starts fresh: Claude's id is not its.
			await pickOrchestratorAgent("codex");
			expect(setPendingTask).toHaveBeenLastCalledWith("o1", {
				argv: ["codex"],
				agentId: "codex",
			});
			// Codex exits before reporting an id. Picking Claude now is again a
			// change of Agent, so it starts fresh too, not with Claude's old id.
			setLayout({ type: "terminal", id: "o1", ptyId: "" });
			await pickOrchestratorAgent("claude");
			expect(setPendingTask).toHaveBeenLastCalledWith("o1", {
				argv: ["claude"],
				agentId: "claude",
			});
		} finally {
			stop();
		}
	});

	it("forgets the remembered session when installed for a Profile", () => {
		useOrchestratorStore.setState({
			lastSession: { agentId: "claude", sessionId: "sid-old" },
		});
		useWindowUiStore.setState({ orchestratorViewOpen: false });
		const stop = installOrchestratorSession();
		try {
			expect(useOrchestratorStore.getState().lastSession).toBeNull();
		} finally {
			stop();
		}
	});

	// ── From the Agents list, in the Workspace view (ADR-0106) ──

	describe("in the Workspace view", () => {
		const running = (session = "sid-1") =>
			ws("orch", "orchestrator", {
				type: "terminal",
				id: "o1",
				ptyId: "p-o1",
				agentId: "claude",
				agentHandle: "Orchestrator",
				agentSessionId: session,
			});
		const agentEntry = { state: "idle", detectionMode: "agent" } as never;
		const active = () => useWorkspaceStore.getState().activeWorkspaceId;
		const viewOpen = () => useWindowUiStore.getState().orchestratorViewOpen;
		const setLayout = (layout: PaneNode) =>
			useWorkspaceStore.setState((s) => ({
				workspaces: s.workspaces.map((w) =>
					w.id === "orch"
						? {
								...w,
								tabs: [{ ...w.tabs[0], layoutJson: JSON.stringify(layout) }],
							}
						: w,
				),
			}));
		let stop: () => void = () => {};

		/** The Orchestrator already runs in this Window. */
		const withRunning = () => {
			useWorkspaceStore.setState({ workspaces: [work, running()] });
			ensure.mockResolvedValue(running());
			terminals = { o1: { ptyId: "p-o1" } };
			usePtyActivityStore.setState({
				openedWorkspaceIds: new Set(["app", "orch"]),
				panePtyMap: { o1: "p-o1" },
				activities: { "p-o1": agentEntry },
			});
		};

		beforeEach(() => {
			agent.mockResolvedValue("claude");
			useWindowUiStore.setState({
				orchestratorViewOpen: false,
				fleetConsoleOpen: false,
				statisticsOverlayOpen: false,
				repeatingTasksOpen: false,
			});
			usePtyActivityStore.setState({ panePtyMap: {}, activities: {} });
			useWorkspaceStore.setState({
				switchingWorkspaceId: null,
				ptyStatuses: {},
			});
		});
		const install = () => {
			stop = installOrchestratorSession();
		};
		afterEach(() => {
			stop();
			stop = () => {};
		});

		it("starts it there without its view, once, however often it is clicked", async () => {
			install();
			const first = startOrchestratorFromList();
			expect(useOrchestratorStore.getState().starting).toBe(true);
			const second = startOrchestratorFromList();
			await Promise.all([first, second]);
			await startOrchestratorFromList();
			expect(ensure).toHaveBeenCalledTimes(1);
			expect(setPendingTask).toHaveBeenCalledTimes(1);
			expect(viewOpen()).toBe(false);
			expect(active()).toBe("orch");
			expect(useWorkspaceStore.getState().focusedPaneId).toBe("o1");
			expect(useOrchestratorStore.getState().returnWorkspaceId).toBe("app");
			// Over once its Agent runs.
			expect(useOrchestratorStore.getState().starting).toBe(true);
			usePtyActivityStore.setState({
				panePtyMap: { o1: "p-new" },
				activities: { "p-new": agentEntry },
			});
			expect(useOrchestratorStore.getState().starting).toBe(false);
		});

		it("shares the start with the view when both are asked for at once", async () => {
			install();
			const click = startOrchestratorFromList();
			useWindowUiStore.setState({ orchestratorViewOpen: true });
			await click;
			await enterOrchestratorView();
			expect(setPendingTask).toHaveBeenCalledTimes(1);
			expect(viewOpen()).toBe(true);
		});

		it("opens the view when no Agent was chosen", async () => {
			agent.mockResolvedValue(null);
			install();
			await startOrchestratorFromList();
			expect(viewOpen()).toBe(true);
			await enterOrchestratorView();
			expect(useOrchestratorStore.getState()).toMatchObject({
				phase: "pick",
				agentChosen: false,
				starting: false,
			});
			expect(active()).toBe("app");
		});

		it("opens the view when the start fails", async () => {
			vi.spyOn(console, "warn").mockImplementation(() => {});
			ensure.mockRejectedValue("Folder not found: /gone");
			install();
			await startOrchestratorFromList();
			expect(viewOpen()).toBe(true);
			await enterOrchestratorView();
			expect(useOrchestratorStore.getState()).toMatchObject({
				phase: "error",
				missingFolder: "/gone",
				starting: false,
			});
		});

		it("does not pull the user back when they moved on, and starts it unseen", async () => {
			const other = ws("two", "work", {
				type: "terminal",
				id: "w2",
				ptyId: "",
			});
			useWorkspaceStore.setState({ workspaces: [work, other] });
			install();
			const click = startOrchestratorFromList();
			useWorkspaceStore.getState().setActiveWorkspace("two");
			await click;
			expect(active()).toBe("two");
			expect(viewOpen()).toBe(false);
			expect(
				usePtyActivityStore.getState().openedWorkspaceIds.has("orch"),
			).toBe(true);
			expect(startPtyUnlessShown).toHaveBeenCalledWith(
				"o1",
				expect.any(Function),
			);
		});

		it("dims after an exit without asking, and a click resumes, the view never opened", async () => {
			withRunning();
			install();
			useWorkspaceStore.getState().setActiveWorkspace("orch");
			vi.useFakeTimers();
			try {
				setLayout({ type: "terminal", id: "o1", ptyId: "p-o1" });
				usePtyActivityStore.setState({
					activities: {
						"p-o1": { state: "idle", detectionMode: "shell" } as never,
					},
				});
				await vi.advanceTimersByTimeAsync(EXIT_PICKER_DELAY_MS + 10);
			} finally {
				vi.useRealTimers();
			}
			expect(useOrchestratorStore.getState().exited).toBe(false);
			expect(active()).toBe("orch");
			await startOrchestratorFromList();
			expect(restartPanePty).toHaveBeenCalledTimes(1);
			expect(restartPanePty).toHaveBeenCalledWith(
				"o1",
				expect.objectContaining({
					task: expect.objectContaining({
						argv: ["claude", "--resume", "sid-1"],
					}),
				}),
			);
			expect(viewOpen()).toBe(false);
		});

		it("leaves no question pending when the view closes on an exited Orchestrator", async () => {
			withRunning();
			install();
			useWindowUiStore.setState({ orchestratorViewOpen: true });
			await enterOrchestratorView();
			useOrchestratorStore.setState({ exited: true });
			useWindowUiStore.setState({ orchestratorViewOpen: false });
			expect(useOrchestratorStore.getState().exited).toBe(false);
		});

		it("starts it in a plain shell that took its pane, never next to a running one", async () => {
			withRunning();
			install();
			await startOrchestratorFromList();
			expect(restartPanePty).not.toHaveBeenCalled();
			usePtyActivityStore.setState({
				activities: {
					"p-o1": { state: "idle", detectionMode: "shell" } as never,
				},
			});
			await startOrchestratorFromList();
			expect(restartPanePty).toHaveBeenCalledTimes(1);
		});

		const frame = () =>
			new Promise((done) => requestAnimationFrame(() => done(null)));
		const nodes = () => {
			const layout = JSON.parse(
				useWorkspaceStore.getState().workspaces.find((w) => w.id === "orch")
					?.tabs[0].layoutJson ?? "{}",
			);
			return layout.type === "split" ? [layout.first, layout.second] : [layout];
		};
		/** The Orchestrator's pane `o1` with a second terminal beside it. */
		const beside = (second: Record<string, unknown>) =>
			setLayout({
				type: "split",
				id: "s",
				direction: "vertical",
				ratio: 0.5,
				first: JSON.parse(running().tabs[0].layoutJson),
				second: { type: "terminal", id: "o2", ptyId: "", ...second } as never,
			});

		it("never kills a command the user runs in its pane: it starts in another", async () => {
			withRunning();
			beside({});
			install();
			usePtyActivityStore.setState({
				activities: {
					"p-o1": {
						state: "working",
						detectionMode: "shell",
						shellCommandRunning: true,
					} as never,
				},
			});
			await startOrchestratorFromList();
			expect(restartPanePty).not.toHaveBeenCalled();
			// The conversation goes along.
			expect(setPendingTask).toHaveBeenCalledWith(
				"o2",
				expect.objectContaining({ argv: ["claude", "--resume", "sid-1"] }),
			);
			const [first, second] = nodes();
			expect(first.agentHandle).toBeUndefined();
			expect(first.agentId).toBeUndefined();
			expect(second.agentHandle).toBe("Orchestrator");
		});

		it("restarts one that runs with no terminal here, and forgets its flag", async () => {
			withRunning();
			terminals = {};
			install();
			useAgentSignalsStore.setState({
				progress: { o1: { text: "old" } },
			} as never);
			await restartOrchestrator();
			expect(killUnmountedPanePty).toHaveBeenCalledWith("o1", "p-o1");
			expect(nodes()[0].ptyId).toBe("");
			expect(setPendingTask).toHaveBeenCalledWith(
				"o1",
				expect.objectContaining({ argv: ["claude", "--resume", "sid-1"] }),
			);
			expect(startPtyUnlessShown).toHaveBeenCalledWith(
				"o1",
				expect.any(Function),
			);
			expect(useAgentSignalsStore.getState().progress.o1).toBeUndefined();
		});

		it("never cuts off a slow start, but starts one over that never came", async () => {
			withRunning();
			install();
			vi.useFakeTimers();
			try {
				await restartOrchestrator();
				expect(restartPanePty).toHaveBeenCalledTimes(1);
				// Its new terminal is there, its Agent is not yet.
				usePtyActivityStore.setState({
					panePtyMap: { o1: "p-new" },
					activities: {
						"p-new": { state: "idle", detectionMode: "shell" } as never,
					},
				});
				await vi.advanceTimersByTimeAsync(LAUNCH_LIMIT_MS + 1);
				// The row can be clicked again, and goes there.
				expect(useOrchestratorStore.getState().starting).toBe(false);
				await startOrchestratorFromList();
				expect(restartPanePty).toHaveBeenCalledTimes(1);
				expect(active()).toBe("orch");
				await vi.advanceTimersByTimeAsync(SLOW_LAUNCH_MS);
				await startOrchestratorFromList();
				expect(restartPanePty).toHaveBeenCalledTimes(2);
			} finally {
				vi.useRealTimers();
			}
		});

		it("clears what the old process said when it restarts in place", async () => {
			withRunning();
			install();
			useAgentSignalsStore.setState({
				progress: { o1: { text: "old" } },
			} as never);
			await restartOrchestrator();
			expect(restartPanePty).toHaveBeenCalledTimes(1);
			expect(useAgentSignalsStore.getState().progress.o1).toBeUndefined();
		});

		it("follows one that already runs in a Workspace not Opened here", async () => {
			const node = JSON.parse(running().tabs[0].layoutJson);
			// An id no other test's restart removed.
			const onHost = ws("orch", "orchestrator", { ...node, ptyId: "p-host" });
			useWorkspaceStore.setState({ workspaces: [work, onHost] });
			ensure.mockResolvedValue(onHost);
			install();
			expect(followHiddenPty).toHaveBeenCalledWith("o1", "p-host", "/orch");
			// Going to it starts nothing.
			await startOrchestratorFromList();
			expect(setPendingTask).not.toHaveBeenCalled();
			expect(killUnmountedPanePty).not.toHaveBeenCalled();
			expect(active()).toBe("orch");
		});

		it("a start begun for another Profile leaves the new one's row alone", async () => {
			install();
			useWorkspaceStore.setState({
				workspaces: [
					work,
					ws("orch", "orchestrator", {
						type: "terminal",
						id: "o1",
						ptyId: "",
						agentId: "claude",
						agentHandle: "Orchestrator",
					}),
				],
			});
			const old = restartOrchestrator();
			stop();
			install();
			await old;
			expect(setPendingTask).not.toHaveBeenCalled();
			expect(useOrchestratorStore.getState().starting).toBe(false);
		});

		it("gives the keyboard to the pane a Switch to chose, never behind the Fleet Console", async () => {
			withRunning();
			beside({ ptyId: "p-o2", agentId: "claude", agentHandle: "Helper" });
			terminals.o2 = { ptyId: "p-o2" };
			ensure.mockImplementation(async () =>
				useWorkspaceStore.getState().workspaces.find((w) => w.id === "orch"),
			);
			install();
			useWorkspaceStore.getState().setActiveWorkspace("orch");
			useWorkspaceStore.getState().setFocusedPane("o1");
			useWindowUiStore.setState({ orchestratorViewOpen: true });
			await enterOrchestratorView();
			await frame();
			focusWhenPlaced.mockClear();
			switchToPane("o2");
			await frame();
			expect(focusWhenPlaced.mock.calls.map((c) => c[0])).toEqual(["o2"]);

			useWindowUiStore.setState({ orchestratorViewOpen: true });
			await enterOrchestratorView();
			await frame();
			focusWhenPlaced.mockClear();
			useWindowUiStore.getState().toggleFleetConsole();
			await frame();
			expect(focusWhenPlaced).not.toHaveBeenCalled();
		});

		it("goes back to it when the view was opened from there, without a restart", async () => {
			withRunning();
			install();
			useWorkspaceStore.getState().setActiveWorkspace("orch");
			useWindowUiStore.setState({ orchestratorViewOpen: true });
			await enterOrchestratorView();
			expect(useOrchestratorStore.getState().phase).toBe("ready");
			useWindowUiStore.setState({ orchestratorViewOpen: false });
			expect(active()).toBe("orch");
			expect(restartPanePty).not.toHaveBeenCalled();
			expect(setPendingTask).not.toHaveBeenCalled();
			// The own Workspace was not forgotten: from there the view returns to it.
			expect(useOrchestratorStore.getState().returnWorkspaceId).toBe("app");
			useWorkspaceStore.getState().setActiveWorkspace("app");
			useWindowUiStore.setState({ orchestratorViewOpen: true });
			await enterOrchestratorView();
			expect(active()).toBe("orch");
			useWindowUiStore.setState({ orchestratorViewOpen: false });
			expect(active()).toBe("app");
		});

		it("Switch to ends on its pane, also from inside the view", async () => {
			withRunning();
			install();
			useWindowUiStore.setState({ orchestratorViewOpen: true });
			await enterOrchestratorView();
			switchToPane("o1");
			expect(viewOpen()).toBe(false);
			expect(active()).toBe("orch");
			expect(useWorkspaceStore.getState().focusedPaneId).toBe("o1");
			useWindowUiStore.setState({ fleetConsoleOpen: true });
			useWorkspaceStore.getState().setActiveWorkspace("app");
			switchToPane("o1");
			expect(useWindowUiStore.getState().fleetConsoleOpen).toBe(false);
			expect(active()).toBe("orch");
		});
	});
});

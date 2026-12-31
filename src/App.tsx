import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AppLoader } from "./components/AppLoader";
import { ClearFailureDialog } from "./components/ClearFailureDialog";
import { CommandPalette } from "./components/CommandPalette";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { ContainerPanel } from "./components/Container/ContainerPanel";
import { ForwardNotices } from "./components/Container/ForwardNotices";
import { DragPanePreview } from "./components/DragPanePreview";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { FileOpenDropOverlay } from "./components/FileOpenDropOverlay";
import { FileSearchPalette } from "./components/FileSearchPalette";
import { FileWindowCloseConfirmDialog } from "./components/FileWindow/FileWindowCloseConfirmDialog";
import { FleetConsole } from "./components/FleetConsole/FleetConsole";
import { JoinedUpdateBanner } from "./components/JoinedUpdateBanner";
import { type LaunchChoice, LaunchPicker } from "./components/LaunchPicker";
import { MissingFolderPanel } from "./components/MissingFolderPanel";
import { Navigator } from "./components/Navigator/Navigator";
import { NewTaskDialog } from "./components/NewTask/NewTaskDialog";
import { NewWorkspaceDialog } from "./components/NewWorkspaceDialog";
import { OpenInDevEnvButton } from "./components/OpenInDevEnvButton";
import { OpenRemoteProfileDialog } from "./components/OpenRemoteProfileDialog";
import { OrchestratorView } from "./components/Orchestrator/OrchestratorView";
import { OVERVIEW_BAR_HEIGHT, OverviewBar } from "./components/OverviewBar";
import { PullDialogs } from "./components/PullDialogs";
import { RemoteHostBanner } from "./components/RemoteHostBanner";
import { RepeatingTasksOverlay } from "./components/RepeatingTasks/RepeatingTasksOverlay";
import { RightSidebar } from "./components/RightSidebar/RightSidebar";
import { SaveConfirmDialog } from "./components/SaveConfirmDialog";
import { ServerRestartNotice } from "./components/ServerRestartNotice";
import { Sidebar } from "./components/Sidebar/Sidebar";
import { SshPromptHost } from "./components/SshPromptDialog";
import { StatisticsOverlay } from "./components/Statistics/StatisticsOverlay";
import { StatusBar } from "./components/StatusBar";
import { TabBar } from "./components/TabBar";
import { TabPanels } from "./components/TabPanels";
import { SplitContainer } from "./components/Terminal/SplitContainer";
import { TerminalPool } from "./components/Terminal/TerminalPool";
import { Titlebar } from "./components/Titlebar";
import { UnsavedTextDialog } from "./components/UnsavedTextDialog";
import { UpdatePrompt } from "./components/UpdatePrompt";
import { WhatsNewCard } from "./components/WhatsNewCard";
import { useConfirmCloseTerminalTab } from "./hooks/useConfirmCloseTerminalTab";
import { useFileReloadWatcher } from "./hooks/useFileReloadWatcher";
import { useFileWindowRaise } from "./hooks/useFileWindowRaise";
import { useFileWindowRestore } from "./hooks/useFileWindowRestore";
import { useGitDataSync } from "./hooks/useGitDataSync";
import { useIncomingSync } from "./hooks/useIncomingSync";
import { useMissingFolderRefresh } from "./hooks/useMissingFolderRefresh";
import { useSplitPane } from "./hooks/useSplitPane";
import { useSystemReduceTransparency } from "./hooks/useSystemReduceTransparency";
import { useTerminalFileDrop } from "./hooks/useTerminalFileDrop";
import { useWorkspace } from "./hooks/useWorkspace";
import { useWorktreeSync } from "./hooks/useWorktreeSync";
import { startAgentCommandsSync } from "./lib/agentCommandsSync";
import { startAgentControl } from "./lib/agentControl/handleControlRequest";
import { syncSignals } from "./lib/agentControl/userSignals";
import { cycleAgent } from "./lib/agentCycle";
import {
	finalizeAllOpenTurns,
	initAgentTurnTracker,
} from "./lib/agentTurnTracker";
import { appWindow } from "./lib/appWindow";
import { createAttentionReporter } from "./lib/attentionCount";
import {
	type BusyCounts,
	buildWindowCloseMessage,
	busyCounts,
	hasBusyWork,
} from "./lib/busyPty";
import { type KeybindingOverrides, toTauriAccelerator } from "./lib/chords";
import { decideWindowClose } from "./lib/closeDecision";
import { containerPanelShown } from "./lib/containerInfo";
import { startContainerSync } from "./lib/containerSync";
import { useDemoBootstrap } from "./lib/demo/useDemoBootstrap";
import {
	cycleFleet,
	fleetConsoleShowing,
	focusedPeekPaneId,
	navigateFleet,
	orchestratorPanesReady,
	orchestratorViewShowing,
	paneLayoutOnly,
	stepTileZoom,
	targetPaneId,
	toggleFleetSpotlight,
	workspaceViewOnly,
} from "./lib/fleetFocus";
import { installFocusSweep } from "./lib/focusSweep";
import { hostSettingsFromApp } from "./lib/hostSettings";
import { startHostSettingsMirror } from "./lib/hostSettingsMirror";
import {
	agentRegistry,
	appMenu,
	hostSettingsApi,
	hostsApi,
	listen,
	listenToThisWindow,
	settingsWindow,
	updates,
	windowSession,
} from "./lib/ipc";
import {
	effectiveChord,
	initKeybindings,
	registerAction,
	registerActionGate,
	setKeybindingOverrides,
} from "./lib/keybindings";
import { toggleMarkdownPreviewForPane } from "./lib/markdownPreview";
import { toggleMarkdownView } from "./lib/markdownViewToggles";
import { applyMonacoOverrides } from "./lib/monacoKeymap";
import { fileWindowTargetForPane, openFileWindow } from "./lib/openFileWindow";
import { openNewTask } from "./lib/openNewTask";
import { closePeekToOrchestrator } from "./lib/orchestratorActions";
import { installOrchestratorSession } from "./lib/orchestratorSession";
import {
	requestCloseOrchestratorTab,
	tabPaneId,
	toggleOrchestratorFileSearch,
} from "./lib/orchestratorTabs";
import { switchToPane } from "./lib/paneLocation";
import { collectFilePaneIds, parseTabLayout } from "./lib/paneTree";
import { startPasteTray } from "./lib/pasteTray";
import { isMac } from "./lib/platform";
import { firePaneSlot } from "./lib/promptActionRegistry";
import {
	startRepeatingTasks,
	syncRepeatingTasks,
} from "./lib/repeatingTasksSync";
import { saveAllSnapshots } from "./lib/snapshotRegistry";
import {
	copyTerminalSelection,
	pasteIntoTerminal,
} from "./lib/terminalClipboard";
import { setAllTerminalsFontSize } from "./lib/terminalManager";
import { unsavedFilePaths } from "./lib/unsavedFiles";
import {
	saveAllUnsavedText,
	startUnsavedTextHandOver,
} from "./lib/unsavedText";
import { addWindowFocusListener } from "./lib/windowFocus";
import { cycleOpenedWorkspace } from "./lib/workspaceCycle";
import { isOrchestrator, workWorkspaces } from "./lib/workspaceKind";
import {
	addWorktreeTargetId,
	buildWorkspaceRows,
	flattenRowsToIds,
} from "./lib/worktreeGrouping";
import {
	rescanIfStale,
	useAgentRegistryStore,
} from "./stores/agentRegistryStore";
import {
	panesWantingAttention,
	useAgentSignalsStore,
} from "./stores/agentSignalsStore";
import { useContainerStore } from "./stores/containerStore";
import { useDevEnvironmentsStore } from "./stores/devEnvironmentsStore";
import { useExplorerStore } from "./stores/explorerStore";
import { confirmFileWindowsClean } from "./stores/fileWindowCloseConfirmStore";
import { useHostLinkStore } from "./stores/hostLinkStore";
import { startMachineLoad } from "./stores/machineLoadStore";
import { useNotesStore } from "./stores/notesStore";
import { useOrchestratorStore } from "./stores/orchestratorStore";
import {
	clearPaneClose,
	usePaneCloseConfirmStore,
} from "./stores/paneCloseConfirmStore";
import { useProfileStore } from "./stores/profileStore";
import {
	cancelProfileSwitch,
	confirmProfileSwitch,
	requestSwitchProfile,
	useProfileSwitchConfirmStore,
} from "./stores/profileSwitchConfirmStore";
import {
	usePromptActionStore,
	watchPromptActions,
} from "./stores/promptActionStore";
import { profilePrCounts, usePrStore } from "./stores/prStore";
import {
	decodeSubagentsByState,
	selectErrorAgentCount,
	selectErrorShellCount,
	selectIdleAgentCount,
	selectIdleShellCount,
	selectReadyAgentCount,
	selectSubagentsByState,
	selectWaitingAgentCount,
	selectWorkingAgentCount,
	selectWorkingShellCount,
	usePtyActivityStore,
} from "./stores/ptyActivityStore";
import {
	quietPanes,
	useRepeatingTasksStore,
} from "./stores/repeatingTasksStore";
import { useSettingsStore } from "./stores/settingsStore";
import {
	clearTabClose,
	useTabCloseConfirmStore,
} from "./stores/tabCloseConfirmStore";
import { useUnsavedTextStore } from "./stores/unsavedTextStore";
import { useUpdateStore } from "./stores/updateStore";
import { startWatchOffers } from "./stores/watchOfferStore";
import { useWindowUiStore, viewCovered } from "./stores/windowUiStore";
import { useWorkspaceGitStore } from "./stores/workspaceGitStore";
import { useWorkspaceStore } from "./stores/workspaceStore";
import { isRemovingWorkspace } from "./stores/worktreeRemovalStore";

// Matches the native macOS title bar height. The React Titlebar component
// renders a single-row strip of this exact height; all other layout (sidebar,
// OverviewBar, content) butts up against it with no gap.
const TITLEBAR_HEIGHT = isMac ? 28 : 0;

/** A sidebar hidden by the Fleet Console: zero width and clipped, but still
 *  mounted (see the note where it is used). */
const HIDDEN_SIDEBAR_STYLE: React.CSSProperties = {
	width: 0,
	overflow: "hidden",
};

/** Workspace-switch overlay. */
const SwitchingOverlay = memo(function SwitchingOverlay() {
	return (
		<div
			className="absolute inset-0 flex items-center justify-center z-50 pointer-events-none"
			style={{
				// Show the ambient gradient (matching the panes) instead of a flat
				// fill, so the workspace-switch loading screen blends in. Still
				// opaque, so it masks the layout swap underneath during the switch.
				background: "var(--ambient-glow-top), var(--bg-primary)",
				paddingTop: TITLEBAR_HEIGHT,
				isolation: "isolate",
				contain: "layout paint",
			}}
		>
			<div
				className="flex gap-[3px]"
				style={{ width: 27, height: 14, contain: "layout paint" }}
			>
				{[0, 1, 2, 3, 4].map((i) => (
					<div
						key={i}
						style={{
							width: 3,
							height: 14,
							borderRadius: 1,
							backgroundColor: "var(--accent)",
							willChange: "transform, opacity",
							animation: `terminal-bar-wave 1.2s ease-in-out ${i * 0.12}s infinite`,
						}}
					/>
				))}
			</div>
		</div>
	);
});

/** Subscribes to the stores feeding the Overview bar so App itself doesn't
 *  re-render on every agent-state transition. Each selector returns a
 *  primitive; Zustand's default Object.is equality bails re-render unless
 *  the specific count it watches has changed. */
const OverviewBarWired = memo(function OverviewBarWired() {
	// The Orchestrator workspace is not one of the user's (ADR-0057).
	const openedIds = usePtyActivityStore((s) => s.openedWorkspaceIds);
	const allWorkspaces = useWorkspaceStore((s) => s.workspaces);
	const openedWorkspaces = useMemo(
		() =>
			workWorkspaces(allWorkspaces).filter((w) => openedIds.has(w.id)).length,
		[allWorkspaces, openedIds],
	);
	const totalWorkspaces = useWorkspaceStore(
		(s) => workWorkspaces(s.workspaces).length,
	);
	const idleAgents = usePtyActivityStore(selectIdleAgentCount);
	const workingAgents = usePtyActivityStore(selectWorkingAgentCount);
	const waitingAgents = usePtyActivityStore(selectWaitingAgentCount);
	const readyAgents = usePtyActivityStore(selectReadyAgentCount);
	const errorAgents = usePtyActivityStore(selectErrorAgentCount);
	const subagentsKey = usePtyActivityStore(selectSubagentsByState);
	const subagentsByState = useMemo(
		() => decodeSubagentsByState(subagentsKey),
		[subagentsKey],
	);
	const idleShells = usePtyActivityStore(selectIdleShellCount);
	const workingShells = usePtyActivityStore(selectWorkingShellCount);
	const errorShells = usePtyActivityStore(selectErrorShellCount);
	// PR chips are Profile-scoped (ADR-0028) and derived on every read from the
	// poller's dataset plus the profile's repository set, so they can never drift
	// from the PR section they summarise.
	const reviewRequested = usePrStore((s) => s.reviewRequested);
	const minePrs = usePrStore((s) => s.mine);
	const profileRepoSlugs = usePrStore((s) => s.profileRepoSlugs);
	const repoSlugsResolved = usePrStore((s) => s.repoSlugsResolved);
	const { review: reviewRequestedPrs, mine: myOpenPrs } = useMemo(
		() =>
			profilePrCounts({
				reviewRequested,
				mine: minePrs,
				profileRepoSlugs,
			}),
		[reviewRequested, minePrs, profileRepoSlugs],
	);
	const showAgentWaiting = useSettingsStore((s) => s.agentHooksEnabled);
	const prPollingEnabled = useSettingsStore((s) => s.prPollEnabled);
	const statisticsOpen = useWindowUiStore((s) => s.statisticsOverlayOpen);
	const toggleStatistics = useWindowUiStore((s) => s.toggleStatisticsOverlay);
	const repeatingOpen = useWindowUiStore((s) => s.repeatingTasksOpen);
	const toggleRepeating = useWindowUiStore((s) => s.toggleRepeatingTasks);
	const fleetOpen = useWindowUiStore(
		(s) => s.fleetConsoleOpen && !viewCovered(s),
	);
	const toggleFleet = useWindowUiStore((s) => s.toggleFleetConsole);
	const orchestratorOpen = useWindowUiStore(
		(s) => s.orchestratorViewOpen && !viewCovered(s),
	);
	const toggleOrchestrator = useWindowUiStore((s) => s.toggleOrchestratorView);
	return (
		<OverviewBar
			openedWorkspaces={openedWorkspaces}
			totalWorkspaces={totalWorkspaces}
			idleAgents={idleAgents}
			workingAgents={workingAgents}
			subagentsByState={subagentsByState}
			waitingAgents={waitingAgents}
			readyAgents={readyAgents}
			errorAgents={errorAgents}
			idleShells={idleShells}
			workingShells={workingShells}
			errorShells={errorShells}
			reviewRequestedPrs={reviewRequestedPrs}
			myOpenPrs={myOpenPrs}
			prRepoSlugsResolved={repoSlugsResolved}
			prPollingEnabled={prPollingEnabled}
			showAgentWaiting={showAgentWaiting}
			statisticsOpen={statisticsOpen}
			onToggleStatistics={toggleStatistics}
			repeatingTasksOpen={repeatingOpen}
			onToggleRepeatingTasks={toggleRepeating}
			fleetConsoleOpen={fleetOpen}
			onToggleFleetConsole={toggleFleet}
			orchestratorViewOpen={orchestratorOpen}
			onToggleOrchestratorView={toggleOrchestrator}
		/>
	);
});

/** Memoized tab content — only re-renders when layoutJson string changes. */
const TabContent = memo(function TabContent({
	layoutJson,
	cwd,
	workspaceId,
}: {
	layoutJson: string;
	cwd: string;
	workspaceId: string;
}) {
	const layout = useMemo(() => parseTabLayout(layoutJson), [layoutJson]);

	if (!layout) return null;
	return (
		<ErrorBoundary
			fallback={(error, reset) => (
				<div
					className="flex flex-col items-center justify-center h-full w-full gap-3"
					style={{
						backgroundColor: "var(--bg-primary)",
						color: "var(--fg-secondary)",
					}}
				>
					<div
						className="flex flex-col items-center gap-2 p-5 rounded-lg max-w-sm text-center"
						style={{
							backgroundColor: "var(--bg-secondary)",
							border: "1px solid var(--border)",
						}}
					>
						<span
							style={{ color: "var(--error)", fontSize: 13, fontWeight: 600 }}
						>
							This tab couldn't be displayed
						</span>
						<span
							style={{ fontSize: 12, opacity: 0.7, wordBreak: "break-word" }}
						>
							{error.message || "Unknown render error"}
						</span>
						<button
							type="button"
							onClick={reset}
							style={{
								marginTop: 4,
								padding: "4px 14px",
								borderRadius: 4,
								background: "var(--accent)",
								color: "var(--bg-primary)",
								border: "none",
								fontSize: 12,
								cursor: "pointer",
								fontWeight: 500,
							}}
						>
							Retry
						</button>
						<span style={{ fontSize: 11, opacity: 0.5 }}>
							Try closing this tab or switching workspaces.
						</span>
					</div>
				</div>
			)}
		>
			<SplitContainer node={layout} cwd={cwd} workspaceId={workspaceId} />
		</ErrorBoundary>
	);
});

/** A pane close refused on the way (its backend went away, ADR-0097): the
 *  pane stays, and its controls say why. */
function warnPaneNotClosed(e: unknown): void {
	console.warn("[close] pane not closed", e);
}

export function App() {
	useWorkspace();
	useSystemReduceTransparency();
	useMissingFolderRefresh();
	useDemoBootstrap();
	useFileReloadWatcher();
	useFileWindowRestore();
	useFileWindowRaise();
	useGitDataSync();
	useIncomingSync();
	useWorktreeSync();
	useTerminalFileDrop();
	const workspaces = useWorkspaceStore((s) => s.workspaces);
	const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
	const activeTabByWorkspace = useWorkspaceStore((s) => s.activeTabByWorkspace);
	const setActiveTab = useWorkspaceStore((s) => s.setActiveTab);
	const createTab = useWorkspaceStore((s) => s.createTab);
	const renameTab = useWorkspaceStore((s) => s.renameTab);
	const reorderTabs = useWorkspaceStore((s) => s.reorderTabs);
	const focusedPaneId = useWorkspaceStore((s) => s.focusedPaneId);
	const {
		splitPaneWithPicker,
		splitPaneWithChoice,
		closePane,
		closePaneNow,
		navigatePane,
		cycleFocusedPane,
	} = useSplitPane();
	const [paletteOpen, setPaletteOpen] = useState(false);
	const [fileSearchOpen, setFileSearchOpen] = useState(false);
	const [navigatorOpen, setNavigatorOpen] = useState(false);
	const [openRemoteOpen, setOpenRemoteOpen] = useState(false);
	const createWorkspace = useWorkspaceStore((s) => s.createWorkspace);

	// LaunchPicker is shared for new-tab and split flows
	const [launchPicker, setLaunchPicker] = useState<
		| { purpose: "tab"; workspaceId: string }
		| { purpose: "split"; paneId: string; direction: "horizontal" | "vertical" }
		| null
	>(null);

	const [newWorkspaceOpen, setNewWorkspaceOpen] = useState(false);

	const requestNewTab = useCallback((workspaceId: string) => {
		setLaunchPicker({ purpose: "tab", workspaceId });
	}, []);

	const requestNewWorkspace = useCallback(() => {
		setNewWorkspaceOpen(true);
	}, []);

	const handleLaunchSelect = useCallback(
		(choice: LaunchChoice) => {
			const picker = launchPicker;
			if (!picker) return;
			const agent = choice.kind === "agent" ? choice.agent : undefined;
			if (picker.purpose === "tab") {
				createTab(picker.workspaceId, agent);
			} else {
				splitPaneWithChoice(picker.paneId, picker.direction, agent);
			}
		},
		[launchPicker, createTab, splitPaneWithChoice],
	);

	// Why the last New workspace was refused (its container could not be set up).
	const [createError, setCreateError] = useState<string | null>(null);
	const handleCreateWorkspace = useCallback(
		({
			name,
			folderPath,
			choice,
			location,
			container,
			containerOwner,
			machine,
		}: {
			name: string;
			folderPath: string;
			choice: LaunchChoice;
			location: { hostId: string; profileId: string } | null;
			container?: boolean;
			containerOwner?: string | null;
			machine?: string;
		}) => {
			const agent = choice.kind === "agent" ? choice.agent : undefined;
			createWorkspace(name, folderPath, agent, location ?? undefined, {
				container: !!container,
				containerOwner: container ? (containerOwner ?? null) : null,
			})
				.then(() => {
					// **Recent folders**: only a Workspace actually made counts.
					if (machine) {
						useSettingsStore.getState().noteRecentFolder(machine, folderPath);
					}
				})
				.catch((err) => {
					console.error("Failed to create workspace:", err);
					setCreateError(err instanceof Error ? err.message : String(err));
				});
		},
		[createWorkspace],
	);

	const {
		requestClose: requestCloseTerminalTab,
		dialogProps: closeTerminalTabDialogProps,
	} = useConfirmCloseTerminalTab();
	const {
		pendingPaneId: closePanePendingId,
		pendingLabel: closePaneLabel,
		pendingDirtyFileName: closePaneDirtyFileName,
		pendingBusy: closePaneBusy,
	} = usePaneCloseConfirmStore();
	const {
		pendingTabId: tabClosePendingId,
		pendingDirtyFileName: tabCloseDirtyFileName,
		pendingOnClean: tabCloseOnClean,
	} = useTabCloseConfirmStore();
	const pendingProfileSwitch = useProfileSwitchConfirmStore((s) => s.pending);

	const [appCloseRequested, setAppCloseRequested] = useState(false);
	// Confirm before closing a Window that has ≥1 Opened workspace (when no
	// unsaved files take precedence). See ADR-0016.
	// The message built when the close was requested, so the dialog names what
	// was busy at that moment rather than re-reading a moving store.
	const [workspaceCloseRequested, setWorkspaceCloseRequested] = useState<
		string | null
	>(null);
	const appWindowRef = useRef<ReturnType<typeof appWindow>>(null);
	const hostAway = useHostLinkStore((s) => s.link.state !== "online");
	const workspacesInitialized = useWorkspaceStore(
		(s) => s.workspacesInitialized,
	);
	const switchingWorkspaceId = useWorkspaceStore((s) => s.switchingWorkspaceId);
	const openedWorkspaceIds = usePtyActivityStore((s) => s.openedWorkspaceIds);
	const missingFolderIds = useWorkspaceStore((s) => s.missingFolderIds);
	// **Container workspaces** (ABIO-16): the Host's word on each container,
	// kept in step for as long as this Window lives.
	const containerInfos = useContainerStore((s) => s.byWorkspace);
	useEffect(() => startContainerSync(), []);
	// Active but not Opened: its folder is missing and nothing started
	// (ADR-0053). The panel takes the place of its panes.
	const missingActive =
		activeWorkspaceId &&
		missingFolderIds.has(activeWorkspaceId) &&
		!openedWorkspaceIds.has(activeWorkspaceId)
			? workspaces.find((w) => w.id === activeWorkspaceId)
			: undefined;
	// The Orchestrator workspace's panes. In the Orchestrator view: under its
	// top area, shown once it is ready, hidden while its Agent picker is up.
	// In the Workspace view: like any Workspace's (ADR-0106).
	const orchestratorViewOpen = useWindowUiStore((s) => s.orchestratorViewOpen);
	const orchestratorViewShown = useWindowUiStore(
		(s) => s.orchestratorViewOpen && !viewCovered(s),
	);
	const orchestratorReady = useOrchestratorStore(orchestratorPanesReady);
	const orchestratorPanesShown = orchestratorViewShown && orchestratorReady;
	const orchestratorPanesTop = useOrchestratorStore((s) => s.panesTop);
	// Both other views hide the sidebars (ADR-0040, ADR-0057).
	const sidebarsHidden = useWindowUiStore(
		(s) => s.fleetConsoleOpen || s.orchestratorViewOpen,
	);
	const newTaskRequest = useWindowUiStore((s) => s.newTaskRequest);

	// Lazy-mount tabs. Active tab mounts immediately; others mount after workspace
	// switch has painted so the new workspace feels instant.
	const [mountedTabIds, setMountedTabIds] = useState<Set<string>>(
		() => new Set(),
	);

	useEffect(() => {
		const targetWorkspaceId = switchingWorkspaceId ?? activeWorkspaceId;
		if (!targetWorkspaceId) return;
		const activeTabId = activeTabByWorkspace[targetWorkspaceId];
		if (!activeTabId) return;
		setMountedTabIds((prev) => {
			if (prev.has(activeTabId)) return prev;
			const next = new Set(prev);
			next.add(activeTabId);
			return next;
		});
	}, [activeWorkspaceId, switchingWorkspaceId, activeTabByWorkspace]);

	// A Workspace opened without being activated — from the Fleet Console, or
	// by New agent there — still gets its active Tab mounted (hidden, in the
	// layered stack), so it is opened *entirely*: its terminals are drawn and
	// their PTYs start, its remembered Agents relaunch in place, and its status
	// icons have statuses to show. Without this only the panes the Console
	// itself drew ever started, and a Workspace with no Agents had no PTYs at
	// all. Deferred a frame, like the other background mounts.
	useEffect(() => {
		const missing: string[] = [];
		for (const id of openedWorkspaceIds) {
			const tabId = activeTabByWorkspace[id];
			if (tabId && !mountedTabIds.has(tabId)) missing.push(tabId);
		}
		if (missing.length === 0) return;
		const rafId = requestAnimationFrame(() => {
			setMountedTabIds((prev) => {
				const next = new Set(prev);
				for (const t of missing) next.add(t);
				return next;
			});
		});
		return () => cancelAnimationFrame(rafId);
	}, [openedWorkspaceIds, activeTabByWorkspace, mountedTabIds]);

	useEffect(() => {
		if (switchingWorkspaceId !== null) return;
		if (!activeWorkspaceId) return;
		const workspace = workspaces.find((w) => w.id === activeWorkspaceId);
		if (!workspace) return;
		const hasUnmounted = workspace.tabs.some((t) => !mountedTabIds.has(t.id));
		if (!hasUnmounted) return;
		const rafId = requestAnimationFrame(() => {
			setMountedTabIds((prev) => {
				const next = new Set(prev);
				for (const t of workspace.tabs) next.add(t.id);
				return next;
			});
		});
		return () => cancelAnimationFrame(rafId);
	}, [activeWorkspaceId, switchingWorkspaceId, workspaces, mountedTabIds]);

	useEffect(() => {
		const cleanup = initKeybindings();
		return cleanup;
	}, []);

	// Push the Shortcut Overrides into the keymap, every open Monaco and the
	// native menu — now, and again whenever they change (including a change
	// made in another Window, which arrives through the settings broadcast).
	// Pushed from here because `keybindings.ts` must not import the store.
	useEffect(() => {
		let lastAccelerator: string | null | undefined;
		const apply = (overrides: KeybindingOverrides) => {
			setKeybindingOverrides(overrides);
			applyMonacoOverrides(overrides);
			const chord = effectiveChord("open-settings", overrides);
			const accelerator = chord ? toTauriAccelerator(chord, isMac) : null;
			if (accelerator === lastAccelerator) return;
			lastAccelerator = accelerator;
			appMenu.setSettingsAccelerator(accelerator).catch((err) => {
				// Forget it, so the next change retries rather than matching.
				lastAccelerator = undefined;
				console.error("[keymap] setting the menu accelerator failed:", err);
			});
		};
		apply(useSettingsStore.getState().keybindingOverrides);
		return useSettingsStore.subscribe((state, prev) => {
			if (state.keybindingOverrides !== prev.keybindingOverrides) {
				apply(state.keybindingOverrides);
			}
		});
	}, []);

	useEffect(() => installFocusSweep(), []);

	// Per-Workspace Notes: load the active workspace's note, and flush the
	// previous one's pending edit before swapping (the editor only debounces).
	const prevNoteWorkspaceId = useRef<string | null>(null);
	useEffect(() => {
		const prev = prevNoteWorkspaceId.current;
		if (prev && prev !== activeWorkspaceId) {
			useNotesStore
				.getState()
				.flushNote(prev)
				.catch(() => {});
		}
		if (activeWorkspaceId) {
			useNotesStore
				.getState()
				.loadNote(activeWorkspaceId)
				.catch(() => {});
		}
		prevNoteWorkspaceId.current = activeWorkspaceId;
	}, [activeWorkspaceId]);

	// Flush the active note on window close so the last keystroke survives quit.
	useEffect(() => {
		const flush = () => {
			const id = useWorkspaceStore.getState().activeWorkspaceId;
			if (id)
				useNotesStore
					.getState()
					.flushNote(id)
					.catch(() => {});
		};
		window.addEventListener("beforeunload", flush);
		return () => window.removeEventListener("beforeunload", flush);
	}, []);

	// Detect installed dev environments once at startup.
	useEffect(() => {
		useDevEnvironmentsStore.getState().load();
	}, []);

	// In-app updater: the Rust background loop checks and emits `update-available`
	// to the focused Window; download progress streams in while staging. The
	// UpdatePrompt renders from useUpdateStore. See ADR-0014.
	useEffect(() => {
		// Adopt whatever the app-global Rust state already holds — another Window
		// may have downloaded before this one existed. Suppression applies: the
		// prompt is a notification, so "Later"/"Skip" must still silence it.
		useUpdateStore.getState().hydrate({ respectSuppression: true });
		const unlistenAvailable = updates.onUpdateAvailable((info) => {
			useUpdateStore.getState().setAvailable(info);
		});
		const unlistenProgress = updates.onDownloadProgress(
			({ downloaded, total }) => {
				useUpdateStore.getState().setProgress(downloaded, total);
			},
		);
		// "You're now on Abundio X", emitted by Rust to one Window on the first
		// launch after an upgrade. See ADR-0036.
		const unlistenWhatsNew = updates.onWhatsNew((note) => {
			useUpdateStore.getState().setWhatsNew(note);
		});
		return () => {
			unlistenAvailable.then((fn) => fn()).catch(() => {});
			unlistenProgress.then((fn) => fn()).catch(() => {});
			unlistenWhatsNew.then((fn) => fn()).catch(() => {});
		};
	}, []);

	// Scan `$PATH` for installed agent CLIs once at startup and, on a genuinely
	// new install, seed the per-Agent Watched toggles from the result so the
	// launch menus describe this machine instead of listing all eight built-ins.
	//
	// The order is load-bearing: **scan → claim → seed → commit**. Claiming
	// before the scan has found something would burn the one-time claim on a
	// login shell that timed out; committing before the seed has landed would
	// burn it on a seed that never happened. Nothing reaches disk until the
	// toggles are actually set, so any failure in between simply leaves the
	// claim for the next launch. See ADR-0037.
	// This computer's Host settings (ADR-0064) move from the app's own
	// storage into its database, once: the first local Window to find none
	// there writes the values the app has (phase 10d-1). A failed read waits
	// for the next start; a remote Window's Host seeds its own.
	useEffect(() => {
		void (async () => {
			if (await hostsApi.remoteProfileForWindow().catch(() => null)) return;
			const have = await hostSettingsApi.get().catch(() => undefined);
			if (have === undefined) return;
			// Session resume became a Host setting later (ADR-0100): a record
			// from before gets this computer's value, once.
			if (have && have.resumeAgentSessions != null) return;
			const { resumeAgentSessions } = useSettingsStore.getState();
			await hostSettingsApi
				.set(
					have
						? { ...have, resumeAgentSessions }
						: hostSettingsFromApp(useSettingsStore.getState()),
				)
				.then(() =>
					console.info(
						"[host settings] this computer's moved into its database",
					),
				)
				.catch((e) =>
					console.warn("[host settings] cannot write this computer's", e),
				);
		})();
	}, []);

	// Coming to the front, scan again if the last scan is old: an Agent
	// installed meanwhile (in a pane, on a Host) shows up without a restart.
	useEffect(
		() =>
			addWindowFocusListener((focused) => {
				if (!focused) return;
				rescanIfStale(useSettingsStore.getState().agents.map((a) => a.command));
			}),
		[],
	);

	useEffect(() => {
		const settings = useSettingsStore.getState();
		const registry = useAgentRegistryStore.getState();
		registry
			.load(settings.agents.map((a) => a.command))
			.then(async () => {
				// The Agent list is this computer's (every Window shares it): a
				// remote Window's scan is its Host's, which must never switch this
				// computer's Agents on or off (phase 10).
				if (await hostsApi.remoteProfileForWindow().catch(() => null)) return;
				const { installedCommands: installed, scannedCommands: scanned } =
					useAgentRegistryStore.getState();
				if (installed.size === 0) return;
				// Before the claim's early return: a converted retired built-in
				// is settled on every launch until it is, not only on the first.
				// Only on the real login-shell `$PATH`: a timed-out shell's
				// fallback scan can find Homebrew agents yet miss one in
				// `~/.local/bin`, and would un-Watch it.
				if (await agentRegistry.pathIsResolved()) {
					await useSettingsStore
						.getState()
						.pruneRetiredAgents(installed, scanned);
				}
				if (!(await agentRegistry.claimSeeding())) return;
				await useSettingsStore.getState().matchAgentsToInstalled(installed);
				await agentRegistry.commitSeeding();
			})
			.catch((err) => {
				// Must never take the app down with it. Nothing durable has been
				// written unless the commit itself succeeded, so the toggles stay
				// as they are and the next launch — which still holds the claim —
				// tries again.
				console.error("[agents] first-run seeding failed:", err);
			});
	}, []);

	// Agent Turn telemetry: wire the tracker to the activity store. Turns are
	// persisted only at finalize (always with an end time), so a crash/hard-quit
	// just drops the in-flight Turn — there are no half-written rows to recover.
	// See ADR-0018.
	useEffect(() => {
		initAgentTurnTracker();
	}, []);

	// Listen for split-with-picker events dispatched by useSplitPane
	useEffect(() => {
		const handler = (e: Event) => {
			const { paneId, direction } = (
				e as CustomEvent<{
					paneId: string;
					direction: "horizontal" | "vertical";
				}>
			).detail;
			setLaunchPicker({ purpose: "split", paneId, direction });
		};
		window.addEventListener("abundio:split-with-picker", handler);
		return () =>
			window.removeEventListener("abundio:split-with-picker", handler);
	}, []);

	const proceedWithClose = useCallback(async () => {
		const win = appWindowRef.current ?? appWindow();
		await Promise.race([
			// Best-effort: persist scrollback and flush any open agent Turns
			// (orphan recovery on next launch is the backstop if this races).
			Promise.all([saveAllSnapshots(), finalizeAllOpenTurns("app_quit")]),
			new Promise((r) => setTimeout(r, 2000)),
		]);
		win?.destroy();
	}, []);

	// Save terminal snapshots before the window closes
	useEffect(() => {
		// `null` outside Tauri (the browser demo): there is no OS window whose
		// close we could intercept, so skip the listener entirely.
		const win = appWindow();
		if (!win) return;
		appWindowRef.current = win;
		const unlisten = win.onCloseRequested(async (event) => {
			event.preventDefault();
			// File windows close with this Window; their unsaved edits live
			// in other webviews, so ask about them first (ADR-0046).
			const opened = [...usePtyActivityStore.getState().openedWorkspaceIds];
			if (!(await confirmFileWindowsClean(opened))) return;
			const dirtyPaneCount =
				Object.values(useExplorerStore.getState().filePanes).filter(
					(p) => p.isDirty,
				).length + useUnsavedTextStore.getState().entries.length;
			const counts = busyCounts(usePtyActivityStore.getState().activities);
			switch (decideWindowClose(dirtyPaneCount, hasBusyWork(counts))) {
				case "save-confirm":
					setAppCloseRequested(true);
					return;
				case "workspace-confirm": {
					const message = buildWindowCloseMessage(counts);
					// `null` would mean `hasBusyWork` and the wording had drifted
					// apart; close rather than show a dialog with a hole in it.
					if (message) {
						setWorkspaceCloseRequested(message);
						return;
					}
					await proceedWithClose();
					return;
				}
				default:
					await proceedWithClose();
			}
		});
		return () => {
			unlisten.then((fn) => fn());
		};
	}, [proceedWithClose]);

	// Mirror this Window's busy tally into Rust so the quit confirmation can sum
	// across all Windows. usePtyActivityStore is a vanilla store (no
	// subscribeWithSelector), so this listener intentionally runs on every PTY
	// tick — that's fine: the body is a tally plus three integer compares, and
	// the `last` guard means we only issue the IPC when the tuple actually
	// changes. Counts are far stabler than status transitions: panes flickering
	// between Idle and Working move a number only when one crosses a boundary.
	// See ADR-0034 (superseding ADR-0016's Opened-workspace count).
	useEffect(() => {
		let last = "";
		const report = (counts: BusyCounts) => {
			const key = `${counts.working}/${counts.waiting}/${counts.commands}`;
			if (key === last) return;
			last = key;
			windowSession.reportBusyCounts(counts).catch(() => {});
		};
		report(busyCounts(usePtyActivityStore.getState().activities));
		return usePtyActivityStore.subscribe((state) => {
			report(busyCounts(state.activities));
		});
	}, []);

	// Mirror this Window's share of the **Attention count** into Rust, which
	// sums every Window's share and draws the **App icon badge**. A disabled
	// badge reports 0; the setting syncs to every Window, so all of them do.
	// Same shape as the busy tally above: runs on every PTY tick, sends only
	// when the number changes.
	useEffect(() => {
		const report = createAttentionReporter(
			() => useSettingsStore.getState().appIconBadgeEnabled,
			() => usePtyActivityStore.getState().activities,
			(count) => {
				windowSession.reportAttentionCount(count).catch(() => {});
			},
			() => {
				const map = usePtyActivityStore.getState().panePtyMap;
				return [...panesWantingAttention(useAgentSignalsStore.getState())].map(
					(paneId) => map[paneId] ?? `pane:${paneId}`,
				);
			},
			() => {
				const map = usePtyActivityStore.getState().panePtyMap;
				return new Set(
					[...quietPanes(useRepeatingTasksStore.getState())].map(
						(paneId) => map[paneId],
					),
				);
			},
		);
		report();
		const unsubPty = usePtyActivityStore.subscribe(report);
		const unsubSettings = useSettingsStore.subscribe(report);
		const unsubSignals = useAgentSignalsStore.subscribe(report);
		const unsubRepeating = useRepeatingTasksStore.subscribe(report);
		return () => {
			unsubPty();
			unsubSettings();
			unsubSignals();
			unsubRepeating();
		};
	}, []);

	// Mirror this Window's unsaved File panes into Rust for the quit
	// confirmation, and answer its Save and Quit by saving all of them.
	useEffect(() => {
		let last = "";
		const report = () => {
			const paths = [
				...new Set([
					...unsavedFilePaths(useExplorerStore.getState().filePanes),
					...useUnsavedTextStore.getState().entries.map((t) => t.filePath),
				]),
			].sort();
			const key = paths.join("\n");
			if (key === last) return;
			last = key;
			windowSession.reportUnsavedFiles(paths).catch(() => {});
		};
		report();
		const unsubscribe = useExplorerStore.subscribe(report);
		const unsubscribeKept = useUnsavedTextStore.subscribe(report);
		const stopHandOver = startUnsavedTextHandOver();
		const unlisten = windowSession.onSaveAllBeforeQuit(() => {
			const explorer = useExplorerStore.getState();
			for (const [paneId, pane] of Object.entries(explorer.filePanes)) {
				if (pane.isDirty) {
					explorer.saveFile(paneId).catch((e) => {
						console.error("[quit] save failed:", e);
					});
				}
			}
			void saveAllUnsavedText();
		});
		return () => {
			unsubscribe();
			unsubscribeKept();
			stopHandOver();
			unlisten.then((fn) => fn()).catch(() => {});
		};
	}, []);

	// Settings menu is now handled entirely in Rust — it opens the singleton
	// `settings` window via window_management::open_or_focus_settings_window.
	// No frontend listener needed in profile windows for that path.

	// The Orchestrator session follows its view, per Profile (ADR-0057).
	const activeProfileId = useProfileStore((s) => s.activeProfileId);
	// A remote Window's Workspaces are all on its Host (phase 10f).
	const remoteHostId = useProfileStore((s) => s.remote?.hostId ?? null);
	// biome-ignore lint/correctness/useExhaustiveDependencies: re-installed for each Profile
	useEffect(() => {
		if (!workspacesInitialized) return;
		return installOrchestratorSession();
	}, [workspacesInitialized, activeProfileId]);

	// What this Profile's Agents show the user, some of it raised while no app
	// was here to see it (ADR-0100). A Joined profile's: `joinedStore`.
	useEffect(() => {
		if (!workspacesInitialized || !activeProfileId) return;
		void syncSignals(null, activeProfileId);
		void syncRepeatingTasks(null, activeProfileId);
	}, [workspacesInitialized, activeProfileId]);

	// Repeating tasks run on their Host; this Window only shows them
	// (ADR-0103).
	useEffect(() => startRepeatingTasks(), []);

	// Go ▸ Orchestrator in the native menu (ADR-0057).
	useEffect(() => {
		const unlisten = listenToThisWindow<void>("open-orchestrator", () => {
			useWindowUiStore.getState().setOrchestratorViewOpen(true);
		});
		return () => {
			unlisten.then((fn) => fn());
		};
	}, []);

	// Go ▸ Navigator… in the native menu. Rust aims it at one Window.
	useEffect(() => {
		const unlisten = listenToThisWindow<void>("open-navigator", () => {
			setPaletteOpen(false);
			setFileSearchOpen(false);
			setNavigatorOpen(true);
		});
		return () => {
			unlisten.then((fn) => fn());
		};
	}, []);

	// File ▸ Open Remote Profile… (phase 7d, development builds). Rust aims
	// it at one Window.
	useEffect(() => {
		const unlisten = listenToThisWindow<void>("open-remote-profile", () =>
			setOpenRemoteOpen(true),
		);
		return () => {
			unlisten.then((fn) => fn());
		};
	}, []);

	// Agent control (ADR-0054): `abundio` calls from this Window's panes.
	useEffect(() => startAgentControl(), []);
	useEffect(() => startPasteTray(), []);

	// The Agents a typed command can start, for Rust's shell integration.
	useEffect(() => startAgentCommandsSync(), []);
	useEffect(() => startWatchOffers(), []);
	// This computer's and every joined Host's machine load (ADR-0011 amendment).
	useEffect(() => startMachineLoad(), []);
	// This computer's Host settings follow its app settings (ADR-0064).
	useEffect(() => startHostSettingsMirror(), []);

	// Listen for native menu "Switch Profile" submenu clicks.
	useEffect(() => {
		const unlisten = listenToThisWindow<string>(
			"switch-profile-request",
			(event) => {
				requestSwitchProfile(event.payload).catch(() => {});
			},
		);
		return () => {
			unlisten.then((fn) => fn());
		};
	}, []);

	// Refresh the ownership map whenever any window opens/closes/switches
	// profile so the Settings panel's disabled-states stay accurate.
	useEffect(() => {
		const refresh = () => {
			useProfileStore
				.getState()
				.refreshOwnershipMap()
				.catch(() => {});
		};
		const unlisten = listen("profile-ownership-changed", refresh);
		return () => {
			unlisten.then((fn) => fn());
		};
	}, []);

	// Prompt actions live in SQLite, not settingsStore (ADR-0039), so each root
	// loads them itself and subscribes to the payload-free change broadcast.
	// Tauri events do not propagate between webview roots, so App and
	// SettingsApp each need their own listener.
	useEffect(() => {
		void usePromptActionStore.getState().load();
		const unwatch = watchPromptActions();
		return () => {
			unwatch.then((fn) => fn()).catch(() => {});
		};
	}, []);

	// A profile rename (or create/delete/reorder) in any window — typically
	// the Settings window — needs to update this window's profile list AND
	// re-apply the window title from the (possibly renamed) active profile.
	useEffect(() => {
		const unlisten = listen("profiles-changed", () => {
			useProfileStore
				.getState()
				.refreshProfiles()
				.catch(() => {});
		});
		return () => {
			unlisten.then((fn) => fn());
		};
	}, []);

	useEffect(() => {
		registerAction(
			"split-horizontal",
			paneLayoutOnly(() => {
				const paneId = useWorkspaceStore.getState().focusedPaneId;
				if (paneId) splitPaneWithPicker(paneId, "horizontal");
			}),
		);
		registerAction(
			"split-vertical",
			paneLayoutOnly(() => {
				const paneId = useWorkspaceStore.getState().focusedPaneId;
				if (paneId) splitPaneWithPicker(paneId, "vertical");
			}),
		);
		registerAction("close-pane", () => {
			// The Peek borrows another Workspace's Agent: Close pane closes the
			// Peek, never that Agent's pane.
			if (focusedPeekPaneId()) {
				closePeekToOrchestrator();
				return;
			}
			const paneId = targetPaneId();
			if (paneId) closePane(paneId);
		});
		registerAction("copy", () => {
			const paneId = targetPaneId();
			if (paneId) copyTerminalSelection(paneId);
		});
		registerAction("paste", () => {
			const paneId = targetPaneId();
			if (paneId) void pasteIntoTerminal(paneId);
		});
		// Action bar position numbers. Resolved against the focused pane, because
		// the number names a slot in *that* pane's bar (see promptActionRegistry).
		for (let n = 1; n <= 9; n++) {
			registerAction(
				`prompt-action-${n}` as Parameters<typeof registerAction>[0],
				() => firePaneSlot(targetPaneId(), n, false),
			);
		}
		// In the Fleet Console, Directional move and Pane cycle walk the grid.
		const move = (dir: "up" | "down" | "left" | "right") => () =>
			fleetConsoleShowing() ? navigateFleet(dir) : navigatePane(dir);
		registerAction("navigate-up", move("up"));
		registerAction("navigate-down", move("down"));
		registerAction("navigate-left", move("left"));
		registerAction("navigate-right", move("right"));
		// Workspace cycle: Opened workspaces only, in Left sidebar order.
		const cycleWorkspace = (step: 1 | -1) => {
			const ws = useWorkspaceStore.getState();
			const order = flattenRowsToIds(
				buildWorkspaceRows(
					ws.workspaces,
					useWorkspaceGitStore.getState().worktreeFacts,
				),
			);
			// Step from a switch still in flight, so a held key keeps advancing.
			const target = cycleOpenedWorkspace(
				order,
				// A Removing worktree is skipped (ADR-0068).
				new Set(
					[...usePtyActivityStore.getState().openedWorkspaceIds].filter(
						(id) => !isRemovingWorkspace(id),
					),
				),
				ws.switchingWorkspaceId ?? ws.activeWorkspaceId,
				step,
			);
			if (target) ws.beginWorkspaceSwitch(target);
		};
		registerAction(
			"add-worktree",
			workspaceViewOnly(() => {
				const ws = useWorkspaceStore.getState();
				const target = addWorktreeTargetId(
					ws.workspaces,
					useWorkspaceGitStore.getState().worktreeFacts,
					ws.activeWorkspaceId,
				);
				if (target) useWindowUiStore.getState().requestAddWorktree(target);
			}),
		);
		registerAction(
			"next-workspace",
			workspaceViewOnly(() => cycleWorkspace(1)),
		);
		registerAction(
			"prev-workspace",
			workspaceViewOnly(() => cycleWorkspace(-1)),
		);
		// Agent cycle: Handle order, wrapping. Switch to in the Workspace view;
		// the Focused tile in the Fleet Console.
		registerAction("next-agent", () => cycleAgent(1));
		registerAction("prev-agent", () => cycleAgent(-1));
		registerAction("next-pane", () =>
			fleetConsoleShowing() ? cycleFleet(1) : cycleFocusedPane(1),
		);
		registerAction("prev-pane", () =>
			fleetConsoleShowing() ? cycleFleet(-1) : cycleFocusedPane(-1),
		);
		registerAction("command-palette", () => {
			setFileSearchOpen(false);
			setNavigatorOpen(false);
			setPaletteOpen((v) => !v);
		});
		// Works in the Fleet Console too: picking a row leaves it (Switch to).
		registerAction("open-navigator", () => {
			setPaletteOpen(false);
			setFileSearchOpen(false);
			setNavigatorOpen((v) => !v);
		});
		registerAction("open-file-search", () => {
			// In the Orchestrator view: every Workspace's files, opened in an
			// Orchestrator tab (ADR-0058).
			if (orchestratorViewShowing()) {
				setPaletteOpen(false);
				setNavigatorOpen(false);
				toggleOrchestratorFileSearch();
				return;
			}
			workspaceViewOnly(() => {
				setPaletteOpen(false);
				setNavigatorOpen(false);
				setFileSearchOpen((v) => !v);
			})();
		});
		registerAction("open-settings", () => {
			setPaletteOpen(false);
			// Settings is now a singleton OS window (ADR-0007). The Rust
			// command opens or focuses it; the panel renders inside that
			// dedicated window, not as a modal here.
			settingsWindow.open().catch(() => {});
		});
		registerAction("search-in-terminal", () => {
			// A file's Orchestrator tab, when that is where focus is: find in
			// its rendered markdown.
			const orch = useOrchestratorStore.getState();
			if (
				orchestratorViewShowing() &&
				orch.fileTabFocused &&
				orch.selectedTabId
			) {
				useWorkspaceStore
					.getState()
					.toggleSearch(tabPaneId(orch.selectedTabId));
				return;
			}
			useWorkspaceStore.getState().toggleSearch(targetPaneId());
		});
		registerAction(
			"new-tab",
			paneLayoutOnly(() => {
				const workspaceId = useWorkspaceStore.getState().activeWorkspaceId;
				if (workspaceId) requestNewTab(workspaceId);
			}),
		);
		registerAction("new-workspace", () => {
			requestNewWorkspace();
		});
		registerAction(
			"close-tab",
			paneLayoutOnly(() => {
				// A file's Orchestrator tab, when that is where focus is: it closes
				// (asking first about unsaved edits), not the Tab of the panes below.
				const orch = useOrchestratorStore.getState();
				if (
					orchestratorViewShowing() &&
					orch.fileTabFocused &&
					orch.selectedTabId
				) {
					requestCloseOrchestratorTab(orch.selectedTabId);
					return;
				}
				const tab = useWorkspaceStore.getState().getActiveTab();
				if (tab) requestCloseTerminalTab(tab.id);
			}),
		);
		registerAction(
			"next-tab",
			paneLayoutOnly(() => {
				const state = useWorkspaceStore.getState();
				const workspace = state.getActiveWorkspace();
				if (!workspace || workspace.tabs.length <= 1) return;
				const currentTabId = state.activeTabByWorkspace[workspace.id];
				const idx = workspace.tabs.findIndex((t) => t.id === currentTabId);
				const nextIdx = (idx + 1) % workspace.tabs.length;
				state.setActiveTab(workspace.id, workspace.tabs[nextIdx].id);
			}),
		);
		registerAction(
			"prev-tab",
			paneLayoutOnly(() => {
				const state = useWorkspaceStore.getState();
				const workspace = state.getActiveWorkspace();
				if (!workspace || workspace.tabs.length <= 1) return;
				const currentTabId = state.activeTabByWorkspace[workspace.id];
				const idx = workspace.tabs.findIndex((t) => t.id === currentTabId);
				const prevIdx =
					(idx - 1 + workspace.tabs.length) % workspace.tabs.length;
				state.setActiveTab(workspace.id, workspace.tabs[prevIdx].id);
			}),
		);
		registerAction("font-size-increase", () => {
			// In the Fleet Console the font keys step the Tile zoom instead.
			if (fleetConsoleShowing()) return stepTileZoom(1);
			const { fontSize, setFontSize } = useSettingsStore.getState();
			const newSize = Math.min(fontSize + 1, 32);
			setFontSize(newSize);
			setAllTerminalsFontSize(newSize);
		});
		registerAction("font-size-decrease", () => {
			if (fleetConsoleShowing()) return stepTileZoom(-1);
			const { fontSize, setFontSize } = useSettingsStore.getState();
			const newSize = Math.max(fontSize - 1, 8);
			setFontSize(newSize);
			setAllTerminalsFontSize(newSize);
		});
		registerAction(
			"save-file",
			paneLayoutOnly(() => {
				const explorer = useExplorerStore.getState();
				// A file in an Orchestrator tab, when that is where focus is.
				const orch = useOrchestratorStore.getState();
				if (
					orchestratorViewShowing() &&
					orch.fileTabFocused &&
					orch.selectedTabId
				) {
					explorer.saveFile(tabPaneId(orch.selectedTabId));
					return;
				}
				const focusedId = useWorkspaceStore.getState().focusedPaneId;
				if (focusedId && explorer.filePanes[focusedId]) {
					explorer.saveFile(focusedId);
					return;
				}
				// Focus is outside a file pane (e.g. a terminal) — save every dirty
				// file pane in the active tab so Cmd+S still works.
				const layout = useWorkspaceStore.getState().getActiveLayout();
				if (!layout) return;
				for (const pid of collectFilePaneIds(layout)) {
					if (explorer.filePanes[pid]?.isDirty) explorer.saveFile(pid);
				}
			}),
		);
		registerAction(
			"toggle-right-sidebar-git",
			workspaceViewOnly(() => {
				useWindowUiStore.getState().toggleRightSidebarTab("git");
			}),
		);
		registerAction(
			"toggle-right-sidebar-explorer",
			workspaceViewOnly(() => {
				useWindowUiStore.getState().toggleRightSidebarTab("explorer");
			}),
		);
		registerAction(
			"toggle-right-sidebar-notes",
			workspaceViewOnly(() => {
				useWindowUiStore.getState().toggleRightSidebarTab("notes");
			}),
		);
		registerAction("toggle-markdown-preview", () => {
			// A markdown File pane switches its view (ADR-0061); a Preview pane
			// closes. In the Orchestrator view, its focused file tab.
			if (fleetConsoleShowing()) return;
			const orch = useOrchestratorStore.getState();
			if (orchestratorViewShowing()) {
				if (orch.fileTabFocused && orch.selectedTabId) {
					toggleMarkdownView(tabPaneId(orch.selectedTabId));
				}
				return;
			}
			const paneId = useWorkspaceStore.getState().focusedPaneId;
			if (paneId && !toggleMarkdownView(paneId)) {
				void toggleMarkdownPreviewForPane(paneId);
			}
		});
		registerAction(
			"open-markdown-window",
			workspaceViewOnly(() => {
				const ws = useWorkspaceStore.getState();
				const paneId = ws.focusedPaneId;
				const workspaceId = ws.activeWorkspaceId;
				if (!paneId || !workspaceId) return;
				const target = fileWindowTargetForPane(
					paneId,
					ws.getActiveLayout(),
					useExplorerStore.getState().filePanes,
				);
				if (target) void openFileWindow(workspaceId, target);
			}),
		);
		registerAction(
			"search-in-workspace",
			workspaceViewOnly(() => {
				useWindowUiStore.getState().toggleRightSidebarTab("search");
			}),
		);
		// Fleet Console only: the gate leaves these keys to the terminal elsewhere.
		// The Fleet Console's Spotlight; while peeking in the Orchestrator view,
		// Switch to the peeked Agent instead.
		registerAction("fleet-spotlight", () => {
			const peek = useOrchestratorStore.getState().peekPaneId;
			if (!fleetConsoleShowing() && orchestratorViewShowing() && peek) {
				switchToPane(peek);
			} else {
				toggleFleetSpotlight();
			}
		});
		registerActionGate(
			"fleet-spotlight",
			() =>
				fleetConsoleShowing() ||
				(orchestratorViewShowing() &&
					useOrchestratorStore.getState().phase === "ready" &&
					useOrchestratorStore.getState().peekPaneId !== null),
		);
		registerAction("fleet-zoom-reset", () => stepTileZoom(0));
		registerActionGate("fleet-zoom-reset", fleetConsoleShowing);
		registerAction("new-task", () => {
			setPaletteOpen(false);
			setFileSearchOpen(false);
			openNewTask();
		});
		registerAction("toggle-fleet-console", () => {
			useWindowUiStore.getState().toggleFleetConsole();
		});
		registerAction("toggle-orchestrator-view", () => {
			useWindowUiStore.getState().toggleOrchestratorView();
		});
		registerAction("toggle-statistics-overlay", () => {
			useWindowUiStore.getState().toggleStatisticsOverlay();
		});
		registerAction("toggle-repeating-tasks", () => {
			useWindowUiStore.getState().toggleRepeatingTasks();
		});
	}, [
		splitPaneWithPicker,
		closePane,
		navigatePane,
		cycleFocusedPane,
		requestNewTab,
		requestNewWorkspace,
		requestCloseTerminalTab,
	]);

	// Derive the active file path for the OpenInDevEnvButton from the focused pane
	const activeFocusedFilePath = useMemo(() => {
		if (!focusedPaneId) return null;
		const pane = useExplorerStore.getState().filePanes[focusedPaneId];
		if (!pane || pane.fileType === "diff") return null;
		return pane.filePath;
	}, [focusedPaneId]);

	return (
		<div className="flex flex-col h-full w-full">
			{!workspacesInitialized && <AppLoader />}
			<Titlebar />
			<RemoteHostBanner />
			<JoinedUpdateBanner />
			<ServerRestartNotice />
			<div className="flex flex-1 min-h-0">
				{/* The Fleet Console hides both sidebars. They stay mounted — the
				    Left sidebar owns the Add worktree dialog the console hands off
				    to, and its fixed-position dialogs escape this clip. */}
				<div
					className="flex shrink-0"
					style={sidebarsHidden ? HIDDEN_SIDEBAR_STYLE : undefined}
				>
					<Sidebar
						titlebarHeight={TITLEBAR_HEIGHT}
						onRequestNewWorkspace={requestNewWorkspace}
					/>
				</div>
				<div
					className="flex-1 min-w-0 flex flex-col relative"
					style={{
						paddingTop: TITLEBAR_HEIGHT + OVERVIEW_BAR_HEIGHT,
						// Frozen while a remote Window's Host is away: what is
						// typed is dropped (`isHostOffline`), and it looks it.
						...(hostAway ? { opacity: 0.55, filter: "grayscale(0.6)" } : {}),
					}}
				>
					<div
						style={{
							position: "absolute",
							top: TITLEBAR_HEIGHT,
							left: 0,
							right: 0,
							zIndex: 40,
						}}
					>
						<OverviewBarWired />
					</div>
					{!activeWorkspaceId && (
						<div
							className="flex items-center justify-center flex-1 min-w-0 overflow-hidden px-4"
							style={{
								color: "var(--fg-secondary)",
								background: "var(--ambient-glow-top), var(--bg-primary)",
							}}
						>
							<div className="text-center max-w-full break-words">
								<div
									className="text-2xl mb-3 font-medium"
									style={{ color: "var(--accent)" }}
								>
									Abundio
								</div>
								<div className="text-base">
									{workspaces.length > 0
										? "Create or select a workspace to get started"
										: "Create a workspace to get started"}
								</div>
							</div>
						</div>
					)}
					{missingActive && <MissingFolderPanel workspace={missingActive} />}
					{workspaces
						.filter((w) => openedWorkspaceIds.has(w.id))
						.map((workspace) => {
							const isActive = workspace.id === activeWorkspaceId;
							const activeTabId = activeTabByWorkspace[workspace.id];
							// While the Orchestrator view is open, the Orchestrator
							// workspace is drawn under that view's top area, above the
							// view, and only while the view shows it (ADR-0057).
							const orchestrator = isOrchestrator(workspace);
							const inOrchestratorView = orchestrator && orchestratorViewOpen;
							const shown = inOrchestratorView
								? isActive && orchestratorPanesShown
								: isActive;
							return (
								<div
									key={workspace.id}
									data-workspace-active={isActive ? "true" : "false"}
									data-workspace-id={workspace.id}
									data-workspace-orchestrator={
										inOrchestratorView ? "" : undefined
									}
									className="absolute flex flex-col"
									style={{
										top:
											TITLEBAR_HEIGHT +
											OVERVIEW_BAR_HEIGHT +
											(inOrchestratorView ? orchestratorPanesTop : 0),
										left: 0,
										right: 0,
										bottom: 0,
										...(inOrchestratorView ? { zIndex: 26 } : {}),
										// Paint the ambient gradient on the whole region (tab bar +
										// content) so a single top-anchored glow runs through both;
										// the tab bar, tabs, and content area below are transparent
										// and reveal it.
										background: "var(--ambient-glow-top), var(--bg-primary)",
										visibility: shown ? "visible" : "hidden",
										pointerEvents: shown ? "auto" : "none",
									}}
								>
									<div
										className="flex items-end shrink-0"
										style={{
											height: 38,
											// Transparent so the gradient (painted on the parent) shows
											// through the tab bar; the TabBar strip is transparent too.
											backgroundColor: "transparent",
											gap: 8,
											paddingRight: 8,
										}}
									>
										<TabBar
											tabs={workspace.tabs}
											activeTabId={activeTabId}
											workspaceActive={isActive}
											onActivate={(tabId) => setActiveTab(workspace.id, tabId)}
											onClose={(tabId) => requestCloseTerminalTab(tabId)}
											onNew={() => requestNewTab(workspace.id)}
											onRename={(tabId, name) => renameTab(tabId, name)}
											onReorder={(ids) => reorderTabs(workspace.id, ids)}
										/>
										{!orchestrator && (
											<OpenInDevEnvButton
												hostId={workspace.joined?.hostId ?? remoteHostId}
												workspaceFolder={workspace.rootFolder}
												activeFilePath={isActive ? activeFocusedFilePath : null}
											/>
										)}
									</div>
									<div
										className="flex-1 min-h-0 relative"
										style={{
											// Transparent — the gradient is painted on the parent
											// workspace container so it spans the tab bar too.
											background: "transparent",
										}}
									>
										<TabPanels
											tabs={workspace.tabs.filter((t) =>
												mountedTabIds.has(t.id),
											)}
											activeId={activeTabId}
										>
											{(tab) => (
												<TabContent
													layoutJson={tab.layoutJson}
													cwd={workspace.rootFolder}
													workspaceId={workspace.id}
												/>
											)}
										</TabPanels>
										{/* Over the panes, which wait refused underneath
										    until the container runs (ABIO-16). */}
										{!orchestrator &&
											containerPanelShown(containerInfos[workspace.id]) && (
												<ContainerPanel
													workspace={workspace}
													info={containerInfos[workspace.id]}
												/>
											)}
									</div>
								</div>
							);
						})}
					{switchingWorkspaceId !== null && <SwitchingOverlay />}
					{/* Statistics overlay — covers the workspace stack (terminals stay
					    alive behind it via the portal registry) when open; renders null
					    otherwise. Sits below the Overview bar's z-40 so its toggle stays
					    clickable, above the workspace stack. See ADR-0018. */}
					<FleetConsole topOffset={TITLEBAR_HEIGHT + OVERVIEW_BAR_HEIGHT} />
					<OrchestratorView topOffset={TITLEBAR_HEIGHT + OVERVIEW_BAR_HEIGHT} />
					<StatisticsOverlay
						topOffset={TITLEBAR_HEIGHT + OVERVIEW_BAR_HEIGHT}
					/>
					<RepeatingTasksOverlay
						topOffset={TITLEBAR_HEIGHT + OVERVIEW_BAR_HEIGHT}
					/>
				</div>
				<div
					className="flex shrink-0"
					style={sidebarsHidden ? HIDDEN_SIDEBAR_STYLE : undefined}
				>
					<RightSidebar titlebarHeight={TITLEBAR_HEIGHT} />
				</div>
			</div>
			<StatusBar />
			<CommandPalette
				open={paletteOpen}
				onClose={() => setPaletteOpen(false)}
				onRequestNewWorkspace={requestNewWorkspace}
			/>
			<FileSearchPalette
				open={fileSearchOpen}
				onClose={() => setFileSearchOpen(false)}
			/>
			<Navigator open={navigatorOpen} onClose={() => setNavigatorOpen(false)} />
			<SshPromptHost />
			{openRemoteOpen && (
				<OpenRemoteProfileDialog onClose={() => setOpenRemoteOpen(false)} />
			)}
			{newTaskRequest && <NewTaskDialog request={newTaskRequest} />}
			<LaunchPicker
				isOpen={!!launchPicker}
				title={
					launchPicker?.purpose === "split"
						? "Split pane with…"
						: "Start a new session"
				}
				onClose={() => setLaunchPicker(null)}
				onSelect={handleLaunchSelect}
			/>
			<NewWorkspaceDialog
				isOpen={newWorkspaceOpen}
				onClose={() => setNewWorkspaceOpen(false)}
				onSubmit={handleCreateWorkspace}
			/>
			{/* Settings is now a dedicated OS-level window (label="settings"),
			    not a modal here. See ADR-0007 + SettingsApp.tsx. */}
			<TerminalPool />
			<ForwardNotices />
			<FileOpenDropOverlay />
			{closeTerminalTabDialogProps && (
				<ConfirmDialog {...closeTerminalTabDialogProps} />
			)}
			{createError && (
				<ConfirmDialog
					title="Workspace not created"
					message={createError}
					confirmLabel="OK"
					hideCancel
					onConfirm={() => setCreateError(null)}
					onCancel={() => setCreateError(null)}
				/>
			)}
			{closePanePendingId &&
				(closePaneDirtyFileName ? (
					<SaveConfirmDialog
						fileName={closePaneDirtyFileName}
						onSave={async () => {
							const id = closePanePendingId;
							clearPaneClose();
							await useExplorerStore.getState().saveFile(id);
							await closePaneNow(id).catch(warnPaneNotClosed);
						}}
						onDontSave={async () => {
							const id = closePanePendingId;
							clearPaneClose();
							await closePaneNow(id).catch(warnPaneNotClosed);
						}}
						onCancel={clearPaneClose}
					/>
				) : (
					<ConfirmDialog
						title="Close pane?"
						message={`Close ${closePaneLabel ?? "this pane"}?${closePaneBusy ? ` ${closePaneBusy}` : ""}`}
						confirmLabel="Close pane"
						confirmVariant="danger"
						onConfirm={() => {
							const id = closePanePendingId;
							clearPaneClose();
							closePaneNow(id).catch(warnPaneNotClosed);
						}}
						onCancel={clearPaneClose}
					/>
				))}
			<PullDialogs />
			<ClearFailureDialog />
			{pendingProfileSwitch && (
				<ConfirmDialog
					title={`Switch to "${pendingProfileSwitch.targetProfileName}"?`}
					message={`This will close ${pendingProfileSwitch.openedWorkspaceCount} opened workspace${pendingProfileSwitch.openedWorkspaceCount === 1 ? "" : "s"} in the current profile and terminate any running agents and PTY processes.`}
					confirmLabel="Switch profile"
					confirmVariant="danger"
					onConfirm={() => {
						confirmProfileSwitch().catch(() => {});
					}}
					onCancel={cancelProfileSwitch}
				/>
			)}
			{tabClosePendingId && tabCloseDirtyFileName && (
				<SaveConfirmDialog
					fileName={tabCloseDirtyFileName}
					onSave={async () => {
						const id = tabClosePendingId;
						const onClean = tabCloseOnClean;
						clearTabClose();
						const tab = useWorkspaceStore
							.getState()
							.workspaces.flatMap((w) => w.tabs)
							.find((t) => t.id === id);
						if (tab) {
							const layout = parseTabLayout(tab.layoutJson);
							if (layout) {
								const filePanes = useExplorerStore.getState().filePanes;
								const dirtyIds = collectFilePaneIds(layout).filter(
									(pid) => filePanes[pid]?.isDirty,
								);
								await Promise.all(
									dirtyIds.map((pid) =>
										useExplorerStore.getState().saveFile(pid),
									),
								);
							}
						}
						onClean?.();
					}}
					onDontSave={() => {
						const onClean = tabCloseOnClean;
						clearTabClose();
						onClean?.();
					}}
					onCancel={clearTabClose}
				/>
			)}
			{appCloseRequested &&
				(() => {
					const dirtyEntries = Object.entries(
						useExplorerStore.getState().filePanes,
					).filter(([, p]) => p.isDirty);
					const names = [
						...dirtyEntries.map(([, p]) => p.fileName ?? "file"),
						...useUnsavedTextStore.getState().entries.map((t) => t.fileName),
					];
					const name = names.length === 1 ? names[0] : `${names.length} files`;
					return (
						<SaveConfirmDialog
							fileName={name}
							onSave={async () => {
								await Promise.all(
									dirtyEntries.map(([paneId]) =>
										useExplorerStore.getState().saveFile(paneId),
									),
								);
								setAppCloseRequested(false);
								// One that cannot be saved without asking is asked about.
								if (!(await saveAllUnsavedText())) return;
								await proceedWithClose();
							}}
							onDontSave={async () => {
								setAppCloseRequested(false);
								await proceedWithClose();
							}}
							onCancel={() => setAppCloseRequested(false)}
						/>
					);
				})()}
			{workspaceCloseRequested && (
				<ConfirmDialog
					title="Close window?"
					message={workspaceCloseRequested}
					confirmLabel="Close window"
					confirmVariant="danger"
					onConfirm={() => {
						setWorkspaceCloseRequested(null);
						proceedWithClose().catch(() => {});
					}}
					onCancel={() => setWorkspaceCloseRequested(null)}
				/>
			)}
			<FileWindowCloseConfirmDialog />
			<UnsavedTextDialog />
			<DragPanePreview />
			<UpdatePrompt />
			<WhatsNewCard />
		</div>
	);
}

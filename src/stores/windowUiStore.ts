import { create } from "zustand";
import { persist } from "zustand/middleware";
import { currentWindowLabel } from "../lib/appWindow";
import {
	clampPeekExplorerWidth,
	clampPeekTerminalWidth,
	PEEK_EXPLORER_DEFAULT,
} from "../lib/orchestratorLayout";
import type { RepeatingTask } from "../lib/repeatingTasks";

/** Per-window UI state — collapse/expand of the left sidebar and the right
 *  sidebar, plus the right sidebar's active tab and PR-section collapsed
 *  state. Persisted to `localStorage` keyed by the window's Tauri label,
 *  so each application Window remembers its own layout independent of any
 *  other Window.
 *
 *  See ADR-0007 (per-Window state) and ADR-0010 (right sidebar as
 *  in-workspace toolbox). */

/** Whether Statistics or the Repeating tasks overview covers the view under
 *  it (the Fleet Console, the Orchestrator view or the Workspace view). */
export function viewCovered(s: {
	statisticsOverlayOpen: boolean;
	repeatingTasksOpen: boolean;
}): boolean {
	return s.statisticsOverlayOpen || s.repeatingTasksOpen;
}

/** The Fleet Console's grid: a preset of columns × *visible* rows (the row
 *  count sets tile height; more agents add rows and the grid scrolls), plus
 *  the divider positions. `null` ratios mean equal sizes. */
export interface FleetGrid {
	preset: "auto" | { columns: number; rows: number };
	colRatios: number[] | null;
	rowRatios: number[] | null;
	/** **Tile zoom**: tiles draw at the terminal font size times this. */
	zoom: number;
	/** The **Filmstrip**'s share of the width in **Spotlight**. */
	filmstripRatio: number;
}

export const TILE_ZOOM_DEFAULT = 0.75;
export const TILE_ZOOM_MIN = 0.5;
export const TILE_ZOOM_MAX = 1;
export const TILE_ZOOM_STEP = 0.05;
export const FILMSTRIP_DEFAULT = 1 / 3;

/** Clamp to the slider's range and snap to its steps. */
export function clampTileZoom(z: number): number {
	const snapped = Math.round(z / TILE_ZOOM_STEP) * TILE_ZOOM_STEP;
	return Math.min(TILE_ZOOM_MAX, Math.max(TILE_ZOOM_MIN, +snapped.toFixed(2)));
}

const DEFAULT_FLEET_GRID: FleetGrid = {
	preset: "auto",
	colRatios: null,
	rowRatios: null,
	zoom: TILE_ZOOM_DEFAULT,
	filmstripRatio: FILMSTRIP_DEFAULT,
};

export interface AddWorktreeRequest {
	workspaceId: string;
	agentId?: string;
	background?: boolean;
}

export type RightSidebarTab = "git" | "explorer" | "search" | "notes";

interface WindowUiState {
	sidebarCollapsed: boolean;
	rightSidebarOpen: boolean;
	rightSidebarActiveTab: RightSidebarTab;
	prSectionCollapsed: boolean;
	/** The **Commits** Anchored section's collapse state. */
	commitsSectionCollapsed: boolean;
	/** The Left sidebar's **Agents list** collapse state. */
	agentsListCollapsed: boolean;

	toggleSidebar: () => void;
	setSidebarCollapsed: (collapsed: boolean) => void;
	toggleRightSidebar: () => void;
	setRightSidebarOpen: (open: boolean) => void;
	setRightSidebarActiveTab: (tab: RightSidebarTab) => void;
	/** Smart toggle: if the sidebar is open and `tab` is already active, close
	 *  it; otherwise open the sidebar and switch to `tab`. This powers the
	 *  Cmd+Shift+G/E/F shortcuts so the same key both opens-and-switches and
	 *  closes when pressed again on the active tab. */
	toggleRightSidebarTab: (tab: RightSidebarTab) => void;
	togglePrSectionCollapsed: () => void;
	setPrSectionCollapsed: (collapsed: boolean) => void;
	toggleCommitsSectionCollapsed: () => void;
	toggleAgentsListCollapsed: () => void;

	/** Worktree sets whose Linked worktree rows are hidden in the Left sidebar
	 *  — **Folded sets**. Keyed by the set's git-derived `worktreeGroupKey`
	 *  (never a Workspace id: grouping itself is derived from git, see
	 *  ADR-0017). Per-Window like the sidebars, so two Windows showing the same
	 *  repository may disagree. Keys are never pruned: a key whose group is not
	 *  currently a rendered set simply has no effect, which is also what makes
	 *  the async git-facts window at launch a non-event. Deliberately *not*
	 *  called "collapsed" — that word means the sidebar itself is narrow. */
	foldedSetKeys: string[];
	toggleSetFolded: (groupKey: string) => void;
	/** The Workspace list's sections folded to their header: `local` and
	 *  `host:<id>` for each Joined profile (phase 10). Per Window, persisted. */
	foldedSectionKeys: string[];
	toggleSectionFolded: (key: string) => void;
	setSetFolded: (groupKey: string, folded: boolean) => void;
	/** The **Opened filter**: the Workspace list shows only the Opened
	 *  workspaces (and the Active one). Per Window, persisted, off by default. */
	openedWorkspacesOnly: boolean;
	toggleOpenedWorkspacesOnly: () => void;

	/** The Statistics overlay covers the workspace stack (terminals stay alive
	 *  behind it via the portal registry) and shows agent Turn stats for this
	 *  Window's Active profile. Per-Window, like the sidebars. See ADR-0018. */
	statisticsOverlayOpen: boolean;
	toggleStatisticsOverlay: () => void;
	setStatisticsOverlayOpen: (open: boolean) => void;
	/** The overview of **Repeating tasks** (ADR-0103): a view over the stack
	 *  as the Statistics overlay is, one of the two at a time. */
	repeatingTasksOpen: boolean;
	toggleRepeatingTasks: () => void;
	setRepeatingTasksOpen: (open: boolean) => void;
	/** The Workspaces its filter is narrowed to, by id; none: all. Emptied
	 *  when the overview closes. Not persisted. */
	repeatingTasksWorkspaceIds: string[];
	setRepeatingTasksWorkspaceIds: (ids: string[]) => void;
	/** The **Fleet Console** replaces everything between the Overview bar and
	 *  the Status bar with a grid of this Window's agent-mode panes. Persisted,
	 *  like every view: a Window reopens in the view it was left in (ADR-0057).
	 *  It and the Statistics overlay are mutually exclusive on screen: opening
	 *  Statistics covers the console, and closing Statistics reveals it again,
	 *  while opening the console closes Statistics. See ADR-0040. At most one
	 *  of `fleetConsoleOpen` and `orchestratorViewOpen` is true; both false is
	 *  the Workspace view. */
	fleetConsoleOpen: boolean;
	toggleFleetConsole: () => void;
	setFleetConsoleOpen: (open: boolean) => void;
	/** The **Orchestrator view** (ADR-0057): the Window's third view.
	 *  Persisted. Same relation to Statistics as the Fleet Console. */
	orchestratorViewOpen: boolean;
	toggleOrchestratorView: () => void;
	setOrchestratorViewOpen: (open: boolean) => void;
	/** Back to the **Workspace view** from either other view (Switch to). */
	showWorkspaceView: () => void;
	/** The Orchestrator view's split: the share of its height (below the tab
	 *  strip) the top area takes, two thirds by default, and whether that area is
	 *  collapsed to the tab strip. Per Window, persisted. */
	orchestratorTopRatio: number;
	orchestratorTopCollapsed: boolean;
	setOrchestratorTopRatio: (ratio: number) => void;
	toggleOrchestratorTopCollapsed: () => void;
	/** The **Peek explorer**: shown or hidden, and its width in px, as the
	 *  user last left them. Per Window, persisted. */
	peekExplorerOpen: boolean;
	peekExplorerWidth: number;
	togglePeekExplorer: () => void;
	setPeekExplorerWidth: (width: number) => void;
	/** The **Peek** terminal's width in px without the Peek explorer, as the
	 *  user last dragged the divider beside it; null (half the top area)
	 *  until then. Per Window, persisted. */
	peekTerminalWidth: number | null;
	setPeekTerminalWidth: (width: number) => void;
	/** The **Focused tile**: the console's own focus, separate from the
	 *  Workspace view's `focusedPaneId` so moving around the grid never
	 *  rearranges the view behind it. Not persisted. */
	focusedTileId: string | null;
	setFocusedTile: (paneId: string | null) => void;
	/** Panes the console is waiting on to become Agents — one it just started
	 *  an Agent in, or a just-opened Workspace's remembered Agents — keyed by
	 *  pane id, valued by when. They are shown as tiles *before* agent mode,
	 *  because a pending launch is typed only once its terminal has been drawn,
	 *  and a Tab that is not on screen is drawn nowhere else. */
	pendingTiles: Record<string, number>;
	/** Start an Agent's tile ahead of agent mode, and focus it. */
	expectFleetTile: (paneId: string) => void;
	/** The same for several panes, without moving focus. */
	expectFleetTiles: (paneIds: string[]) => void;
	/** Stop showing these panes unless they are Agents by now. */
	settleFleetTiles: (paneIds: string[]) => void;
	/** Remembered per Window: two monitors want different grids. */
	fleetGrid: FleetGrid;
	/** Choosing a preset resets the dividers to equal sizes. */
	setFleetPreset: (preset: FleetGrid["preset"]) => void;
	setFleetRatios: (
		colRatios: number[] | null,
		rowRatios: number[] | null,
	) => void;
	setTileZoom: (zoom: number) => void;
	setFilmstripRatio: (ratio: number) => void;
	/** The tile in **Spotlight**, or null for the grid. Kept across closing
	 *  and reopening the Console within a session, so Switch to and back
	 *  resumes where the user was; not persisted across launches. */
	spotlightTileId: string | null;
	/** The grid's scroll position when the Console last closed, restored when
	 *  it reopens. Session-only, like the spotlight. */
	fleetScrollTop: number;
	setSpotlight: (paneId: string | null) => void;
	/** A pending request, from the keyboard shortcut or the Fleet Console's
	 *  New agent, to open the Add worktree dialog for this main-worktree
	 *  Workspace. The Left sidebar owns the dialog (it stays mounted while the
	 *  console hides it), so it takes the request and clears it. `agentId`
	 *  pre-selects the Agent; `background` opens the new Workspace without
	 *  making it Active. Not persisted. */
	addWorktreeRequest: AddWorktreeRequest | null;
	requestAddWorktree: (
		workspaceId: string,
		opts?: { agentId?: string; background?: boolean },
	) => void;
	clearAddWorktreeRequest: () => void;
	/** The open **New task** dialog, or null. `workspaceId` is the Workspace
	 *  the user asked for (a sidebar row's, the Focused tile's), or null to
	 *  start on the Active one; `fromFleet` makes the dialog keep the Workspace
	 *  view as it is. Not persisted. */
	newTaskRequest: NewTaskRequest | null;
	requestNewTask: (request: NewTaskRequest) => void;
	closeNewTask: () => void;
}

export interface NewTaskRequest {
	workspaceId: string | null;
	fromFleet: boolean;
	/** Set when opened from **Add agent**'s chooser, which it returns to. */
	onBack?: () => void;
	/** The **Repeating task** to change, instead of starting a new one. */
	repeating?: RepeatingTask;
}

/** Orchestrator view split: default and limits of the top area's share.
 *  By default the top area takes two thirds, the Orchestrator's panes a
 *  third. */
export const ORCHESTRATOR_TOP_DEFAULT = 2 / 3;
export const ORCHESTRATOR_TOP_MIN = 0.1;
export const ORCHESTRATOR_TOP_MAX = 0.9;

const persistKey = `abundio-window-ui-${currentWindowLabel()}`;

export const useWindowUiStore = create<WindowUiState>()(
	persist(
		(set, get) => ({
			sidebarCollapsed: false,
			rightSidebarOpen: false,
			rightSidebarActiveTab: "git",
			prSectionCollapsed: false,
			commitsSectionCollapsed: false,
			agentsListCollapsed: false,
			toggleSidebar: () =>
				set((s) => ({ sidebarCollapsed: !s.sidebarCollapsed })),
			setSidebarCollapsed: (collapsed) => set({ sidebarCollapsed: collapsed }),
			toggleRightSidebar: () =>
				set((s) => ({ rightSidebarOpen: !s.rightSidebarOpen })),
			setRightSidebarOpen: (open) => set({ rightSidebarOpen: open }),
			setRightSidebarActiveTab: (rightSidebarActiveTab) =>
				set({ rightSidebarActiveTab }),
			toggleRightSidebarTab: (tab) => {
				const s = get();
				if (s.rightSidebarOpen && s.rightSidebarActiveTab === tab) {
					set({ rightSidebarOpen: false });
				} else {
					set({ rightSidebarOpen: true, rightSidebarActiveTab: tab });
				}
			},
			togglePrSectionCollapsed: () =>
				set((s) => ({ prSectionCollapsed: !s.prSectionCollapsed })),
			setPrSectionCollapsed: (collapsed) =>
				set({ prSectionCollapsed: collapsed }),
			toggleCommitsSectionCollapsed: () =>
				set((s) => ({ commitsSectionCollapsed: !s.commitsSectionCollapsed })),
			toggleAgentsListCollapsed: () =>
				set((s) => ({ agentsListCollapsed: !s.agentsListCollapsed })),
			foldedSectionKeys: [],
			toggleSectionFolded: (key) =>
				set((s) => ({
					foldedSectionKeys: s.foldedSectionKeys.includes(key)
						? s.foldedSectionKeys.filter((k) => k !== key)
						: [...s.foldedSectionKeys, key],
				})),
			foldedSetKeys: [],
			toggleSetFolded: (groupKey) =>
				set((s) => ({
					foldedSetKeys: s.foldedSetKeys.includes(groupKey)
						? s.foldedSetKeys.filter((k) => k !== groupKey)
						: [...s.foldedSetKeys, groupKey],
				})),
			setSetFolded: (groupKey, folded) =>
				set((s) => {
					const has = s.foldedSetKeys.includes(groupKey);
					if (has === folded) return s;
					return {
						foldedSetKeys: folded
							? [...s.foldedSetKeys, groupKey]
							: s.foldedSetKeys.filter((k) => k !== groupKey),
					};
				}),
			openedWorkspacesOnly: false,
			toggleOpenedWorkspacesOnly: () =>
				set((s) => ({ openedWorkspacesOnly: !s.openedWorkspacesOnly })),
			statisticsOverlayOpen: false,
			repeatingTasksOpen: false,
			toggleStatisticsOverlay: () =>
				set((s) => ({
					statisticsOverlayOpen: !s.statisticsOverlayOpen,
					repeatingTasksOpen: false,
				})),
			setStatisticsOverlayOpen: (open) =>
				set(
					open
						? { statisticsOverlayOpen: true, repeatingTasksOpen: false }
						: { statisticsOverlayOpen: false },
				),
			toggleRepeatingTasks: () =>
				set((s) => ({
					repeatingTasksOpen: !s.repeatingTasksOpen,
					statisticsOverlayOpen: false,
				})),
			setRepeatingTasksOpen: (open) =>
				set(
					open
						? { repeatingTasksOpen: true, statisticsOverlayOpen: false }
						: { repeatingTasksOpen: false },
				),
			repeatingTasksWorkspaceIds: [],
			setRepeatingTasksWorkspaceIds: (repeatingTasksWorkspaceIds) =>
				set({ repeatingTasksWorkspaceIds }),
			fleetConsoleOpen: false,
			toggleFleetConsole: () => {
				const s = get();
				// The button reads "show the console" while Statistics covers it.
				if (viewCovered(s) || !s.fleetConsoleOpen) {
					set({
						statisticsOverlayOpen: false,
						repeatingTasksOpen: false,
						fleetConsoleOpen: true,
						orchestratorViewOpen: false,
					});
				} else {
					set({ fleetConsoleOpen: false });
				}
			},
			orchestratorViewOpen: false,
			toggleOrchestratorView: () => {
				const s = get();
				if (viewCovered(s) || !s.orchestratorViewOpen) {
					set({
						statisticsOverlayOpen: false,
						repeatingTasksOpen: false,
						orchestratorViewOpen: true,
						fleetConsoleOpen: false,
					});
				} else {
					set({ orchestratorViewOpen: false });
				}
			},
			setOrchestratorViewOpen: (open) =>
				set(
					open
						? {
								orchestratorViewOpen: true,
								fleetConsoleOpen: false,
								statisticsOverlayOpen: false,
								repeatingTasksOpen: false,
							}
						: { orchestratorViewOpen: false },
				),
			showWorkspaceView: () =>
				set({
					fleetConsoleOpen: false,
					orchestratorViewOpen: false,
					statisticsOverlayOpen: false,
					repeatingTasksOpen: false,
				}),
			orchestratorTopRatio: ORCHESTRATOR_TOP_DEFAULT,
			orchestratorTopCollapsed: false,
			setOrchestratorTopRatio: (ratio) =>
				set({
					orchestratorTopRatio: Math.min(
						ORCHESTRATOR_TOP_MAX,
						Math.max(ORCHESTRATOR_TOP_MIN, ratio),
					),
				}),
			toggleOrchestratorTopCollapsed: () =>
				set((s) => ({ orchestratorTopCollapsed: !s.orchestratorTopCollapsed })),
			peekExplorerOpen: true,
			peekExplorerWidth: PEEK_EXPLORER_DEFAULT,
			togglePeekExplorer: () =>
				set((s) => ({ peekExplorerOpen: !s.peekExplorerOpen })),
			setPeekExplorerWidth: (width) =>
				set({ peekExplorerWidth: clampPeekExplorerWidth(width) }),
			peekTerminalWidth: null,
			setPeekTerminalWidth: (width) =>
				set({ peekTerminalWidth: clampPeekTerminalWidth(width) }),
			focusedTileId: null,
			setFocusedTile: (paneId) => set({ focusedTileId: paneId }),
			pendingTiles: {},
			expectFleetTile: (paneId) =>
				set((s) => ({
					focusedTileId: paneId,
					pendingTiles: { ...s.pendingTiles, [paneId]: Date.now() },
				})),
			expectFleetTiles: (paneIds) =>
				set((s) => {
					if (paneIds.length === 0) return s;
					const at = Date.now();
					const next = { ...s.pendingTiles };
					for (const id of paneIds) next[id] = at;
					return { pendingTiles: next };
				}),
			settleFleetTiles: (paneIds) =>
				set((s) => {
					const next = { ...s.pendingTiles };
					let changed = false;
					for (const id of paneIds) {
						if (id in next) {
							delete next[id];
							changed = true;
						}
					}
					return changed ? { pendingTiles: next } : s;
				}),
			fleetGrid: DEFAULT_FLEET_GRID,
			// Choosing a grid size is a request for the grid: it ends Spotlight.
			setFleetPreset: (preset) =>
				set((s) => ({
					fleetGrid: {
						...s.fleetGrid,
						preset,
						colRatios: null,
						rowRatios: null,
					},
					spotlightTileId: null,
				})),
			setTileZoom: (zoom) =>
				set((s) => ({
					fleetGrid: { ...s.fleetGrid, zoom: clampTileZoom(zoom) },
				})),
			setFilmstripRatio: (ratio) =>
				set((s) => ({
					fleetGrid: {
						...s.fleetGrid,
						filmstripRatio: Math.min(0.5, Math.max(0.12, ratio)),
					},
				})),
			spotlightTileId: null,
			fleetScrollTop: 0,
			setSpotlight: (paneId) => set({ spotlightTileId: paneId }),
			setFleetRatios: (colRatios, rowRatios) =>
				set((s) => ({ fleetGrid: { ...s.fleetGrid, colRatios, rowRatios } })),
			setFleetConsoleOpen: (open) =>
				set(
					open
						? {
								fleetConsoleOpen: true,
								orchestratorViewOpen: false,
								statisticsOverlayOpen: false,
								repeatingTasksOpen: false,
							}
						: { fleetConsoleOpen: false },
				),
			addWorktreeRequest: null,
			requestAddWorktree: (workspaceId, opts) =>
				set({ addWorktreeRequest: { workspaceId, ...opts } }),
			clearAddWorktreeRequest: () => set({ addWorktreeRequest: null }),
			newTaskRequest: null,
			requestNewTask: (newTaskRequest) => set({ newTaskRequest }),
			closeNewTask: () => set({ newTaskRequest: null }),
		}),
		{
			name: persistKey,
			version: 3,
			// biome-ignore lint/suspicious/noExplicitAny: persisted shape is opaque pre-migration
			migrate: (persistedState: any, version: number) => {
				if (!persistedState) return persistedState;
				let state = persistedState as Record<string, unknown>;
				// v1: gitPanelOpen → rightSidebarOpen (see ADR-0010).
				if (version < 1) {
					if (typeof state.gitPanelOpen === "boolean") {
						state = { ...state, rightSidebarOpen: state.gitPanelOpen };
					}
					const { gitPanelOpen: _drop, ...rest } = state;
					state = rest;
				}
				// v2: the Filmstrip default widened from 25% to a third. A stored
				// 0.25 is the old default, never dragged, so it follows the new one.
				if (version < 2) {
					const grid = state.fleetGrid as
						| { filmstripRatio?: number }
						| undefined;
					if (grid?.filmstripRatio === 0.25) {
						state = {
							...state,
							fleetGrid: { ...grid, filmstripRatio: FILMSTRIP_DEFAULT },
						};
					}
				}
				// v3: the Orchestrator view's top area widened from half to two
				// thirds. A stored 0.5 is the old default, never dragged, so it
				// follows the new one. A drag that landed on exactly half moves
				// too; that is rare and accepted, as in v2.
				if (version < 3 && state.orchestratorTopRatio === 0.5) {
					state = { ...state, orchestratorTopRatio: ORCHESTRATOR_TOP_DEFAULT };
				}
				return state;
			},
			// Fill fields a stored grid predates (zoom, filmstrip), rather than
			// letting the shallow default merge drop them.
			merge: (persisted, current) => {
				const p = (persisted ?? {}) as Partial<WindowUiState>;
				return {
					...current,
					...p,
					fleetGrid: { ...DEFAULT_FLEET_GRID, ...(p.fleetGrid ?? {}) },
				};
			},
			partialize: (s) => ({
				sidebarCollapsed: s.sidebarCollapsed,
				rightSidebarOpen: s.rightSidebarOpen,
				rightSidebarActiveTab: s.rightSidebarActiveTab,
				prSectionCollapsed: s.prSectionCollapsed,
				commitsSectionCollapsed: s.commitsSectionCollapsed,
				agentsListCollapsed: s.agentsListCollapsed,
				statisticsOverlayOpen: s.statisticsOverlayOpen,
				repeatingTasksOpen: s.repeatingTasksOpen,
				// Every view is restored on launch (ADR-0057).
				fleetConsoleOpen: s.fleetConsoleOpen,
				orchestratorViewOpen: s.orchestratorViewOpen,
				orchestratorTopRatio: s.orchestratorTopRatio,
				orchestratorTopCollapsed: s.orchestratorTopCollapsed,
				peekExplorerOpen: s.peekExplorerOpen,
				peekExplorerWidth: s.peekExplorerWidth,
				peekTerminalWidth: s.peekTerminalWidth,
				foldedSetKeys: s.foldedSetKeys,
				foldedSectionKeys: s.foldedSectionKeys,
				openedWorkspacesOnly: s.openedWorkspacesOnly,
				fleetGrid: s.fleetGrid,
			}),
		},
	),
);

/**
 * Which terminal panes hold a WebGL context. See ADR-0080 (and ADR-0041,
 * which it partly supersedes).
 *
 * xterm's WebGL and DOM renderers place glyphs slightly differently, so a pane
 * whose renderer changes on screen shows its text jump. The budget therefore
 * keeps as many recently viewed Tabs on the GPU as the cap allows (the **Warm
 * Tabs**), so most switches need no renderer change at all: first what the
 * view is about (the spotlighted tile in the **Fleet Console**, the **Peek** in
 * the Orchestrator view), then the visible Tab, then every other Tab in the
 * order the user last viewed it. While the Console is on screen, a pane shown
 * as a **Fleet tile** is left out (other than the spotlight), so the grid stays
 * on the DOM renderer as a whole.
 *
 * The cap is what ADR-0002's "every pane" lacked: Chromium allows 16 live
 * contexts per page and silently evicts the oldest past that, leaving its pane
 * a blank canvas. Building a context costs ~85 ms for one pane and ~260 ms for
 * eight (Chromium, including two frames), which is why the reconciler spreads
 * the loads over frames after a switch has painted.
 */

/**
 * Maximum simultaneous WebGL contexts across all terminal panes.
 *
 * Chromium evicts at 16 and Safari/WKWebView is not documented to be higher, so
 * this leaves headroom for anything else on the page that may want a context.
 */
export const MAX_WEBGL_CONTEXTS = 12;

/** How many viewed Tabs the recency list remembers. Far more than the cap can
 *  ever warm; only there so a long session's list cannot grow without end. */
export const RECENT_TABS_KEPT = 64;

interface TabLike {
	id: string;
	/** Pane ids of this tab's layout, in tree order. */
	paneIds: string[];
}

interface WorkspaceLike {
	id: string;
	tabs: TabLike[];
}

export interface TabRef {
	workspaceId: string;
	tabId: string;
}

export interface WebglBudgetInput {
	/** Every workspace known to this window, with its tabs' pane ids. */
	workspaces: WorkspaceLike[];
	/** Workspaces whose PTYs are alive — the only ones eligible at all. */
	openedWorkspaceIds: ReadonlySet<string>;
	/** The workspace on screen. */
	activeWorkspaceId: string | null;
	/** workspaceId → the tab on screen in it. */
	activeTabByWorkspace: Record<string, string>;
	/** Tabs most recently viewed first (`noteViewedTab`). It may name the
	 *  visible Tab, closed Workspaces and Tabs that no longer exist: those are
	 *  skipped. */
	recentTabs?: readonly TabRef[];
	/** Set while the Fleet Console is on screen: the spotlighted tile goes
	 *  first, and no other Fleet tile qualifies. */
	fleetConsole?: {
		spotlightPaneId: string | null;
		tilePaneIds: ReadonlySet<string>;
	} | null;
	/** Whether the recent Tabs are kept warm at all. False while the Window
	 *  is not focused: the cap is per Window but the browser's limit may be
	 *  shared by every Window, so only the Window being used keeps Warm Tabs. */
	warm?: boolean;
	/** The peeked pane, while the Orchestrator view is on screen. */
	peekPaneId?: string | null;
	/** Defaults to MAX_WEBGL_CONTEXTS; injectable for tests. */
	cap?: number;
}

/**
 * The recency list after `tab` became the visible Tab: it moves to the front.
 * Pure; returns the same list when `tab` is already first.
 */
export function noteViewedTab(
	recent: readonly TabRef[],
	tab: TabRef,
	keep = RECENT_TABS_KEPT,
): readonly TabRef[] {
	const first = recent[0];
	if (
		first &&
		first.workspaceId === tab.workspaceId &&
		first.tabId === tab.tabId
	)
		return recent;
	const rest = recent.filter(
		(t) => !(t.workspaceId === tab.workspaceId && t.tabId === tab.tabId),
	);
	return [tab, ...rest].slice(0, keep);
}

/**
 * The pane ids that should hold a WebGL context, best-first and capped.
 *
 * The spotlighted tile (Fleet Console) or the Peek (Orchestrator view); then
 * the visible Tab (the active workspace's active Tab, or its first Tab if that
 * id is stale); then the recent Tabs in recency order. Closed workspaces never
 * qualify. Order within a Tab is layout order.
 *
 * Deterministic and pure, so the reconciler's policy can be tested without a
 * browser — a WebGL context is exactly the thing jsdom cannot give us.
 */
export function pickWebglPanes(input: WebglBudgetInput): Set<string> {
	const {
		workspaces,
		openedWorkspaceIds,
		activeWorkspaceId,
		activeTabByWorkspace,
		recentTabs = [],
		warm = true,
		fleetConsole,
		peekPaneId,
		cap = MAX_WEBGL_CONTEXTS,
	} = input;

	const picked = new Set<string>();
	const add = (paneId: string): boolean => {
		if (picked.size >= cap) return false;
		picked.add(paneId);
		return true;
	};

	const first = fleetConsole ? fleetConsole.spotlightPaneId : peekPaneId;
	if (first) add(first);

	const findTab = (workspaceId: string, tabId?: string): TabLike | null => {
		if (!openedWorkspaceIds.has(workspaceId)) return null;
		const ws = workspaces.find((w) => w.id === workspaceId);
		if (!ws) return null;
		return ws.tabs.find((t) => t.id === tabId) ?? null;
	};

	const tabs: TabLike[] = [];
	if (activeWorkspaceId && openedWorkspaceIds.has(activeWorkspaceId)) {
		const ws = workspaces.find((w) => w.id === activeWorkspaceId);
		// activeTabByWorkspace is persisted and can name a closed tab: fall back
		// to the first, which is what the Workspace view shows then.
		const visible =
			findTab(activeWorkspaceId, activeTabByWorkspace[activeWorkspaceId]) ??
			ws?.tabs[0] ??
			null;
		if (visible) tabs.push(visible);
	}
	for (const ref of warm ? recentTabs : []) {
		const tab = findTab(ref.workspaceId, ref.tabId);
		if (tab && !tabs.includes(tab)) tabs.push(tab);
	}

	const tiles = fleetConsole?.tilePaneIds;
	for (const tab of tabs) {
		for (const paneId of tab.paneIds) {
			if (tiles?.has(paneId)) continue;
			if (!add(paneId)) return picked;
		}
	}
	return picked;
}

/**
 * The panes to free right now so `paneId` can take a context: when the cap is
 * full and `paneId` is in the budget, every loaded pane the budget no longer
 * covers. Those are the least recently viewed ones, since the budget is cut in
 * recency order. In the Workspace view that is never a visible pane, since
 * visible panes come first in the budget; in the Fleet Console a grid tile is
 * on screen yet outside the budget, so it can be freed here (and is redrawn on
 * the DOM renderer, hidden until it has drawn). Empty when there is room, or when `paneId` does not qualify.
 *
 * Projection asks for its pane's context at once; without this it was refused
 * whenever the panes being left still held the cap, because they give their
 * contexts up only in the deferred reconcile.
 */
export function panesToFreeFor(
	paneId: string,
	loaded: ReadonlySet<string>,
	budget: ReadonlySet<string>,
	cap = MAX_WEBGL_CONTEXTS,
): string[] {
	if (!budget.has(paneId) || loaded.has(paneId) || loaded.size < cap) return [];
	return [...loaded].filter((id) => !budget.has(id));
}

export interface WebglReconcilePlan {
	/** Panes to dispose, because they are no longer in the budget. */
	toUnload: string[];
	/** Panes to give a context, in priority order. */
	toLoad: string[];
}

/**
 * What to dispose and what to create to bring the live contexts in line with
 * the budget — the decision the reconciler in `terminalManager.ts` acts on.
 *
 * Unloading has to happen before loading, and this returning both halves is
 * what lets the caller honour that. When every slot is spoken for and the
 * budget moves elsewhere (switching to a workspace whose panes hold none), a
 * caller that interleaves the two would refuse each new pane — the cap is still
 * saturated at the moment it is asked — and then free the contexts afterwards,
 * ending with a visible workspace on the DOM renderer and nothing scheduled to
 * fix it.
 *
 * `toLoad` never exceeds what the cap leaves free after `toUnload` is applied,
 * and follows the budget's own order, so a binding cap spends its slots on the
 * active tab first.
 */
export function webglReconcilePlan(
	loaded: ReadonlySet<string>,
	budget: ReadonlySet<string>,
	cap = MAX_WEBGL_CONTEXTS,
): WebglReconcilePlan {
	const toUnload: string[] = [];
	for (const paneId of loaded) {
		if (!budget.has(paneId)) toUnload.push(paneId);
	}

	let free = cap - (loaded.size - toUnload.length);
	const toLoad: string[] = [];
	for (const paneId of budget) {
		if (free <= 0) break;
		if (loaded.has(paneId)) continue;
		toLoad.push(paneId);
		free--;
	}

	return { toUnload, toLoad };
}

export interface WebglLoadStep {
	/** Panes to give a context in this step, in priority order. */
	now: string[];
	/** Whether loadable panes remain for a later step. */
	more: boolean;
}

/**
 * One step of a reconcile that creates at most `maxLoads` contexts. Only the
 * panes that can take a context right now count: the budget is built from
 * every pane id in a layout, so it also names File panes and terminals that
 * don't exist yet. If those counted toward the step, a step whose first entry
 * was one would load nothing and still report more to do, every frame forever,
 * and the terminals after it would never get a context.
 */
export function webglLoadStep(
	toLoad: readonly string[],
	canLoad: (paneId: string) => boolean,
	maxLoads: number,
): WebglLoadStep {
	const pending = toLoad.filter(canLoad);
	const now = pending.slice(0, maxLoads);
	return { now, more: pending.length > now.length };
}

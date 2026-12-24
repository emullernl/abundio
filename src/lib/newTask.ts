// Pure decisions behind the **New task** dialog: which panes in a Workspace
// run an Agent, which one **Restart agent** targets, which Agent is picked by
// default, and which **Task destination** is shown. See GLOSSARY.md.

import type { PtyActivityEntry } from "../stores/ptyActivityStore";
import type { TaskDestinationPreference } from "../stores/settingsStore";
import { isTaskCapable } from "./agents";
import {
	collectAgentPanes,
	collectTerminalIds,
	parseTabLayout,
} from "./paneTree";
import type { CodingAgent, WorkspaceWithTabs } from "./types";

export type TaskDestination = TaskDestinationPreference;

/** A pane of the Workspace whose PTY is in agent mode right now. */
export interface AgentPane {
	paneId: string;
	tabId: string;
	tabName: string;
	/** Detected from the running process, else the id stamped on the layout. */
	agentId: string | undefined;
	/** Working or Waiting: restarting it would interrupt the user's work. */
	busy: "working" | "waiting" | null;
	/** No Agent runs there now: only the pane a **Repeating task** being
	 *  changed was saved with (`withTargetPane`). */
	stopped?: true;
}

export interface LiveAgentState {
	panePtyMap: Record<string, string>;
	agentPtyIds: Set<string>;
	detectedAgentIds: Record<string, string>;
	activities: Record<string, PtyActivityEntry>;
}

/** Every agent-mode pane of `ws`, in Tab then layout order. */
export function workspaceAgentPanes(
	ws: WorkspaceWithTabs,
	live: LiveAgentState,
): AgentPane[] {
	const out: AgentPane[] = [];
	for (const tab of ws.tabs) {
		const layout = parseTabLayout(tab.layoutJson);
		if (!layout) continue;
		const stamped = new Map(
			collectAgentPanes(layout).map((p) => [p.paneId, p.agentId]),
		);
		for (const paneId of collectTerminalIds(layout)) {
			const ptyId = live.panePtyMap[paneId];
			if (!ptyId || !live.agentPtyIds.has(ptyId)) continue;
			const state = live.activities[ptyId]?.state;
			out.push({
				paneId,
				tabId: tab.id,
				tabName: tab.name,
				agentId: live.detectedAgentIds[ptyId] ?? stamped.get(paneId),
				busy:
					state === "active"
						? "working"
						: state === "waiting"
							? "waiting"
							: null,
			});
		}
	}
	return out;
}

/** `panes` plus the pane a **Repeating task** being changed runs in, when it
 *  still exists but no Agent runs there now. */
export function withTargetPane(
	panes: AgentPane[],
	ws: Pick<WorkspaceWithTabs, "tabs">,
	task: { targetPaneId: string | null; agentId: string } | undefined,
): AgentPane[] {
	const paneId = task?.targetPaneId;
	if (!task || !paneId || panes.some((p) => p.paneId === paneId)) return panes;
	for (const tab of ws.tabs) {
		const layout = parseTabLayout(tab.layoutJson);
		if (!layout || !collectTerminalIds(layout).includes(paneId)) continue;
		return [
			...panes,
			{
				paneId,
				tabId: tab.id,
				tabName: tab.name,
				agentId: task.agentId,
				busy: null,
				stopped: true,
			},
		];
	}
	return panes;
}

/**
 * Why a **Repeating task** cannot run in a pane whose Agent is `agentId`, or
 * `null` when it can. `agents` is the list of the Workspace's Host.
 */
export function targetRefusal(
	agentId: string | undefined,
	agents: readonly CodingAgent[],
): string | null {
	const agent = agents.find((a) => a.id === agentId);
	if (!agent) return "Not recognised";
	if (!agent.enabled) return "Switched off in Settings";
	return isTaskCapable(agent) ? null : "Cannot take a task";
}

/**
 * The pane a **Repeating task** uses for its Runs. One that was picked (or
 * saved) is that one or nothing: when it cannot be used any more, no other is
 * taken in its place, because each Run ends the session there. With no pick,
 * the only pane that can be used; with several, `null` until the user picks.
 */
export function repeatTargetPane(
	panes: AgentPane[],
	pickedPaneId: string | null,
	agents: readonly CodingAgent[],
): AgentPane | null {
	const usable = panes.filter((p) => !targetRefusal(p.agentId, agents));
	if (pickedPaneId)
		return usable.find((p) => p.paneId === pickedPaneId) ?? null;
	return usable.length === 1 ? usable[0] : null;
}

/**
 * The pane **Restart agent** acts on without asking: the focused pane (or
 * Focused tile) if it runs an Agent, else the Workspace's only agent pane.
 * `null` with several candidates means the dialog shows a picker; with none,
 * Restart agent is unavailable.
 */
export function defaultRestartPane(
	panes: AgentPane[],
	focusedPaneId: string | null,
): AgentPane | null {
	const focused = panes.find((p) => p.paneId === focusedPaneId);
	if (focused) return focused;
	return panes.length === 1 ? panes[0] : null;
}

/**
 * The Agent pre-selected in the dialog: the first of `preferred` (the restart
 * target's Agent, then the Workspace's other running Agents) that can take a
 * Task, else the first Task-capable Agent. `offered` is already filtered to
 * Watched + Task-capable.
 */
export function defaultTaskAgentId(
	offered: CodingAgent[],
	preferred: (string | undefined)[],
): string | undefined {
	const ids = new Set(offered.map((a) => a.id));
	return preferred.find((id) => id && ids.has(id)) ?? offered[0]?.id;
}

/** The Agents New task offers: Watched and Task-capable. */
export function taskAgents(agents: CodingAgent[]): CodingAgent[] {
	return agents.filter((a) => a.enabled && isTaskCapable(a));
}

/**
 * The destination the dialog shows for a chosen one: that one, except that
 * it falls back to New tab when it is unavailable — Restart agent when the
 * Workspace runs no Agent, New worktree when it is not a git Workspace. The
 * fallback is shown, never saved — the preference changes only on an
 * explicit pick.
 */
export function initialDestination(
	chosen: TaskDestinationPreference,
	canRestart: boolean,
	canWorktree: boolean,
): TaskDestination {
	if (chosen === "restart" && !canRestart) return "newTab";
	if (chosen === "worktree" && !canWorktree) return "newTab";
	return chosen;
}

/**
 * Whether a chunk of a **New task** pane's output shows its setup failing:
 * the task script's `command_end` arrives before any `command_start`, so the
 * Agent never ran. Order within the chunk matters — a `command_start` first
 * means the Agent started and that `command_end` is its exit. See
 * `task_script` in `pty_manager.rs`.
 */
export function taskSetupFailed(
	awaitingTaskStart: boolean,
	commands: readonly { type: string }[],
): boolean {
	if (!awaitingTaskStart) return false;
	for (const c of commands) {
		if (c.type === "command_start") return false;
		if (c.type === "command_end") return true;
	}
	return false;
}

/** `../<repo>.worktrees/<branch with / as ->`, as Add worktree derives it. */
export function defaultWorktreeFolder(repo: string, branch: string): string {
	const slug = branch.replace(/\//g, "-");
	return slug ? `../${repo}.worktrees/${slug}` : "";
}

/**
 * Whether New task can launch through this shell: zsh or bash, matched on
 * the binary name as `pty_manager::detect_shell_type` does (ADR-0042).
 */
export function shellSupportsTasks(shellPath: string): boolean {
	const base = (shellPath.split(/[\\/]/).pop() ?? "").toLowerCase();
	return base.includes("zsh") || base.includes("bash");
}

/**
 * The picked issue as far as the dialog is concerned: only while the search
 * still shows it. A pick hidden by the filter must not be what Start uses —
 * the user would launch an issue they can no longer see.
 */
export function visibleIssue<T extends { number: number }>(
	picked: T | null,
	shown: T[],
): T | null {
	return picked && shown.some((i) => i.number === picked.number)
		? picked
		: null;
}

/**
 * The row an arrow key moves to. `current` is the highlighted row, or -1 when
 * nothing is: the first Down then lands on the first row rather than skipping
 * it. Clamped at both ends; `null` when the list is empty.
 */
export function stepIssueIndex(
	current: number,
	step: 1 | -1,
	count: number,
): number | null {
	if (count === 0) return null;
	if (current < 0) return step === 1 ? 0 : count - 1;
	return Math.max(0, Math.min(count - 1, current + step));
}

/**
 * The Workspace a **New task** dialog starts on. `editedId` is that of the
 * **Repeating task** being changed: always kept, it is fixed. `requestedId` is
 * one the user asked for (a sidebar row, the Orchestrator graph): kept also
 * with a **Missing folder** (ADR-0053), so the dialog can say why nothing
 * starts there. Else the Active workspace, else the first one that is listed
 * and has its folder. From the Fleet Console `requestedId` is only the Focused
 * tile's, so a Missing folder is skipped there too.
 */
export function initialTaskWorkspaceId({
	editedId,
	requestedId,
	activeId,
	fromFleet,
	workspaceIds,
	missingFolderIds,
}: {
	editedId?: string;
	requestedId: string | null;
	activeId: string | null;
	fromFleet: boolean;
	/** The Workspaces the dialog lists, in its order. */
	workspaceIds: readonly string[];
	missingFolderIds: ReadonlySet<string>;
}): string {
	if (editedId) return editedId;
	const listed = (id: string | null): id is string =>
		!!id && workspaceIds.includes(id);
	if (!fromFleet && listed(requestedId)) return requestedId;
	const wanted = [requestedId, activeId].find(listed);
	if (wanted && !missingFolderIds.has(wanted)) return wanted;
	return (
		workspaceIds.find((id) => !missingFolderIds.has(id)) ??
		wanted ??
		workspaceIds[0] ??
		""
	);
}

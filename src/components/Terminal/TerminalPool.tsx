import { useEffect, useMemo, useRef, useState } from "react";
import { isWatchedAgent, sizeForHiddenPane } from "../../lib/hiddenAgentStart";
import { collectTerminals, parseTabLayout } from "../../lib/paneTree";
import { hasPendingAgent } from "../../lib/pendingAgentRegistry";
import {
	followHiddenPty,
	shownGrid,
	startPtyUnlessShown,
} from "../../lib/terminalManager";
import {
	hostOfWorkspace,
	useHostAgentsStore,
} from "../../stores/hostAgentsStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { TerminalInstance } from "./TerminalInstance";

interface TerminalInfo {
	paneId: string;
	ptyId: string;
	cwd?: string;
	/** The Watched Agent this pane remembers, if any. */
	agentId?: string;
}

export function TerminalPool() {
	const workspaces = useWorkspaceStore((s) => s.workspaces);
	const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
	const openedWorkspaceIds = usePtyActivityStore((s) => s.openedWorkspaceIds);
	const [loadAll, setLoadAll] = useState(false);

	// Defer non-active workspace PTY spawning by 2s so the active workspace is responsive first.
	useEffect(() => {
		if (!activeWorkspaceId) return;
		const timer = setTimeout(() => setLoadAll(true), 2000);
		return () => clearTimeout(timer);
	}, [activeWorkspaceId]);

	// Collect terminals from opened workspaces so they survive workspace switches
	// but unmount cleanly when a workspace is closed.
	const terminals = useMemo(() => {
		const result: (TerminalInfo & { cwd: string })[] = [];
		for (const workspace of workspaces) {
			if (!openedWorkspaceIds.has(workspace.id)) continue;
			// The deferral puts the active workspace first. With no active
			// workspace there is nothing to put first — e.g. a Workspace opened
			// from the Fleet Console before any was activated — and waiting
			// would mean waiting for good: `loadAll` only arms once one is.
			if (!loadAll && activeWorkspaceId && workspace.id !== activeWorkspaceId) {
				continue;
			}
			for (const tab of workspace.tabs) {
				const layout = parseTabLayout(tab.layoutJson);
				if (!layout) continue;
				for (const t of collectTerminals(layout)) {
					result.push({
						paneId: t.id,
						ptyId: t.ptyId,
						cwd: t.cwd ?? workspace.rootFolder,
						agentId: t.agentId,
					});
				}
			}
		}
		return result;
	}, [workspaces, activeWorkspaceId, openedWorkspaceIds, loadAll]);

	// An Opened workspace runs every Watched Agent its layout remembers, in
	// every Tab — not only once its Tab is shown — so each is in the Agents
	// list at once. A pane that is shown within moments starts the usual way;
	// the rest start hidden, at a size worked out from the layout. Plain
	// shells keep waiting for their Tab.
	// Re-checked when any Agent list changes; each pane asks its own Host's.
	const agents = useSettingsStore((s) => s.agents);
	const hostAgents = useHostAgentsStore((s) => s.byHost);
	const hiddenStarts = useRef(new Map<string, () => void>());
	// One that already runs (an Agent started it, or it ran on while no app
	// was connected) is followed at once, shown or not (ADR-0100). First: it
	// also takes back an Agent queued to start in its pane.
	useEffect(() => {
		for (const t of terminals) {
			if (t.ptyId) followHiddenPty(t.paneId, t.ptyId, t.cwd);
		}
	}, [terminals]);
	useEffect(() => {
		const starts = hiddenStarts.current;
		const present = new Set(terminals.map((t) => t.paneId));
		for (const [paneId, cancel] of starts) {
			if (present.has(paneId)) continue;
			cancel();
			starts.delete(paneId);
		}
		for (const t of terminals) {
			if (starts.has(t.paneId)) continue;
			if (!hasPendingAgent(t.paneId)) continue;
			// Each pane asks its own Host's list (ADR-0064).
			const host = hostOfWorkspace(
				useWorkspaceStore.getState().findWorkspaceForPane?.(t.paneId)?.id,
			);
			const list = host ? (hostAgents[host] ?? []) : agents;
			if (!isWatchedAgent(list, t.agentId)) continue;
			starts.set(
				t.paneId,
				startPtyUnlessShown(t.paneId, () => {
					const s = useWorkspaceStore.getState();
					return sizeForHiddenPane(
						t.paneId,
						s.workspaces,
						s.focusedPaneId,
						shownGrid,
					);
				}),
			);
		}
	}, [terminals, agents, hostAgents]);
	useEffect(() => {
		const starts = hiddenStarts.current;
		return () => {
			for (const cancel of starts.values()) cancel();
			starts.clear();
		};
	}, []);

	return (
		<div
			data-terminal-pool=""
			style={{
				position: "fixed",
				left: "-9999px",
				visibility: "hidden",
				width: 0,
				height: 0,
			}}
		>
			{terminals.map((t) => (
				<TerminalInstance
					key={t.paneId}
					paneId={t.paneId}
					ptyId={t.ptyId}
					cwd={t.cwd}
				/>
			))}
		</div>
	);
}

import { create } from "zustand";
import { isBusyPty } from "../lib/busyPty";
import { entryFromHost } from "../lib/hostPtyStatus";
import { workspaces as workspacesApi } from "../lib/ipc";
import { findNode, parseTabLayout } from "../lib/paneTree";
import { paneUnreachable } from "../lib/workspaceReach";
import { useExplorerStore } from "./explorerStore";
import { type PtyActivityEntry, usePtyActivityStore } from "./ptyActivityStore";
import { useWorkspaceStore } from "./workspaceStore";

interface PaneCloseConfirmState {
	pendingPaneId: string | null;
	pendingLabel: string | null;
	pendingDirtyFileName: string | null;
	/** What is still running in the pane, said in the confirmation; null
	 *  when nothing is (or not known yet). */
	pendingBusy: string | null;
}

export const usePaneCloseConfirmStore = create<PaneCloseConfirmState>(() => ({
	pendingPaneId: null,
	pendingLabel: null,
	pendingDirtyFileName: null,
	pendingBusy: null,
}));

/** The confirmation's sentence about a busy terminal, or null. Pure. */
export function paneBusyText(
	entry: PtyActivityEntry | undefined,
): string | null {
	if (!entry || !isBusyPty(entry)) return null;
	return entry.detectionMode === "agent"
		? "An agent is still working in it."
		: "A command is still running in it.";
}

/** The pane's PTY as this Window knows it: its live id, else its layout's
 *  (on a Host a pane never shown here can still run one, ADR-0097). */
function ptyOfPane(paneId: string): string {
	const live = usePtyActivityStore.getState().panePtyMap[paneId];
	if (live) return live;
	const ws = useWorkspaceStore.getState().findWorkspaceForPane(paneId);
	for (const tab of ws?.tabs ?? []) {
		const layout = parseTabLayout(tab.layoutJson);
		const node = layout ? findNode(layout, paneId) : null;
		if (node?.type === "terminal") return node.ptyId;
	}
	return "";
}

/** Whether the pane's terminal is busy: from this Window's status, or,
 *  when it has none, from the pane's backend (ADR-0097). */
export async function paneBusy(paneId: string): Promise<string | null> {
	const ptyId = ptyOfPane(paneId);
	if (!ptyId) return null;
	const own = usePtyActivityStore.getState().activities[ptyId];
	if (own) return paneBusyText(own);
	const ws = useWorkspaceStore.getState().findWorkspaceForPane(paneId);
	if (!ws) return null;
	try {
		const check = await workspacesApi.closeCheck(ws.id);
		return paneBusyText(
			entryFromHost(check.ptys.find((p) => p.ptyId === ptyId)),
		);
	} catch {
		return null;
	}
}

export function requestPaneClose(paneId: string, label?: string): void {
	// Its terminal ends on its backend: never while that is out of reach
	// (the controls say why, ADR-0097).
	if (paneUnreachable(paneId)) return;
	const pane = useExplorerStore.getState().filePanes[paneId];
	const dirtyFileName = pane?.isDirty ? pane.fileName : null;
	usePaneCloseConfirmStore.setState({
		pendingPaneId: paneId,
		pendingLabel: label ?? null,
		pendingDirtyFileName: dirtyFileName,
		pendingBusy: null,
	});
	void paneBusy(paneId).then((busy) => {
		if (busy && usePaneCloseConfirmStore.getState().pendingPaneId === paneId) {
			usePaneCloseConfirmStore.setState({ pendingBusy: busy });
		}
	});
}

export function clearPaneClose(): void {
	usePaneCloseConfirmStore.setState({
		pendingPaneId: null,
		pendingLabel: null,
		pendingDirtyFileName: null,
		pendingBusy: null,
	});
}

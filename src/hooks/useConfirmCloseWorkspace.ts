import { useCallback, useState } from "react";
import { isBusyPty } from "../lib/busyPty";
import { checkClose, livePtyIds, mergedActivities } from "../lib/hostPtyStatus";
import type { WorkspaceCloseCheck } from "../lib/ipc";
import { parseTabLayout } from "../lib/paneTree";
import { workspaceUnreachable } from "../lib/workspaceReach";
import { confirmFileWindowsClean } from "../stores/fileWindowCloseConfirmStore";
import {
	collectPtyIds,
	type PtyActivityEntry,
	usePtyActivityStore,
} from "../stores/ptyActivityStore";
import { useWorkspaceStore } from "../stores/workspaceStore";

export interface WorkSignals {
	hasWorkingAgent: boolean;
	hasRunningCommand: boolean;
}

/** Does any PTY in this layout hold a Working agent or an in-progress command?
 *  Pure: callers supply the predicates so this stays trivially testable. */
export function detectWorkInLayout(
	layoutJson: string,
	isAgentWorking: (ptyId: string) => boolean,
	isCommandRunning: (ptyId: string) => boolean,
	panePtyMap: Record<string, string>,
): WorkSignals {
	const layout = parseTabLayout(layoutJson);
	if (!layout) return { hasWorkingAgent: false, hasRunningCommand: false };
	let hasWorkingAgent = false;
	let hasRunningCommand = false;
	for (const ptyId of collectPtyIds(layout, panePtyMap)) {
		if (isAgentWorking(ptyId)) hasWorkingAgent = true;
		if (isCommandRunning(ptyId)) hasRunningCommand = true;
	}
	return { hasWorkingAgent, hasRunningCommand };
}

/** Said after every Close workspace warning: closing is easy to mistake for
 *  deleting, and it deletes nothing (#206). */
export const CLOSE_WORKSPACE_KEEPS =
	"Closing stops its terminals. The workspace stays in your list, and no files or folders are deleted.";

export function buildCloseWorkspaceMessage({
	hasWorkingAgent,
	hasRunningCommand,
}: WorkSignals): string {
	const busy =
		hasWorkingAgent && hasRunningCommand
			? "An agent is still working and a command is in progress in this workspace."
			: hasWorkingAgent
				? "An agent is still working in this workspace."
				: "A command is still in progress in this workspace.";
	return `${busy} ${CLOSE_WORKSPACE_KEEPS}`;
}

/** glossary Working for an Agent: an agent-mode PTY mid-turn (`active`). A
 *  Waiting agent (blocked on a prompt) is `waiting`, not `active`, so it is
 *  deliberately excluded — see the unload-confirm plan (the action was then
 *  labelled "Unload Workspace"). */
function makeIsAgentWorking(
	activities: Record<string, PtyActivityEntry>,
): (ptyId: string) => boolean {
	return (ptyId) => {
		const entry = activities[ptyId];
		return entry?.state === "active" && entry?.detectionMode === "agent";
	};
}

/** A shell command in flight, read off the PTY's status entry — the same field
 *  the **Status indicator** reads, so the icon and this confirmation can never
 *  disagree about whether a terminal is busy (ADR-0034). Together with
 *  `makeIsAgentWorking` above this is exactly `isBusyPty`, split in two because
 *  the dialog names which half fired. */
function makeIsCommandRunning(
	activities: Record<string, PtyActivityEntry>,
): (ptyId: string) => boolean {
	return (ptyId) => {
		const entry = activities[ptyId];
		return entry?.detectionMode !== "agent" && isBusyPty(entry);
	};
}

/** OR the Working signals across every tab of the workspace, and across
 *  the terminals its backend says still run there (`check`, ADR-0097): on a
 *  Host a Tab this Window never showed can hold a busy terminal it has no
 *  status for. The backend's status wins; the Window's own entry stands in
 *  for a terminal the backend has none for. */
export function detectWorkForWorkspace(
	workspaceId: string,
	check: WorkspaceCloseCheck | null = null,
): WorkSignals {
	const ws = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.id === workspaceId);
	if (!ws) return { hasWorkingAgent: false, hasRunningCommand: false };
	const { activities: own, panePtyMap } = usePtyActivityStore.getState();
	const activities = mergedActivities(own, check);
	const isAgentWorking = makeIsAgentWorking(activities);
	const isCommandRunning = makeIsCommandRunning(activities);
	let hasWorkingAgent = false;
	let hasRunningCommand = false;
	for (const tab of ws.tabs) {
		const s = detectWorkInLayout(
			tab.layoutJson,
			isAgentWorking,
			isCommandRunning,
			panePtyMap,
		);
		if (s.hasWorkingAgent) hasWorkingAgent = true;
		if (s.hasRunningCommand) hasRunningCommand = true;
	}
	for (const ptyId of livePtyIds(check)) {
		if (isAgentWorking(ptyId)) hasWorkingAgent = true;
		if (isCommandRunning(ptyId)) hasRunningCommand = true;
	}
	return { hasWorkingAgent, hasRunningCommand };
}

/** What the user is told when a close failed: the Workspace stays open. */
export function closeFailedMessage(name: string, error: unknown): string {
	const why = error instanceof Error ? error.message : String(error);
	return `${name} is still open: ${why}.`;
}

function nameOf(workspaceId: string): string {
	return (
		useWorkspaceStore.getState().workspaces.find((w) => w.id === workspaceId)
			?.name ?? "The workspace"
	);
}

/** Close `workspaceId` unless its terminals are busy, and hand back what to
 *  warn about instead (`null`: it closed). `check` is its backend's answer
 *  to `workspace_close_check`. Open in another Window, nothing stops, so a
 *  busy terminal is no reason to warn, as long as that is still so when the
 *  close lands: the close is then sent `onlyIfKept`, and if the other Window
 *  went meanwhile nothing happened, so it checks again and warns as for any
 *  close (ADR-0097). A failed close throws. */
export async function closeUnlessBusy(
	workspaceId: string,
	check: WorkspaceCloseCheck | null,
): Promise<WorkSignals | null> {
	const signals = detectWorkForWorkspace(workspaceId, check);
	const busy = signals.hasWorkingAgent || signals.hasRunningCommand;
	if (busy && !check?.openElsewhere) return signals;
	const store = useWorkspaceStore.getState();
	const answer = await store.closeWorkspace(workspaceId, { onlyIfKept: busy });
	if (answer !== "wouldEnd") return null;
	const again = detectWorkForWorkspace(
		workspaceId,
		await checkClose(workspaceId),
	);
	if (again.hasWorkingAgent || again.hasRunningCommand) return again;
	await useWorkspaceStore.getState().closeWorkspace(workspaceId);
	return null;
}

/** Closing a Workspace (`closeWorkspace`) ends every PTY in it, so a
 *  Working agent or in-progress command is lost. Confirm first when there's
 *  live work; otherwise close straight away. Its folder, files, Tabs and
 *  layout are kept: it stays in the Left sidebar, ready to reopen.
 *
 *  On a Host another connected Window may have it open: then nothing stops,
 *  so there is nothing to warn about (ADR-0097). Unsaved edits are still
 *  asked about, since those live in this Window. While its backend is not
 *  connected nothing is closed, and a failed close says so. */
export function useConfirmCloseWorkspace() {
	const [pending, setPending] = useState<{
		workspaceId: string;
		signals: WorkSignals;
	} | null>(null);
	const [failure, setFailure] = useState<string | null>(null);

	const requestClose = useCallback(async (workspaceId: string) => {
		const unreachable = workspaceUnreachable(workspaceId);
		if (unreachable) {
			setFailure(closeFailedMessage(nameOf(workspaceId), unreachable));
			return;
		}
		// Unsaved edits in its File windows are asked about first: they live
		// in other webviews, so the busy check below cannot see them (ADR-0046).
		if (!(await confirmFileWindowsClean([workspaceId]))) return;
		try {
			const warn = await closeUnlessBusy(
				workspaceId,
				await checkClose(workspaceId),
			);
			if (warn) setPending({ workspaceId, signals: warn });
		} catch (e) {
			setFailure(closeFailedMessage(nameOf(workspaceId), e));
		}
	}, []);

	const dialogProps = failure
		? {
				title: "Workspace not closed",
				message: failure,
				confirmLabel: "OK",
				hideCancel: true,
				onConfirm: () => setFailure(null),
				onCancel: () => setFailure(null),
			}
		: pending
			? {
					title: "Close workspace?",
					message: buildCloseWorkspaceMessage(pending.signals),
					confirmLabel: "Close",
					confirmVariant: "danger" as const,
					onConfirm: () => {
						const id = pending.workspaceId;
						setPending(null);
						useWorkspaceStore
							.getState()
							.closeWorkspace(id)
							.catch((e) => setFailure(closeFailedMessage(nameOf(id), e)));
					},
					onCancel: () => {
						setPending(null);
					},
				}
			: null;

	return { requestClose, dialogProps };
}

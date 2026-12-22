/**
 * Terminal statuses for the close warnings (ADR-0097). A Window has a status
 * only for the panes it showed; on a Host a pane never shown can still run a
 * busy terminal. So the warnings ask the backend (`workspaces.closeCheck`)
 * and read its status first: Rust is the authority for status (ADR-0063).
 * A terminal the backend has no status for (tests, the browser demo, a
 * status not sent yet) falls back to the Window's own entry.
 */
import type { PtyActivityEntry } from "../stores/ptyActivityStore";
import {
	type HostPtyStatus,
	type WorkspaceCloseCheck,
	workspaces as workspacesApi,
} from "./ipc";
import type { PtyActivityState } from "./types";

const LEGACY: Record<NonNullable<HostPtyStatus["state"]>, PtyActivityState> = {
	idle: "idle",
	working: "active",
	waiting: "waiting",
	ready: "ready",
	error: "error",
};

/** A backend status as the status entry the busy tests read, or undefined
 *  when the backend has none. Pure. */
export function entryFromHost(
	s: HostPtyStatus | undefined,
): PtyActivityEntry | undefined {
	if (!s?.state || !s.mode) return undefined;
	return {
		state: LEGACY[s.state],
		detectionMode: s.mode,
		shellCommandRunning: s.shellCommandRunning,
		hookDriven: false,
		hasEverReceivedOutput: true,
		lastOutputAt: null,
	};
}

/** Every status to judge a close by: the backend's, and the Window's own
 *  entry for a terminal the backend has none for. Pure. */
export function mergedActivities(
	windowEntries: Record<string, PtyActivityEntry>,
	check: WorkspaceCloseCheck | null,
): Record<string, PtyActivityEntry> {
	const out = { ...windowEntries };
	for (const s of check?.ptys ?? []) {
		const entry = entryFromHost(s);
		if (entry) out[s.ptyId] = entry;
	}
	return out;
}

/** The terminal ids the backend says still run in the Workspace. */
export function livePtyIds(check: WorkspaceCloseCheck | null): string[] {
	return (check?.ptys ?? []).map((p) => p.ptyId);
}

/** Ask the Workspace's backend what a close would do. `null` when it
 *  cannot say: the Window's own statuses stand in, and the close itself,
 *  sent to the same backend, reports a lost connection. */
export async function checkClose(
	workspaceId: string,
): Promise<WorkspaceCloseCheck | null> {
	try {
		return await workspacesApi.closeCheck(workspaceId);
	} catch (e) {
		console.warn("[close] cannot ask what a close would stop", e);
		return null;
	}
}

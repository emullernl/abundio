/**
 * Pure rules for **Removing worktrees** (ADR-0068). The Host keeps the
 * Profile's set and sends it whole (`worktree-removals-changed`); a Window
 * adds its own guesses on top, so a row never flickers back to normal:
 *
 *  - `pending`: removals this Window started and is still waiting on (shown
 *    at once, before the Host's first message arrives);
 *  - `gone`: removals that succeeded, whose Workspace this Window has not
 *    dropped yet (the Workspace list is read again a moment later).
 */
import type { WorktreeRemoval } from "./types";

export interface RemovalView {
	/** The Host's set, by Workspace id. */
	host: Record<string, WorktreeRemoval>;
	pending: ReadonlySet<string>;
	gone: ReadonlySet<string>;
	/** Pending removals whose reply was lost with the connection to a remote
	 *  Host: still shown as removing until the Host's next set decides. */
	awaitingHost: ReadonlySet<string>;
}

export const EMPTY_REMOVALS: RemovalView = {
	host: {},
	pending: new Set(),
	gone: new Set(),
	awaitingHost: new Set(),
};

export function isRemoving(view: RemovalView, workspaceId: string): boolean {
	return (
		workspaceId in view.host ||
		view.pending.has(workspaceId) ||
		view.gone.has(workspaceId)
	);
}

/** The removal that just ended, as the Host reports it with its new set. */
export interface RemovalEnded {
	workspaceId: string;
	ok: boolean;
}

/**
 * The Host's new set. `started` are the removals this Window had not heard of
 * yet: a Window showing one of them must leave it. A removal that `ended`
 * well stays greyed (`gone`) until its Workspace leaves this Window's list,
 * which is read again a moment later.
 */
export function applyHostRemovals(
	view: RemovalView,
	list: WorktreeRemoval[],
	ended?: RemovalEnded,
): { view: RemovalView; started: WorktreeRemoval[] } {
	const host: Record<string, WorktreeRemoval> = {};
	for (const r of list) host[r.workspaceId] = r;
	const started = list.filter(
		(r) => !(r.workspaceId in view.host) && !view.pending.has(r.workspaceId),
	);
	const gone = ended?.ok
		? new Set([...view.gone, ended.workspaceId])
		: view.gone;
	// The Host now says what a lost reply would have.
	let { pending, awaitingHost } = view;
	if (awaitingHost.size > 0) {
		pending = new Set([...pending].filter((id) => !awaitingHost.has(id)));
		awaitingHost = new Set();
	}
	return { view: { ...view, host, gone, pending, awaitingHost }, started };
}

/** This Window starts removing `workspaceId`. */
export function startPending(
	view: RemovalView,
	workspaceId: string,
): RemovalView {
	const pending = new Set(view.pending);
	pending.add(workspaceId);
	return { ...view, pending };
}

/**
 * This Window's removal ended. On success the row stays greyed (`gone`) until
 * the Workspace leaves the list; on failure it is an ordinary row again.
 */
export function endPending(
	view: RemovalView,
	workspaceId: string,
	ok: boolean,
): RemovalView {
	const pending = new Set(view.pending);
	pending.delete(workspaceId);
	const gone = new Set(view.gone);
	if (ok) gone.add(workspaceId);
	const host = { ...view.host };
	if (!ok) delete host[workspaceId];
	return { ...view, host, pending, gone };
}

/** The reply to this Window's removal was lost with the connection: keep it
 *  removing until the Host's next set says how it went. */
export function awaitHost(view: RemovalView, workspaceId: string): RemovalView {
	return {
		...view,
		awaitingHost: new Set([...view.awaitingHost, workspaceId]),
	};
}

/** The remote Host's connection dropped while it ran: the removal may still
 *  be running there (`remote_error` in `host_commands.rs`). */
export function isConnectionLost(error: string): boolean {
	return (
		error.includes("connection to the Host was lost") ||
		error.startsWith("not connected to ")
	);
}

/** Forget `gone` ids whose Workspace has left the list. */
export function pruneGone(
	view: RemovalView,
	workspaceIds: ReadonlySet<string>,
): RemovalView {
	if (view.gone.size === 0) return view;
	const gone = new Set([...view.gone].filter((id) => workspaceIds.has(id)));
	return gone.size === view.gone.size ? view : { ...view, gone };
}

/** A failed removal, waiting for the user (Close or Try again). */
export interface RemovalFailure {
	workspaceId: string;
	name: string;
	primaryCwd: string;
	worktreePath: string;
	error: string;
}

/** The error as the user reads it (an IPC error arrives as a bare string). */
export function removalErrorText(e: unknown): string {
	const text = e instanceof Error ? e.message : String(e);
	return text.trim() || "The worktree could not be removed.";
}

/**
 * A Removing worktree's row ignores clicks, its X, its context menu (the
 * browser's own one too) and never starts a drag. `handlers` is the row's
 * `onClick` / `onDelete` / `onContextMenu` / `onMouseDown` and the rest.
 */
export function guardRemovingRow<H extends object>(
	removing: boolean,
	handlers: H,
): H {
	if (!removing) return handlers;
	return {
		...handlers,
		onClick: () => {},
		onDelete: () => {},
		onContextMenu: (e: { preventDefault: () => void }) => e.preventDefault(),
		onMouseDown: () => {},
	} as H;
}

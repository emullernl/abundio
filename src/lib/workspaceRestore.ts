/**
 * **Workspace restore** (ADR-0052): each Profile remembers which Workspaces
 * were Opened and which one was Active, so it comes back as it was left.
 *
 * Writes go straight to SQLite on every change (never at quit), so a crash
 * restores too. They are fire-and-forget: a failed write is logged and must
 * never break opening or closing a Workspace.
 */
import {
	type WorkspaceCloseAnswer,
	type WorkspaceRestoreSet,
	workspaces,
} from "./ipc";

/** The last write queued per row, so writes to one row land in the order
 *  they were made. The commands are `async`, so Tauri runs each invoke as
 *  its own task and two in a row can reach the database in either order — a
 *  close followed at once by a reopen could otherwise leave the Workspace
 *  Opened but off the list, with nothing to put it back. */
const lastWrite = new Map<string, Promise<void>>();

/** Run one write after the previous write to the same row, swallowing any
 *  failure, synchronous or not. */
function fire(key: string, what: string, write: () => Promise<void>): void {
	const log = (err: unknown) =>
		console.warn(`[abundio] workspace restore: ${what} failed`, err);
	const run = async () => {
		try {
			await write();
		} catch (err) {
			log(err);
		}
	};
	const next = (lastWrite.get(key) ?? Promise.resolve()).then(run);
	lastWrite.set(key, next);
	void next.then(() => {
		if (lastWrite.get(key) === next) lastWrite.delete(key);
	});
}

/** Run `write` after the previous write to the same row, and hand back
 *  its answer or its failure (unlike `fire`). */
function queued<T>(key: string, write: () => Promise<T>): Promise<T> {
	const result = (lastWrite.get(key) ?? Promise.resolve()).then(write);
	const next = result.then(
		() => {},
		() => {},
	);
	lastWrite.set(key, next);
	void next.then(() => {
		if (lastWrite.get(key) === next) lastWrite.delete(key);
	});
	return result;
}

/** **Close workspace** on its backend (ADR-0097), after any open of the same
 *  Workspace still being sent, so the backend sees them in order. Its
 *  failure is the caller's: the Workspace then stays open. */
export function closeOnHost(
	workspaceId: string,
	forget: boolean,
	onlyIfKept = false,
): Promise<WorkspaceCloseAnswer> {
	return queued(`opened:${workspaceId}`, () =>
		workspaces.close(workspaceId, forget, onlyIfKept),
	);
}

/** Put a Workspace on its Profile's restore list. Also tells its backend
 *  that this Window has it open (ADR-0097). */
export function rememberOpened(workspaceId: string): void {
	fire(`opened:${workspaceId}`, "remember opened", () =>
		workspaces.setRestoreOpened(workspaceId, true),
	);
}

/** Remember which Workspace is Active in a Profile. */
export function rememberActive(profileId: string, workspaceId: string): void {
	fire(`active:${profileId}`, "remember active", () =>
		workspaces.setRestoreActive(profileId, workspaceId),
	);
}

/** The Workspace to make Active after a restore: the remembered one if it
 *  came back, else the first restored one in sidebar order, else none. */
export function pickActive(set: WorkspaceRestoreSet): string | null {
	if (set.active && set.opened.includes(set.active)) return set.active;
	return set.opened[0] ?? null;
}

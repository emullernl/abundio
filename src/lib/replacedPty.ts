// A pane has at most one running PTY, and `pty_spawn` decides (ADR-0096):
// a spawn for a pane that already runs one returns that one. A spawn meant
// to replace a PTY must name it (`replacesPtyId`), or it would attach to it.
//
// Kills are not waited for, so the PTY this Window last killed for a pane
// may still run when the pane's next spawn arrives (a Restart, a Workspace
// closed and opened again quickly). This remembers it, per pane, for that
// next spawn to name. One use: taken by the spawn.

const lastKilled = new Map<string, string>();

/** This Window killed `ptyId`, the PTY of `paneId`. */
export function noteKilledPty(paneId: string, ptyId: string): void {
	if (ptyId) lastKilled.set(paneId, ptyId);
}

/** The PTY the pane's next spawn replaces, if this Window killed one. */
export function takeReplacedPty(paneId: string): string | undefined {
	const id = lastKilled.get(paneId);
	lastKilled.delete(paneId);
	return id;
}

// A pane has at most one running PTY, and `pty_spawn` decides (ADR-0096):
// a spawn for a pane that already runs one returns that one. A spawn meant
// to replace a PTY must name it (`replacesPtyId`), or it would attach to it.
//
// Kills are not waited for, so the PTY this Window last killed for a pane
// may still run when the pane's next spawn arrives (a Restart, a Workspace
// closed and opened again quickly). This remembers it, per pane, for that
// next spawn to name. One use: taken by the spawn. An entry is forgotten
// after `KILLED_PTY_MEMORY_MS` (by then the kill has landed and naming the
// PTY changes nothing), so panes closed for good do not pile up.

/** How long a killed PTY is remembered for its pane's next spawn. */
export const KILLED_PTY_MEMORY_MS = 5 * 60_000;

interface Killed {
	ptyId: string;
	/** Killed by a deliberate restart (Restart agent, a Bundle change,
	 *  Reset), not by closing the pane. */
	restart: boolean;
	at: number;
}

const lastKilled = new Map<string, Killed>();

function forgetOld(now: number): void {
	for (const [pane, k] of lastKilled) {
		if (now - k.at >= KILLED_PTY_MEMORY_MS) lastKilled.delete(pane);
	}
}

/** This Window killed `ptyId`, the PTY of `paneId`: for a restart
 *  (`restart`), or because the pane closed. */
export function noteKilledPty(
	paneId: string,
	ptyId: string,
	opts: { restart?: boolean } = {},
): void {
	const now = Date.now();
	forgetOld(now);
	if (ptyId) {
		lastKilled.set(paneId, { ptyId, restart: !!opts.restart, at: now });
	}
}

/** The PTY the pane's next spawn replaces, if this Window killed one
 *  recently, and whether that was a deliberate restart. */
export function takeReplacedPty(
	paneId: string,
): { ptyId: string; restart: boolean } | undefined {
	forgetOld(Date.now());
	const k = lastKilled.get(paneId);
	lastKilled.delete(paneId);
	return k ? { ptyId: k.ptyId, restart: k.restart } : undefined;
}

/** How many panes are remembered (tests). */
export function rememberedKillCount(): number {
	return lastKilled.size;
}

/**
 * Asks a backend to drop the Workspaces whose worktree was removed outside
 * Abundio (ADR-0017). The Host decides, because only it can tell a removed
 * worktree from a folder that is merely missing; a dropped Workspace leaves
 * this Window through `workspaces-changed`. Asked on load, on reconnect, on
 * focus and when a watched repository's worktrees change. Never fails the
 * caller: a check that could not be made is made again at the next of these.
 */
import { fallbackProfileId } from "../stores/profileStore";
import { joinedApi, worktrees } from "./ipc";

/** For this Window's own Profile, on its own backend. */
export async function dropRemovedWorktrees(): Promise<void> {
	try {
		await worktrees.dropRemoved(fallbackProfileId());
	} catch (e) {
		console.warn("[worktree] cannot check for removed worktrees", e);
	}
}

/** For a Joined profile, on its Host. */
export async function dropRemovedWorktreesOn(
	hostId: string,
	remoteProfileId: string,
): Promise<void> {
	try {
		await joinedApi.callOn(hostId, "worktrees_drop_removed", {
			profileId: remoteProfileId,
		});
	} catch (e) {
		console.warn(
			`[worktree] cannot check for removed worktrees on ${hostId}`,
			e,
		);
	}
}

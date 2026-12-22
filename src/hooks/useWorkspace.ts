import { useEffect } from "react";
import { copyHostPromptActionsOnce } from "../lib/promptActionsCopy";
import type { CodingAgent } from "../lib/types";
import { readHostAgents } from "../stores/hostAgentsStore";
import { useHostLinkStore } from "../stores/hostLinkStore";
import { useJoinedStore } from "../stores/joinedStore";
import { useProfileStore } from "../stores/profileStore";
import { useWorkspaceStore } from "../stores/workspaceStore";

/** Counts loads: a newer one ends an older one's waiting. */
let loads = 0;

/** Load the Window's Profiles, then its Workspaces. Profiles come first so
 *  workspaceStore.loadWorkspaces sees the active profile id (reconciled
 *  against the persisted value). A remote Window whose Host is not
 *  connected has nothing to load yet: it shows empty, with its "Sign in
 *  needed" banner, instead of the loading screen, and reloads once the
 *  Host connects.
 *
 *  A remote Window reads its Host's Agent list before its Workspaces
 *  (ABUNDIO-53): their relaunch lines come from it, and an unread list
 *  would open every Agent's pane as a plain shell. Until it is read,
 *  nothing of the Host's loads; a connection lost meanwhile shows the
 *  banner, and the reload on reconnect reads again. */
export async function loadWindow(): Promise<void> {
	const load = ++loads;
	await useProfileStore.getState().loadProfiles();
	if (useProfileStore.getState().remoteError) {
		useWorkspaceStore.setState({ workspacesInitialized: true });
		return;
	}
	// A remote Window's Agents are its Host's (Host settings, ADR-0064).
	const remote = useProfileStore.getState().remote;
	let agents: CodingAgent[] | undefined;
	if (remote) {
		const read = await readHostAgents(
			remote.hostId,
			() =>
				load === loads &&
				useHostLinkStore.getState().link.state === "online" &&
				useProfileStore.getState().remote?.hostId === remote.hostId,
		);
		if (!read) {
			// Not on the loading screen for ever: the banner says why.
			if (load === loads) {
				useWorkspaceStore.setState({ workspacesInitialized: true });
			}
			return;
		}
		agents = read;
		// Its Prompt actions were the Host's until now: copied here once.
		void copyHostPromptActionsOnce(remote.hostId).catch(() => {});
	}
	await useWorkspaceStore.getState().loadWorkspaces({ agents });
	// The Joined profiles connect in the background (phase 10).
	void useJoinedStore.getState().loadJoined();
}

export function useWorkspace() {
	useEffect(() => {
		void loadWindow();
	}, []);
}

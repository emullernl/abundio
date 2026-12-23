import { create } from "zustand";
import { agentSignals, type PaneSignals } from "../lib/ipc";
import { fallbackProfileId } from "./profileStore";
import { useWorkspaceStore } from "./workspaceStore";

// What Agents show the user about their own pane through Agent control
// (ADR-0056): the **Attention flag** and the **Progress line**, by pane id.
// Their Host keeps them (ADR-0100); this is what it last said. What the user
// clears here goes at once, and the Host is told, so it goes in every app.

export type AttentionFlag = NonNullable<PaneSignals["flag"]>;

interface AgentSignalsState {
	flags: Record<string, AttentionFlag>;
	progress: Record<string, string>;
	/** What a pane shows now, as its Host says. */
	take: (now: PaneSignals) => void;
	/** The user has seen a flag: gone here and in every other app. */
	clearFlag: (paneId: string) => void;
	/** Everything about a pane ends (it closed, or its Agent left), here and
	 *  in every other app. What its server put there after a restart stays
	 *  until the user has seen it, or the pane `closed`. */
	clearPane: (paneId: string, closed?: boolean) => void;
	/** Drop a pane here only: its Host already did. */
	forget: (paneId: string) => void;
}

function without<T>(map: Record<string, T>, key: string): Record<string, T> {
	if (!(key in map)) return map;
	const { [key]: _gone, ...rest } = map;
	return rest;
}

function tellHost(paneId: string, flagId: string | null): void {
	const profileId =
		useWorkspaceStore.getState().findWorkspaceForPane(paneId)?.profileId ??
		fallbackProfileId();
	Promise.resolve(agentSignals.clear(profileId, paneId, flagId)).catch((e) =>
		console.warn("[signals] the Host did not hear of it", e),
	);
}

export const useAgentSignalsStore = create<AgentSignalsState>()((set, get) => ({
	flags: {},
	progress: {},
	take: ({ paneId, flag, progress }) =>
		set((s) => ({
			flags: flag ? { ...s.flags, [paneId]: flag } : without(s.flags, paneId),
			progress:
				progress === null
					? without(s.progress, paneId)
					: { ...s.progress, [paneId]: progress },
		})),
	clearFlag: (paneId) => {
		const flag = get().flags[paneId];
		if (!flag) return;
		set((s) => ({ flags: without(s.flags, paneId) }));
		// By id: one the Agent raised meanwhile stays.
		tellHost(paneId, flag.id);
	},
	clearPane: (paneId, closed = false) => {
		const { flags, progress } = get();
		if (!(paneId in flags) && !(paneId in progress)) return;
		if (flags[paneId]?.restart) {
			if (closed) get().clearFlag(paneId);
			if (!(paneId in progress)) return;
			set((s) => ({ progress: without(s.progress, paneId) }));
		} else {
			get().forget(paneId);
		}
		tellHost(paneId, null);
	},
	forget: (paneId) =>
		set((s) => ({
			flags: without(s.flags, paneId),
			progress: without(s.progress, paneId),
		})),
}));

/** Panes that want the user without a status saying so: those with an
 *  Attention flag. Each feeds the **Attention count**. */
export function panesWantingAttention(
	s: Pick<AgentSignalsState, "flags">,
): Set<string> {
	return new Set(Object.keys(s.flags));
}

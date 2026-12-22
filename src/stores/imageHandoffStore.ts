import { create } from "zustand";

/** How long a failed hand-off's message stays in its pane. */
export const HANDOFF_ERROR_MS = 8000;

/** A pane's **image hand-off** cue: an image on its way to the Host, or why
 *  the last one did not arrive. */
export type HandoffCue =
	| { kind: "sending"; ptyId: string }
	| { kind: "error"; ptyId: string; message: string; token: number };

interface ImageHandoffState {
	/** Per pane id. View state of this Window, in memory only. */
	byPane: Record<string, HandoffCue>;
	/** Start a send for `paneId`. False, and nothing changes, while one is
	 *  already in flight there: a second gesture is ignored so paths never
	 *  arrive out of order. Clears an error shown there. */
	start: (paneId: string, ptyId: string) => boolean;
	/** The send settled: success or a discarded result. */
	done: (paneId: string) => void;
	/** The send failed: show `message` for a while. */
	fail: (paneId: string, ptyId: string, message: string) => void;
	/** Drop the error shown for `ptyId`'s pane (its status changed). */
	clearErrorsOfPty: (ptyId: string) => void;
}

let nextToken = 0;

function without(byPane: Record<string, HandoffCue>, paneId: string) {
	const next = { ...byPane };
	delete next[paneId];
	return next;
}

export const useImageHandoffStore = create<ImageHandoffState>((set, get) => ({
	byPane: {},
	start: (paneId, ptyId) => {
		if (get().byPane[paneId]?.kind === "sending") return false;
		set((s) => ({
			byPane: { ...s.byPane, [paneId]: { kind: "sending", ptyId } },
		}));
		return true;
	},
	done: (paneId) =>
		set((s) => (s.byPane[paneId] ? { byPane: without(s.byPane, paneId) } : s)),
	fail: (paneId, ptyId, message) => {
		const token = ++nextToken;
		set((s) => ({
			byPane: {
				...s.byPane,
				[paneId]: { kind: "error", ptyId, message, token },
			},
		}));
		setTimeout(() => {
			const cue = get().byPane[paneId];
			if (cue?.kind === "error" && cue.token === token) get().done(paneId);
		}, HANDOFF_ERROR_MS);
	},
	clearErrorsOfPty: (ptyId) =>
		set((s) => {
			const hit = Object.entries(s.byPane).filter(
				([, c]) => c.kind === "error" && c.ptyId === ptyId,
			);
			if (hit.length === 0) return s;
			let byPane = s.byPane;
			for (const [paneId] of hit) byPane = without(byPane, paneId);
			return { byPane };
		}),
}));

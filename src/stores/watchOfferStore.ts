import { create } from "zustand";
import { sentByOwnerOf } from "../lib/hostRouting";
import { watchOfferApi } from "../lib/ipc";
import {
	addOffer,
	closeOffersFor,
	isKnownOffer,
	type PaneWatchOffer,
	paneOfPty,
	removeOffer,
	type WatchOffers,
} from "../lib/watchOffer";
import { usePtyActivityStore } from "./ptyActivityStore";

/**
 * The **Watch offers** this Window shows (docs/plans/watch-offer.md), one per
 * pane at most. View state: in memory, this Window's own. Rust raises them
 * (`watch-offer`) and says when one was answered anywhere
 * (`watch-offer-closed`).
 */
interface WatchOfferState {
	offers: WatchOffers;
	add: (paneId: string, offer: PaneWatchOffer) => void;
	remove: (paneId: string) => void;
	closeFor: (
		agentId: string,
		watched: boolean,
		onHost?: (paneId: string) => boolean,
		answeredIn?: string,
	) => void;
}

export const useWatchOfferStore = create<WatchOfferState>((set) => ({
	offers: {},
	add: (paneId, offer) =>
		set((s) => ({ offers: addOffer(s.offers, paneId, offer) })),
	remove: (paneId) => set((s) => ({ offers: removeOffer(s.offers, paneId) })),
	closeFor: (agentId, watched, onHost, answeredIn) =>
		set((s) => ({
			offers: closeOffersFor(s.offers, agentId, watched, onHost, answeredIn),
		})),
}));

/** Hear Rust's offers and answers. Profile windows only (`App.tsx`).
 *  Returns a stop function. */
export function startWatchOffers(): () => void {
	const stops: Promise<() => void>[] = [
		watchOfferApi.onOffer((e) => {
			if (!isKnownOffer(e)) return;
			const paneId = paneOfPty(
				usePtyActivityStore.getState().panePtyMap,
				e.ptyId,
			);
			if (!paneId) return;
			useWatchOfferStore
				.getState()
				.add(paneId, { agentId: e.agentId, kind: e.kind });
		}),
		watchOfferApi.onClosed((e) =>
			useWatchOfferStore.getState().closeFor(
				e.agentId,
				!!e.watched,
				(paneId) =>
					// A restart offer's answer: never a newer watch offer there.
					(!e.paneOnly ||
						(paneId === e.paneId &&
							useWatchOfferStore.getState().offers[paneId]?.kind ===
								"restart")) &&
					sentByOwnerOf(e.fromHost, "pane", paneId),
				e.paneId,
			),
		),
	];
	return () => {
		for (const p of stops) void p.then((stop) => stop()).catch(() => {});
	};
}

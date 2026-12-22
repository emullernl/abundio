import { create } from "zustand";

/** Why a **Clear Terminal** did not remove everything (ADR-0099). */
export interface ClearFailure {
	/** `saved`: the Host cleared the screens, and only saved text is left.
	 *  `unknown`: the connection was lost, or the Host did not answer, before
	 *  it said so. `nothing`: the Host never had it. */
	left: "saved" | "unknown" | "nothing";
	reason: string;
}

/** The failure this Window's dialog shows (`ClearFailureDialog`). */
export const useClearFailureStore = create<{
	failure: ClearFailure | null;
	show: (failure: ClearFailure) => void;
	close: () => void;
}>((set) => ({
	failure: null,
	show: (failure) => set({ failure }),
	close: () => set({ failure: null }),
}));

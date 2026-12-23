import { create } from "zustand";
import type { ServerRestart } from "../lib/ipc";

// What the restarts of this Window's Hosts did (ADR-0101): the notices this
// Window took from their Host to show, each until the user closes it.

export interface RestartNotice {
	/** A Joined profile's Host; `null`: the Window's own. */
	hostId: string | null;
	hostName: string;
	restart: ServerRestart;
}

interface ServerRestartState {
	notices: RestartNotice[];
	show: (notice: RestartNotice) => void;
	close: (id: string) => void;
}

/** A page reload (a Host that came back causes one) keeps them: their Host
 *  no longer has them. */
const KEY = "abundio-restart-notices";

function kept(): RestartNotice[] {
	try {
		const list = JSON.parse(sessionStorage.getItem(KEY) ?? "[]");
		return Array.isArray(list) ? list : [];
	} catch {
		return [];
	}
}

export const useServerRestartStore = create<ServerRestartState>()((set) => {
	const change = (next: (now: RestartNotice[]) => RestartNotice[]) =>
		set((s) => {
			const notices = next(s.notices);
			try {
				sessionStorage.setItem(KEY, JSON.stringify(notices));
			} catch {
				// Private mode: a reload loses them.
			}
			return { notices };
		});
	return {
		notices: kept(),
		show: (notice) => change((now) => [...now, notice]),
		close: (id) => change((now) => now.filter((n) => n.restart.id !== id)),
	};
});

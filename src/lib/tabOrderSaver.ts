import { keepsOrder } from "./tabOrder";

interface Saving {
	/** The order to save next, or null when the last one is on its way. */
	next: string[] | null;
	/** The order the backend has, as far as this Window knows. */
	saved: string[];
	/** Another Window changed the tabs since the last call was sent. */
	changedElsewhere: boolean;
}

/**
 * Moves tabs at once and saves the order behind it, one save at a time for
 * each bar (`key`), so an older order never lands on a newer one. The backend
 * answers the order it kept, which can hold a tab another Window just made,
 * and the Window takes that over. When a save fails the last saved order
 * comes back, unless the tabs were put in another order meanwhile.
 *
 * Two cases leave it open which order the backend has: a failed save may have
 * arrived all the same (the connection was lost before the answer), and
 * another Window's change may be older or newer than the answer. Then the
 * order is read again.
 */
export function createTabOrderSaver(bar: {
	/** The bar's tab ids as shown now; null when it is not here. */
	read: (key: string) => string[] | null;
	/** Show this order; ids it does not have are skipped, tabs missing from
	 *  it stay at the end. */
	show: (key: string, ids: string[]) => void;
	save: (key: string, ids: string[]) => Promise<string[]>;
	/** The order the backend has now. */
	load: (key: string) => Promise<string[]>;
}): {
	move: (key: string, ids: string[]) => void;
	/** Another Window changed this bar's tabs. */
	changedElsewhere: (key: string) => void;
} {
	const saving = new Map<string, Saving>();

	/** Saves `ids`. True when the answer is certainly the latest order. */
	const save = async (key: string, ids: string[], s: Saving) => {
		s.changedElsewhere = false;
		try {
			s.saved = await bar.save(key, ids);
			return !s.changedElsewhere;
		} catch (e) {
			console.warn("[tabs] could not save the new order", e);
			if (!s.next && keepsOrder(bar.read(key) ?? [], ids)) {
				bar.show(key, s.saved);
			}
			return false;
		}
	};

	/** Reads the order again. False when it cannot be read. */
	const load = async (key: string, s: Saving) => {
		try {
			do {
				s.changedElsewhere = false;
				s.saved = await bar.load(key);
			} while (s.changedElsewhere && !s.next);
			return true;
		} catch {
			return false;
		}
	};

	const run = async (key: string, s: Saving) => {
		while (s.next) {
			const ids = s.next;
			s.next = null;
			const known = await save(key, ids, s);
			if (s.next) continue;
			const certain = known || (await load(key, s));
			if (s.next) continue;
			if (certain) bar.show(key, s.saved);
		}
		saving.delete(key);
	};

	return {
		move: (key, ids) => {
			const before = bar.read(key);
			if (!before) return;
			bar.show(key, ids);
			const shown = bar.read(key) ?? ids;
			const running = saving.get(key);
			if (running) {
				running.next = shown;
				return;
			}
			const s = { next: shown, saved: before, changedElsewhere: false };
			saving.set(key, s);
			void run(key, s);
		},
		changedElsewhere: (key) => {
			const s = saving.get(key);
			if (s) s.changedElsewhere = true;
		},
	};
}

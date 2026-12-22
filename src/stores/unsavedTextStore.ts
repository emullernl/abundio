import { create } from "zustand";

/**
 * Unsaved text of Workspaces closed or removed elsewhere (ADR-0100): by an
 * Agent, or in another app while this Window was away from their Host. Kept
 * for as long as the Window lives, until the user saves, or discards it. The
 * rules are in `lib/unsavedText.ts`, the dialog in `UnsavedTextDialog`.
 */
export interface UnsavedText {
	id: string;
	filePath: string;
	fileName: string;
	workspaceName: string;
	/** The Host the file is on; `null`: the Window's own backend. */
	hostId: string | null;
	content: string;
	/** What was on disk when editing began; `null` when not known. */
	base: string | null;
}

interface UnsavedTextState {
	entries: UnsavedText[];
	/** The dialog is on screen. */
	open: boolean;
	/** Keep these, and show the dialog. The same text of one file is kept
	 *  once (two panes can show it). */
	add: (texts: Omit<UnsavedText, "id">[]) => void;
	/** Saved, or discarded. The dialog goes with the last one. */
	drop: (id: string) => void;
	dropAll: () => void;
	setOpen: (open: boolean) => void;
}

export const useUnsavedTextStore = create<UnsavedTextState>()((set) => ({
	entries: [],
	open: false,
	add: (texts) =>
		set((s) => {
			const entries = [...s.entries];
			for (const t of texts) {
				const same = entries.some(
					(e) =>
						e.filePath === t.filePath &&
						e.hostId === t.hostId &&
						e.content === t.content,
				);
				if (!same) entries.push({ ...t, id: crypto.randomUUID() });
			}
			return entries.length === s.entries.length ? s : { entries, open: true };
		}),
	drop: (id) =>
		set((s) => {
			const entries = s.entries.filter((e) => e.id !== id);
			return { entries, open: s.open && entries.length > 0 };
		}),
	dropAll: () => set({ entries: [], open: false }),
	setOpen: (open) => set({ open }),
}));

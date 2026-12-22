import { create } from "zustand";
import { sentByOwnerOf } from "../lib/hostRouting";
import { type Note, notes as notesApi } from "../lib/ipc";
import { onSharedFromRust } from "../lib/layoutSync";
import { parseNoteContent } from "../lib/notesContent";
import { notesEditorFor, showInNotesEditor } from "../lib/notesEditors";
import {
	applyNoteChange,
	mergeUnsavedNote,
	type NoteChange,
	sameNote,
} from "../lib/notesMerge";

/**
 * Per-Workspace Notes state.
 *
 * Mirrors the `updateLocal` / debounced-`persist` split used for pane layouts
 * in `workspaceStore` (`updateLayoutLocal` / `persistLayout`): typing updates an
 * in-memory cache instantly and schedules a debounced DB write, so the editor
 * never blocks on IPC and SQLite isn't hammered on every keystroke.
 *
 * Content is an opaque TipTap JSON string (see ADR-0012); `""` means "no note
 * yet". Other apps and Agents change notes too (ADR-0100), so each has a
 * **revision**: a save says which one it was made from, and the Host refuses
 * one made from an older note. Nothing typed is lost then: the Host's note
 * stays, and this Window's is added below it (`mergeUnsavedNote`). A change
 * heard while typing here (`applyRemote`) is made to the typing instead.
 */

const DEBOUNCE_MS = 500;

/** How long a refused save waits for word of the change that outdated it,
 *  which is on its way, before both notes are kept. */
const REFUSED_WAIT_MS = 300;

/** Pending debounced-save timers, keyed by workspace id. Kept outside the
 *  store so they never trigger re-renders. */
const saveTimers = new Map<string, ReturnType<typeof setTimeout>>();

/** The revision each note shown here was made from. */
const revisions = new Map<string, number>();

/** Notes with typing not saved yet: when it was typed last. */
const unsaved = new Map<string, Date>();

/** Each note's saves and changes, one at a time. */
const queues = new Map<string, Promise<void>>();

function inTurn(workspaceId: string, job: () => Promise<void>): Promise<void> {
	const before = queues.get(workspaceId);
	const now = before ? before.then(job, job) : job();
	queues.set(workspaceId, now);
	const done = () => {
		if (queues.get(workspaceId) === now) queues.delete(workspaceId);
	};
	now.then(done, done);
	return now;
}

function clearTimer(workspaceId: string): void {
	const timer = saveTimers.get(workspaceId);
	if (timer) clearTimeout(timer);
	saveTimers.delete(workspaceId);
}

/** The newest version heard of a note that is not read here yet. */
const heardUnread = new Map<string, Note>();

/** A note changed on its Host: by another Window (its content only), or by
 *  an Agent (the change itself too, and the revision it was made to). */
export interface RemoteNote extends Note {
	baseRevision?: number;
	change?: NoteChange;
}

interface NotesState {
	/** workspace id → TipTap JSON string (`""` = no note yet). */
	contentByWorkspaceId: Record<string, string>;
	/** Workspaces whose note has been fetched at least once this session. */
	loadedWorkspaceIds: Set<string>;

	/** Fetch a workspace's note once and cache it. No-op if already loaded. */
	loadNote: (workspaceId: string) => Promise<void>;
	/** Instant in-memory update + scheduled debounced persist (typing path). */
	updateNoteLocal: (workspaceId: string, content: string) => void;
	/** Save the unsaved typing now (the debounce target). */
	persistNote: (workspaceId: string) => Promise<void>;
	/** Cancel any pending debounce and persist right now (blur / switch / close). */
	flushNote: (workspaceId: string) => Promise<void>;
	/** Drop any pending debounced save without persisting. Call when the
	 *  workspace is being deleted — its note row is cascade-deleted, so a
	 *  pending `notesApi.set` would hit a now-missing FK and error. */
	cancelPendingSave: (workspaceId: string) => void;
	/** The note changed on its Host. */
	applyRemote: (workspaceId: string, note: RemoteNote) => Promise<void>;
	/** This Window is back on these Workspaces' Host: save what was typed
	 *  meanwhile, or take what changed there. */
	syncNotes: (workspaceIds: readonly string[]) => Promise<void>;
}

export const useNotesStore = create<NotesState>((set, get) => {
	const put = (workspaceId: string, content: string) =>
		set((state) => ({
			contentByWorkspaceId: {
				...state.contentByWorkspaceId,
				[workspaceId]: content,
			},
		}));

	/** Show content that did not come from the open editor. */
	const show = (workspaceId: string, content: string) => {
		if (get().contentByWorkspaceId[workspaceId] === content) return;
		put(workspaceId, content);
		try {
			showInNotesEditor(workspaceId, parseNoteContent(content));
		} catch (e) {
			console.warn("[notes] cannot show the changed note", e);
		}
	};

	const saveLater = (workspaceId: string, ms: number) => {
		clearTimer(workspaceId);
		saveTimers.set(
			workspaceId,
			setTimeout(() => {
				saveTimers.delete(workspaceId);
				get()
					.persistNote(workspaceId)
					.catch(() => {});
			}, ms),
		);
	};

	/** The Host's note is newer than what the typing here was made from:
	 *  keep both. */
	const keepBoth = (workspaceId: string, note: Note) => {
		const typedAt = unsaved.get(workspaceId);
		const mine = get().contentByWorkspaceId[workspaceId] ?? "";
		revisions.set(workspaceId, note.revision);
		const both = typedAt && mergeUnsavedNote(note.content, mine, typedAt);
		if (both) {
			show(workspaceId, both);
			saveLater(workspaceId, 0);
		} else {
			unsaved.delete(workspaceId);
			clearTimer(workspaceId);
			show(workspaceId, note.content);
		}
	};

	const save = async (workspaceId: string, wait: boolean): Promise<void> => {
		const typedAt = unsaved.get(workspaceId);
		const content = get().contentByWorkspaceId[workspaceId];
		if (!typedAt || content === undefined) return;
		const base = revisions.get(workspaceId) ?? 0;
		let answer: Awaited<ReturnType<typeof notesApi.set>>;
		try {
			answer = await notesApi.set(workspaceId, content, base);
		} catch (error) {
			// Still unsaved: the next typing, or being back on its Host, tries
			// again.
			console.error(
				`Failed to persist note for workspace ${workspaceId}:`,
				error,
			);
			return;
		}
		// Deleted meanwhile: nothing is kept of it.
		if (!unsaved.has(workspaceId)) return;
		if (answer.saved) {
			revisions.set(workspaceId, answer.revision);
			// Typing done while the save was on its way has its own timer.
			if (get().contentByWorkspaceId[workspaceId] === content) {
				unsaved.delete(workspaceId);
			}
			return;
		}
		const { note } = answer;
		if (!wait) {
			keepBoth(workspaceId, note);
			return;
		}
		clearTimer(workspaceId);
		saveTimers.set(
			workspaceId,
			setTimeout(() => {
				saveTimers.delete(workspaceId);
				void inTurn(workspaceId, async () => {
					if (!unsaved.has(workspaceId)) return;
					// Heard of meanwhile, and already made to what is typed here.
					if ((revisions.get(workspaceId) ?? 0) >= note.revision) {
						await save(workspaceId, true);
					} else {
						keepBoth(workspaceId, note);
					}
				});
			}, REFUSED_WAIT_MS),
		);
	};

	return {
		contentByWorkspaceId: {},
		loadedWorkspaceIds: new Set(),

		loadNote: async (workspaceId) => {
			if (get().loadedWorkspaceIds.has(workspaceId)) return;
			try {
				const read = await notesApi.get(workspaceId);
				if (get().loadedWorkspaceIds.has(workspaceId)) return;
				// A change heard of while the read was on its way is newer.
				const heard = heardUnread.get(workspaceId);
				heardUnread.delete(workspaceId);
				const note = heard && heard.revision > read.revision ? heard : read;
				revisions.set(workspaceId, note.revision);
				put(workspaceId, note.content);
				set((state) => ({
					loadedWorkspaceIds: new Set(state.loadedWorkspaceIds).add(
						workspaceId,
					),
				}));
			} catch (error) {
				console.error(
					`Failed to load note for workspace ${workspaceId}:`,
					error,
				);
			}
		},

		updateNoteLocal: (workspaceId, content) => {
			unsaved.set(workspaceId, new Date());
			put(workspaceId, content);
			saveLater(workspaceId, DEBOUNCE_MS);
		},

		persistNote: (workspaceId) =>
			inTurn(workspaceId, () => save(workspaceId, true)),

		flushNote: async (workspaceId) => {
			clearTimer(workspaceId);
			await get().persistNote(workspaceId);
		},

		cancelPendingSave: (workspaceId) => {
			clearTimer(workspaceId);
			unsaved.delete(workspaceId);
		},

		applyRemote: (workspaceId, note) =>
			inTurn(workspaceId, async () => {
				// Not read here yet: kept for a read that may be on its way.
				if (!get().loadedWorkspaceIds.has(workspaceId)) {
					const heard = heardUnread.get(workspaceId);
					if (!heard || note.revision > heard.revision) {
						heardUnread.set(workspaceId, note);
					}
					return;
				}
				const base = revisions.get(workspaceId) ?? 0;
				if (note.revision <= base) return;
				if (!unsaved.has(workspaceId)) {
					revisions.set(workspaceId, note.revision);
					show(workspaceId, note.content);
					return;
				}
				// An Agent's change to the very note typed in here: made to what is
				// typed. Replacing all of it needs an editor to undo it in.
				const { change } = note;
				const fits =
					change &&
					note.baseRevision === base &&
					(change.op !== "write" || notesEditorFor(workspaceId));
				const mine = get().contentByWorkspaceId[workspaceId] ?? "";
				const next = fits ? applyNoteChange(mine, change) : null;
				if (next === null) {
					keepBoth(workspaceId, note);
					return;
				}
				revisions.set(workspaceId, note.revision);
				show(workspaceId, next);
				saveLater(workspaceId, DEBOUNCE_MS);
			}),

		syncNotes: async (workspaceIds) => {
			const loaded = get().loadedWorkspaceIds;
			await Promise.all(
				workspaceIds
					.filter((id) => loaded.has(id))
					.map((id) =>
						inTurn(id, async () => {
							let note: Note;
							try {
								note = await notesApi.get(id);
							} catch {
								return;
							}
							const typed = unsaved.has(id);
							if (note.revision !== (revisions.get(id) ?? 0)) {
								const mine = get().contentByWorkspaceId[id] ?? "";
								if (typed && !sameNote(note.content, mine)) {
									keepBoth(id, note);
								} else {
									unsaved.delete(id);
									revisions.set(id, note.revision);
									show(id, note.content);
								}
							}
							clearTimer(id);
							await save(id, false);
							// Refused once more: both are kept, and saved now.
							clearTimer(id);
							await save(id, false);
						}),
					),
			);
		},
	};
});

onSharedFromRust<RemoteNote & { workspaceId: string; fromHost?: string }>(
	"note-changed",
	({ workspaceId, fromHost, ...note }) => {
		// A Host writes only its own Workspaces' notes (ADR-0065).
		if (!sentByOwnerOf(fromHost, "workspace", workspaceId)) return;
		void useNotesStore.getState().applyRemote(workspaceId, note);
	},
);

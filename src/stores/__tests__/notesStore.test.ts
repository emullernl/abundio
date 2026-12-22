import { beforeEach, describe, expect, it, vi } from "vitest";
import { useNotesStore } from "../notesStore";

vi.mock("../../lib/ipc", () => ({
	notes: {
		get: vi.fn(),
		set: vi.fn(),
	},
}));

import { notes } from "../../lib/ipc";
import { noteToText } from "../../lib/notesText";

const doc = (...lines: string[]) =>
	JSON.stringify({
		type: "doc",
		content: lines.map((text) => ({
			type: "paragraph",
			content: [{ type: "text", text }],
		})),
	});
const textOf = (id: string) =>
	noteToText(JSON.parse(useNotesStore.getState().contentByWorkspaceId[id]));
/** A note read from its Host at revision 1. */
async function shown(id: string, ...lines: string[]) {
	vi.mocked(notes.get).mockResolvedValueOnce({
		content: doc(...lines),
		revision: 1,
	});
	await useNotesStore.getState().loadNote(id);
}

function resetStore() {
	useNotesStore.setState({
		contentByWorkspaceId: {},
		loadedWorkspaceIds: new Set(),
	});
}

describe("notesStore", () => {
	beforeEach(() => {
		vi.clearAllMocks();
		vi.useRealTimers();
		resetStore();
		vi.mocked(notes.set)
			.mockReset()
			.mockImplementation(async (_w, _c, base) => ({
				saved: true,
				revision: base + 1,
			}));
	});

	it("loadNote populates the cache and marks loaded", async () => {
		vi.mocked(notes.get).mockResolvedValueOnce({
			content: "stored-json",
			revision: 3,
		});
		await useNotesStore.getState().loadNote("w1");
		expect(notes.get).toHaveBeenCalledWith("w1");
		expect(useNotesStore.getState().contentByWorkspaceId.w1).toBe(
			"stored-json",
		);
		expect(useNotesStore.getState().loadedWorkspaceIds.has("w1")).toBe(true);
	});

	it("loadNote takes a change heard while the read was on its way", async () => {
		let answer!: (n: { content: string; revision: number }) => void;
		vi.mocked(notes.get).mockReturnValueOnce(
			new Promise((r) => {
				answer = r;
			}),
		);
		const loading = useNotesStore.getState().loadNote("racing");
		await useNotesStore
			.getState()
			.applyRemote("racing", { content: doc("old", "added"), revision: 5 });
		answer({ content: doc("old"), revision: 4 });
		await loading;
		expect(textOf("racing")).toContain("added");
	});

	it("loadNote is a no-op once loaded", async () => {
		vi.mocked(notes.get).mockResolvedValue({ content: "once", revision: 1 });
		await useNotesStore.getState().loadNote("w1");
		await useNotesStore.getState().loadNote("w1");
		expect(notes.get).toHaveBeenCalledTimes(1);
	});

	it("updateNoteLocal updates cache without persisting immediately", () => {
		vi.useFakeTimers();
		useNotesStore.getState().updateNoteLocal("w1", "typed");
		expect(useNotesStore.getState().contentByWorkspaceId.w1).toBe("typed");
		expect(notes.set).not.toHaveBeenCalled();
	});

	it("updateNoteLocal persists after the debounce window", () => {
		vi.useFakeTimers();
		useNotesStore.getState().updateNoteLocal("w1", "typed");
		vi.advanceTimersByTime(500);
		expect(notes.set).toHaveBeenCalledWith("w1", "typed", expect.any(Number));
	});

	it("flushNote persists current content and cancels the pending debounce", async () => {
		vi.useFakeTimers();
		useNotesStore.getState().updateNoteLocal("w1", "latest");
		await useNotesStore.getState().flushNote("w1");
		expect(notes.set).toHaveBeenCalledTimes(1);
		expect(notes.set).toHaveBeenCalledWith("w1", "latest", expect.any(Number));
		// The debounce timer must not fire a second write afterwards.
		vi.advanceTimersByTime(500);
		expect(notes.set).toHaveBeenCalledTimes(1);
	});

	it("cancelPendingSave drops the pending debounce without persisting", () => {
		vi.useFakeTimers();
		useNotesStore.getState().updateNoteLocal("w1", "typed");
		// Workspace is being deleted — its note row is cascade-deleted, so the
		// pending save must not fire (it would error on a missing FK).
		useNotesStore.getState().cancelPendingSave("w1");
		vi.advanceTimersByTime(500);
		expect(notes.set).not.toHaveBeenCalled();
	});

	it("flushNote writes nothing when nothing was typed", async () => {
		await shown("w2", "a");
		await useNotesStore.getState().flushNote("w2");
		expect(notes.set).not.toHaveBeenCalled();
	});

	describe("a note changed elsewhere (ADR-0100)", () => {
		beforeEach(() => vi.useFakeTimers());
		const type = (id: string, ...lines: string[]) =>
			useNotesStore.getState().updateNoteLocal(id, doc(...lines));

		it("shows another app's save", async () => {
			await shown("r1", "a");
			await useNotesStore
				.getState()
				.applyRemote("r1", { content: doc("b"), revision: 2 });
			expect(textOf("r1")).toBe("b");
			expect(notes.set).not.toHaveBeenCalled();
		});

		it("makes an Agent's change to what is being typed, and saves again", async () => {
			await shown("r2", "plan");
			type("r2", "plan", "typing");
			await useNotesStore.getState().applyRemote("r2", {
				content: doc("plan", "from the Agent"),
				revision: 2,
				baseRevision: 1,
				change: { op: "append", text: "from the Agent", byline: "Agent One" },
			});
			expect(textOf("r2")).toMatch(/^plan\ntyping\n.*from the Agent$/);
			await vi.advanceTimersByTimeAsync(500);
			expect(notes.set).toHaveBeenCalledTimes(1);
			expect(vi.mocked(notes.set).mock.calls[0][2]).toBe(2);
		});

		it("keeps both when a save is refused, and saves the merged note", async () => {
			await shown("r3", "a");
			type("r3", "mine");
			vi.mocked(notes.set).mockResolvedValueOnce({
				saved: false,
				note: { content: doc("theirs"), revision: 5 },
			});
			await vi.advanceTimersByTimeAsync(1000);
			expect(textOf("r3")).toMatch(
				/^theirs\n\*\*Unsaved notes from .+\*\*\nmine$/,
			);
			expect(vi.mocked(notes.set).mock.calls[1][2]).toBe(5);
		});

		it("adds nothing when a refused save says the same", async () => {
			await shown("r4", "a");
			type("r4", "same");
			vi.mocked(notes.set).mockResolvedValueOnce({
				saved: false,
				note: { content: doc("same"), revision: 5 },
			});
			await vi.advanceTimersByTimeAsync(1000);
			expect(textOf("r4")).toBe("same");
			expect(notes.set).toHaveBeenCalledTimes(1);
		});

		it("does not merge a refused save whose cause it hears of a moment later", async () => {
			await shown("r5", "a");
			type("r5", "a", "mine");
			vi.mocked(notes.set).mockResolvedValueOnce({
				saved: false,
				note: { content: doc("a", "agent"), revision: 2 },
			});
			await vi.advanceTimersByTimeAsync(500);
			await useNotesStore.getState().applyRemote("r5", {
				content: doc("a", "agent"),
				revision: 2,
				baseRevision: 1,
				change: { op: "edit", old: "a\n", new: "agent\n" },
			});
			await vi.advanceTimersByTimeAsync(1000);
			expect(textOf("r5")).not.toContain("Unsaved notes");
			expect(vi.mocked(notes.set).mock.lastCall?.[2]).toBe(2);
		});

		it("back on its Host, saves what was typed or keeps both", async () => {
			await shown("r6", "a");
			type("r6", "offline");
			vi.mocked(notes.set).mockRejectedValueOnce(new Error("offline"));
			await vi.advanceTimersByTimeAsync(500);
			vi.mocked(notes.get).mockResolvedValueOnce({
				content: doc("agent's"),
				revision: 4,
			});
			await useNotesStore.getState().syncNotes(["r6"]);
			expect(textOf("r6")).toMatch(
				/^agent's\n.*Unsaved notes from .*\noffline$/,
			);
			expect(vi.mocked(notes.set).mock.lastCall?.[2]).toBe(4);
		});
	});
});

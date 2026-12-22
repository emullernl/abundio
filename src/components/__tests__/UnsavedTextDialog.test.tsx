import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
	folderThere: true,
	save: vi.fn(),
	copied: [] as string[],
}));
vi.mock("../../lib/unsavedText", () => ({
	folderExists: async () => h.folderThere,
	saveUnsavedText: (...a: unknown[]) => h.save(...a),
}));
vi.mock("../../lib/clipboard", () => ({
	writeClipboardText: async (t: string) => {
		h.copied.push(t);
	},
}));

import { useUnsavedTextStore } from "../../stores/unsavedTextStore";
import { UnsavedTextChip, UnsavedTextDialog } from "../UnsavedTextDialog";

const text = (name: string) => ({
	filePath: `/w/${name}`,
	fileName: name,
	workspaceName: "Work",
	hostId: null,
	content: `text of ${name}`,
	base: null,
});
let root: Root;
let host: HTMLElement;
const show = () =>
	act(async () => {
		root.render(
			<>
				<UnsavedTextDialog />
				<UnsavedTextChip />
			</>,
		);
	});
const buttons = (label: string) =>
	[...document.querySelectorAll("button")].filter(
		(b) => b.textContent === label,
	);
/** Clicks the first button with this text, or the last (a confirm's). */
const click = (label: string, which: 0 | -1 = 0) =>
	act(async () => {
		buttons(label).slice(which)[0]?.click();
	});
const names = () =>
	useUnsavedTextStore.getState().entries.map((e) => e.fileName);

beforeEach(() => {
	host = document.body.appendChild(document.createElement("div"));
	root = createRoot(host);
	h.folderThere = true;
	h.save.mockReset().mockResolvedValue({ state: "saved" });
	h.copied.length = 0;
	useUnsavedTextStore.setState({ entries: [], open: false });
	useUnsavedTextStore.getState().add([text("a.ts"), text("b.ts")]);
});
afterEach(() => {
	act(() => root.unmount());
	host.remove();
});

describe("UnsavedTextDialog", () => {
	it("copies, and discards one after asking", async () => {
		await show();
		await click("Copy");
		expect(h.copied).toEqual(["text of a.ts"]);
		await click("Discard");
		expect(names()).toEqual(["a.ts", "b.ts"]);
		await click("Discard", -1);
		expect(names()).toEqual(["b.ts"]);
	});

	it("discards all only after asking once more", async () => {
		await show();
		await click("Discard all");
		expect(names()).toHaveLength(2);
		await click("Discard all", -1);
		expect(names()).toEqual([]);
	});

	it("keeps the text when closed, and the Status bar opens it again", async () => {
		await show();
		await click("Decide later");
		expect(document.querySelector('[role="dialog"]')).toBeNull();
		expect(names()).toHaveLength(2);
		await click("2 unsaved");
		expect(document.querySelector('[role="dialog"]')).toBeTruthy();
	});

	it("cannot save where the folder is gone, and says why", async () => {
		h.folderThere = false;
		await show();
		expect(document.body.textContent).toContain("folder no longer exists");
		expect(buttons("Save")[0].disabled).toBe(true);
	});

	it("asks before replacing a file changed on disk", async () => {
		h.save.mockResolvedValueOnce({ state: "changed" });
		await show();
		await click("Save");
		await click("Replace");
		expect(h.save).toHaveBeenLastCalledWith(
			expect.objectContaining({ fileName: "a.ts" }),
			{ overwrite: true },
		);
	});
});

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../../lib/ipc", () => ({
	promptAttachments: { fromClipboard: vi.fn() },
}));
const openDialog = vi.fn();
vi.mock("../../../lib/desktop", () => ({
	openDialog: (...a: unknown[]) => openDialog(...a),
}));

import type { HandoffSource } from "../../../lib/ipc";
import { promptAttachments } from "../../../lib/ipc";
import { AttachmentField } from "../AttachmentField";

const fromClipboard = vi.mocked(promptAttachments.fromClipboard);

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
	(
		globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
	).IS_REACT_ACT_ENVIRONMENT = true;
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
	fromClipboard.mockReset();
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

function render(paths: string[], multiple: boolean, onChange = vi.fn()) {
	act(() => {
		root.render(
			<AttachmentField multiple={multiple} paths={paths} onChange={onChange} />,
		);
	});
	return onChange;
}

function pasteButton(): HTMLButtonElement {
	const btn = Array.from(container.querySelectorAll("button")).find((b) =>
		b.textContent?.includes("Paste from clipboard"),
	);
	if (!btn) throw new Error("no Paste from clipboard button");
	return btn;
}

async function clickPaste() {
	await act(async () => {
		pasteButton().click();
	});
}

describe("AttachmentField — Paste from clipboard", () => {
	it("appends the saved clipboard image to a multi-file value", async () => {
		fromClipboard.mockResolvedValue(["/att/abc.png"]);
		const onChange = render(["/a.txt"], true);
		await clickPaste();
		expect(onChange).toHaveBeenCalledWith(["/a.txt", "/att/abc.png"]);
	});

	it("replaces the value when only one file is allowed", async () => {
		fromClipboard.mockResolvedValue(["/att/abc.png"]);
		const onChange = render(["/a.txt"], false);
		await clickPaste();
		expect(onChange).toHaveBeenCalledWith(["/att/abc.png"]);
	});

	it("says so when the clipboard holds no image, and changes nothing", async () => {
		fromClipboard.mockResolvedValue([]);
		const onChange = render([], true);
		await clickPaste();
		expect(onChange).not.toHaveBeenCalled();
		expect(container.textContent).toContain(
			"no image or file on the clipboard",
		);
	});

	it("attaches every copied file when several are allowed", async () => {
		fromClipboard.mockResolvedValue(["/x/one.png", "/x/two.pdf"]);
		const onChange = render([], true);
		await clickPaste();
		expect(onChange).toHaveBeenCalledWith(["/x/one.png", "/x/two.pdf"]);
	});

	it("shows a clipboard error", async () => {
		fromClipboard.mockRejectedValue("Clipboard error: read failed");
		const onChange = render([], true);
		await clickPaste();
		expect(onChange).not.toHaveBeenCalled();
		expect(container.textContent).toContain("read failed");
	});
});

describe("AttachmentField — hand-off to a remote Host or container", () => {
	const PREVIEW = { thumb: "t", full: "f", width: 4, height: 2 };

	function renderWith(
		handoff: (
			from: HandoffSource,
		) => Promise<{ path: string; preview: typeof PREVIEW }>,
		onHandedOff = vi.fn(),
	) {
		const onChange = vi.fn();
		act(() => {
			root.render(
				<AttachmentField
					multiple
					paths={[]}
					onChange={onChange}
					handoff={handoff}
					onHandedOff={onHandedOff}
				/>,
			);
		});
		return { onChange, onHandedOff };
	}

	function chooseButton(): HTMLButtonElement {
		const btn = Array.from(container.querySelectorAll("button")).find((b) =>
			b.textContent?.includes("Choose file"),
		);
		if (!btn) throw new Error("no Choose file button");
		return btn;
	}

	it("hands picked images off and attaches where the Host saved them", async () => {
		openDialog.mockResolvedValue(["/local/a.png", "/local/b.jpg"]);
		const handoff = vi
			.fn()
			.mockImplementation(async (from: { path: string }) => ({
				path: `/host/${from.path.split("/").pop()}.png`,
				preview: PREVIEW,
			}));
		const { onChange, onHandedOff } = renderWith(handoff);
		await act(async () => {
			chooseButton().click();
		});
		expect(openDialog.mock.calls[0][0].filters[0].extensions).toContain("png");
		expect(handoff).toHaveBeenCalledWith({
			source: "path",
			path: "/local/a.png",
		});
		expect(onChange).toHaveBeenCalledWith([
			"/host/a.png.png",
			"/host/b.jpg.png",
		]);
		expect(onHandedOff).toHaveBeenCalledTimes(2);
	});

	it("refuses a picked file that is not an image", async () => {
		openDialog.mockResolvedValue(["/local/notes.txt"]);
		const handoff = vi.fn();
		const { onChange } = renderWith(handoff);
		await act(async () => {
			chooseButton().click();
		});
		expect(handoff).not.toHaveBeenCalled();
		expect(onChange).not.toHaveBeenCalled();
		expect(container.textContent).toContain(
			"Only images can be attached to a remote or container Workspace.",
		);
	});

	it("attaches the path on the Host, not the local clipboard route", async () => {
		const handoff = vi.fn().mockResolvedValue({
			path: "/home/abundio/.abundio/pasted-images/a.png",
			preview: PREVIEW,
		});
		const { onChange, onHandedOff } = renderWith(handoff);
		await clickPaste();
		expect(fromClipboard).not.toHaveBeenCalled();
		expect(onChange).toHaveBeenCalledWith([
			"/home/abundio/.abundio/pasted-images/a.png",
		]);
		expect(onHandedOff).toHaveBeenCalledWith(
			"/home/abundio/.abundio/pasted-images/a.png",
			PREVIEW,
		);
	});

	it("says Sending image… while it travels", async () => {
		let finish: (v: unknown) => void = () => {};
		const handoff = vi.fn(
			() =>
				new Promise<{ path: string; preview: typeof PREVIEW }>((r) => {
					finish = r as (v: unknown) => void;
				}),
		);
		renderWith(handoff);
		await act(async () => {
			pasteButton().click();
		});
		expect(container.textContent).toContain("Sending image…");
		await act(async () => {
			finish({ path: "/p.png", preview: PREVIEW });
		});
		expect(container.textContent).not.toContain("Sending image…");
	});

	it("shows the plain reason and attaches nothing when it fails", async () => {
		const handoff = vi
			.fn()
			.mockRejectedValue("Invalid operation: E_PASTED_IMAGE_HOST: raw detail");
		const { onChange, onHandedOff } = renderWith(handoff);
		await clickPaste();
		expect(onChange).not.toHaveBeenCalled();
		expect(onHandedOff).not.toHaveBeenCalled();
		expect(container.textContent).toContain(
			"The image could not be attached: the remote computer is not connected.",
		);
		expect(container.textContent).not.toContain("raw detail");
	});

	it("refuses copied files", async () => {
		const handoff = vi.fn().mockRejectedValue("E_PASTED_IMAGE_FILES: files");
		const { onChange } = renderWith(handoff);
		await clickPaste();
		expect(onChange).not.toHaveBeenCalled();
		expect(container.textContent).toContain(
			"Copied files cannot be attached to a remote or container Workspace. Paste an image instead.",
		);
	});
});

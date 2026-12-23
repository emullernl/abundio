import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const save = vi.fn();
vi.mock("@tauri-apps/plugin-dialog", () => ({
	save: (...a: unknown[]) => save(...a),
}));

const kinds = vi.hoisted(() => vi.fn());
const list = vi.hoisted(() => vi.fn());
vi.mock("../../../lib/ipc", () => ({
	machineFs: {
		list,
		kinds,
		home: () => Promise.resolve("/home/dev"),
		roots: () => Promise.resolve(["/"]),
	},
}));

import { EnvExportDialog } from "../EnvExportDialog";

describe("EnvExportDialog", () => {
	let container: HTMLDivElement;
	let root: ReturnType<typeof createRoot>;

	beforeEach(() => {
		container = document.createElement("div");
		document.body.appendChild(container);
		root = createRoot(container);
		save.mockReset();
	});

	afterEach(() => {
		act(() => {
			root.unmount();
		});
		container.remove();
	});

	function render(
		overrides: Partial<Parameters<typeof EnvExportDialog>[0]> = {},
	) {
		const onExport = vi.fn().mockResolvedValue(null);
		const onExportHere = vi.fn().mockResolvedValue(null);
		act(() => {
			root.render(
				<EnvExportDialog
					bundle="production"
					count={3}
					inheritedCount={0}
					workspaceFolder="/tmp/proj"
					host={null}
					onExport={onExport}
					onExportHere={onExportHere}
					onClose={() => {}}
					{...overrides}
				/>,
			);
		});
		return { onExport, onExportHere };
	}

	const button = (label: string) =>
		Array.from(container.querySelectorAll("button")).find(
			(el) => el.textContent === label,
		) as HTMLButtonElement | undefined;

	it("names the bundle and how many variables will be written", () => {
		render();
		expect(container.textContent).toContain("production");
		expect(container.textContent).toContain("3 variables");
	});

	it("shows no plaintext preview", () => {
		render();
		// The whole point: this dialog never renders a value.
		expect(container.querySelector("textarea")).toBeNull();
		expect(container.querySelector("code")).toBeNull();
	});

	it("says how many rows are inherited and therefore left out", () => {
		render({ count: 1, inheritedCount: 2 });
		expect(container.textContent).toContain("2 variables are inherited");
	});

	// Defaults to `<folder>/<bundle>.env`, never a bare `.env` that would
	// replace the project's own file on a careless Enter.
	it("defaults the save dialog to <folder>/<bundle>.env", async () => {
		save.mockResolvedValue("/tmp/proj/production.env");
		const { onExport } = render();

		await act(async () => {
			button("Choose file…")?.dispatchEvent(
				new MouseEvent("click", { bubbles: true }),
			);
		});

		expect(save).toHaveBeenCalledWith(
			expect.objectContaining({ defaultPath: "/tmp/proj/production.env" }),
		);
		expect(onExport).toHaveBeenCalledWith("/tmp/proj/production.env");
	});

	it("does nothing when the user cancels the save dialog", async () => {
		save.mockResolvedValue(null);
		const { onExport } = render();

		await act(async () => {
			button("Choose file…")?.dispatchEvent(
				new MouseEvent("click", { bubbles: true }),
			);
		});

		expect(onExport).not.toHaveBeenCalled();
	});

	it("refuses to export a bundle with nothing in it", () => {
		render({ count: 0 });
		expect(button("Choose file…")?.disabled).toBe(true);
		expect(container.textContent).toContain("No variables");
	});

	// The reason is shown here rather than pointed at: the variables list that
	// also carries it is behind this modal.
	it("shows the refusal reason inline and claims no file was written", async () => {
		save.mockResolvedValue("/tmp/proj/production.env");
		const reason =
			"Cannot export production: 1 variable(s) could not be decrypted (BAD). Nothing was written.";
		render({ onExport: vi.fn().mockResolvedValue(reason) });

		await act(async () => {
			button("Choose file…")?.dispatchEvent(
				new MouseEvent("click", { bubbles: true }),
			);
		});

		expect(container.textContent).toContain(reason);
		expect(container.textContent).not.toContain("Written to");
		expect(container.textContent).not.toContain("See the message in the list");
	});

	// Both dialogs open from the same settings section, so they must stack and
	// announce themselves the same way.
	it("is an announced dialog above the settings modal", () => {
		render();
		const dialog = container.querySelector('[role="dialog"]');
		expect(dialog?.getAttribute("aria-label")).toBe(
			"Export production to a .env file",
		);
		const backdrop = container.querySelector('[role="presentation"]');
		expect(backdrop).not.toBeNull();
	});

	// Escape belongs to the topmost overlay; the hook's stack supplies that.
	it("closes on Escape", () => {
		const onClose = vi.fn();
		render({ onClose });
		act(() => {
			document.dispatchEvent(
				new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
			);
		});
		expect(onClose).toHaveBeenCalled();
	});

	describe("for a Workspace on a Host", () => {
		const host = { id: "h1", name: "devbox" };
		const click = async (label: string) => {
			const el = Array.from(document.body.querySelectorAll("button")).find(
				(b) => b.textContent === label,
			);
			if (!el) throw new Error(`no button ${label}`);
			await act(async () => el.click());
		};

		beforeEach(() => {
			list.mockReset().mockResolvedValue([]);
			kinds.mockReset().mockResolvedValue(["missing"]);
		});

		it("offers this computer first, then the Host", () => {
			render({ host });
			const labels = Array.from(container.querySelectorAll("button")).map(
				(b) => b.textContent,
			);
			expect(labels).toEqual([
				"Save on this computer…",
				"Save on devbox…",
				"Cancel",
			]);
		});

		it("offers neither for a bundle with nothing in it", () => {
			render({ host, count: 0 });
			expect(button("Save on this computer…")?.disabled).toBe(true);
			expect(button("Save on devbox…")?.disabled).toBe(true);
		});

		it("saves here through the system dialog, without the Host's folder", async () => {
			save.mockResolvedValue("/Users/me/production.env");
			const { onExport, onExportHere } = render({ host });
			await click("Save on this computer…");

			expect(save.mock.calls[0][0].defaultPath).toBe("production.env");
			expect(onExportHere).toHaveBeenCalledWith(
				"/Users/me/production.env",
				"h1",
			);
			expect(onExport).not.toHaveBeenCalled();
			expect(container.textContent).toContain(
				"/Users/me/production.env on this computer",
			);
		});

		it("saves on the Host through the Host file picker", async () => {
			const { onExport, onExportHere } = render({ host });
			await click("Save on devbox…");
			expect(list).toHaveBeenCalledWith("h1", "/tmp/proj");
			await click("Save");

			expect(kinds).toHaveBeenCalledWith("h1", ["/tmp/proj/production.env"]);
			expect(save).not.toHaveBeenCalled();
			expect(onExportHere).not.toHaveBeenCalled();
			expect(onExport).toHaveBeenCalledWith("/tmp/proj/production.env");
			expect(container.textContent).toContain(
				"/tmp/proj/production.env on devbox",
			);
		});

		it("closes only the picker on Escape, writing nothing", async () => {
			const onClose = vi.fn();
			const { onExport } = render({ host, onClose });
			await click("Save on devbox…");
			act(() => {
				document.dispatchEvent(
					new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
				);
			});
			expect(document.body.querySelectorAll('[role="dialog"]')).toHaveLength(1);
			expect(onClose).not.toHaveBeenCalled();
			expect(onExport).not.toHaveBeenCalled();
		});

		it.each([
			["Channel error: not connected to h1", "Not connected to devbox."],
			[
				"Channel error: the connection to the Host was lost; the action may have happened, so check before retrying",
				"devbox did not answer. Nothing was written.",
			],
		])("says plainly why nothing was saved here: %s", async (raw, shown) => {
			save.mockResolvedValue("/Users/me/production.env");
			render({ host, onExportHere: vi.fn().mockResolvedValue(raw) });
			await click("Save on this computer…");
			expect(container.textContent).toContain(shown);
			expect(container.textContent).not.toContain("Written to");
		});
	});
});

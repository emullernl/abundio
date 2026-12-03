import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../lib/desktop", async (importOriginal) => ({
	...(await importOriginal<typeof import("../../lib/desktop")>()),
	openDialog: vi.fn(() => Promise.resolve("/home/dev/app")),
}));
vi.mock("../../lib/ipc", async (importOriginal) => {
	const real = await importOriginal<typeof import("../../lib/ipc")>();
	return {
		...real,
		workspaces: {
			...real.workspaces,
			folderCheck: vi.fn(() => new Promise(() => {})),
		},
		containersApi: {
			...real.containersApi,
			dockerCheck: vi.fn(() =>
				Promise.resolve({ installed: false, running: false, message: null }),
			),
		},
	};
});

import { NewWorkspaceDialog } from "../NewWorkspaceDialog";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

async function fillAndCreate(onSubmit: (args: unknown) => void, on: boolean) {
	await act(async () => {
		root.render(
			<NewWorkspaceDialog isOpen onClose={() => {}} onSubmit={onSubmit} />,
		);
	});
	const choose = [...container.querySelectorAll("button")].find((b) =>
		b.textContent?.includes("Choose folder"),
	);
	await act(async () => {
		choose?.click();
	});
	const toggle = container.querySelector<HTMLButtonElement>(
		'[role="switch"][aria-label="Run in container"]',
	);
	expect(toggle?.getAttribute("aria-checked")).toBe("false");
	if (on) {
		await act(async () => {
			toggle?.click();
		});
		expect(toggle?.getAttribute("aria-checked")).toBe("true");
		// This Host has no Docker (mocked): said before the Workspace is made.
		expect(container.querySelector('[role="note"]')?.textContent).toContain(
			"Docker isn't installed",
		);
	}
	const create = [...container.querySelectorAll("button")].find(
		(b) => b.textContent?.trim() === "Create",
	);
	await act(async () => {
		create?.click();
	});
}

describe("NewWorkspaceDialog: Run in container (ABIO-16)", () => {
	it("is off by default", async () => {
		const onSubmit = vi.fn();
		await fillAndCreate(onSubmit, false);
		expect(onSubmit).toHaveBeenCalledWith(
			expect.objectContaining({
				folderPath: "/home/dev/app",
				container: false,
			}),
		);
	});

	it("asks for a Container workspace when switched on", async () => {
		const onSubmit = vi.fn();
		await fillAndCreate(onSubmit, true);
		expect(onSubmit).toHaveBeenCalledWith(
			expect.objectContaining({ container: true }),
		);
	});
});

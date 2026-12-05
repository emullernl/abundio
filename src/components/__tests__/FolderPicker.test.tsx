import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const dir = (path: string) => ({
	name: path.slice(path.lastIndexOf("/") + 1),
	path,
	isDir: true,
	isSymlink: false,
	size: 0,
	extension: null,
});
let tree: Record<string, string[]>;
const list = vi.fn((_h: string | null, path: string) => {
	const kids = tree[path];
	return kids
		? Promise.resolve(kids.map(dir))
		: Promise.reject(new Error("Permission denied (os error 13)"));
});
const create = vi.fn((_h: string | null, path: string) => {
	const parent = path.slice(0, path.lastIndexOf("/"));
	if (tree[path]) {
		return Promise.reject(new Error(`folder already exists: ${path}`));
	}
	tree[path] = [];
	tree[parent] = [...(tree[parent] ?? []), path];
	return Promise.resolve();
});

vi.mock("../../lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("../../lib/ipc")>()),
	folderBrowse: {
		list: (h: string | null, p: string) => list(h, p),
		home: () => Promise.resolve("/home/dev"),
		roots: () => Promise.resolve(["/"]),
		create: (h: string | null, p: string) => create(h, p),
	},
}));

import { useSettingsStore } from "../../stores/settingsStore";
import { FolderBrowser, FolderPickerDialog } from "../FolderPicker";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let picks: (string | null)[];

beforeEach(() => {
	tree = {
		"/": ["/home"],
		"/home": ["/home/dev"],
		"/home/dev": ["/home/dev/app", "/home/dev/locked"],
		"/home/dev/app": ["/home/dev/app/src"],
		"/home/dev/app/src": [],
		"/code": ["/code/x"],
	};
	list.mockClear();
	create.mockClear();
	picks = [];
	useSettingsStore.setState({ recentFolders: {} });
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

const flush = () => act(async () => {});
const row = (path: string) =>
	document.body.querySelector<HTMLElement>(`[data-path="${path}"]`);
const last = () => picks[picks.length - 1];

async function render(hostId: string | null = null, machine = "local") {
	await act(async () => {
		root.render(
			<FolderBrowser
				hostId={hostId}
				machine={machine}
				onPick={(p) => picks.push(p)}
			/>,
		);
	});
	await flush();
}

async function fire(el: Element | null, type: "click" | "dblclick") {
	await act(async () => {
		el?.dispatchEvent(new MouseEvent(type, { bubbles: true }));
	});
	await flush();
}

function typeInto(input: HTMLInputElement, value: string) {
	const setter = Object.getOwnPropertyDescriptor(
		HTMLInputElement.prototype,
		"value",
	)?.set;
	act(() => {
		setter?.call(input, value);
		input.dispatchEvent(new Event("input", { bubbles: true }));
	});
}

async function key(el: Element | null, k: string) {
	await act(async () => {
		el?.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
	});
	await flush();
}

describe("Folder picker", () => {
	it("opens in home and picks nothing until the user does", async () => {
		await render();
		expect(list).toHaveBeenCalledWith(null, "/home/dev");
		expect(row("/home/dev/app")).not.toBeNull();
		expect(last() ?? null).toBeNull();
	});

	it("picks on one click and opens on a double-click", async () => {
		await render();
		await fire(row("/home/dev/app"), "click");
		expect(last()).toBe("/home/dev/app");
		await fire(row("/home/dev/app"), "dblclick");
		expect(row("/home/dev/app/src")).not.toBeNull();
		// Nothing highlighted inside: the opened folder is the pick.
		expect(last()).toBe("/home/dev/app");
	});

	it("moves with the arrow keys", async () => {
		await render();
		const listbox = container.querySelector('[role="listbox"]');
		await key(listbox, "ArrowDown");
		expect(last()).toBe("/home/dev/app");
		await key(listbox, "ArrowRight");
		expect(row("/home/dev/app/src")).not.toBeNull();
		await key(listbox, "ArrowLeft");
		expect(row("/home/dev/app")?.getAttribute("aria-selected")).toBe("true");
	});

	it("shows why a folder can't be opened, and stays put", async () => {
		await render();
		await fire(row("/home/dev/locked"), "dblclick");
		expect(container.querySelector('[role="alert"]')?.textContent).toContain(
			"Permission denied",
		);
		expect(row("/home/dev/app")).not.toBeNull();
	});

	it("goes to a typed path on Enter", async () => {
		await render();
		const input = container.querySelector<HTMLInputElement>(
			'[aria-label="Folder path"]',
		);
		if (!input) throw new Error("no path box");
		typeInto(input, "/code");
		await key(input, "Enter");
		expect(row("/code/x")).not.toBeNull();
		expect(last()).toBe("/code");
	});

	it("makes a New folder and picks it, or says it exists", async () => {
		await render();
		const newButton = container.querySelector<HTMLButtonElement>(
			'[aria-label="New folder"]',
		);
		await fire(newButton, "click");
		const nameBox = container.querySelector<HTMLInputElement>(
			'[aria-label="New folder name"]',
		);
		if (!nameBox) throw new Error("no name box");
		typeInto(nameBox, "app");
		await key(nameBox, "Enter");
		expect(container.textContent).toContain("is already here");
		typeInto(nameBox, "a/b");
		await key(nameBox, "Enter");
		expect(container.textContent).toContain("can't contain");
		typeInto(nameBox, "fresh");
		await key(nameBox, "Enter");
		expect(create).toHaveBeenLastCalledWith(null, "/home/dev/fresh");
		expect(row("/home/dev/fresh")?.getAttribute("aria-selected")).toBe("true");
		expect(last()).toBe("/home/dev/fresh");
	});

	it("opens in the newest Recent folder that still lists", async () => {
		useSettingsStore.setState({
			recentFolders: { local: ["/gone", "/code"], other: ["/home"] },
		});
		await render();
		expect(row("/code/x")).not.toBeNull();
		// Chips for this machine only.
		const jumps = container.querySelector(
			'[data-testid="folder-picker-jumps"]',
		);
		expect(jumps?.textContent).toContain("code");
		expect(jumps?.textContent).not.toContain("home");
	});

	it("resolves a relative typed path inside the viewed folder", async () => {
		await render();
		const input = container.querySelector<HTMLInputElement>(
			'[aria-label="Folder path"]',
		);
		if (!input) throw new Error("no path box");
		typeInto(input, "app");
		await key(input, "Enter");
		expect(list).toHaveBeenLastCalledWith(null, "/home/dev/app");
		expect(last()).toBe("/home/dev/app");
	});

	it("drops a hidden pick when hidden folders are hidden again", async () => {
		tree["/home/dev"].push("/home/dev/.config");
		tree["/home/dev/.config"] = [];
		await render();
		const box = container.querySelector<HTMLInputElement>(
			'input[type="checkbox"]',
		);
		await fire(box, "click");
		await fire(row("/home/dev/.config"), "click");
		expect(last()).toBe("/home/dev/.config");
		await fire(box, "click");
		expect(last() ?? null).toBeNull();
	});

	it("never jumps away from where the user went while starting", async () => {
		useSettingsStore.setState({ recentFolders: { local: ["/slow", "/code"] } });
		let release: (() => void) | undefined;
		list.mockImplementationOnce(
			() =>
				new Promise((_res, rej) => {
					release = () => rej(new Error("gone"));
				}),
		);
		await render();
		// The user goes Home while /slow is still listing.
		await fire(container.querySelector('[aria-label="Home folder"]'), "click");
		expect(row("/home/dev/app")).not.toBeNull();
		await act(async () => release?.());
		await flush();
		expect(row("/home/dev/app")).not.toBeNull();
		expect(row("/code/x")).toBeNull();
		expect(last()).toBe("/home/dev");
	});

	it("browses a Joined profile's Host", async () => {
		await render("host-1", "host-1");
		expect(list).toHaveBeenCalledWith("host-1", "/home/dev");
	});
});

describe("Folder picker pop-up: Enter on a button", () => {
	it("lets a focused Cancel cancel instead of choosing", async () => {
		const onChoose = vi.fn();
		const onCancel = vi.fn();
		await act(async () => {
			root.render(
				<FolderPickerDialog
					title="Pick"
					onChoose={onChoose}
					onCancel={onCancel}
				/>,
			);
		});
		await flush();
		await fire(row("/home/dev/app"), "click");
		const cancel = [...document.body.querySelectorAll("button")].find(
			(b) => b.textContent === "Cancel",
		);
		cancel?.focus();
		await key(cancel ?? null, "Enter");
		expect(onChoose).not.toHaveBeenCalled();
		// The list itself still chooses on Enter.
		await key(document.body.querySelector('[role="listbox"]'), "Enter");
		expect(onChoose).toHaveBeenCalledWith("/home/dev/app");
	});
});

describe("Folder picker pop-up", () => {
	it("chooses the pick, and Escape cancels", async () => {
		const onChoose = vi.fn();
		const onCancel = vi.fn();
		await act(async () => {
			root.render(
				<FolderPickerDialog
					title="Pick"
					onChoose={onChoose}
					onCancel={onCancel}
				/>,
			);
		});
		await flush();
		await fire(row("/home/dev/app"), "click");
		const choose = [...document.body.querySelectorAll("button")].find((b) =>
			b.textContent?.includes("Choose “app”"),
		);
		await fire(choose ?? null, "click");
		expect(onChoose).toHaveBeenCalledWith("/home/dev/app");
		await key(document.body, "Escape");
		expect(onCancel).toHaveBeenCalled();
	});
});

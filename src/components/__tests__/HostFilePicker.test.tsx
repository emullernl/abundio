import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

/** A folder's children; a string value is a file's kind. */
let tree: Record<string, string[] | "file" | "link-to-dir">;
const kindOf = (path: string) => {
	const at = tree[path];
	if (at === undefined) return "missing";
	return at === "file" ? "file" : "dir";
};
const list = vi.fn((_host: string, path: string) => {
	const kids = tree[path];
	if (!Array.isArray(kids)) return Promise.reject("IO error: No such file");
	return Promise.resolve(
		kids.map((name) => {
			const full = path === "/" ? `/${name}` : `${path}/${name}`;
			return {
				name,
				path: full,
				isDir: Array.isArray(tree[full]),
				isSymlink: tree[full] === "link-to-dir",
				size: 0,
				extension: null,
			};
		}),
	);
});
const kinds = vi.fn((_host: string, paths: string[]) =>
	Promise.resolve(paths.map(kindOf)),
);
const create = vi.fn((_host: string, path: string) => {
	if (tree[path]) return Promise.reject("folder already exists");
	const i = path.lastIndexOf("/");
	tree[path] = [];
	(tree[path.slice(0, i)] as string[]).push(path.slice(i + 1));
	return Promise.resolve();
});

vi.mock("../../lib/ipc", () => ({
	machineFs: {
		list: (h: string, p: string) => list(h, p),
		kinds: (h: string, p: string[]) => kinds(h, p),
		create: (h: string, p: string) => create(h, p),
		home: () => Promise.resolve("/home/dev"),
		roots: () => Promise.resolve(["/"]),
	},
	folderBrowse: {},
}));

import { HostFilePicker } from "../HostFilePicker";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
const onChoose = vi.fn();
const onCancel = vi.fn();

beforeEach(() => {
	tree = {
		"/": ["home", "w"],
		"/home/dev": ["notes.txt"],
		"/home/dev/notes.txt": "file",
		"/w": ["conf", "linked", ".env", "app.env"],
		"/w/conf": ["prod.env"],
		"/w/conf/prod.env": "file",
		"/w/linked": "link-to-dir",
		"/w/.env": "file",
		"/w/app.env": "file",
	};
	vi.clearAllMocks();
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

const open = (saveAs?: string, startPath = "/w") =>
	act(async () => {
		root.render(
			<HostFilePicker
				title="Pick"
				host={{ id: "h1", name: "devbox" }}
				startPath={startPath}
				saveAs={saveAs}
				onChoose={onChoose}
				onCancel={onCancel}
			/>,
		);
	});
const row = (path: string) =>
	document.body.querySelector<HTMLElement>(`[data-path="${path}"]`);
const button = (label: string) => {
	const found = Array.from(document.body.querySelectorAll("button")).find(
		(b) => b.textContent === label || b.getAttribute("aria-label") === label,
	);
	if (!found) throw new Error(`no button ${label}`);
	return found;
};
const click = (el: HTMLElement | null) => act(async () => el?.click());
const openFolder = (path: string) =>
	act(async () => {
		row(path)?.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
	});
const field = (label: string) =>
	label === "Path"
		? document.body.querySelector<HTMLInputElement>('[aria-label="Path"]')
		: document.body.querySelector<HTMLInputElement>("label input:not([type])");
const type = (label: string, value: string) =>
	act(async () => {
		const el = field(label);
		if (!el) throw new Error(label);
		Object.getOwnPropertyDescriptor(
			HTMLInputElement.prototype,
			"value",
		)?.set?.call(el, value);
		el.dispatchEvent(new Event("input", { bubbles: true }));
	});
const enter = (label: string) =>
	act(async () => {
		field(label)?.dispatchEvent(
			new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
		);
	});
const goTo = async (path: string) => {
	await type("Path", path);
	await enter("Path");
};
const pressEscape = () =>
	act(async () => {
		document.dispatchEvent(
			new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
		);
	});
const text = () => document.body.textContent ?? "";

describe("HostFilePicker, picking a file", () => {
	it("opens in the Workspace folder on its Host, hidden files shown", async () => {
		await open();
		expect(list).toHaveBeenCalledWith("h1", "/w");
		expect(row("/w/.env")).not.toBeNull();
		expect(row("/w/conf")).not.toBeNull();
	});

	it("chooses only a file", async () => {
		await open();
		expect(button("Choose").disabled).toBe(true);
		await click(row("/w/conf"));
		expect(button("Choose").disabled).toBe(true);
		await click(row("/w/.env"));
		await click(button("Choose"));
		expect(onChoose).toHaveBeenCalledWith("/w/.env");
	});

	it("drops a hidden pick when hidden files are hidden", async () => {
		await open();
		await click(row("/w/.env"));
		await click(
			document.body.querySelector<HTMLElement>('input[type="checkbox"]'),
		);
		expect(row("/w/.env")).toBeNull();
		expect(row("/w/app.env")).not.toBeNull();
		expect(button("Choose").disabled).toBe(true);
	});

	it("opens folders, goes up, and goes home", async () => {
		await open();
		await openFolder("/w/conf");
		expect(row("/w/conf/prod.env")).not.toBeNull();
		await click(button("Up one folder"));
		expect(row("/w/conf")?.getAttribute("aria-selected")).toBe("true");
		await click(button("Home folder"));
		expect(row("/home/dev/notes.txt")).not.toBeNull();
	});

	it("counts a link to a folder as a folder", async () => {
		await open();
		await click(row("/w/linked"));
		expect(button("Choose").disabled).toBe(true);
	});

	it("takes a typed file, opens a typed folder, refuses a missing one", async () => {
		await open();
		await goTo("~/notes.txt");
		expect(button("Choose").disabled).toBe(false);
		await goTo("/w/conf");
		expect(row("/w/conf/prod.env")).not.toBeNull();
		await goTo("nope.env");
		expect(text()).toContain("no file or folder at /w/conf/nope.env on devbox");
	});

	it("falls back to home, saying why, when its folder cannot be listed", async () => {
		await open(undefined, "/gone");
		expect(row("/home/dev/notes.txt")).not.toBeNull();
		expect(text()).toContain("Can't open /gone");
	});

	it("names the Host when it is away", async () => {
		list.mockRejectedValueOnce("Channel error: not connected to h1");
		list.mockRejectedValueOnce("Channel error: not connected to h1");
		await open();
		expect(text()).toContain("Not connected to devbox.");
	});
});

describe("HostFilePicker, saving", () => {
	it("saves in the viewed folder, or in the highlighted one", async () => {
		await open("new.env");
		await click(button("Save"));
		expect(onChoose).toHaveBeenLastCalledWith("/w/new.env");
		await click(row("/w/conf"));
		await click(button("Save"));
		expect(onChoose).toHaveBeenLastCalledWith("/w/conf/new.env");
	});

	it("asks before replacing, and again for another name", async () => {
		await open("app.env");
		await click(button("Save"));
		expect(onChoose).not.toHaveBeenCalled();
		expect(text()).toContain("“app.env” already exists");

		// Escape takes back the question, not the picker.
		await pressEscape();
		expect(onCancel).not.toHaveBeenCalled();
		expect(text()).not.toContain("already exists");

		await click(button("Save"));
		await type("File name", ".env");
		expect(text()).not.toContain("already exists");
		await click(button("Save"));
		await click(button("Replace"));
		expect(onChoose.mock.calls).toEqual([["/w/.env"]]);
	});

	it("refuses a folder's name and names that are no file name", async () => {
		await open("conf");
		await click(button("Save"));
		expect(text()).toContain("“conf” is a folder");
		await type("File name", "a/b");
		await click(button("Save"));
		expect(text()).toContain("can't contain /");
		expect(onChoose).not.toHaveBeenCalled();
	});

	it("takes a full typed path as folder and name", async () => {
		await open("new.env");
		await goTo("/w/conf/other.env");
		expect(field("File name")?.value).toBe("other.env");
		await click(button("Save"));
		expect(onChoose).toHaveBeenCalledWith("/w/conf/other.env");
	});

	it("does not take a misspelled folder for a file", async () => {
		await open("new.env");
		await goTo("/w/cnf");
		expect(field("File name")?.value).toBe("new.env");
		expect(text()).toContain("no file or folder at /w/cnf");
	});

	it("makes a folder on the Host and saves in it", async () => {
		await open("new.env");
		await click(button("New folder"));
		await act(async () => {
			const el = document.body.querySelector<HTMLInputElement>(
				'[aria-label="New folder name"]',
			);
			Object.getOwnPropertyDescriptor(
				HTMLInputElement.prototype,
				"value",
			)?.set?.call(el, "made");
			el?.dispatchEvent(new Event("input", { bubbles: true }));
		});
		await click(button("Make folder"));
		expect(create).toHaveBeenCalledWith("h1", "/w/made");
		await click(button("Save"));
		expect(onChoose).toHaveBeenCalledWith("/w/made/new.env");
	});

	it("does not save when it is closed while the name is being checked", async () => {
		await open("new.env");
		let answer: (kinds: Awaited<ReturnType<typeof kinds>>) => void = () => {};
		kinds.mockReturnValueOnce(
			new Promise((resolve) => {
				answer = resolve;
			}),
		);
		await click(button("Save"));
		await act(async () => root.render(null));
		await act(async () => answer(["missing"]));
		expect(onChoose).not.toHaveBeenCalled();
	});

	it("writes nothing on Cancel, Escape or when the check fails", async () => {
		await open("new.env");
		kinds.mockRejectedValueOnce("Channel error: not connected to h1");
		await click(button("Save"));
		expect(text()).toContain("Not connected to devbox.");
		await click(button("Cancel"));
		await pressEscape();
		expect(onCancel).toHaveBeenCalledTimes(2);
		expect(onChoose).not.toHaveBeenCalled();
	});
});

import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useDragPaneStore } from "../../lib/dragPaneStore";
import type { Tab } from "../../lib/types";
import { useHostLinkStore } from "../../stores/hostLinkStore";
import { useProfileStore } from "../../stores/profileStore";
import { TabBar } from "../TabBar";
import { TabPanels } from "../TabPanels";
import { layOutTabs, mouse } from "./tabDragHelpers";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const makeTab = (id: string, position: number): Tab => ({
	id,
	workspaceId: "w",
	name: id.toUpperCase(),
	layoutJson: JSON.stringify({ type: "terminal", id: `p-${id}`, ptyId: "" }),
	position,
	createdAt: 0,
	updatedAt: 0,
});

let host: HTMLDivElement;
let root: Root;
let setTabs: (ids: string[]) => void;
const onActivate = vi.fn();
const onClose = vi.fn();
const onRename = vi.fn();
const onReorder = vi.fn();

function Bar({
	initial,
	shown = true,
}: {
	initial: string[];
	shown?: boolean;
}) {
	const [ids, setIds] = useState(initial);
	setTabs = setIds;
	return (
		<TabBar
			tabs={ids.map(makeTab)}
			activeTabId="a"
			workspaceActive={shown}
			onActivate={onActivate}
			onClose={onClose}
			onNew={() => {}}
			onRename={onRename}
			onReorder={(order) => {
				onReorder(order);
				setIds(order);
			}}
		/>
	);
}

function render(ids = ["a", "b", "c"]) {
	act(() => root.render(<Bar initial={ids} />));
	layOutTabs(host, "data-tab-id");
}

const tabEl = (id: string) =>
	host.querySelector(`[data-tab-id="${id}"]`) as HTMLElement;
const copy = () => document.querySelector<HTMLElement>("[data-tab-drag-copy]");
const line = () => document.querySelector<HTMLElement>("[data-tab-drop-line]");
const menuItem = (start: string) =>
	Array.from(
		document.querySelectorAll<HTMLButtonElement>("[data-tab-menu] button"),
	).find((b) => b.textContent?.startsWith(start)) as HTMLButtonElement;
/** What a browser does when the button is let go over `el`. */
function release(el: EventTarget, x: number, y = 10) {
	mouse(el, "mouseup", x, y);
	mouse(el, "click", x, y);
}
const afterClick = () => act(() => new Promise((r) => setTimeout(r, 5)));

beforeEach(() => {
	vi.clearAllMocks();
	host = document.createElement("div");
	document.body.appendChild(host);
	root = createRoot(host);
});

afterEach(async () => {
	await afterClick();
	act(() => root.unmount());
	host.remove();
	useProfileStore.setState({ remote: null });
});

describe("dragging a Tab", () => {
	it("moves it once, showing a copy and a line, and does not open it", async () => {
		render();
		mouse(tabEl("a"), "mousedown", 50);
		mouse(document, "mousemove", 190);
		expect(copy()?.textContent).toContain("A");
		expect(copy()?.style.left).toBe("140px");
		expect(tabEl("a").style.opacity).toBe("0.4");
		expect(line()?.style.left).toBe("199px");
		expect(useDragPaneStore.getState().isDragging).toBe(false);
		release(tabEl("b"), 190);
		expect(onReorder).toHaveBeenCalledExactlyOnceWith(["b", "a", "c"]);
		expect(onActivate).not.toHaveBeenCalled();
		expect(copy()).toBeNull();
		expect(line()).toBeNull();
		expect(document.body.className).toBe("");
		// The next click is an ordinary one.
		await afterClick();
		mouse(tabEl("b"), "click", 10);
		expect(onActivate).toHaveBeenCalledExactlyOnceWith("b");
	});

	it("shows no line at its own place, and changes nothing there", () => {
		render();
		mouse(tabEl("b"), "mousedown", 150);
		mouse(document, "mousemove", 170);
		expect(copy()).not.toBeNull();
		expect(line()?.style.display).toBe("none");
		release(tabEl("b"), 170);
		expect(onReorder).not.toHaveBeenCalled();
		expect(onActivate).not.toHaveBeenCalled();
	});

	it("stays a click when the mouse hardly moves", () => {
		render();
		mouse(tabEl("b"), "mousedown", 150);
		mouse(document, "mousemove", 153);
		expect(copy()).toBeNull();
		release(tabEl("b"), 153);
		expect(onActivate).toHaveBeenCalledExactlyOnceWith("b");
		expect(onReorder).not.toHaveBeenCalled();
	});

	it("changes nothing after Escape, which goes no further", async () => {
		render();
		mouse(tabEl("a"), "mousedown", 50);
		mouse(document, "mousemove", 290);
		const heard = vi.fn();
		document.addEventListener("keydown", heard);
		act(() => {
			document.body.dispatchEvent(
				new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
			);
		});
		document.removeEventListener("keydown", heard);
		expect(heard).not.toHaveBeenCalled();
		expect(copy()).toBeNull();
		release(tabEl("a"), 50);
		expect(onReorder).not.toHaveBeenCalled();
		expect(onActivate).not.toHaveBeenCalled();
	});

	it("changes nothing when let go away from the bar, or when focus leaves the app", () => {
		render();
		mouse(tabEl("a"), "mousedown", 50);
		mouse(document, "mousemove", 290, 200);
		expect(line()?.style.display).toBe("none");
		release(document.body, 290, 200);
		mouse(tabEl("a"), "mousedown", 50);
		mouse(document, "mousemove", 290);
		act(() => {
			window.dispatchEvent(new Event("blur"));
		});
		expect(copy()).toBeNull();
		release(document.body, 290);
		expect(onReorder).not.toHaveBeenCalled();
	});

	it("starts only with the main button, not from the close button or a lone Tab", () => {
		render();
		mouse(tabEl("a"), "mousedown", 50, 10, 1);
		mouse(document, "mousemove", 290);
		expect(copy()).toBeNull();
		const close = tabEl("a").querySelector("button") as HTMLElement;
		mouse(close, "mousedown", 90);
		mouse(document, "mousemove", 290);
		expect(copy()).toBeNull();
		act(() => setTabs(["a"]));
		mouse(tabEl("a"), "mousedown", 50);
		mouse(document, "mousemove", 290);
		expect(copy()).toBeNull();
	});

	it("ends when the button was let go unseen, and the next click works", () => {
		const move = (x: number, buttons: number) =>
			act(() => {
				document.dispatchEvent(
					new MouseEvent("mousemove", { clientX: x, clientY: 10, buttons }),
				);
			});
		render();
		mouse(tabEl("a"), "mousedown", 50);
		move(290, 1);
		expect(copy()).not.toBeNull();
		move(280, 0);
		expect(copy()).toBeNull();
		// Not seen by a move either: the next press ends it.
		mouse(tabEl("a"), "mousedown", 50);
		move(290, 1);
		mouse(tabEl("b"), "mousedown", 150);
		expect(copy()).toBeNull();
		release(tabEl("b"), 150);
		expect(onActivate).toHaveBeenCalledExactlyOnceWith("b");
		expect(onReorder).not.toHaveBeenCalled();
	});

	it("does not start from the rename field", () => {
		render();
		mouse(tabEl("a"), "dblclick", 50);
		const input = tabEl("a").querySelector("input") as HTMLInputElement;
		expect(mouse(input, "mousedown", 50).defaultPrevented).toBe(false);
		mouse(document, "mousemove", 290);
		expect(copy()).toBeNull();
	});

	it("ends when the Tab is closed under it, and follows other changes", () => {
		render();
		mouse(tabEl("a"), "mousedown", 50);
		mouse(document, "mousemove", 290);
		act(() => setTabs(["a", "b"]));
		release(document.body, 210);
		expect(onReorder).toHaveBeenCalledExactlyOnceWith(["b", "a"]);
		onReorder.mockClear();
		mouse(tabEl("a"), "mousedown", 150);
		mouse(document, "mousemove", 5);
		expect(copy()).not.toBeNull();
		act(() => setTabs(["b", "c"]));
		expect(copy()).toBeNull();
		release(document.body, 5);
		expect(onReorder).not.toHaveBeenCalled();
	});
});

describe("a Tab's menu", () => {
	it("moves it one place, greyed out at the ends", () => {
		render();
		mouse(tabEl("a"), "contextmenu", 10);
		expect(menuItem("Move Left").disabled).toBe(true);
		act(() => menuItem("Move Right").click());
		expect(onReorder).toHaveBeenLastCalledWith(["b", "a", "c"]);
		mouse(tabEl("c"), "contextmenu", 10);
		expect(menuItem("Move Right").disabled).toBe(true);
		act(() => menuItem("Move Left").click());
		expect(onReorder).toHaveBeenLastCalledWith(["b", "c", "a"]);
	});

	it("closes when its Workspace leaves the screen, or on a Shortcut", () => {
		const menu = () => document.querySelector("[data-tab-menu]");
		render();
		mouse(tabEl("a"), "contextmenu", 10);
		expect(menu()).not.toBeNull();
		act(() => root.render(<Bar initial={["a", "b", "c"]} shown={false} />));
		expect(menu()).toBeNull();
		act(() => root.render(<Bar initial={["a", "b", "c"]} />));
		expect(menu()).toBeNull();
		mouse(tabEl("a"), "contextmenu", 10);
		act(() => {
			window.dispatchEvent(
				new KeyboardEvent("keydown", { key: "a", ctrlKey: true }),
			);
		});
		expect(menu()).toBeNull();
	});

	it("says why moving is off while the Host is not connected, and dragging is too", () => {
		useProfileStore.setState({
			remote: { hostId: "h", hostName: "box", profileName: "P" } as never,
		});
		useHostLinkStore.setState({ link: { state: "offline" } as never });
		render();
		mouse(tabEl("b"), "contextmenu", 10);
		const item = menuItem("Move Left");
		expect(item.textContent).toBe("Move Left (Not connected to box)");
		expect(item.disabled).toBe(true);
		expect(menuItem("Move Right").disabled).toBe(true);
		mouse(tabEl("b"), "mousedown", 150);
		mouse(document, "mousemove", 290);
		expect(copy()).toBeNull();
	});
});

describe("TabPanels", () => {
	it("leaves what is behind the Tabs in place when their order changes", () => {
		const draw = (ids: string[]) =>
			act(() =>
				root.render(
					<TabPanels tabs={ids.map((id) => ({ id }))} activeId="b">
						{(tab) => <input data-panel={tab.id} />}
					</TabPanels>,
				),
			);
		const panels = () => Array.from(host.querySelectorAll("input"));
		draw(["b", "c", "a"]);
		const before = panels();
		const active = host.querySelector('[data-panel="b"]') as HTMLElement;
		active.focus();
		draw(["a", "b", "c"]);
		expect(panels()).toEqual(before);
		expect(document.activeElement).toBe(active);
		expect(active.parentElement?.style.display).toBe("block");
	});
});

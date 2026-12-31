import {
	type RefObject,
	useCallback,
	useEffect,
	useLayoutEffect,
	useRef,
	useState,
} from "react";
import { isMac } from "../lib/platform";
import {
	edgeScrollSpeed,
	isOnBar,
	nearestSlot,
	orderAfterTabDrop,
	slotX,
	TAB_DRAG_THRESHOLD,
} from "../lib/tabOrder";
import { type TabIdAttribute, tabElement } from "../lib/tabStripScroll";

interface TabDragOptions {
	/** The bar's tabs, in order. */
	ids: string[];
	/** The attribute that carries a tab's id on its element. */
	attribute: TabIdAttribute;
	/** The element that holds the tabs and scrolls. */
	stripRef: RefObject<HTMLElement | null>;
	/** The whole bar: letting go away from it changes nothing. */
	barRef: RefObject<HTMLElement | null>;
	/** Moving is off (its backend is not connected). */
	off: boolean;
	onReorder: (ids: string[]) => void;
}

/** A press on a tab, and the drag it may become. */
interface Press {
	/** The tabs or the connection changed. */
	refresh: () => void;
	cancel: () => void;
}

/**
 * Dragging a tab to another place in its own bar: a Workspace's Tabs and the
 * Orchestrator view's file tabs. Built on mouse events, as the pane drag is,
 * and apart from its state: moving a tab never opens one or makes one.
 *
 * The faded copy and the line are plain elements on `<body>`, moved without
 * rendering the bar again; only `draggedId` is React state. A press starts no
 * drag on an element inside `[data-no-tab-drag]`.
 */
export function useTabDrag(options: TabDragOptions): {
	draggedId: string | null;
	onMouseDown: (e: React.MouseEvent, id: string) => void;
} {
	const latest = useRef(options);
	latest.current = options;
	const press = useRef<Press | null>(null);
	const [draggedId, setDraggedId] = useState<string | null>(null);

	const onMouseDown = useCallback((e: React.MouseEvent, id: string) => {
		// On macOS, Ctrl+click opens the menu.
		if (e.button !== 0 || (isMac && e.ctrlKey)) return;
		if ((e.target as Element).closest("[data-no-tab-drag]")) return;
		press.current?.cancel();
		press.current = startPress(e, id, () => latest.current, {
			started: () => setDraggedId(id),
			ended: () => {
				press.current = null;
				setDraggedId(null);
			},
		});
	}, []);

	const key = options.ids.join("\n");
	// biome-ignore lint/correctness/useExhaustiveDependencies: the triggers; the values are read through `latest`
	useLayoutEffect(() => {
		press.current?.refresh();
	}, [key, options.off]);

	useEffect(() => () => press.current?.cancel(), []);

	return { draggedId, onMouseDown };
}

function startPress(
	down: React.MouseEvent,
	id: string,
	options: () => TabDragOptions,
	on: { started: () => void; ended: () => void },
): Press {
	const start = { x: down.clientX, y: down.clientY };
	let mouse = start;
	let drag: {
		copy: HTMLElement;
		line: HTMLElement;
		grab: typeof start;
	} | null = null;
	let frame = 0;

	/** Whether this tab can be moved right now. */
	const movable = () => {
		const { ids, off } = options();
		return !off && ids.length > 1 && ids.includes(id);
	};

	/** The order if the mouse let go here, or null for no change. Draws the
	 *  line there. */
	const place = (): string[] | null => {
		if (!drag) return null;
		const { ids, attribute, stripRef, barRef } = options();
		const { line } = drag;
		line.style.display = "none";
		const strip = stripRef.current;
		const bar = barRef.current?.getBoundingClientRect();
		if (!strip || !bar || !isOnBar(bar, mouse.x, mouse.y)) return null;
		const tabs: DOMRect[] = [];
		for (const other of ids) {
			const el = tabElement(strip, attribute, other);
			if (!el) return null;
			tabs.push(el.getBoundingClientRect());
		}
		const slot = nearestSlot(tabs, mouse.x);
		const order = orderAfterTabDrop(ids, id, slot);
		if (!order) return null;
		const view = strip.getBoundingClientRect();
		const x = Math.min(view.right, Math.max(view.left, slotX(tabs, slot)));
		Object.assign(line.style, {
			display: "block",
			left: `${x - 1}px`,
			top: `${view.top}px`,
			height: `${view.height}px`,
		});
		return order;
	};

	const begin = (): boolean => {
		const { attribute, stripRef } = options();
		const source =
			stripRef.current && tabElement(stripRef.current, attribute, id);
		if (!source || !movable()) return false;
		const rect = source.getBoundingClientRect();
		drag = {
			copy: copyOf(source, attribute, rect),
			line: makeLine(),
			grab: { x: start.x - rect.left, y: start.y - rect.top },
		};
		document.body.append(drag.copy, drag.line);
		document.body.classList.add("dragging-pane");
		window.addEventListener("keydown", onKeyDown, true);
		window.addEventListener("blur", cancel);
		on.started();

		let last = performance.now();
		let scrolled = stripRef.current?.scrollLeft;
		// Whole pixels only: some browsers round `scrollLeft`, and a slow
		// scroll would then never move.
		let rest = 0;
		const tick = (now: number) => {
			frame = requestAnimationFrame(tick);
			const { stripRef, barRef } = options();
			const strip = stripRef.current;
			const bar = barRef.current?.getBoundingClientRect();
			const seconds = Math.min(0.1, Math.max(0, now - last) / 1000);
			last = now;
			if (!strip || !bar) return;
			const speed = isOnBar(bar, mouse.x, mouse.y)
				? edgeScrollSpeed(mouse.x, strip.getBoundingClientRect())
				: 0;
			rest = speed === 0 ? 0 : rest + speed * seconds;
			const whole = Math.trunc(rest);
			rest -= whole;
			if (whole !== 0) strip.scrollLeft += whole;
			// Also after the wheel scrolled it.
			if (strip.scrollLeft !== scrolled) {
				scrolled = strip.scrollLeft;
				place();
			}
		};
		frame = requestAnimationFrame(tick);
		return true;
	};

	const end = () => {
		document.removeEventListener("mousemove", onMouseMove);
		document.removeEventListener("mouseup", onMouseUp);
		document.removeEventListener("mousedown", onOtherMouseDown, true);
		window.removeEventListener("keydown", onKeyDown, true);
		window.removeEventListener("blur", cancel);
		cancelAnimationFrame(frame);
		if (drag) {
			drag.copy.remove();
			drag.line.remove();
			document.body.classList.remove("dragging-pane");
			drag = null;
		}
		on.ended();
	};

	const cancel = () => {
		// The button is still down: letting go of it must not open the tab.
		if (drag) swallowClickOfThisPress();
		end();
	};

	/** The browser reports the held button while the mouse moves. */
	let held = false;

	const onMouseMove = (e: MouseEvent) => {
		if (e.buttons & 1) held = true;
		else if (held) {
			// Let go where the page could not see it.
			end();
			return;
		}
		mouse = { x: e.clientX, y: e.clientY };
		if (!drag) {
			const moved = Math.hypot(mouse.x - start.x, mouse.y - start.y);
			if (moved <= TAB_DRAG_THRESHOLD) return;
			if (!begin()) {
				end();
				return;
			}
		}
		if (!drag) return;
		drag.copy.style.left = `${mouse.x - drag.grab.x}px`;
		drag.copy.style.top = `${mouse.y - drag.grab.y}px`;
		place();
	};

	const onMouseUp = (e: MouseEvent) => {
		if (e.button !== 0) return;
		if (!drag) {
			end();
			return;
		}
		mouse = { x: e.clientX, y: e.clientY };
		const order = place();
		swallowNextClick();
		end();
		if (order) options().onReorder(order);
	};

	const onKeyDown = (e: KeyboardEvent) => {
		if (e.key !== "Escape") return;
		e.preventDefault();
		e.stopPropagation();
		cancel();
	};

	const onOtherMouseDown = (e: MouseEvent) => {
		if (e === down.nativeEvent) return;
		// The main button again: its release was missed, and this new press is
		// an ordinary one. Another button: the main one is still down.
		if (e.button === 0) end();
		else cancel();
	};

	document.addEventListener("mousemove", onMouseMove);
	document.addEventListener("mouseup", onMouseUp);
	document.addEventListener("mousedown", onOtherMouseDown, true);

	return {
		refresh: () => {
			if (!movable()) cancel();
			else place();
		},
		cancel,
	};
}

/** The faded copy of a tab that follows the mouse. */
function copyOf(
	source: HTMLElement,
	attribute: TabIdAttribute,
	rect: DOMRect,
): HTMLElement {
	const copy = source.cloneNode(true) as HTMLElement;
	for (const name of [attribute, "role", "tabindex"]) {
		copy.removeAttribute(name);
	}
	copy.setAttribute("aria-hidden", "true");
	copy.setAttribute("data-tab-drag-copy", "");
	Object.assign(copy.style, {
		position: "fixed",
		left: `${rect.left}px`,
		top: `${rect.top}px`,
		width: `${rect.width}px`,
		height: `${rect.height}px`,
		margin: "0",
		opacity: "0.75",
		zIndex: "9999",
		pointerEvents: "none",
		transition: "none",
		// The active tab is see-through in its bar.
		background: "var(--bg-tertiary)",
		filter: "drop-shadow(0 4px 12px rgba(0, 0, 0, 0.3))",
	});
	return copy;
}

/** The line at the landing place. Added after the copy, so it shows over it. */
function makeLine(): HTMLElement {
	const line = document.createElement("div");
	line.setAttribute("data-tab-drop-line", "");
	Object.assign(line.style, {
		position: "fixed",
		display: "none",
		width: "2px",
		borderRadius: "1px",
		background: "var(--accent)",
		zIndex: "9999",
		pointerEvents: "none",
	});
	return line;
}

/** Swallow the click the browser sends right after a mouse release. */
function swallowNextClick(): void {
	const swallow = (e: MouseEvent) => {
		e.preventDefault();
		e.stopPropagation();
	};
	window.addEventListener("click", swallow, true);
	setTimeout(() => window.removeEventListener("click", swallow, true), 0);
}

/** The same for a press whose button is still down. */
function swallowClickOfThisPress(): void {
	const stop = () => {
		window.removeEventListener("mouseup", onMouseUp, true);
		window.removeEventListener("mousedown", stop, true);
	};
	const onMouseUp = (e: MouseEvent) => {
		if (e.button !== 0) return;
		stop();
		swallowNextClick();
	};
	window.addEventListener("mouseup", onMouseUp, true);
	// A new press: this one's release was missed.
	window.addEventListener("mousedown", stop, true);
}

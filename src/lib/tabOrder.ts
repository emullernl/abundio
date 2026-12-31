// Pure rules for putting tabs in another order, shared by a Workspace's tab
// bar and the Orchestrator view's file tabs.

/** Movement before a press on a tab becomes a drag, in px. */
export const TAB_DRAG_THRESHOLD = 4;

/** How far beside the bar the mouse still counts as on it, in px. */
export const TAB_BAR_SLACK = 24;

/** How close to an edge of the strip a drag starts to scroll it, in px. */
export const EDGE_SCROLL_ZONE = 32;

const EDGE_SCROLL_MIN = 120;
const EDGE_SCROLL_MAX = 1000;

interface Item {
	id: string;
}

interface Span {
	left: number;
	right: number;
}

/** `items` in the order of `ids`. Ids without an item are skipped; items
 *  missing from `ids` follow at the end, in their old order. */
export function inOrder<T extends Item>(
	items: readonly T[],
	ids: readonly string[],
): T[] {
	const byId = new Map(items.map((t) => [t.id, t]));
	const ordered = new Set<T>();
	for (const id of ids) {
		const item = byId.get(id);
		if (item) ordered.add(item);
	}
	for (const item of items) ordered.add(item);
	return [...ordered];
}

/** `items` in an order that moving a tab never changes. For drawing what is
 *  behind the tabs: React moves elements on the page when their order
 *  changes, and that drops keyboard focus and scroll positions. */
export function inFixedOrder<T extends Item>(items: readonly T[]): T[] {
	return [...items].sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
}

/** Whether `current` still has the tabs of `shown` in that order, whatever
 *  was added or closed since. */
export function keepsOrder(
	current: readonly string[],
	shown: readonly string[],
): boolean {
	const both = shown.filter((id) => current.includes(id));
	const now = current.filter((id) => shown.includes(id));
	return both.every((id, i) => id === now[i]);
}

/** The landing place nearest to `x`: 0 is before the first tab,
 *  `tabs.length` after the last. */
export function nearestSlot(tabs: readonly Span[], x: number): number {
	let best = 0;
	let bestDistance = Number.POSITIVE_INFINITY;
	for (let slot = 0; slot <= tabs.length; slot++) {
		const distance = Math.abs(x - slotX(tabs, slot));
		if (distance < bestDistance) {
			best = slot;
			bestDistance = distance;
		}
	}
	return best;
}

/** Where a landing place is: halfway between its two tabs. */
export function slotX(tabs: readonly Span[], slot: number): number {
	const before = tabs[slot - 1];
	const after = tabs[slot];
	if (before && after) return (before.right + after.left) / 2;
	return after?.left ?? before?.right ?? 0;
}

/** The order after dropping `id` in landing place `slot`, or null when that
 *  changes nothing. */
export function orderAfterTabDrop(
	ids: readonly string[],
	id: string,
	slot: number,
): string[] | null {
	const from = ids.indexOf(id);
	if (from < 0 || slot === from || slot === from + 1) return null;
	const order = ids.filter((other) => other !== id);
	order.splice(slot > from ? slot - 1 : slot, 0, id);
	return order;
}

/** The order after moving `id` one place left (-1) or right (1), or null at
 *  that end. */
export function orderAfterStep(
	ids: readonly string[],
	id: string,
	step: -1 | 1,
): string[] | null {
	const from = ids.indexOf(id);
	const to = from + step;
	if (from < 0 || to < 0 || to >= ids.length) return null;
	return orderAfterTabDrop(ids, id, step < 0 ? to : to + 1);
}

/** How fast a drag at `x` scrolls the strip, in px per second: negative to
 *  the left, faster closer to the edge, 0 away from the edges. */
export function edgeScrollSpeed(x: number, strip: Span): number {
	const toLeft = x - strip.left;
	const toRight = strip.right - x;
	const near = Math.min(toLeft, toRight);
	if (near >= EDGE_SCROLL_ZONE) return 0;
	const depth = 1 - Math.max(0, near) / EDGE_SCROLL_ZONE;
	const speed = EDGE_SCROLL_MIN + depth * (EDGE_SCROLL_MAX - EDGE_SCROLL_MIN);
	return toLeft < toRight ? -speed : speed;
}

/** Whether the mouse counts as on the bar. A bar that is not on screen has
 *  no size, and nothing is on it. */
export function isOnBar(
	bar: Span & { top: number; bottom: number },
	x: number,
	y: number,
): boolean {
	return (
		bar.right > bar.left &&
		x >= bar.left - TAB_BAR_SLACK &&
		x <= bar.right + TAB_BAR_SLACK &&
		y >= bar.top - TAB_BAR_SLACK &&
		y <= bar.bottom + TAB_BAR_SLACK
	);
}

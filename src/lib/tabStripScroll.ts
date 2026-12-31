// Keeping the active Tab in view in an overflowing Tab bar.

/** Room left beside the Tab when scrolling to it, so its neighbour peeks in
 *  and the user can see there is more. */
export const TAB_SCROLL_MARGIN = 24;

/**
 * The strip's new `scrollLeft` that shows a Tab spanning `left`..`right`
 * (offsets inside the strip's content), or `null` when it is already in
 * full view. Scrolls as little as possible.
 */
export function scrollToShowTab(opts: {
	scrollLeft: number;
	viewWidth: number;
	contentWidth: number;
	left: number;
	right: number;
}): number | null {
	const { scrollLeft, viewWidth, contentWidth, left, right } = opts;
	const max = Math.max(0, contentWidth - viewWidth);
	let next: number | null = null;
	if (left < scrollLeft) next = left - TAB_SCROLL_MARGIN;
	else if (right > scrollLeft + viewWidth)
		next = right - viewWidth + TAB_SCROLL_MARGIN;
	if (next === null) return null;
	return Math.min(max, Math.max(0, next));
}

/** The attribute that carries a tab's id: in a Workspace's tab bar, and in
 *  the Orchestrator view's strip. */
export type TabIdAttribute = "data-tab-id" | "data-orchestrator-tab-id";

/** The element of the tab `id` in its strip. */
export function tabElement(
	strip: HTMLElement,
	attribute: TabIdAttribute,
	id: string,
): HTMLElement | null {
	return (
		Array.from(strip.querySelectorAll<HTMLElement>(`[${attribute}]`)).find(
			(el) => el.getAttribute(attribute) === id,
		) ?? null
	);
}

/** Scrolls the strip just enough to show the tab `id`. */
export function showTabInStrip(
	strip: HTMLElement | null,
	attribute: TabIdAttribute,
	id: string,
): void {
	const el = strip && tabElement(strip, attribute, id);
	if (!el) return;
	const tab = el.getBoundingClientRect();
	const left = tab.left - strip.getBoundingClientRect().left + strip.scrollLeft;
	const next = scrollToShowTab({
		scrollLeft: strip.scrollLeft,
		viewWidth: strip.clientWidth,
		contentWidth: strip.scrollWidth,
		left,
		right: left + tab.width,
	});
	if (next !== null) strip.scrollLeft = next;
}

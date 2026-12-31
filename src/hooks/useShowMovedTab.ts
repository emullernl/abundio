import { type RefObject, useCallback, useLayoutEffect, useState } from "react";
import { showTabInStrip, type TabIdAttribute } from "../lib/tabStripScroll";

/**
 * Scrolls a tab moved from its menu into view once the bar shows the new
 * order. A dragged tab needs none of this: the user put it where they look.
 */
export function useShowMovedTab(
	stripRef: RefObject<HTMLElement | null>,
	attribute: TabIdAttribute,
): (id: string, reorder: () => void) => void {
	// A new object for every move. It is drawn together with the new order, and
	// a move that changed nothing leaves nothing behind for a later change.
	const [moved, setMoved] = useState<{ id: string } | null>(null);
	useLayoutEffect(() => {
		if (moved) showTabInStrip(stripRef.current, attribute, moved.id);
	}, [moved, stripRef, attribute]);
	return useCallback((id, reorder) => {
		setMoved({ id });
		reorder();
	}, []);
}

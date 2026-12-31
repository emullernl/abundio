import { type RefObject, useCallback, useLayoutEffect, useRef } from "react";
import { showTabInStrip, type TabIdAttribute } from "../lib/tabStripScroll";

/**
 * Scrolls a tab moved from its menu into view once the bar shows the new
 * order. A dragged tab needs none of this: the user put it where they look.
 */
export function useShowMovedTab(
	stripRef: RefObject<HTMLElement | null>,
	attribute: TabIdAttribute,
	ids: string[],
): (id: string, reorder: () => void) => void {
	const moved = useRef<string | null>(null);
	const key = ids.join("\n");
	// biome-ignore lint/correctness/useExhaustiveDependencies: key is the trigger, a change of the order
	useLayoutEffect(() => {
		if (moved.current)
			showTabInStrip(stripRef.current, attribute, moved.current);
		moved.current = null;
	}, [key]);
	return useCallback((id, reorder) => {
		moved.current = id;
		reorder();
	}, []);
}

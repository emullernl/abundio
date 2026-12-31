import type { ReactNode } from "react";
import { inFixedOrder } from "../lib/tabOrder";

/**
 * What is behind a bar's tabs: one layer each, only the active one shown.
 * Drawn in a fixed order, not the bar's: when a tab moves, React would move
 * its layer on the page too, and the terminal in it would lose keyboard
 * focus and an editor its scroll position.
 */
export function TabPanels<T extends { id: string }>({
	tabs,
	activeId,
	children,
}: {
	tabs: readonly T[];
	activeId: string | null | undefined;
	/** A tab's content. */
	children: (tab: T) => ReactNode;
}) {
	return inFixedOrder(tabs).map((tab) => (
		<div
			key={tab.id}
			className="absolute inset-0"
			style={{ display: tab.id === activeId ? "block" : "none" }}
		>
			{children(tab)}
		</div>
	));
}

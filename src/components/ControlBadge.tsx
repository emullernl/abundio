import { controlledByText } from "../lib/agentRowTitle";
import { useControlBadgeStore } from "../stores/controlBadgeStore";

/**
 * The **Control badge**: another Agent is driving this pane right now. One
 * look and one text for the pane title bars and the **Agent row**.
 *
 * `inRow` is the Agent row's: at the line's right edge, giving way before
 * anything else on it, and with no tooltip of its own (the row's names the
 * caller).
 */
export function ControlBadge({
	paneId,
	inRow = false,
}: {
	paneId: string;
	inRow?: boolean;
}) {
	const by = useControlBadgeStore((s) => s.badges[paneId]?.by);
	if (!by) return null;
	return (
		<span
			className="truncate select-none rounded"
			data-testid="control-badge"
			title={inRow ? undefined : controlledByText(by)}
			style={{
				fontSize: 10,
				lineHeight: "16px",
				padding: "0 6px",
				maxWidth: 140,
				color: "var(--bg-primary)",
				backgroundColor: "var(--accent)",
				...(inRow
					? {
							marginLeft: "auto",
							// Far above the Host chip's, which is far above the handle's:
							// flexbox shares a shortage by these, so each gives way only
							// once the one before it is at its minimum.
							flexShrink: 1e10,
							// Room for the arrow and the "…", or a whole "← p2".
							minWidth: 38,
						}
					: { marginLeft: 6, flexShrink: 0 }),
			}}
		>
			{`← ${by}`}
		</span>
	);
}

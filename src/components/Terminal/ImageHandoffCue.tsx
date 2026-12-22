import { useImageHandoffStore } from "../../stores/imageHandoffStore";

/**
 * A pane's **image hand-off** cue: "Sending image…" while a pasted or
 * dropped image travels to the Host or container, then the plain reason if it
 * did not arrive. A chip floating over the bottom edge of the terminal, above
 * the Paste tray and Action bar: absolutely placed in a zero-height row, so
 * showing it never resizes the terminal, and it never takes focus or clicks.
 * Shown whatever the Paste tray setting says.
 */
export function ImageHandoffCue({ paneId }: { paneId: string }) {
	const cue = useImageHandoffStore((s) => s.byPane[paneId]);
	return (
		<div className="relative shrink-0" style={{ height: 0 }}>
			{cue && (
				<div
					role="status"
					aria-live="polite"
					className="absolute rounded-md"
					style={{
						right: 8,
						bottom: 6,
						maxWidth: "calc(100% - 16px)",
						padding: "3px 8px",
						fontSize: 11.5,
						pointerEvents: "none",
						zIndex: 5,
						color:
							cue.kind === "error" ? "var(--error)" : "var(--fg-secondary)",
						background: "var(--bg-secondary)",
						border: `1px solid ${cue.kind === "error" ? "var(--error)" : "var(--border)"}`,
					}}
				>
					{cue.kind === "sending" ? "Sending image…" : cue.message}
				</div>
			)}
		</div>
	);
}

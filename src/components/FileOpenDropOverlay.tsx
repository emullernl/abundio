import { AnimatePresence, motion } from "framer-motion";
import { useFileDropStore } from "../lib/fileDropStore";
import { ConfirmDialog } from "./ConfirmDialog";

/**
 * The Window's **File open drop** feedback (ADR-0067): while an OS file is
 * dragged where it would open, the area it would open in, with what will
 * happen; after a drop, a short note (folders skipped, nothing opened); and
 * the question before opening many files at once. The terminal path insert
 * keeps its own per-pane `FileDropHighlight`.
 */
export function FileOpenDropOverlay() {
	const open = useFileDropStore((s) => s.open);
	const note = useFileDropStore((s) => s.note);
	const confirm = useFileDropStore((s) => s.confirm);

	return (
		<>
			<AnimatePresence>
				{open && (
					<motion.div
						key="file-open-drop"
						initial={{ opacity: 0 }}
						animate={{ opacity: 1 }}
						exit={{ opacity: 0 }}
						transition={{ duration: 0.12, ease: [0.2, 0, 0, 1] }}
						style={{
							position: "fixed",
							left: open.rect.left,
							top: open.rect.top,
							width: open.rect.width,
							height: open.rect.height,
							pointerEvents: "none",
							zIndex: 60,
							border: `2px ${open.blocked ? "dashed" : "solid"} ${
								open.blocked ? "var(--fg-secondary)" : "var(--accent)"
							}`,
							background: open.blocked
								? "color-mix(in srgb, var(--bg-primary) 55%, transparent)"
								: "color-mix(in srgb, var(--accent) 12%, transparent)",
							display: "flex",
							alignItems: "center",
							justifyContent: "center",
						}}
					>
						{open.label && (
							<span
								className="text-sm font-medium rounded"
								style={{
									padding: "6px 12px",
									maxWidth: "90%",
									textAlign: "center",
									background: "var(--bg-secondary)",
									color: open.blocked ? "var(--fg-primary)" : "var(--accent)",
									border: "1px solid var(--border)",
								}}
							>
								{open.label}
							</span>
						)}
					</motion.div>
				)}
			</AnimatePresence>
			<AnimatePresence>
				{note && (
					<motion.div
						key="file-drop-note"
						role="status"
						initial={{ opacity: 0, y: 8 }}
						animate={{ opacity: 1, y: 0 }}
						exit={{ opacity: 0, y: 8 }}
						transition={{ duration: 0.15 }}
						className="text-sm rounded"
						style={{
							position: "fixed",
							bottom: 40,
							left: "50%",
							// framer-motion owns `transform` (it animates `y`).
							x: "-50%",
							zIndex: 61,
							padding: "8px 14px",
							maxWidth: "calc(100vw - 32px)",
							pointerEvents: "none",
							background: "var(--bg-secondary)",
							color: "var(--fg-primary)",
							border: "1px solid var(--border)",
							boxShadow: "0 4px 16px rgba(0,0,0,0.25)",
						}}
					>
						{note}
					</motion.div>
				)}
			</AnimatePresence>
			{confirm && (
				<ConfirmDialog
					title={`Open ${confirm.count} files?`}
					message={
						confirm.where === "orchestrator"
							? `Each file opens as an Orchestrator tab, unless it is open already.`
							: `Each file opens in its own Tab, unless it is open already.`
					}
					confirmLabel="Open"
					onConfirm={() => confirm.resolve(true)}
					onCancel={() => confirm.resolve(false)}
				/>
			)}
		</>
	);
}

import { AnimatePresence, motion } from "framer-motion";
import { AlertTriangle } from "lucide-react";
import { type ReactNode, useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { useEscapeKey } from "../hooks/useEscapeKey";

interface ConfirmDialogProps {
	title: string;
	message: string;
	confirmLabel: string;
	confirmVariant?: "danger" | "default";
	onConfirm: () => void;
	onCancel: () => void;
	/** One button only: a notice to acknowledge, not a choice. Escape and
	 *  the backdrop still dismiss it through `onCancel`. */
	hideCancel?: boolean;
	/** Shown under the message, e.g. a list of files. */
	details?: ReactNode;
	/** The second button's text; "Cancel" by default. */
	cancelLabel?: string;
}

function ConfirmDialogBody({
	title,
	message,
	confirmLabel,
	confirmVariant = "default",
	onConfirm,
	onCancel,
	hideCancel = false,
	details,
	cancelLabel = "Cancel",
}: ConfirmDialogProps) {
	const confirmRef = useRef<HTMLButtonElement>(null);

	// The backdrop's own onKeyDown below never fires — the card stops
	// propagation and focus starts on the confirm button inside it — so Escape
	// did nothing until this. Cancelling is the safe direction here.
	useEscapeKey(onCancel);

	useEffect(() => {
		confirmRef.current?.focus();
	}, []);

	const isDanger = confirmVariant === "danger";

	return (
		<AnimatePresence>
			<motion.div
				role="presentation"
				className="fixed inset-0 z-[200] flex items-center justify-center"
				initial={{ opacity: 0 }}
				animate={{ opacity: 1 }}
				exit={{ opacity: 0 }}
				transition={{ duration: 0.15 }}
				style={{ backgroundColor: "rgba(0,0,0,0.6)" }}
				onClick={onCancel}
				onKeyDown={(e) => e.key === "Escape" && onCancel()}
			>
				<motion.div
					role="dialog"
					className="rounded-2xl overflow-hidden flex flex-col"
					initial={{ opacity: 0, scale: 0.95, y: 10 }}
					animate={{ opacity: 1, scale: 1, y: 0 }}
					exit={{ opacity: 0, scale: 0.95, y: 10 }}
					transition={{ duration: 0.15, ease: [0.2, 0, 0, 1] }}
					style={{
						width: 420,
						backgroundColor: "var(--bg-secondary)",
						border: "1px solid var(--border)",
						boxShadow:
							"0 25px 60px rgba(0,0,0,0.5), 0 0 0 1px rgba(255,255,255,0.03) inset",
					}}
					onClick={(e) => e.stopPropagation()}
					onKeyDown={(e) => e.stopPropagation()}
				>
					{/* Icon + Content */}
					<div
						className="flex flex-col items-center text-center"
						style={{ padding: "28px 28px 24px" }}
					>
						{isDanger && (
							<div
								className="w-12 h-12 rounded-full flex items-center justify-center"
								style={{
									marginBottom: 18,
									backgroundColor:
										"color-mix(in srgb, var(--error) 15%, transparent)",
									color: "var(--error)",
								}}
							>
								<AlertTriangle size={22} />
							</div>
						)}
						<h2
							className="font-semibold"
							style={{
								color: "var(--fg-primary)",
								fontSize: 16,
								lineHeight: 1.35,
								marginBottom: 10,
							}}
						>
							{title}
						</h2>
						<p
							className="leading-relaxed"
							style={{
								color: "var(--fg-secondary)",
								fontSize: 13,
								maxWidth: 320,
							}}
						>
							{message}
						</p>
						{details}
					</div>

					{/* Actions */}
					<div
						className="flex flex-col gap-2"
						style={{
							borderTop: "1px solid var(--border)",
							backgroundColor:
								"color-mix(in srgb, var(--bg-primary) 40%, var(--bg-secondary))",
							padding: "20px 24px",
						}}
					>
						<button
							ref={confirmRef}
							type="button"
							onClick={onConfirm}
							className="w-full rounded-lg transition-all cursor-pointer font-medium"
							style={{
								padding: "10px 0",
								fontSize: 13,
								color: "white",
								backgroundColor: isDanger ? "var(--error)" : "var(--accent)",
							}}
							onMouseEnter={(e) => {
								e.currentTarget.style.opacity = "0.85";
							}}
							onMouseLeave={(e) => {
								e.currentTarget.style.opacity = "1";
							}}
						>
							{confirmLabel}
						</button>
						{!hideCancel && (
							<button
								type="button"
								onClick={onCancel}
								className="w-full rounded-lg transition-all cursor-pointer"
								style={{
									padding: "10px 0",
									fontSize: 13,
									color: "var(--fg-secondary)",
									backgroundColor: "var(--bg-tertiary)",
								}}
								onMouseEnter={(e) => {
									e.currentTarget.style.color = "var(--fg-primary)";
								}}
								onMouseLeave={(e) => {
									e.currentTarget.style.color = "var(--fg-secondary)";
								}}
							>
								{cancelLabel}
							</button>
						)}
					</div>
				</motion.div>
			</motion.div>
		</AnimatePresence>
	);
}

/**
 * Rendered into `document.body`, not where it is used: a pane may sit inside
 * an element that captures `position: fixed` children (a transformed or
 * animated ancestor, as a Fleet tile can be) or inside a lower stacking layer
 * (the Fleet Console), and an overlay drawn there is positioned against the
 * wrong box, clipped, and painted under its neighbours.
 */
export function ConfirmDialog(props: Parameters<typeof ConfirmDialogBody>[0]) {
	return createPortal(<ConfirmDialogBody {...props} />, document.body);
}

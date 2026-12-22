import { motion } from "framer-motion";
import { FilePenLine } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useEscapeKey } from "../hooks/useEscapeKey";
import { writeClipboardText } from "../lib/clipboard";
import { folderExists, saveUnsavedText } from "../lib/unsavedText";
import {
	type UnsavedText,
	useUnsavedTextStore,
} from "../stores/unsavedTextStore";
import { ConfirmDialog } from "./ConfirmDialog";
import {
	primaryButtonClass,
	secondaryButtonClass,
} from "./PromptActions/fieldStyles";

const smallButton = { fontSize: 12, height: 28, padding: "0 12px" } as const;

/**
 * The unsaved text of Workspaces closed or removed elsewhere (ADR-0100).
 * Closing it keeps the text: the Status bar's chip opens it again.
 */
export function UnsavedTextDialog() {
	const entries = useUnsavedTextStore((s) => s.entries);
	const open = useUnsavedTextStore((s) => s.open);
	if (!open || entries.length === 0) return null;
	return createPortal(<Body entries={entries} />, document.body);
}

function Body({ entries }: { entries: UnsavedText[] }) {
	const { setOpen, drop, dropAll } = useUnsavedTextStore.getState();
	const cardRef = useRef<HTMLDivElement>(null);
	const [discarding, setDiscarding] = useState<UnsavedText | "all" | null>(
		null,
	);
	const [overwriting, setOverwriting] = useState<UnsavedText | null>(null);
	const [problems, setProblems] = useState<Record<string, string>>({});
	const later = useCallback(() => setOpen(false), [setOpen]);
	useEscapeKey(later);
	useEffect(() => cardRef.current?.focus(), []);

	const save = async (t: UnsavedText, overwrite = false) => {
		const r = await saveUnsavedText(t, { overwrite });
		if (r.state === "changed") setOverwriting(t);
		else if (r.state === "failed")
			setProblems((p) => ({ ...p, [t.id]: `Not saved. ${r.reason}` }));
	};

	const one = entries.length === 1;
	return (
		<motion.div
			role="presentation"
			className="fixed inset-0 z-[190] flex items-center justify-center"
			initial={{ opacity: 0 }}
			animate={{ opacity: 1 }}
			transition={{ duration: 0.15 }}
			style={{ backgroundColor: "rgba(0,0,0,0.6)" }}
			onClick={later}
		>
			<motion.div
				ref={cardRef}
				role="dialog"
				aria-modal="true"
				aria-label="Unsaved text"
				tabIndex={-1}
				className="rounded-2xl overflow-hidden flex flex-col"
				initial={{ opacity: 0, scale: 0.95, y: 10 }}
				animate={{ opacity: 1, scale: 1, y: 0 }}
				transition={{ duration: 0.15, ease: [0.2, 0, 0, 1] }}
				style={{
					width: "min(620px, calc(100vw - 48px))",
					maxHeight: "calc(100vh - 96px)",
					backgroundColor: "var(--bg-secondary)",
					border: "1px solid var(--border)",
					boxShadow: "0 25px 60px rgba(0,0,0,0.5)",
					outline: "none",
				}}
				onClick={(e) => e.stopPropagation()}
				onKeyDown={(e) => e.stopPropagation()}
			>
				<div style={{ padding: "20px 24px 14px" }}>
					<h2
						className="font-semibold"
						style={{ color: "var(--fg-primary)", fontSize: 16 }}
					>
						Unsaved text
					</h2>
					<p
						style={{
							color: "var(--fg-secondary)",
							fontSize: 13,
							lineHeight: 1.5,
							marginTop: 6,
						}}
					>
						{one ? "This file" : "These files"} had unsaved edits when{" "}
						{one ? "its workspace was" : "their workspaces were"} closed or
						removed from outside this window.
					</p>
				</div>
				<ul
					className="flex flex-col overflow-y-auto"
					style={{ padding: "0 24px", gap: 8 }}
				>
					{entries.map((t) => (
						<Row
							key={t.id}
							text={t}
							problem={problems[t.id]}
							onSave={() => save(t)}
							onDiscard={() => setDiscarding(t)}
						/>
					))}
				</ul>
				<div
					className="flex items-center justify-between"
					style={{ padding: "16px 24px 20px" }}
				>
					<button
						type="button"
						className={`${secondaryButtonClass} rounded-lg`}
						style={smallButton}
						onClick={() => setDiscarding("all")}
					>
						Discard all
					</button>
					<button
						type="button"
						className={`${secondaryButtonClass} rounded-lg`}
						style={smallButton}
						title="The text is kept until this window closes"
						onClick={later}
					>
						Decide later
					</button>
				</div>
			</motion.div>
			{discarding && (
				<ConfirmDialog
					title={discarding === "all" ? "Discard all?" : "Discard?"}
					message={
						discarding === "all"
							? `The unsaved text of ${one ? "1 file" : `${entries.length} files`} is lost.`
							: `The unsaved text of ${discarding.fileName} is lost.`
					}
					confirmLabel={discarding === "all" ? "Discard all" : "Discard"}
					confirmVariant="danger"
					onConfirm={() => {
						if (discarding === "all") dropAll();
						else drop(discarding.id);
						setDiscarding(null);
					}}
					onCancel={() => setDiscarding(null)}
				/>
			)}
			{overwriting && (
				<ConfirmDialog
					title="Replace the file on disk?"
					message={`${overwriting.fileName} changed on disk since you edited it. Saving replaces those changes with your text.`}
					confirmLabel="Replace"
					confirmVariant="danger"
					onConfirm={() => {
						const t = overwriting;
						setOverwriting(null);
						void save(t, true);
					}}
					onCancel={() => setOverwriting(null)}
				/>
			)}
		</motion.div>
	);
}

function Row({
	text,
	problem,
	onSave,
	onDiscard,
}: {
	text: UnsavedText;
	problem: string | undefined;
	onSave: () => Promise<void>;
	onDiscard: () => void;
}) {
	const [folderGone, setFolderGone] = useState(false);
	const [copied, setCopied] = useState(false);
	const [saving, setSaving] = useState(false);
	useEffect(() => {
		let live = true;
		void folderExists(text).then((there) => {
			if (live) setFolderGone(there === false);
		});
		return () => {
			live = false;
		};
	}, [text]);
	const note = folderGone
		? "Its folder no longer exists, so it cannot be saved there. Copy the text to keep it."
		: problem;
	return (
		<li
			className="rounded-lg flex flex-col"
			style={{
				listStyle: "none",
				padding: "10px 12px",
				gap: 6,
				border: "1px solid var(--border)",
				backgroundColor: "var(--bg-primary)",
			}}
		>
			<div className="flex items-center gap-3">
				<div className="flex flex-col flex-1 min-w-0">
					<span
						className="truncate"
						style={{ fontSize: 13, color: "var(--fg-primary)" }}
					>
						{text.fileName}
					</span>
					<span
						className="truncate"
						title={text.filePath}
						style={{ fontSize: 11, color: "var(--fg-secondary)" }}
					>
						{text.workspaceName} · {text.filePath}
					</span>
				</div>
				<button
					type="button"
					className={`${secondaryButtonClass} rounded-md`}
					style={smallButton}
					onClick={onDiscard}
				>
					Discard
				</button>
				<button
					type="button"
					className={`${secondaryButtonClass} rounded-md`}
					style={smallButton}
					onClick={() => {
						writeClipboardText(text.content)
							.then(() => setCopied(true))
							.catch(() => {});
					}}
				>
					{copied ? "Copied" : "Copy"}
				</button>
				<button
					type="button"
					className={`${primaryButtonClass} rounded-md disabled:opacity-50`}
					style={{
						...smallButton,
						color: "white",
						backgroundColor: "var(--accent)",
					}}
					disabled={folderGone || saving}
					title={folderGone ? "Its folder no longer exists" : undefined}
					onClick={() => {
						setSaving(true);
						void onSave().finally(() => setSaving(false));
					}}
				>
					Save
				</button>
			</div>
			{note && (
				<span role="note" style={{ fontSize: 11, color: "var(--warning)" }}>
					{note}
				</span>
			)}
		</li>
	);
}

/** The Status bar's way back to text kept after the dialog was closed. */
export function UnsavedTextChip() {
	const count = useUnsavedTextStore((s) => s.entries.length);
	if (count === 0) return null;
	return (
		<button
			type="button"
			className="flex items-center gap-1.5 rounded text-[var(--warning)] hover:bg-[var(--bg-tertiary)] cursor-pointer"
			style={{ fontSize: 11, padding: "1px 6px" }}
			title="Unsaved text of workspaces closed or removed elsewhere"
			onClick={() => useUnsavedTextStore.getState().setOpen(true)}
		>
			<FilePenLine size={12} />
			{count} unsaved
		</button>
	);
}

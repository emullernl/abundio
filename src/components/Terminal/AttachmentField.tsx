/**
 * The **Attachment** parameter's field.
 *
 * Three ways in, and they differ in whether a path already exists:
 *
 * - **File picker** — Tauri's dialog returns real paths. Nothing is copied;
 *   the file stays where the user keeps it.
 * - **Paste from clipboard** — a button, not Cmd+V. Rust reads the OS clipboard: files
 *   copied in Finder/Explorer attach by their own paths; otherwise the image
 *   is written to a content-hashed PNG under the versioned root and *that*
 *   path is used. A keyboard paste cannot work here: WebKit only fires `paste` on an
 *   editable element, so on macOS Cmd+V on a button never arrived at all.
 * - **Drag-drop of a pasted-looking image** is not handled here: OS file drops
 *   are delivered app-wide by Tauri and are already owned by
 *   `useTerminalFileDrop`, which targets panes. Intercepting them for a modal
 *   would fight that.
 *
 * The value is always **paths**, never bytes — see ADR-0038. The clipboard is
 * only ever read, never written, and no `Ctrl+V` is synthesised.
 *
 * For a Workspace on a remote **Host** or in a container (`handoff` given),
 * Paste from clipboard and Choose file… hand the image to that Host instead
 * and attach the path it was saved at there; copied files and picked files
 * that are not images are refused, since their local paths are no use to the
 * Agent. Its preview goes to the dialog
 * (`onHandedOff`), which adds it to the Paste tray only if the action fires.
 */

import { ClipboardPaste, ImagePlus, Paperclip, X } from "lucide-react";
import { useState } from "react";
import { openDialog } from "../../lib/desktop";
import { IMAGE_EXTENSIONS, isImagePath } from "../../lib/fileDrop";
import {
	type HandoffSource,
	type ImageHandoff,
	type PastedImage,
	promptAttachments,
} from "../../lib/ipc";
import {
	attachmentHandoffMessage,
	NO_CLIPBOARD_CONTENT_MESSAGE,
	NOT_AN_IMAGE_MESSAGE,
} from "../../lib/pastedImageErrors";
import type { ParamValue } from "../../lib/promptActions";
import { secondaryButtonClass } from "../PromptActions/fieldStyles";

interface AttachmentFieldProps {
	multiple: boolean;
	paths: string[];
	onChange: (v: ParamValue) => void;
	/** The "Choose file…" button, which the dialog focuses when Enter is pressed
	 *  while this field is still empty. */
	chooseRef?: React.Ref<HTMLButtonElement>;
	/** The remote and container image hand-off of the clipboard's image or a
	 *  picked image file, for a Workspace whose Agent cannot reach this
	 *  computer. */
	handoff?: (from: HandoffSource) => Promise<ImageHandoff>;
	/** A handed-off image was attached at `path`. */
	onHandedOff?: (path: string, preview: PastedImage) => void;
}

const buttonStyle: React.CSSProperties = {
	padding: "0 12px",
	height: 32,
	fontSize: 12,
};

const buttonClass = `${secondaryButtonClass} rounded-md`;

function basename(p: string): string {
	const i = Math.max(p.lastIndexOf("/"), p.lastIndexOf("\\"));
	return i >= 0 ? p.slice(i + 1) : p;
}

export function AttachmentField({
	multiple,
	paths,
	onChange,
	chooseRef,
	handoff,
	onHandedOff,
}: AttachmentFieldProps) {
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string | null>(null);
	// Once a file is attached, Enter on either button submits the dialog rather
	// than reopening the picker or pasting again; Space still activates them.
	// Empty, the buttons are how the field gets filled, so Enter keeps them.
	const enterSubmits = paths.length > 0 || undefined;

	function add(next: string[]) {
		const merged = multiple ? [...paths, ...next] : next.slice(0, 1);
		// De-duplicate: attaching the same file twice says nothing extra, and a
		// content-hashed paste of the same image produces the same path.
		onChange([...new Set(merged)]);
	}

	async function pick() {
		setError(null);
		try {
			// Dynamic import, matching NewWorkspaceDialog and EnvImportDialog: the
			// plugin has no Tauri to reach in `pnpm demo:web`, so it must not be
			// pulled in until a click actually asks for a picker.
			const picked = await openDialog({
				multiple,
				directory: false,
				// A hand-off Workspace's Agent can only be given images.
				...(handoff
					? { filters: [{ name: "Images", extensions: IMAGE_EXTENSIONS }] }
					: {}),
			});
			if (!picked) return;
			const list = Array.isArray(picked) ? picked : [picked];
			if (handoff) await handOffPicked(handoff, list);
			else add(list);
		} catch (e) {
			setError(handoff ? attachmentHandoffMessage(e) : String(e));
		}
	}

	/** Send each picked image to the Host and attach where it was saved. */
	async function handOffPicked(
		send: (from: HandoffSource) => Promise<ImageHandoff>,
		list: string[],
	) {
		if (list.some((p) => !isImagePath(p))) {
			setError(NOT_AN_IMAGE_MESSAGE);
			return;
		}
		setBusy(true);
		try {
			const sent: string[] = [];
			for (const path of list) {
				const done = await send({ source: "path", path });
				sent.push(done.path);
				onHandedOff?.(done.path, done.preview);
			}
			add(sent);
		} finally {
			setBusy(false);
		}
	}

	async function pasteImage() {
		setBusy(true);
		setError(null);
		try {
			if (handoff) {
				const sent = await handoff({ source: "clipboard" });
				add([sent.path]);
				onHandedOff?.(sent.path, sent.preview);
				return;
			}
			const pasted = await promptAttachments.fromClipboard();
			if (pasted.length > 0) add(pasted);
			else setError(NO_CLIPBOARD_CONTENT_MESSAGE);
		} catch (err) {
			setError(handoff ? attachmentHandoffMessage(err) : String(err));
		} finally {
			setBusy(false);
		}
	}

	return (
		<div className="flex flex-col gap-1.5">
			<div
				className="rounded-lg flex flex-col gap-2.5"
				style={{
					padding: 12,
					backgroundColor: "var(--bg-primary)",
					border:
						"1px dashed color-mix(in srgb, var(--border) 80%, transparent)",
				}}
			>
				{paths.length > 0 && (
					<div className="flex flex-wrap gap-1.5">
						{paths.map((p) => (
							<span
								key={p}
								className="inline-flex items-center gap-1.5 rounded-md max-w-full"
								style={{
									padding: "5px 8px",
									fontFamily: "var(--font-mono)",
									fontSize: 11,
									color: "var(--fg-primary)",
									backgroundColor:
										"color-mix(in srgb, var(--accent) 14%, transparent)",
								}}
								title={p}
							>
								<Paperclip size={10} className="shrink-0" />
								<span className="truncate">{basename(p)}</span>
								<button
									type="button"
									aria-label={`Remove ${basename(p)}`}
									style={{ color: "var(--fg-secondary)" }}
									onClick={() => onChange(paths.filter((x) => x !== p))}
								>
									<X size={10} />
								</button>
							</span>
						))}
					</div>
				)}

				<div className="flex flex-wrap gap-2">
					<button
						ref={chooseRef}
						type="button"
						data-enter-submits={enterSubmits}
						className={buttonClass}
						style={buttonStyle}
						onClick={pick}
						disabled={busy}
					>
						<ImagePlus size={11} />
						{paths.length > 0 && !multiple ? "Replace…" : "Choose file…"}
					</button>
					<button
						type="button"
						className={buttonClass}
						style={buttonStyle}
						onClick={pasteImage}
						disabled={busy}
						data-enter-submits={enterSubmits}
					>
						<ClipboardPaste size={11} />
						{busy
							? handoff
								? "Sending image…"
								: "Pasting…"
							: "Paste from clipboard"}
					</button>
				</div>
			</div>

			{error && (
				<span style={{ fontSize: 10, color: "var(--error)" }}>{error}</span>
			)}
		</div>
	);
}

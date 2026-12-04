import { Check, Copy, FileCode2, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useEscapeKey } from "../../hooks/useEscapeKey";
import { writeClipboardText } from "../../lib/clipboard";
import { containersApi } from "../../lib/ipc";
import type { UsedDockerfile } from "../../lib/types";
import { secondaryButtonClass } from "../PromptActions/fieldStyles";

type Load =
	| { kind: "loading" }
	| { kind: "failed"; error: string }
	| { kind: "loaded"; files: UsedDockerfile[] };

/** What the dialog says when the Host has no record of the Dockerfiles. */
export const NOT_RECORDED =
	"Nothing recorded yet. They are recorded when the container is built. A container made by an earlier version of Abundio has none: Reset container to build it again.";

/**
 * A link that shows the Dockerfiles a **Container workspace**'s container was
 * built from (ABIO-16), so nobody has to guess what runs in it.
 */
export function DockerfilesLink({
	workspaceId,
	label = "View",
}: {
	workspaceId: string;
	label?: string;
}) {
	const [open, setOpen] = useState(false);
	return (
		<>
			<button
				type="button"
				data-dockerfiles-link
				onClick={() => setOpen(true)}
				className="inline-flex items-center text-[var(--accent)] hover:underline"
				style={{ gap: 4, fontSize: "inherit" }}
			>
				<FileCode2 size={12} />
				{label}
			</button>
			{open && (
				<DockerfilesDialog
					workspaceId={workspaceId}
					onClose={() => setOpen(false)}
				/>
			)}
		</>
	);
}

/** The Dockerfiles, in build order, read-only, each with a Copy button. */
export function DockerfilesDialog({
	workspaceId,
	onClose,
}: {
	workspaceId: string;
	onClose: () => void;
}) {
	const [load, setLoad] = useState<Load>({ kind: "loading" });
	const closeRef = useRef<HTMLButtonElement>(null);
	useEscapeKey(onClose);

	useEffect(() => {
		closeRef.current?.focus();
		let live = true;
		containersApi
			.dockerfiles(workspaceId)
			.then((files) => live && setLoad({ kind: "loaded", files }))
			.catch((e) => live && setLoad({ kind: "failed", error: String(e) }));
		return () => {
			live = false;
		};
	}, [workspaceId]);

	return createPortal(
		// biome-ignore lint/a11y/noStaticElementInteractions: modal backdrop dismiss
		<div
			role="presentation"
			className="fixed inset-0 z-[210] flex items-center justify-center"
			style={{ backgroundColor: "rgba(0,0,0,0.6)" }}
			onClick={onClose}
		>
			<div
				role="dialog"
				aria-label="Dockerfiles"
				className="rounded-2xl overflow-hidden flex flex-col"
				style={{
					width: 720,
					maxWidth: "calc(100vw - 48px)",
					maxHeight: "calc(100vh - 80px)",
					backgroundColor: "var(--bg-secondary)",
					border: "1px solid var(--border)",
					boxShadow: "0 25px 60px rgba(0,0,0,0.5)",
				}}
				onClick={(e) => e.stopPropagation()}
				onKeyDown={(e) => e.stopPropagation()}
			>
				<div
					className="flex items-start"
					style={{
						gap: 12,
						padding: "16px 18px 12px",
						borderBottom: "1px solid var(--border)",
					}}
				>
					<div className="flex flex-col min-w-0 flex-1" style={{ gap: 4 }}>
						<h2
							className="font-semibold"
							style={{ fontSize: 15, color: "var(--fg-primary)" }}
						>
							How this container is built
						</h2>
						<p
							style={{
								fontSize: 12,
								lineHeight: 1.5,
								color: "var(--fg-secondary)",
							}}
						>
							The Dockerfiles used, in build order. Each one starts from the
							image the one before it made.
						</p>
					</div>
					<button
						ref={closeRef}
						type="button"
						aria-label="Close"
						onClick={onClose}
						className="rounded-md text-[var(--fg-secondary)] hover:text-[var(--fg-primary)] hover:bg-[var(--bg-tertiary)]"
						style={{ padding: 4 }}
					>
						<X size={16} />
					</button>
				</div>
				<div
					className="overflow-auto flex flex-col"
					style={{ padding: "14px 18px 18px", gap: 18 }}
				>
					{load.kind === "loading" && <Note>Loading…</Note>}
					{load.kind === "failed" && (
						<span role="alert" style={{ fontSize: 12, color: "var(--error)" }}>
							{load.error}
						</span>
					)}
					{load.kind === "loaded" && load.files.length === 0 && (
						<Note>{NOT_RECORDED}</Note>
					)}
					{load.kind === "loaded" &&
						load.files.map((f, i) => (
							<DockerfileView
								key={`${f.title}-${f.image}`}
								step={i + 1}
								file={f}
							/>
						))}
				</div>
			</div>
		</div>,
		document.body,
	);
}

function DockerfileView({
	step,
	file,
}: {
	step: number;
	file: UsedDockerfile;
}) {
	const [copied, setCopied] = useState(false);
	const copy = async () => {
		await writeClipboardText(file.text);
		setCopied(true);
		setTimeout(() => setCopied(false), 1500);
	};
	return (
		<section
			data-dockerfile={file.title}
			className="flex flex-col"
			style={{ gap: 6 }}
		>
			<div className="flex items-center" style={{ gap: 8 }}>
				<h3
					className="font-medium flex-1 min-w-0"
					style={{ fontSize: 13, color: "var(--fg-primary)" }}
				>
					{step}. {file.title}
				</h3>
				{file.text && (
					<button
						type="button"
						onClick={() => void copy()}
						className={`${secondaryButtonClass} rounded-md inline-flex items-center`}
						style={{ padding: "3px 8px", fontSize: 11.5, gap: 4 }}
					>
						{copied ? <Check size={12} /> : <Copy size={12} />}
						{copied ? "Copied" : "Copy"}
					</button>
				)}
			</div>
			<div
				className="break-all"
				style={{
					fontSize: 11.5,
					fontFamily: "var(--font-mono)",
					color: "var(--fg-secondary)",
				}}
			>
				{file.image}
				{file.origin && <> · {file.origin}</>}
			</div>
			{file.text ? (
				<pre
					className="overflow-auto rounded-lg"
					style={{
						maxHeight: 320,
						padding: "10px 12px",
						fontSize: 11.5,
						lineHeight: 1.5,
						fontFamily: "var(--font-mono)",
						color: "var(--fg-primary)",
						backgroundColor: "var(--bg-primary)",
						border: "1px solid var(--border)",
						whiteSpace: "pre",
					}}
				>
					{file.text}
				</pre>
			) : (
				<Note>No Dockerfile: Docker pulls this image as it is.</Note>
			)}
		</section>
	);
}

function Note({ children }: { children: React.ReactNode }) {
	return (
		<p style={{ fontSize: 12, lineHeight: 1.5, color: "var(--fg-secondary)" }}>
			{children}
		</p>
	);
}

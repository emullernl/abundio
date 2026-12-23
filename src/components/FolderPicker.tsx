import {
	ArrowUp,
	Check,
	Folder,
	FolderPlus,
	HardDrive,
	Home,
	X,
} from "lucide-react";
import {
	useCallback,
	useEffect,
	useLayoutEffect,
	useRef,
	useState,
} from "react";
import { createPortal } from "react-dom";
import { useEscapeKey } from "../hooks/useEscapeKey";
import { folderBrowse } from "../lib/ipc";
import {
	folderKey,
	isRootPath,
	joinPath,
	LOCAL_MACHINE,
	lastPart,
	newFolderNameProblem,
	parentPath,
	pickableFolders,
	pickedFolder,
	resolveTypedPath,
	trimPath,
} from "../lib/remoteFolders";
import type { DirEntry } from "../lib/types";
import { useProfileStore } from "../stores/profileStore";
import { useSettingsStore } from "../stores/settingsStore";
import {
	primaryButtonClass,
	secondaryButtonClass,
} from "./PromptActions/fieldStyles";

/** Plain text for an error from a listing or a New folder. */
function errorText(e: unknown): string {
	return String(e instanceof Error ? e.message : e)
		.replace(/^Error:\s*/, "")
		.replace(/^IO error:\s*/i, "");
}

export interface FolderBrowserProps {
	/** A Joined profile's Host to browse; null: the Window's own backend
	 *  (this computer, or a Remote profile's Host). */
	hostId: string | null;
	/** The **Recent folders** key of that machine: `local` or a Host id. */
	machine: string;
	/** Folders that already hold a Workspace (by `folderKey`), with its name. */
	used?: Map<string, string>;
	/** Called with the pick whenever it changes (null: nothing picked yet). */
	onPick: (path: string | null) => void;
	/** Where to open; else the newest Recent folder that lists, else home. */
	startPath?: string;
	autoFocus?: boolean;
	/** Height of the folder list. */
	listHeight?: number;
}

/**
 * The **Folder picker** (ADR-0081): browses this computer or a Host the same
 * way. One click picks a folder, a double-click or → opens it, ← goes up;
 * with nothing highlighted the folder being viewed is the pick, once the
 * user has gone somewhere (the start folder alone is not a choice).
 * Enter is left to the surrounding dialog.
 */
export function FolderBrowser({
	hostId,
	machine,
	used,
	onPick,
	startPath,
	autoFocus,
	listHeight = 208,
}: FolderBrowserProps) {
	const [viewing, setViewing] = useState<string | null>(null);
	const [typed, setTyped] = useState("");
	const [entries, setEntries] = useState<DirEntry[]>([]);
	const [error, setError] = useState<string | null>(null);
	const [showHidden, setShowHidden] = useState(false);
	const [highlighted, setHighlighted] = useState<string | null>(null);
	// The viewed folder counts as the pick only after the user moved.
	const [moved, setMoved] = useState(false);
	const [home, setHome] = useState<string | null>(null);
	const [roots, setRoots] = useState<string[]>([]);
	const [making, setMaking] = useState(false);
	const recent = useSettingsStore((s) => s.recentFolders[machine]) ?? [];
	const listRef = useRef<HTMLDivElement>(null);
	// The newest load wins: a slow listing never replaces a later one.
	const loadSeq = useRef(0);

	/**
	 * List `to` and show it, highlighting the entry named `highlightName`
	 * (matched by name: Rust builds entry paths in its own separator style).
	 * "stale": a later load replaced this one before it answered.
	 */
	const load = useCallback(
		async (
			to: string,
			highlightName: string | null = null,
		): Promise<"ok" | "failed" | "stale"> => {
			const seq = ++loadSeq.current;
			const target = trimPath(to);
			try {
				const list = await folderBrowse.list(hostId, target);
				if (seq !== loadSeq.current) return "stale";
				const hit = highlightName
					? (list.find((e) => e.name === highlightName)?.path ?? null)
					: null;
				setViewing(target);
				setTyped(target);
				setEntries(list);
				setHighlighted(hit);
				setError(null);
				if (!hit && listRef.current) listRef.current.scrollTop = 0;
				return "ok";
			} catch (e) {
				if (seq !== loadSeq.current) return "stale";
				setError(`Can't open ${to}: ${errorText(e)}`);
				return "failed";
			}
		},
		[hostId],
	);

	/** Go to a folder because the user asked to. */
	const go = useCallback(
		async (to: string, highlightName: string | null = null) => {
			if ((await load(to, highlightName)) === "ok") setMoved(true);
		},
		[load],
	);
	const goUp = () => {
		if (viewing && !isRootPath(viewing)) {
			void go(parentPath(viewing), lastPart(viewing));
		}
	};

	// Start: the given folder, else the newest Recent folder that lists,
	// else home. Read once per machine.
	// biome-ignore lint/correctness/useExhaustiveDependencies: start once per machine
	useEffect(() => {
		let live = true;
		setViewing(null);
		setEntries([]);
		setMoved(false);
		setHighlighted(null);
		const homeP = folderBrowse.home(hostId);
		homeP.then((h) => live && setHome(h)).catch(() => {});
		folderBrowse
			.roots(hostId)
			.then((r) => live && setRoots(Array.isArray(r) ? r : []))
			.catch(() => {});
		(async () => {
			const tries = [
				...(startPath ? [startPath] : []),
				...(useSettingsStore.getState().recentFolders[machine] ?? []),
			];
			// Stops at the first that lists, and as soon as the user went
			// somewhere themselves (their load makes this one "stale").
			for (const p of tries) {
				if (!live) return;
				if ((await load(p)) !== "failed") return;
			}
			try {
				const h = await homeP;
				if (live) await load(h);
			} catch (e) {
				if (live) setError(`Can't find the home folder: ${errorText(e)}`);
			}
		})();
		return () => {
			live = false;
		};
	}, [hostId, machine]);

	useEffect(() => {
		if (autoFocus) listRef.current?.focus({ preventScroll: true });
	}, [autoFocus]);

	const picked = pickedFolder(highlighted, moved ? viewing : null);
	const latestOnPick = useRef(onPick);
	latestOnPick.current = onPick;
	useEffect(() => {
		latestOnPick.current(picked);
	}, [picked]);

	const folders = pickableFolders(entries, showHidden);
	const highlightIndex = folders.findIndex((f) => f.path === highlighted);

	useLayoutEffect(() => {
		if (highlightIndex < 0) return;
		const row = listRef.current?.querySelector<HTMLElement>(
			`#fp-row-${highlightIndex}`,
		);
		row?.scrollIntoView?.({ block: "nearest" });
	}, [highlightIndex]);

	const onListKeyDown = (e: React.KeyboardEvent) => {
		if (e.key === "ArrowDown" || e.key === "ArrowUp") {
			e.preventDefault();
			e.stopPropagation();
			if (folders.length === 0) return;
			const next =
				e.key === "ArrowDown"
					? Math.min(highlightIndex + 1, folders.length - 1)
					: highlightIndex <= 0
						? 0
						: highlightIndex - 1;
			setHighlighted(folders[next].path);
			return;
		}
		if (e.key === "ArrowRight" && highlighted) {
			e.preventDefault();
			e.stopPropagation();
			void go(highlighted);
			return;
		}
		if (e.key === "ArrowLeft" && viewing && !isRootPath(viewing)) {
			e.preventDefault();
			e.stopPropagation();
			goUp();
		}
	};

	const chip = (
		label: string,
		title: string,
		to: string,
		icon?: React.ReactNode,
	) => (
		<button
			key={`${label}:${to}`}
			type="button"
			title={title}
			className={`${secondaryButtonClass} rounded-full`}
			style={{
				height: 22,
				padding: "0 9px",
				fontSize: 11,
				maxWidth: 160,
				flexShrink: 0,
			}}
			onClick={() => void go(to)}
		>
			{icon}
			<span className="truncate">{label}</span>
		</button>
	);

	return (
		<div
			className="flex flex-col rounded-lg overflow-hidden"
			data-testid="folder-picker"
			style={{
				border: "1px solid var(--border)",
				backgroundColor: "var(--bg-primary)",
			}}
		>
			{/* Where: up, path, home, new folder */}
			<div
				className="flex items-center"
				style={{
					gap: 6,
					padding: "8px 8px 6px",
					borderBottom: "1px solid var(--border)",
					backgroundColor: "var(--bg-secondary)",
				}}
			>
				<IconButton
					label="Up one folder"
					disabled={!viewing || isRootPath(viewing)}
					onClick={goUp}
				>
					<ArrowUp size={14} />
				</IconButton>
				<IconButton
					label="Home folder"
					disabled={!home}
					onClick={() => home && void go(home)}
				>
					<Home size={14} />
				</IconButton>
				<input
					aria-label="Folder path"
					className="rounded-md flex-1 min-w-0"
					style={{
						height: 28,
						padding: "0 8px",
						fontSize: 12,
						fontFamily: "var(--font-mono)",
						color: "var(--fg-primary)",
						backgroundColor: "var(--bg-primary)",
						border: "1px solid var(--border)",
						outline: "none",
					}}
					value={typed}
					spellCheck={false}
					autoCapitalize="off"
					autoCorrect="off"
					onChange={(e) => setTyped(e.target.value)}
					onKeyDown={(e) => {
						if (e.key === "Enter") {
							e.preventDefault();
							e.stopPropagation();
							const to = resolveTypedPath(typed, viewing, home);
							if (to) void go(to);
							else
								setError(
									"Type a full path, like /Users/me/code, or one inside this folder.",
								);
						}
					}}
				/>
				<IconButton
					label="New folder"
					disabled={!viewing || making}
					onClick={() => setMaking(true)}
				>
					<FolderPlus size={14} />
				</IconButton>
			</div>

			{/* Jumps: drives and Recent folders */}
			{(roots.length > 1 || recent.length > 0) && (
				<div
					className="flex items-center overflow-x-auto"
					style={{
						gap: 5,
						padding: "6px 8px",
						borderBottom: "1px solid var(--border)",
						backgroundColor: "var(--bg-secondary)",
					}}
					data-testid="folder-picker-jumps"
				>
					{roots.length > 1 &&
						roots.map((r) =>
							chip(
								r.replace(/[\\/]$/, ""),
								`Drive ${r}`,
								r,
								<HardDrive size={11} />,
							),
						)}
					{recent.length > 0 && (
						<span
							style={{
								fontSize: 11,
								color: "var(--fg-secondary)",
								flexShrink: 0,
								marginLeft: roots.length > 1 ? 4 : 0,
							}}
						>
							Recent
						</span>
					)}
					{recent.map((p) => chip(lastPart(p), p, p))}
				</div>
			)}

			{making && viewing && (
				<NewFolderRow
					onCancel={() => {
						setMaking(false);
						listRef.current?.focus({ preventScroll: true });
					}}
					onCreate={async (name) => {
						const path = joinPath(viewing, name.trim());
						try {
							await folderBrowse.create(hostId, path);
						} catch (e) {
							const text = errorText(e);
							return /exists/i.test(text)
								? `A folder named “${name.trim()}” is already here.`
								: `Couldn't make the folder: ${text}`;
						}
						setMaking(false);
						await go(viewing, name.trim());
						// Back to the list, so Enter goes on to the dialog's Create.
						listRef.current?.focus({ preventScroll: true });
						return null;
					}}
				/>
			)}

			{error && (
				<div
					role="alert"
					style={{
						padding: "6px 10px",
						fontSize: 12,
						color: "var(--error)",
						borderBottom: "1px solid var(--border)",
					}}
				>
					{error}
				</div>
			)}

			{/* The folders */}
			<div
				ref={listRef}
				role="listbox"
				aria-label={viewing ? `Folders in ${viewing}` : "Folders"}
				aria-activedescendant={
					highlightIndex >= 0 ? `fp-row-${highlightIndex}` : undefined
				}
				tabIndex={0}
				className="flex flex-col overflow-y-auto outline-none focus-visible:shadow-[inset_0_0_0_1px_var(--accent)]"
				style={{ height: listHeight, padding: "4px 0" }}
				onKeyDown={onListKeyDown}
			>
				{viewing === null && !error && <div style={emptyStyle}>Loading…</div>}
				{viewing !== null && folders.length === 0 && (
					<div style={emptyStyle}>
						No folders in here. Use New folder to make one, or pick this one.
					</div>
				)}
				{folders.map((f, i) => {
					const on = f.path === highlighted;
					const usedBy = used?.get(folderKey(f.path));
					return (
						// biome-ignore lint/a11y/useKeyWithClickEvents: the listbox handles the keys
						<div
							key={f.path}
							id={`fp-row-${i}`}
							role="option"
							aria-selected={on}
							data-path={f.path}
							tabIndex={-1}
							className={`flex items-center cursor-default select-none ${
								on ? "" : "hover:bg-[var(--bg-tertiary)]"
							}`}
							style={{
								gap: 8,
								height: 28,
								flexShrink: 0,
								padding: "0 10px",
								margin: "0 4px",
								borderRadius: 5,
								fontSize: 12.5,
								color: "var(--fg-primary)",
								backgroundColor: on
									? "color-mix(in srgb, var(--accent) 22%, transparent)"
									: undefined,
							}}
							onClick={() => {
								setHighlighted(f.path);
								listRef.current?.focus({ preventScroll: true });
							}}
							onDoubleClick={() => void go(f.path)}
						>
							<Folder
								size={14}
								style={{
									flexShrink: 0,
									color: usedBy ? "var(--fg-secondary)" : "var(--accent)",
								}}
							/>
							<span className="truncate flex-1">{f.name}</span>
							{usedBy && (
								<span
									className="truncate"
									title={`Already the Workspace “${usedBy}”`}
									style={{
										fontSize: 10.5,
										maxWidth: 150,
										padding: "1px 7px",
										borderRadius: 9,
										color: "var(--fg-secondary)",
										border: "1px solid var(--border)",
										flexShrink: 0,
									}}
								>
									{usedBy === f.name ? "Workspace" : usedBy}
								</span>
							)}
						</div>
					);
				})}
			</div>

			{/* The pick, and hidden folders */}
			<div
				className="flex items-center"
				style={{
					gap: 8,
					padding: "6px 10px",
					borderTop: "1px solid var(--border)",
					backgroundColor: "var(--bg-secondary)",
					fontSize: 11.5,
				}}
			>
				<span
					className="flex items-center min-w-0 flex-1"
					style={{
						gap: 6,
						color: picked ? "var(--fg-primary)" : "var(--fg-secondary)",
					}}
					data-testid="folder-picker-picked"
				>
					{picked ? (
						<>
							<Check
								size={12}
								style={{ color: "var(--accent)", flexShrink: 0 }}
							/>
							<span
								className="truncate"
								title={picked}
								style={{ fontFamily: "var(--font-mono)" }}
							>
								{picked}
							</span>
						</>
					) : (
						"Click a folder to pick it, double-click to open it"
					)}
				</span>
				<label
					className="flex items-center"
					style={{ gap: 5, color: "var(--fg-secondary)", flexShrink: 0 }}
				>
					<input
						type="checkbox"
						checked={showHidden}
						onChange={(e) => {
							setShowHidden(e.target.checked);
							// A hidden folder out of sight is no longer the pick.
							if (
								!e.target.checked &&
								highlighted &&
								lastPart(highlighted).startsWith(".")
							) {
								setHighlighted(null);
							}
						}}
					/>
					Show hidden
				</label>
			</div>
		</div>
	);
}

export const emptyStyle: React.CSSProperties = {
	padding: "10px 12px",
	fontSize: 12,
	color: "var(--fg-secondary)",
};

export function IconButton({
	label,
	disabled,
	onClick,
	children,
}: {
	label: string;
	disabled?: boolean;
	onClick: () => void;
	children: React.ReactNode;
}) {
	return (
		<button
			type="button"
			aria-label={label}
			title={label}
			className={`${secondaryButtonClass} rounded-md disabled:opacity-40`}
			style={{ width: 28, height: 28, flexShrink: 0 }}
			disabled={disabled}
			onClick={onClick}
		>
			{children}
		</button>
	);
}

/** The inline name box New folder opens. Escape closes it alone. */
export function NewFolderRow({
	onCreate,
	onCancel,
}: {
	/** Resolves to an error to show, or null when made. */
	onCreate: (name: string) => Promise<string | null>;
	onCancel: () => void;
}) {
	const [name, setName] = useState("");
	const [problem, setProblem] = useState<string | null>(null);
	const [busy, setBusy] = useState(false);
	useEscapeKey(onCancel);
	const submit = async () => {
		const p = newFolderNameProblem(name);
		if (p) {
			setProblem(p);
			return;
		}
		setBusy(true);
		const err = await onCreate(name);
		setBusy(false);
		setProblem(err);
	};
	return (
		<div
			className="flex flex-col"
			style={{
				gap: 4,
				padding: "6px 8px",
				borderBottom: "1px solid var(--border)",
			}}
		>
			<div className="flex items-center" style={{ gap: 6 }}>
				<FolderPlus
					size={14}
					style={{ color: "var(--accent)", flexShrink: 0 }}
				/>
				<input
					// biome-ignore lint/a11y/noAutofocus: the user just asked for it
					autoFocus
					aria-label="New folder name"
					placeholder="New folder name"
					className="rounded-md flex-1 min-w-0"
					style={{
						height: 26,
						padding: "0 8px",
						fontSize: 12,
						color: "var(--fg-primary)",
						backgroundColor: "var(--bg-primary)",
						border: "1px solid var(--border)",
						outline: "none",
					}}
					value={name}
					spellCheck={false}
					onChange={(e) => {
						setName(e.target.value);
						setProblem(null);
					}}
					onKeyDown={(e) => {
						if (e.key === "Enter") {
							e.preventDefault();
							e.stopPropagation();
							if (!busy) void submit();
						}
					}}
				/>
				<button
					type="button"
					className={`${primaryButtonClass} rounded-md`}
					style={{
						height: 26,
						padding: "0 10px",
						fontSize: 11.5,
						color: "white",
						backgroundColor: "var(--accent)",
					}}
					disabled={busy}
					onClick={() => void submit()}
				>
					Make folder
				</button>
				<IconButton label="Cancel new folder" onClick={onCancel}>
					<X size={13} />
				</IconButton>
			</div>
			{problem && (
				<span role="alert" style={{ fontSize: 11.5, color: "var(--error)" }}>
					{problem}
				</span>
			)}
		</div>
	);
}

/**
 * The **Folder picker** as a pop-up (the Orchestrator folder): pick, then
 * Choose. Escape closes only the pop-up.
 */
export function FolderPickerDialog({
	title,
	hostId = null,
	startPath,
	onChoose,
	onCancel,
}: {
	title: string;
	hostId?: string | null;
	startPath?: string;
	onChoose: (path: string) => void;
	onCancel: () => void;
}) {
	const [picked, setPicked] = useState<string | null>(null);
	useEscapeKey(onCancel);
	const choose = () => picked && onChoose(picked);
	return createPortal(
		// biome-ignore lint/a11y/noStaticElementInteractions: modal backdrop dismiss
		<div
			role="presentation"
			className="fixed inset-0 z-[220] flex items-center justify-center"
			style={{ backgroundColor: "rgba(0,0,0,0.5)" }}
			onClick={onCancel}
		>
			<div
				role="dialog"
				aria-label={title}
				className="rounded-2xl flex flex-col"
				style={{
					width: 540,
					maxWidth: "calc(100vw - 32px)",
					gap: 14,
					padding: "20px 22px",
					backgroundColor: "var(--bg-secondary)",
					border: "1px solid var(--border)",
					boxShadow: "0 25px 60px rgba(0,0,0,0.5)",
				}}
				onClick={(e) => e.stopPropagation()}
				onKeyDown={(e) => {
					e.stopPropagation();
					// A focused button (Cancel, Up, a chip…) does its own thing.
					if ((e.target as HTMLElement).tagName === "BUTTON") return;
					if (e.key === "Enter" && picked) {
						e.preventDefault();
						choose();
					}
				}}
			>
				<h2
					className="font-semibold"
					style={{ fontSize: 15, color: "var(--fg-primary)" }}
				>
					{title}
				</h2>
				<FolderBrowser
					hostId={hostId}
					machine={
						hostId ?? useProfileStore.getState().remote?.hostId ?? LOCAL_MACHINE
					}
					startPath={startPath}
					onPick={setPicked}
					autoFocus
					listHeight={260}
				/>
				<div className="flex items-center justify-end" style={{ gap: 8 }}>
					<button
						type="button"
						className={`${secondaryButtonClass} rounded-md`}
						style={{ fontSize: 12, height: 30, padding: "0 14px" }}
						onClick={onCancel}
					>
						Cancel
					</button>
					<button
						type="button"
						className={`${primaryButtonClass} rounded-md disabled:opacity-50`}
						style={{
							fontSize: 12,
							height: 30,
							padding: "0 14px",
							color: "white",
							backgroundColor: "var(--accent)",
						}}
						disabled={!picked}
						onClick={choose}
					>
						{picked ? `Choose “${lastPart(picked)}”` : "Choose"}
					</button>
				</div>
			</div>
		</div>,
		document.body,
	);
}

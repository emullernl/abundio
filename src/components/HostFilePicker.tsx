import {
	ArrowUp,
	Check,
	File,
	Folder,
	FolderPlus,
	HardDrive,
	Home,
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
import {
	fileNameProblem,
	type HostRef,
	hostErrorText,
	isHiddenName,
	savePath,
	typedNewFile,
	visibleEntries,
} from "../lib/hostFiles";
import { machineFs } from "../lib/ipc";
import {
	isRootPath,
	joinPath,
	lastPart,
	parentPath,
	resolveTypedPath,
	trimPath,
} from "../lib/remoteFolders";
import type { DirEntry } from "../lib/types";
import { emptyStyle, IconButton, NewFolderRow } from "./FolderPicker";
import {
	primaryButtonClass,
	secondaryButtonClass,
} from "./PromptActions/fieldStyles";

interface Props {
	title: string;
	host: HostRef;
	/** The folder it opens in: the Workspace's. */
	startPath: string;
	/** Given when saving: the file name to start with. Without it the user
	 *  picks a file that is there. */
	saveAs?: string;
	/** The chosen file's path on the Host. When saving, the user has already
	 *  agreed to replace a file that is there. */
	onChoose: (path: string) => void;
	onCancel: () => void;
}

/**
 * The **Host file picker**: a file on a Host, picked or named. The file-aware
 * sibling of the **Folder picker** (ADR-0081), because the operating system's
 * file dialog only sees this computer.
 *
 * Every call names the Host: a path alone does not say which machine it is on.
 */
export function HostFilePicker({
	title,
	host,
	startPath,
	saveAs,
	onChoose,
	onCancel,
}: Props) {
	const saving = saveAs !== undefined;
	const [viewing, setViewing] = useState<string | null>(null);
	const [typed, setTyped] = useState("");
	const [entries, setEntries] = useState<DirEntry[]>([]);
	const [error, setError] = useState<string | null>(null);
	const [showHidden, setShowHidden] = useState(true);
	const [highlighted, setHighlighted] = useState<DirEntry | null>(null);
	const [home, setHome] = useState<string | null>(null);
	const [roots, setRoots] = useState<string[]>([]);
	const [making, setMaking] = useState(false);
	const [name, setName] = useState(saveAs ?? "");
	const [nameError, setNameError] = useState<string | null>(null);
	const [checking, setChecking] = useState(false);
	/** The existing file the user is asked to replace. */
	const [replacing, setReplacing] = useState<string | null>(null);
	const listRef = useRef<HTMLDivElement>(null);
	// The newest request wins: a slow answer never replaces a later one.
	const seq = useRef(0);
	// A check still under way when the user cancels must not save after all.
	const closed = useRef(false);

	const load = useCallback(
		async (
			to: string,
			highlightName: string | null = null,
		): Promise<"ok" | "failed" | "stale"> => {
			const mine = ++seq.current;
			const target = trimPath(to);
			try {
				const list = await followLinks(
					host.id,
					await machineFs.list(host.id, target),
				);
				if (mine !== seq.current) return "stale";
				const hit = list.find((e) => e.name === highlightName) ?? null;
				if (hit && isHiddenName(hit.name)) setShowHidden(true);
				setViewing(target);
				setTyped(target);
				setEntries(list);
				setHighlighted(hit);
				setError(null);
				if (!hit && listRef.current) listRef.current.scrollTop = 0;
				return "ok";
			} catch (e) {
				if (mine !== seq.current) return "stale";
				setError(`Can't open ${target}: ${hostErrorText(e, host.name)}`);
				return "failed";
			}
		},
		[host.id, host.name],
	);

	const goUp = () => {
		if (viewing && !isRootPath(viewing)) {
			void load(parentPath(viewing), lastPart(viewing));
		}
	};

	// Start in the Workspace folder; when it cannot be listed, at home, still
	// saying why.
	// biome-ignore lint/correctness/useExhaustiveDependencies: start once per Host
	useEffect(() => {
		let live = true;
		closed.current = false;
		const homeP = machineFs.home(host.id);
		homeP.then((h) => live && setHome(h)).catch(() => {});
		machineFs
			.roots(host.id)
			.then((r) => live && setRoots(Array.isArray(r) ? r : []))
			.catch(() => {});
		(async () => {
			if ((await load(startPath)) !== "failed" || !live) return;
			const mine = seq.current;
			const h = await homeP.catch(() => null);
			// Not when the user has gone somewhere meanwhile.
			if (!h || !live || mine !== seq.current) return;
			if ((await load(h)) === "ok" && live) {
				setError(`Can't open ${startPath}. This is the home folder.`);
			}
		})();
		listRef.current?.focus({ preventScroll: true });
		return () => {
			live = false;
			closed.current = true;
			seq.current++;
		};
	}, [host.id]);

	const goTyped = async () => {
		const to = resolveTypedPath(typed, viewing, home);
		if (!to) {
			setError(
				"Type a full path, like /home/me/code, or one inside this folder.",
			);
			return;
		}
		const mine = ++seq.current;
		try {
			const [kind] = await machineFs.kinds(host.id, [to]);
			if (mine !== seq.current) return;
			if (kind === "dir") {
				await load(to);
				return;
			}
			const file =
				kind === "file"
					? { folder: parentPath(to), name: lastPart(to) }
					: saving
						? typedNewFile(typed, to)
						: null;
			if (!file) {
				setError(`There is no file or folder at ${to} on ${host.name}.`);
				return;
			}
			const done = await load(file.folder, file.name);
			if (done === "ok" && saving) rename(file.name);
		} catch (e) {
			if (mine === seq.current) {
				setError(`Can't open ${to}: ${hostErrorText(e, host.name)}`);
			}
		}
	};

	const rename = (to: string) => {
		setName(to);
		setNameError(null);
	};

	const highlight = (entry: DirEntry) => {
		setHighlighted(entry);
		// As in every save dialog: clicking a file takes its name.
		if (saving && !entry.isDir) rename(entry.name);
	};

	const folder = highlighted?.isDir ? highlighted.path : viewing;
	const target = saving
		? savePath(folder, name)
		: highlighted && !highlighted.isDir
			? highlighted.path
			: null;
	const latestTarget = useRef(target);
	latestTarget.current = target;
	// Only for the path it was asked about: another folder or name asks again.
	const askReplace = replacing !== null && replacing === target;

	const choose = async () => {
		if (checking) return;
		if (!saving) {
			if (target) onChoose(target);
			return;
		}
		const problem = fileNameProblem(name);
		if (problem || !target) {
			setNameError(problem);
			return;
		}
		setNameError(null);
		setChecking(true);
		try {
			const [kind] = await machineFs.kinds(host.id, [target]);
			if (closed.current || latestTarget.current !== target) return;
			if (kind === "dir") {
				setNameError(`“${name.trim()}” is a folder. Type another name.`);
			} else if (kind === "file") {
				setReplacing(target);
			} else {
				onChoose(target);
			}
		} catch (e) {
			setNameError(hostErrorText(e, host.name));
		} finally {
			setChecking(false);
		}
	};

	// Escape takes back the question first, then closes.
	useEscapeKey(() => (askReplace ? setReplacing(null) : onCancel()));

	const shown = visibleEntries(entries, showHidden);
	const index = shown.findIndex((e) => e.path === highlighted?.path);

	useLayoutEffect(() => {
		if (index < 0) return;
		const row = listRef.current?.querySelector<HTMLElement>(`#hf-row-${index}`);
		row?.scrollIntoView?.({ block: "nearest" });
	}, [index]);

	const onListKeyDown = (e: React.KeyboardEvent) => {
		const claim = () => {
			e.preventDefault();
			e.stopPropagation();
		};
		if (e.key === "ArrowDown" || e.key === "ArrowUp") {
			claim();
			if (shown.length === 0) return;
			const next = e.key === "ArrowDown" ? index + 1 : index - 1;
			highlight(shown[Math.max(0, Math.min(next, shown.length - 1))]);
		} else if (e.key === "ArrowLeft") {
			claim();
			goUp();
		} else if (e.key === "ArrowRight" || e.key === "Enter") {
			if (highlighted?.isDir) {
				claim();
				void load(highlighted.path);
			} else if (e.key === "Enter") {
				claim();
				void choose();
			}
		}
	};

	return createPortal(
		// biome-ignore lint/a11y/noStaticElementInteractions: modal backdrop dismiss
		<div
			role="presentation"
			// Above the env dialogs (210) it opens from.
			className="fixed inset-0 z-[230] flex items-center justify-center"
			style={{ backgroundColor: "rgba(0,0,0,0.5)" }}
			onClick={(e) => {
				// A portal's clicks still reach the dialog behind it in React.
				e.stopPropagation();
				onCancel();
			}}
		>
			<div
				role="dialog"
				aria-label={title}
				className="rounded-2xl flex flex-col"
				style={{
					width: 560,
					maxWidth: "calc(100vw - 32px)",
					gap: 14,
					padding: "20px 22px",
					backgroundColor: "var(--bg-secondary)",
					border: "1px solid var(--border)",
					boxShadow: "0 25px 60px rgba(0,0,0,0.5)",
				}}
				onClick={(e) => e.stopPropagation()}
				onKeyDown={(e) => e.stopPropagation()}
			>
				<h2
					className="font-semibold"
					style={{ fontSize: 15, color: "var(--fg-primary)" }}
				>
					{title}
				</h2>

				<div
					className="flex flex-col rounded-lg overflow-hidden"
					style={{
						border: "1px solid var(--border)",
						backgroundColor: "var(--bg-primary)",
					}}
				>
					<div className="flex items-center" style={barStyle}>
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
							onClick={() => home && void load(home)}
						>
							<Home size={14} />
						</IconButton>
						<input
							aria-label="Path"
							className="rounded-md flex-1 min-w-0"
							style={{ ...inputStyle, fontFamily: "var(--font-mono)" }}
							value={typed}
							spellCheck={false}
							autoCapitalize="off"
							autoCorrect="off"
							onChange={(e) => setTyped(e.target.value)}
							onKeyDown={(e) => {
								if (e.key !== "Enter") return;
								e.preventDefault();
								void goTyped();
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

					{roots.length > 1 && (
						<div className="flex items-center overflow-x-auto" style={barStyle}>
							{roots.map((r) => (
								<button
									key={r}
									type="button"
									title={`Drive ${r}`}
									className={`${secondaryButtonClass} rounded-full`}
									style={{
										height: 22,
										padding: "0 9px",
										fontSize: 11,
										flexShrink: 0,
									}}
									onClick={() => void load(r)}
								>
									<HardDrive size={11} />
									{r.replace(/[\\/]$/, "")}
								</button>
							))}
						</div>
					)}

					{making && viewing && (
						<NewFolderRow
							onCancel={() => {
								setMaking(false);
								listRef.current?.focus({ preventScroll: true });
							}}
							onCreate={async (folderName) => {
								const made = folderName.trim();
								try {
									await machineFs.create(host.id, joinPath(viewing, made));
								} catch (e) {
									const text = hostErrorText(e, host.name);
									return /exists/i.test(text)
										? `“${made}” is already here.`
										: `Couldn't make the folder: ${text}`;
								}
								setMaking(false);
								await load(viewing, made);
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
								wordBreak: "break-word",
							}}
						>
							{error}
						</div>
					)}

					<div
						ref={listRef}
						role="listbox"
						aria-label={viewing ? `Files in ${viewing}` : "Files"}
						aria-activedescendant={index >= 0 ? `hf-row-${index}` : undefined}
						tabIndex={0}
						className="flex flex-col overflow-y-auto outline-none focus-visible:shadow-[inset_0_0_0_1px_var(--accent)]"
						style={{ height: 260, padding: "4px 0" }}
						onKeyDown={onListKeyDown}
					>
						{viewing === null && !error && (
							<div style={emptyStyle}>Loading…</div>
						)}
						{viewing !== null && shown.length === 0 && (
							<div style={emptyStyle}>
								{entries.length > 0
									? "Only hidden files in here."
									: "This folder is empty."}
							</div>
						)}
						{shown.map((f, i) => {
							const on = i === index;
							const Icon = f.isDir ? Folder : File;
							return (
								// biome-ignore lint/a11y/useKeyWithClickEvents: the listbox handles the keys
								<div
									key={f.path}
									id={`hf-row-${i}`}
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
										highlight(f);
										listRef.current?.focus({ preventScroll: true });
									}}
									onDoubleClick={() => f.isDir && void load(f.path)}
								>
									<Icon
										size={14}
										style={{
											flexShrink: 0,
											color: f.isDir ? "var(--accent)" : "var(--fg-secondary)",
										}}
									/>
									<span className="truncate flex-1">{f.name}</span>
								</div>
							);
						})}
					</div>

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
							data-testid="host-file-target"
							style={{
								gap: 6,
								color: target ? "var(--fg-primary)" : "var(--fg-secondary)",
							}}
						>
							{target ? (
								<>
									<Check
										size={12}
										style={{ color: "var(--accent)", flexShrink: 0 }}
									/>
									<span
										className="truncate"
										title={target}
										style={{ fontFamily: "var(--font-mono)" }}
									>
										{target}
									</span>
								</>
							) : saving ? (
								"Pick a folder and type a file name"
							) : (
								"Click a file to pick it, double-click a folder to open it"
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
									// Out of sight, it is no longer the pick.
									if (
										!e.target.checked &&
										highlighted &&
										isHiddenName(highlighted.name)
									) {
										setHighlighted(null);
									}
								}}
							/>
							Show hidden
						</label>
					</div>
				</div>

				{saving && (
					<div className="flex flex-col" style={{ gap: 5 }}>
						<label
							className="flex items-center"
							style={{ gap: 10, fontSize: 12, color: "var(--fg-secondary)" }}
						>
							File name
							<input
								className="rounded-md flex-1 min-w-0"
								style={inputStyle}
								value={name}
								spellCheck={false}
								autoCapitalize="off"
								autoCorrect="off"
								onChange={(e) => rename(e.target.value)}
								onKeyDown={(e) => {
									if (e.key !== "Enter") return;
									e.preventDefault();
									void choose();
								}}
							/>
						</label>
						{nameError && (
							<span
								role="alert"
								style={{ fontSize: 11.5, color: "var(--error)" }}
							>
								{nameError}
							</span>
						)}
					</div>
				)}

				{askReplace ? (
					<div className="flex items-center justify-end" style={{ gap: 8 }}>
						<span
							role="alert"
							className="flex-1 min-w-0"
							style={{
								fontSize: 12,
								color: "var(--fg-primary)",
								wordBreak: "break-word",
							}}
						>
							A file named “{name.trim()}” already exists.
						</span>
						<button
							type="button"
							className={`${secondaryButtonClass} rounded-md`}
							style={buttonStyle}
							onClick={() => setReplacing(null)}
						>
							Cancel
						</button>
						<button
							type="button"
							className={`${primaryButtonClass} rounded-md`}
							style={{
								...buttonStyle,
								color: "white",
								backgroundColor: "var(--error)",
							}}
							onClick={() => target && onChoose(target)}
						>
							Replace
						</button>
					</div>
				) : (
					<div className="flex items-center justify-end" style={{ gap: 8 }}>
						<button
							type="button"
							className={`${secondaryButtonClass} rounded-md`}
							style={buttonStyle}
							onClick={onCancel}
						>
							Cancel
						</button>
						<button
							type="button"
							className={`${primaryButtonClass} rounded-md disabled:opacity-50`}
							style={{
								...buttonStyle,
								color: "white",
								backgroundColor: "var(--accent)",
							}}
							// A bad name stays clickable: the click says what is wrong.
							disabled={checking || (saving ? !folder : !target)}
							onClick={() => void choose()}
						>
							{saving ? "Save" : "Choose"}
						</button>
					</div>
				)}
			</div>
		</div>,
		document.body,
	);
}

/** `entries` with each link to a folder counted as a folder. */
async function followLinks(
	hostId: string,
	entries: DirEntry[],
): Promise<DirEntry[]> {
	const links = entries.filter((e) => e.isSymlink && !e.isDir);
	if (links.length === 0) return entries;
	const kinds = await machineFs.kinds(
		hostId,
		links.map((e) => e.path),
	);
	const folders = new Set(links.filter((_, i) => kinds[i] === "dir"));
	return entries.map((e) => (folders.has(e) ? { ...e, isDir: true } : e));
}

const barStyle: React.CSSProperties = {
	gap: 6,
	padding: "8px 8px 6px",
	borderBottom: "1px solid var(--border)",
	backgroundColor: "var(--bg-secondary)",
};

const inputStyle: React.CSSProperties = {
	height: 28,
	padding: "0 8px",
	fontSize: 12,
	color: "var(--fg-primary)",
	backgroundColor: "var(--bg-primary)",
	border: "1px solid var(--border)",
	outline: "none",
};

const buttonStyle: React.CSSProperties = {
	fontSize: 12,
	height: 30,
	padding: "0 14px",
	flexShrink: 0,
};

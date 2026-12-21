import type { DirEntry } from "./types";

/**
 * Pure path rules for the **Folder picker** (ADR-0081). It browses this
 * computer or a Host, so a path may be POSIX (`/home/dev`) or Windows
 * (`C:\Users\dev`, `\\server\share\x`); each is kept in its own style.
 */

const DRIVE = /^[A-Za-z]:/;
const UNC = /^\\\\[^\\/]+[\\/][^\\/]+/;

/** Whether `path` is a Windows path: a drive letter or a `\\server\share`. */
export function isWindowsPath(path: string): boolean {
	return DRIVE.test(path) || UNC.test(path);
}

/** The separator `path` uses: `\` for Windows paths unless it only has `/`. */
function separatorOf(path: string): string {
	if (!isWindowsPath(path)) return "/";
	return path.includes("\\") || !path.includes("/") ? "\\" : "/";
}

/** The top of `path`'s tree: `/`, `C:\` or `\\server\share`. */
export function rootOf(path: string): string {
	if (DRIVE.test(path)) return `${path.slice(0, 2)}${separatorOf(path)}`;
	const unc = path.match(UNC);
	if (unc) return unc[0];
	return "/";
}

/** `path` without trailing separators, the root kept whole. */
export function trimPath(path: string): string {
	const root = rootOf(path);
	if (path.length <= root.length) return root;
	const trimmed = isWindowsPath(path)
		? path.replace(/[\\/]+$/, "")
		: path.replace(/\/+$/, "");
	return trimmed.length < root.length ? root : trimmed;
}

/** Whether `path` is the top of its tree (nothing above it). */
export function isRootPath(path: string): boolean {
	return trimPath(path) === rootOf(path);
}

/** The folder above `path`, or `path` itself at the root. */
export function parentPath(path: string): string {
	const trimmed = trimPath(path);
	const root = rootOf(path);
	if (trimmed === root) return root;
	const i = isWindowsPath(path)
		? Math.max(trimmed.lastIndexOf("\\"), trimmed.lastIndexOf("/"))
		: trimmed.lastIndexOf("/");
	return i < root.length ? root : trimmed.slice(0, i);
}

/** `path`'s last part, for a Workspace name; the root names itself. */
export function lastPart(path: string): string {
	if (isRootPath(path)) return rootOf(path);
	const parts = trimPath(path).split(isWindowsPath(path) ? /[\\/]/ : "/");
	return parts[parts.length - 1] || rootOf(path);
}

/** `name` inside the folder `dir`, in `dir`'s own style. */
export function joinPath(dir: string, name: string): string {
	const sep = separatorOf(dir);
	return dir.endsWith(sep) || dir.endsWith("/") ? dir + name : dir + sep + name;
}

/**
 * The form two paths are compared in: no trailing separator, and on Windows
 * (where case does not matter) lower case with `\`. A hint only: Rust's
 * `workspace_folder_check` compares real paths.
 */
export function folderKey(path: string): string {
	const trimmed = trimPath(path);
	return isWindowsPath(path)
		? trimmed.replace(/\//g, "\\").toLowerCase()
		: trimmed;
}

/** The entries a folder picker lists: folders (and links, which may be
 *  folders), hidden ones only when asked. */
export function pickableFolders(
	entries: DirEntry[],
	showHidden: boolean,
): DirEntry[] {
	return entries.filter(
		(e) => (e.isDir || e.isSymlink) && (showHidden || !e.name.startsWith(".")),
	);
}

/** The pick: the highlighted folder, else the one being viewed. */
export function pickedFolder(
	highlighted: string | null,
	viewing: string | null,
): string | null {
	return highlighted ?? viewing;
}

/** Why a New folder name cannot be used, or null when it can. */
export function newFolderNameProblem(name: string): string | null {
	const n = name.trim();
	if (!n) return "Type a name for the folder.";
	if (/[\\/]/.test(n)) return "A folder name can't contain / or \\.";
	if (n === "." || n === "..") return "That name is taken by the system.";
	return null;
}

/** How many **Recent folders** each machine keeps. */
export const RECENT_FOLDERS_MAX = 5;

/** The key of this computer in the Recent folders map; a Host uses its id. */
export const LOCAL_MACHINE = "local";

/**
 * The **Recent folders** after a Workspace was made in `folder` on
 * `machine`: its parent first, no duplicates, at most five per machine.
 */
export function withRecentFolder(
	recent: Record<string, string[]>,
	machine: string,
	folder: string,
): Record<string, string[]> {
	const parent = parentPath(folder);
	const key = folderKey(parent);
	const before = recent[machine] ?? [];
	const list = [parent, ...before.filter((p) => folderKey(p) !== key)].slice(
		0,
		RECENT_FOLDERS_MAX,
	);
	return { ...recent, [machine]: list };
}

/** Folders that already hold a Workspace, by `folderKey`, with its name. */
export function usedFolderNames(
	workspaces: readonly { rootFolder: string; name: string }[],
): Map<string, string> {
	const map = new Map<string, string>();
	for (const w of workspaces) {
		if (w.rootFolder) map.set(folderKey(w.rootFolder), w.name);
	}
	return map;
}

/** Whether `path` starts at a root (`/`, `C:\`, `\\server\share`). */
export function isAbsolutePath(path: string): boolean {
	return path.startsWith("/") || /^[A-Za-z]:[\\/]/.test(path) || UNC.test(path);
}

/** `path` with its `.` and `..` parts worked out, never above its root. */
export function normalizePath(path: string): string {
	const root = rootOf(path);
	const win = isWindowsPath(path);
	const sep = separatorOf(path);
	const rest = path.slice(root.length).split(win ? /[\\/]+/ : /\/+/);
	const parts: string[] = [];
	for (const p of rest) {
		if (!p || p === ".") continue;
		if (p === "..") parts.pop();
		else parts.push(p);
	}
	if (parts.length === 0) return root;
	return root.endsWith(sep) || root.endsWith("/")
		? root + parts.join(sep)
		: root + sep + parts.join(sep);
}

/**
 * A path typed in the picker's path box, made full: `~` is the home folder,
 * anything else not starting at a root is inside the folder being viewed.
 * Null when it cannot be worked out (no folder or home known yet).
 */
export function resolveTypedPath(
	typed: string,
	viewing: string | null,
	home: string | null,
): string | null {
	const t = typed.trim();
	if (!t) return null;
	if (t === "~" || t.startsWith("~/") || t.startsWith("~\\")) {
		return home
			? normalizePath(t === "~" ? home : joinPath(home, t.slice(2)))
			: null;
	}
	// On Windows `\foo` (or `/foo`) starts at the viewed folder's drive.
	if (viewing && isWindowsPath(viewing) && /^[\\/](?![\\/])/.test(t)) {
		return normalizePath(joinPath(rootOf(viewing), t.slice(1)));
	}
	if (isAbsolutePath(t)) return normalizePath(t);
	// `C:foo` (relative to drive C's own current folder) means nothing here.
	if (/^[A-Za-z]:(?![\\/])/.test(t)) return null;
	if (!viewing) return null;
	return normalizePath(joinPath(viewing, t));
}

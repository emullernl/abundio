/**
 * **Outside file** (ADR-0067): a file shown in a Workspace that lies outside
 * its folder. Only a user's **File open drop** opens one.
 */

function trimSep(path: string): string {
	return path.length > 1 ? path.replace(/[\\/]+$/, "") : path;
}

/** `/` separators, and lower case for a Windows path (`C:` and `c:` are one
 *  drive), as `relativeToWorkspace` compares. */
function comparable(path: string): string {
	const posix = trimSep(path.replace(/\\/g, "/"));
	return /^[A-Za-z]:\//.test(posix) ? posix.toLowerCase() : posix;
}

/** Whether `path` lies inside `root` (or is it). Both are absolute. */
export function isInsideFolder(path: string, root: string): boolean {
	if (!root) return false;
	const r = comparable(root);
	const p = comparable(path);
	return p === r || p.startsWith(r === "/" ? "/" : `${r}/`);
}

/** Whether a File pane's `path` is an Outside file of the Workspace at
 *  `root`. A diff key (`diff:` …) or relative path is never one. */
export function isOutsideFile(path: string, root: string): boolean {
	if (!root || !isAbsolutePath(path)) return false;
	return !isInsideFolder(path, root);
}

export function isAbsolutePath(path: string): boolean {
	return path.startsWith("/") || /^[A-Za-z]:[\\/]/.test(path);
}

/** The file's full location for its title bar, the home folder as `~`. */
export function displayLocation(path: string, home: string | null): string {
	if (home && isInsideFolder(path, home)) {
		const h = trimSep(home);
		return path.length <= h.length ? "~" : `~${path.slice(h.length)}`;
	}
	return path;
}

/** The Workspace whose folder holds `path`, the innermost when folders
 *  nest (a worktree inside its repository); `null` when none does. */
export function workspaceHoldingPath(
	path: string,
	workspaces: ReadonlyArray<{ id: string; rootFolder: string }>,
): string | null {
	let best: { id: string; len: number } | null = null;
	for (const w of workspaces) {
		if (!isInsideFolder(path, w.rootFolder)) continue;
		if (!best || w.rootFolder.length > best.len) {
			best = { id: w.id, len: w.rootFolder.length };
		}
	}
	return best?.id ?? null;
}

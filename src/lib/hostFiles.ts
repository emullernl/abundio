import { isNotConnectedError } from "../stores/hostLinkStore";
import { joinPath, lastPart, parentPath } from "./remoteFolders";
import type { DirEntry } from "./types";

/**
 * Pure rules for choosing a file on a **Host** (the **Host file picker**) and
 * for telling the user about it.
 */

/** A Workspace's Host, as the dialogs that offer it need it. */
export interface HostRef {
	id: string;
	name: string;
}

/** What a path is on the Host (`fs_path_kinds`). */
export type PathKind = "file" | "dir" | "missing";

/** Hidden by the Unix rule: the name starts with a dot. */
export function isHiddenName(name: string): boolean {
	return name.startsWith(".");
}

/** The entries the picker lists: everything, hidden ones only when shown. */
export function visibleEntries(
	entries: readonly DirEntry[],
	showHidden: boolean,
): DirEntry[] {
	return entries.filter((e) => showHidden || !isHiddenName(e.name));
}

/** Why a file cannot have this name, or null when it can. */
export function fileNameProblem(name: string): string | null {
	const n = name.trim();
	if (!n) return "Type a name for the file.";
	if (/[\\/]/.test(n)) return "A file name can't contain / or \\.";
	if (n === "." || n === "..") return "That name is taken by the system.";
	return null;
}

/** Where a save goes: `name` in `folder`, or null while either is missing. */
export function savePath(folder: string | null, name: string): string | null {
	return folder && !fileNameProblem(name)
		? joinPath(folder, name.trim())
		: null;
}

/**
 * A path typed when saving that is not there yet, read as a new file: its
 * folder and its name. Only when the last part looks like a file name (it has
 * a dot), so a misspelled folder is an error and not a file.
 */
export function typedNewFile(
	typed: string,
	resolved: string,
): { folder: string; name: string } | null {
	if (/[\\/]$/.test(typed.trim())) return null;
	const name = lastPart(resolved);
	if (!name.includes(".") || fileNameProblem(name)) return null;
	return { folder: parentPath(resolved), name };
}

/** A Host's failure as the user is told: its name, not its id, and without
 *  the error's own prefixes. */
export function hostErrorText(e: unknown, hostName: string): string {
	if (isNotConnectedError(e)) return `Not connected to ${hostName}.`;
	return String(e instanceof Error ? e.message : e)
		.replace(/^Error:\s*/, "")
		.replace(/^(IO|Channel) error:\s*/i, "");
}

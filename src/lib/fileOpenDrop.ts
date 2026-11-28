/**
 * **File open drop** (ADR-0067): pure rules for what an OS file drop does
 * outside a terminal's path-insert area. `useTerminalFileDrop` reads the DOM
 * under the cursor into a `DropProbe`; everything after that is decided here.
 */

export type PaneEdge = "top" | "right" | "bottom" | "left";

/** The edge band of a File pane: the outer quarter of each side. */
export const FILE_PANE_BAND = 0.25;
/** The edge band of a terminal pane: narrower, so most of it still inserts. */
export const TERMINAL_BAND = 0.15;
/** More files than this ask before opening. */
export const CONFIRM_ABOVE = 10;

/**
 * The edge a point falls on, when it is inside the band on that side; the
 * nearest edge wins where two bands overlap (a corner). `relX`/`relY` are the
 * point's position in the pane, 0..1, so a band is a share of that side's
 * length. `null` is the middle.
 */
export function edgeInBand(
	relX: number,
	relY: number,
	band: number,
): PaneEdge | null {
	const distances: Array<[PaneEdge, number]> = [
		["left", relX],
		["right", 1 - relX],
		["top", relY],
		["bottom", 1 - relY],
	];
	let best: [PaneEdge, number] | null = null;
	for (const d of distances) {
		if (d[1] < band && (!best || d[1] < best[1])) best = d;
	}
	return best ? best[0] : null;
}

/** What is under the cursor, as `useTerminalFileDrop` read it. */
export type DropProbe =
	/** The sidebar, status bar, title strip, or no Workspace at all. */
	| { region: "ignore" }
	/** The Fleet Console; `terminalPaneId` is the tile under the cursor. */
	| { region: "fleet"; terminalPaneId: string | null }
	/** The Orchestrator view; `terminalPaneId` is a terminal under the
	 *  cursor (the Peek, or the Orchestrator's own pane). */
	| { region: "orchestrator"; terminalPaneId: string | null }
	/** A Workspace view. `pane` is the pane of a Tab under the cursor; null
	 *  for the tab bar, empty space and the side panels. */
	| {
			region: "workspace";
			workspaceId: string;
			pane: {
				id: string;
				tabId: string;
				kind: "terminal" | "file";
				relX: number;
				relY: number;
			} | null;
	  };

export type DropTarget =
	/** Today's **File drop**: the path is typed into this terminal. */
	| { kind: "insert"; paneId: string }
	/** One file, opened in a new pane on this side of `paneId`. */
	| {
			kind: "beside";
			workspaceId: string;
			tabId: string;
			paneId: string;
			edge: PaneEdge;
	  }
	/** One Tab per file. `fromEdge`: several files dropped on an edge band,
	 *  which open as Tabs rather than chopping the pane into slivers. */
	| { kind: "tabs"; workspaceId: string; fromEdge: boolean }
	/** One Orchestrator tab per file. */
	| { kind: "orchestrator" }
	/** Nothing opens, and the highlight says why. */
	| { kind: "blocked"; message: string };

/** Where the Workspace's files live when they are not on this computer:
 *  the Host's name, or `null` when it is not known. */
export type RemoteHost = { name: string | null } | null;

export function remoteMessage(host: { name: string | null }): string {
	return host.name
		? `Local files can't be opened in a Workspace on ${host.name}`
		: "Local files can't be opened in a Workspace on another computer";
}

/**
 * What a drop of `fileCount` files (folders not counted) does at `probe`. `remote` is the Host the
 * Workspace's files live on, when not this computer: then nothing opens,
 * though a terminal still takes the path. `null` ignores the drop.
 */
export function decideDropTarget(
	probe: DropProbe,
	fileCount: number,
	remote: RemoteHost,
): DropTarget | null {
	// Nothing to open (only folders): a terminal still takes the paths, even
	// on its edge band, since `cd <dropped folder>` is a common gesture.
	if (fileCount === 0) {
		if (probe.region === "workspace") {
			return probe.pane?.kind === "terminal"
				? { kind: "insert", paneId: probe.pane.id }
				: null;
		}
		return probe.region !== "ignore" && probe.terminalPaneId
			? { kind: "insert", paneId: probe.terminalPaneId }
			: null;
	}
	const open = (target: DropTarget): DropTarget =>
		remote ? { kind: "blocked", message: remoteMessage(remote) } : target;

	switch (probe.region) {
		case "ignore":
			return null;
		case "fleet":
			// The grid stays agents only: a tile takes the path, nothing else.
			return probe.terminalPaneId
				? { kind: "insert", paneId: probe.terminalPaneId }
				: null;
		case "orchestrator":
			return probe.terminalPaneId
				? { kind: "insert", paneId: probe.terminalPaneId }
				: open({ kind: "orchestrator" });
		case "workspace": {
			const { pane, workspaceId } = probe;
			if (!pane) return open({ kind: "tabs", workspaceId, fromEdge: false });
			const band = pane.kind === "terminal" ? TERMINAL_BAND : FILE_PANE_BAND;
			const edge = edgeInBand(pane.relX, pane.relY, band);
			if (!edge) {
				return pane.kind === "terminal"
					? { kind: "insert", paneId: pane.id }
					: open({ kind: "tabs", workspaceId, fromEdge: false });
			}
			if (fileCount > 1) {
				return open({ kind: "tabs", workspaceId, fromEdge: true });
			}
			return open({
				kind: "beside",
				workspaceId,
				tabId: pane.tabId,
				paneId: pane.id,
				edge,
			});
		}
	}
}

/** The words the highlight shows for an opening target; none for insert. */
export function targetLabel(target: DropTarget, fileCount: number): string {
	switch (target.kind) {
		case "insert":
			return "";
		case "beside":
			return "Opens beside";
		case "tabs":
			if (target.fromEdge) return `Opens as ${fileCount} Tabs`;
			return fileCount > 1
				? `Opens as ${fileCount} Tabs`
				: "Opens in a new Tab";
		case "orchestrator":
			return fileCount > 1
				? `Opens as ${fileCount} Orchestrator tabs`
				: "Opens as an Orchestrator tab";
		case "blocked":
			return target.message;
	}
}

export interface DropPlan {
	/** The files to open, in drop order, each once. */
	files: string[];
	folders: number;
	missing: number;
	/** More than `CONFIRM_ABOVE` files: ask first. */
	needsConfirm: boolean;
}

/** Sorts the dropped paths by what they are (`kinds`, in the same order). */
export function planDroppedFiles(
	paths: readonly string[],
	kinds: readonly ("file" | "dir" | "missing")[],
): DropPlan {
	const files: string[] = [];
	const seen = new Set<string>();
	let folders = 0;
	let missing = 0;
	paths.forEach((path, i) => {
		const kind = kinds[i] ?? "missing";
		if (kind === "dir") folders++;
		else if (kind === "missing") missing++;
		else if (!seen.has(path)) {
			seen.add(path);
			files.push(path);
		}
	});
	return {
		files,
		folders,
		missing,
		needsConfirm: files.length > CONFIRM_ABOVE,
	};
}

const plural = (n: number, one: string, many: string) =>
	`${n} ${n === 1 ? one : many}`;

/** The short note after a drop that skipped something; `null` when nothing
 *  was skipped. */
export function skippedNote(plan: DropPlan): string | null {
	const parts: string[] = [];
	if (plan.folders > 0) parts.push(plural(plan.folders, "folder", "folders"));
	if (plan.missing > 0)
		parts.push(plural(plan.missing, "missing file", "missing files"));
	if (parts.length === 0) return null;
	const what = parts.join(" and ");
	return plan.folders > 0 && plan.missing === 0
		? `Skipped ${what}: only files open`
		: `Skipped ${what}`;
}

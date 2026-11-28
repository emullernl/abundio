import { create } from "zustand";

// Ephemeral state for OS file drags. `hoverPaneId` is the terminal a **File
// drop** would type into, so FileDropHighlight can light it up. `open` is
// what a **File open drop** would do instead (ADR-0067), drawn once for the
// Window by FileOpenDropOverlay. Separate from `dragPaneStore` (mouse-driven
// pane reordering) — the two drag systems are orthogonal.

/** A rectangle in CSS px, relative to the viewport. */
export interface DropRect {
	left: number;
	top: number;
	width: number;
	height: number;
}

export interface OpenHighlight {
	rect: DropRect;
	label: string;
	/** Nothing opens here (a remote Workspace): drawn as a refusal. */
	blocked: boolean;
}

interface FileDropState {
	hoverPaneId: string | null;
	open: OpenHighlight | null;
	/** A short note after a drop (folders skipped, nothing opened). */
	note: string | null;
	/** Waiting for the user to allow opening this many files. */
	confirm: {
		count: number;
		where: "tabs" | "orchestrator";
		resolve: (ok: boolean) => void;
	} | null;
	setHoverPane: (paneId: string | null) => void;
	setOpen: (open: OpenHighlight | null) => void;
	clear: () => void;
}

function sameRect(a: DropRect, b: DropRect): boolean {
	return (
		a.left === b.left &&
		a.top === b.top &&
		a.width === b.width &&
		a.height === b.height
	);
}

function sameOpen(a: OpenHighlight | null, b: OpenHighlight | null): boolean {
	if (a === b) return true;
	if (!a || !b) return false;
	return (
		a.label === b.label && a.blocked === b.blocked && sameRect(a.rect, b.rect)
	);
}

export const useFileDropStore = create<FileDropState>((set) => ({
	hoverPaneId: null,
	open: null,
	note: null,
	confirm: null,
	setHoverPane: (hoverPaneId) =>
		set((s) => (s.hoverPaneId === hoverPaneId ? s : { hoverPaneId })),
	setOpen: (open) => set((s) => (sameOpen(s.open, open) ? s : { open })),
	clear: () =>
		set((s) =>
			s.hoverPaneId === null && s.open === null
				? s
				: { hoverPaneId: null, open: null },
		),
}));

let noteTimer: ReturnType<typeof setTimeout> | null = null;

/** Shows `text` for a few seconds. */
export function showDropNote(text: string): void {
	if (noteTimer) clearTimeout(noteTimer);
	useFileDropStore.setState({ note: text });
	noteTimer = setTimeout(() => {
		noteTimer = null;
		useFileDropStore.setState({ note: null });
	}, 4000);
}

/** Asks whether to open `count` files at once, as Tabs or as Orchestrator
 *  tabs. */
export function askToOpenMany(
	count: number,
	where: "tabs" | "orchestrator",
): Promise<boolean> {
	return new Promise((resolve) => {
		useFileDropStore.getState().confirm?.resolve(false);
		useFileDropStore.setState({
			confirm: {
				count,
				where,
				resolve: (ok) => {
					useFileDropStore.setState({ confirm: null });
					resolve(ok);
				},
			},
		});
	});
}

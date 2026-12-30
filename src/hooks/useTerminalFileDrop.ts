import { useEffect } from "react";
import { appWebview } from "../lib/appWindow";
import { isDemoMode } from "../lib/demo";
import {
	buildDropText,
	type DropMode,
	isImagePath,
	isMsysBashShell,
} from "../lib/fileDrop";
import {
	type DropRect,
	showDropNote,
	useFileDropStore,
} from "../lib/fileDropStore";
import {
	type DropProbe,
	type DropTarget,
	decideDropTarget,
	type PaneEdge,
	planDroppedFiles,
	type RemoteHost,
	skippedNote,
	targetLabel,
} from "../lib/fileOpenDrop";
import { droppedPathKinds, openDroppedFiles } from "../lib/fileOpenDropActions";
import { focusPaneForInput, orchestratorViewShowing } from "../lib/fleetFocus";
import { handoffTargetForPane } from "../lib/imageHandoff";
import { clipboardImage, pty, shells } from "../lib/ipc";
import { collectPaneIds, parseTabLayout } from "../lib/paneTree";
import { CTRL_V, notePastedImage } from "../lib/pasteTray";
import { isWindows } from "../lib/platform";
import { handoffToTerminal } from "../lib/terminalImageHandoff";
import { getTerminal } from "../lib/terminalManager";
import { isOrchestrator } from "../lib/workspaceKind";
import { useProfileStore } from "../stores/profileStore";
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import { useSettingsStore } from "../stores/settingsStore";
import { useWorkspaceStore } from "../stores/workspaceStore";

// The PTY's "System Default" shell, resolved once in Rust and memoized. Only
// needed on Windows to tell whether the default is Git Bash (→ unix paths).
let _defaultShell: string | null = null;
let _defaultShellInflight: Promise<string> | null = null;
function getDefaultShell(): Promise<string> {
	if (_defaultShell !== null) return Promise.resolve(_defaultShell);
	if (!_defaultShellInflight) {
		_defaultShellInflight = shells
			.default()
			.then((s) => {
				_defaultShell = s;
				return s;
			})
			.catch(() => {
				_defaultShell = "";
				return "";
			});
	}
	return _defaultShellInflight;
}

function rectOf(el: Element): DropRect {
	const r = el.getBoundingClientRect();
	return { left: r.left, top: r.top, width: r.width, height: r.height };
}

/** The half of `rect` a pane opened on `edge` would take. */
function halfRect(rect: DropRect, edge: PaneEdge): DropRect {
	const { left, top, width, height } = rect;
	switch (edge) {
		case "top":
			return { left, top, width, height: height / 2 };
		case "bottom":
			return { left, top: top + height / 2, width, height: height / 2 };
		case "left":
			return { left, top, width: width / 2, height };
		case "right":
			return { left: left + width / 2, top, width: width / 2, height };
	}
}

/** The terminal pane at `el`, if it is one. */
function terminalAt(el: Element): string | null {
	const id = el.closest("[data-pane-id]")?.getAttribute("data-pane-id");
	return id && getTerminal(id) ? id : null;
}

/** The Tab of `workspaceId` whose layout holds `paneId`. */
function tabOfPane(workspaceId: string, paneId: string): string | null {
	const state = useWorkspaceStore.getState();
	const ws = state.workspaces.find((w) => w.id === workspaceId);
	// Called at pointer rate during a drag: only the shown Tab's panes can be
	// under the cursor, so try it before parsing every other layout.
	const shown = state.activeTabByWorkspace[workspaceId];
	const tabs = [...(ws?.tabs ?? [])].sort(
		(a, b) => Number(b.id === shown) - Number(a.id === shown),
	);
	for (const tab of tabs) {
		const layout = parseTabLayout(tab.layoutJson);
		if (layout && collectPaneIds(layout).includes(paneId)) return tab.id;
	}
	return null;
}

interface ProbeResult {
	probe: DropProbe;
	/** The area a new Tab or Orchestrator tab would show in. */
	regionRect: DropRect | null;
	/** The pane under the cursor, in a Workspace view. */
	paneRect: DropRect | null;
	workspaceId: string | null;
}

const IGNORE: ProbeResult = {
	probe: { region: "ignore" },
	regionRect: null,
	paneRect: null,
	workspaceId: null,
};

/** Reads what is under a drop position (physical px; `elementFromPoint`
 *  wants CSS px, so divide out the device ratio). Only the marked regions
 *  take a drop: the Fleet Console, the Orchestrator view, a Workspace view
 *  and the side panels (`data-file-drop-open`). */
function probeAt(physX: number, physY: number): ProbeResult {
	const dpr = window.devicePixelRatio || 1;
	const x = physX / dpr;
	const y = physY / dpr;
	const el = document.elementFromPoint(x, y);
	if (!el) return IGNORE;

	if (el.closest("[data-fleet-console]")) {
		return {
			...IGNORE,
			probe: { region: "fleet", terminalPaneId: terminalAt(el) },
		};
	}

	const wsState = useWorkspaceStore.getState();
	const active = wsState.workspaces.find(
		(w) => w.id === wsState.activeWorkspaceId,
	);
	const orchestratorEl = el.closest(
		"[data-orchestrator-view], [data-workspace-orchestrator]",
	);
	const sidePanel = el.closest("[data-file-drop-open]");
	if (
		orchestratorEl ||
		(sidePanel && isOrchestrator(active) && orchestratorViewShowing())
	) {
		const view = document.querySelector("[data-orchestrator-view]");
		return {
			...IGNORE,
			probe: { region: "orchestrator", terminalPaneId: terminalAt(el) },
			regionRect: rectOf(view ?? orchestratorEl ?? el),
			workspaceId: active?.id ?? null,
		};
	}

	const wsEl =
		el.closest<HTMLElement>('[data-workspace-active="true"]') ??
		(sidePanel
			? document.querySelector<HTMLElement>('[data-workspace-active="true"]')
			: null);
	const workspaceId = wsEl?.getAttribute("data-workspace-id") ?? null;
	if (!wsEl || !workspaceId) return IGNORE;
	const regionRect = rectOf(wsEl);

	const paneEl = sidePanel ? null : el.closest<HTMLElement>("[data-pane-id]");
	const paneId = paneEl?.getAttribute("data-pane-id");
	const tabId = paneId ? tabOfPane(workspaceId, paneId) : null;
	if (!paneEl || !paneId || !tabId || el.closest("[data-tab-strip]")) {
		return {
			probe: { region: "workspace", workspaceId, pane: null },
			regionRect,
			paneRect: null,
			workspaceId,
		};
	}
	const paneRect = rectOf(paneEl);
	if (paneRect.width === 0 || paneRect.height === 0) return IGNORE;
	return {
		probe: {
			region: "workspace",
			workspaceId,
			pane: {
				id: paneId,
				tabId,
				kind: getTerminal(paneId) ? "terminal" : "file",
				relX: (x - paneRect.left) / paneRect.width,
				relY: (y - paneRect.top) / paneRect.height,
			},
		},
		regionRect,
		paneRect,
		workspaceId,
	};
}

/** The Host a Workspace's files live on when not this computer: a remote
 *  Profile's, or a joined Host's (ADR-0065). */
function remoteHostOf(workspaceId: string | null): RemoteHost {
	const remote = useProfileStore.getState().remote;
	if (remote) return { name: remote.hostName ?? null };
	const ws = workspaceId
		? useWorkspaceStore.getState().workspaces.find((w) => w.id === workspaceId)
		: null;
	return ws?.joined ? { name: null } : null;
}

/** What a drop of `count` files at this position does, and where its
 *  highlight goes. */
function targetAt(
	physX: number,
	physY: number,
	count: number,
): { target: DropTarget | null; rect: DropRect | null } {
	const { probe, regionRect, paneRect, workspaceId } = probeAt(physX, physY);
	const target = decideDropTarget(probe, count, remoteHostOf(workspaceId));
	if (!target) return { target, rect: null };
	if (target.kind === "beside" && paneRect) {
		return { target, rect: halfRect(paneRect, target.edge) };
	}
	if (target.kind === "tabs" && target.fromEdge && paneRect) {
		return { target, rect: paneRect };
	}
	return { target, rect: regionRect };
}

/** Shows what a drag over this position would do. */
function highlight(physX: number, physY: number, count: number): void {
	const { target, rect } = targetAt(physX, physY, count);
	const store = useFileDropStore.getState();
	if (target?.kind === "insert") {
		store.setOpen(null);
		store.setHoverPane(target.paneId);
		return;
	}
	store.setHoverPane(null);
	store.setOpen(
		target && rect
			? {
					rect,
					label: targetLabel(target, count),
					blocked: target.kind === "blocked",
				}
			: null,
	);
}

/**
 * Drop OS files into the Window. Registered once per Window in App.tsx.
 * Onto a terminal pane's middle (or a Fleet tile, or the Peek) it is a
 * **File drop**; anywhere else in a Workspace view it is a **File open
 * drop**, which opens the files (ADR-0067, `lib/fileOpenDrop.ts`).
 *
 * Base behaviour: dropping file(s) onto a terminal pane inserts their path(s)
 * (mode-aware: raw for agents, shell-quoted for plain shells), via bracketed
 * paste so nothing executes. Smart image drop: a single image dropped onto an
 * agent-mode pane (with the setting on) is placed on the clipboard as PNG and
 * the agent gets a Ctrl+V, so it ingests the image as if pasted; for an Agent
 * on a remote Host or in a container it is handed over and its saved path
 * typed instead (`terminalImageHandoff.ts`). See
 * `docs/plans/terminal-file-drop.md`.
 */
export function useTerminalFileDrop(): void {
	useEffect(() => {
		// No OS drag-drop events in the web demo.
		if (isDemoMode()) return;

		let unlisten: (() => void) | undefined;
		let disposed = false;
		// Only `enter` carries the paths; `over` needs their count. The count
		// is the paths' until Rust says which are folders, then the files'.
		let dragCount = 0;
		let dragSeq = 0;
		let lastPos: { x: number; y: number } | null = null;

		const webview = appWebview();
		if (!webview) return;
		webview
			.onDragDropEvent((event) => {
				const p = event.payload;
				if (p.type === "enter") {
					const seq = ++dragSeq;
					dragCount = p.paths.length;
					lastPos = p.position;
					highlight(p.position.x, p.position.y, dragCount);
					// Folders never open: count only the files once Rust says
					// which are which, so the target and its words are right.
					void droppedPathKinds(p.paths).then((kinds) => {
						if (seq !== dragSeq || !lastPos) return;
						dragCount = countFiles(kinds);
						highlight(lastPos.x, lastPos.y, dragCount);
					});
				} else if (p.type === "over") {
					lastPos = p.position;
					highlight(p.position.x, p.position.y, dragCount);
				} else if (p.type === "leave") {
					dragSeq++;
					lastPos = null;
					useFileDropStore.getState().clear();
				} else if (p.type === "drop") {
					dragSeq++;
					lastPos = null;
					useFileDropStore.getState().clear();
					void handleDrop(p.paths, p.position.x, p.position.y);
				}
			})
			.then((fn) => {
				if (disposed) fn();
				else unlisten = fn;
			})
			.catch(() => {});

		return () => {
			disposed = true;
			useFileDropStore.getState().clear();
			unlisten?.();
		};
	}, []);
}

/** The dropped paths that would open: files, not folders or missing paths. */
function countFiles(kinds: readonly string[]): number {
	return kinds.filter((k) => k === "file").length;
}

async function handleDrop(
	paths: string[],
	physX: number,
	physY: number,
): Promise<void> {
	if (!paths || paths.length === 0) return;

	// Only files open, so a file and a folder on an edge band still open
	// beside it. A terminal's insert still takes every path.
	const kinds = await droppedPathKinds(paths);
	const { target } = targetAt(physX, physY, countFiles(kinds));
	if (!target) {
		const note = skippedNote(planDroppedFiles(paths, kinds));
		if (note) showDropNote(note);
		return;
	}
	if (target.kind === "blocked") {
		showDropNote(target.message);
		return;
	}
	if (target.kind !== "insert") {
		await openDroppedFiles(target, paths, kinds);
		return;
	}
	await insertDroppedPaths(target.paneId, paths);
}

/** **File drop**: the path(s) typed into a terminal pane, or one image
 *  handed to an Agent (**Smart image drop**). */
async function insertDroppedPaths(
	paneId: string,
	paths: string[],
): Promise<void> {
	const managed = getTerminal(paneId);
	const ptyId = managed?.ptyId;
	if (!managed || !ptyId) return;

	// Focus the target pane so subsequent typing lands where the file did —
	// the Focused tile when it was dropped on a Fleet tile.
	focusPaneForInput(paneId);

	// Gate on `detectionMode` — the same canonical agent/shell signal TerminalSlot
	// and the status indicators read — so this never diverges from the rest of
	// the UI. (agentPtyIds is kept in lockstep with it by setAgentPty/clearAgentPty,
	// but detectionMode is the one source of truth.)
	const isAgent =
		usePtyActivityStore.getState().activities[ptyId]?.detectionMode === "agent";
	const mode: DropMode = isAgent ? "agent" : "shell";

	// Smart image drop: single image onto an agent, setting on → clipboard + Ctrl+V.
	if (
		isAgent &&
		useSettingsStore.getState().smartImageDrop &&
		paths.length === 1 &&
		isImagePath(paths[0])
	) {
		// An Agent on a remote Host or in a container cannot read this
		// computer's clipboard or open its path: hand the image over instead.
		// A failed hand-off shows why and never falls back to the local path.
		const target = handoffTargetForPane(paneId);
		if (target) {
			await handoffToTerminal(
				paneId,
				target,
				{ source: "path", path: paths[0] },
				"drop",
			);
			return;
		}
		try {
			await clipboardImage.setFromPath(paths[0]);
			pty.write(ptyId, CTRL_V);
			void notePastedImage(ptyId);
			return;
		} catch (err) {
			// Decode/clipboard failure → fall through to a path insert so the drop
			// still does something useful. Leave a breadcrumb: a silent fallback is
			// indistinguishable from "the setting is off" for a bug reporter.
			console.warn(
				"[fileDrop] clipboard image trick failed, inserting path instead:",
				err,
			);
		}
	}

	// On Windows, a Git-Bash pane needs Unix-style paths (/c/Users/…); cmd.exe
	// and PowerShell want native C:\… paths. Resolve the pane's shell (the user's
	// setting, or the System Default from Rust) to decide. Non-Windows skips this
	// entirely — no IPC, no behaviour change.
	let msys = false;
	if (isWindows) {
		const shellPath =
			useSettingsStore.getState().shellPath ?? (await getDefaultShell());
		msys = isMsysBashShell(shellPath, isWindows);
	}

	// Base behaviour: bracketed-paste the path(s) — never executed.
	managed.term.paste(buildDropText(paths, mode, msys));
}

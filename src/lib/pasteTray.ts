// The **Paste tray** (docs/plans/paste-tray.md): which pastes add a
// **Pasted image**, and when the tray empties.

import { useImageHandoffStore } from "../stores/imageHandoffStore";
import { usePasteTrayStore } from "../stores/pasteTrayStore";
import {
	type StatusSnapshot,
	subscribeStatusChange,
	usePtyActivityStore,
} from "../stores/ptyActivityStore";
import { useSettingsStore } from "../stores/settingsStore";
import { handoffTargetForPane } from "./imageHandoff";
import { clipboardImage } from "./ipc";
import { handoffToTerminal } from "./terminalImageHandoff";

/** The Agent's paste keystroke (Ctrl+V). Agents that read a clipboard image
 *  (Claude Code, Gemini CLI) do so when they receive it. */
export const CTRL_V = "\x16";

/** Whether a status change empties the tray: the Agent took the prompt
 *  (Working), or the pane left agent mode (the Agent exited). */
export function clearsTray(
	prev: StatusSnapshot,
	next: StatusSnapshot,
): boolean {
	if (next.detectionMode !== "agent") return true;
	return next.state === "active" && prev.state !== "active";
}

export function isAgentPty(ptyId: string): boolean {
	return (
		usePtyActivityStore.getState().activities[ptyId]?.detectionMode === "agent"
	);
}

/** A Ctrl+V reached `ptyId` through typed input (the byte goes to the PTY
 *  untouched): the user's own, or one **Smart image paste** sent. For an
 *  Agent on a remote Host or in a container it starts the image hand-off. */
export function noteTypedCtrlV(ptyId: string): void {
	const paneId = paneOfPty(ptyId);
	const target = paneId ? handoffTargetForPane(paneId) : null;
	if (paneId && target) {
		void handOffTypedCtrlV(paneId, ptyId, target);
		return;
	}
	void notePastedImage(ptyId);
}

/** A Ctrl+V typed into a remote or container Agent (common on Windows and
 *  Linux, where the paste shortcut is Ctrl+Shift+V): the byte has gone to an
 *  Agent that finds no image on its own clipboard, so hand this computer's
 *  image off as the paste shortcut would. Only when the clipboard holds an
 *  image alone, Smart image paste is on and the pane is an Agent's. */
async function handOffTypedCtrlV(
	paneId: string,
	ptyId: string,
	target: NonNullable<ReturnType<typeof handoffTargetForPane>>,
): Promise<void> {
	if (!isAgentPty(ptyId) || !useSettingsStore.getState().smartImageDrop) return;
	try {
		if (!(await clipboardImage.isImagePaste())) return;
	} catch (err) {
		console.warn("[pasteTray] could not read the clipboard:", err);
		return;
	}
	await handoffToTerminal(paneId, target, { source: "clipboard" }, "paste");
}

/** The pane showing `ptyId`, if this Window knows it. */
function paneOfPty(ptyId: string): string | null {
	const map = usePtyActivityStore.getState().panePtyMap;
	for (const [paneId, id] of Object.entries(map)) {
		if (id === ptyId) return paneId;
	}
	return null;
}

/** Whether `ptyId`'s Agent cannot read this computer's clipboard (a remote
 *  Host or a container, `imageHandoff.ts`). */
function isHandoffPty(ptyId: string): boolean {
	const paneId = paneOfPty(ptyId);
	return paneId !== null && handoffTargetForPane(paneId) !== null;
}

/** The clipboard was just pasted into `ptyId`'s Agent: add its image to the
 *  tray, if there is one and the tray is on. Never for an Agent on a remote
 *  Host or in a container: it never sees this computer's clipboard, and its
 *  hand-off adds its own thumbnail. Never throws. */
export async function notePastedImage(ptyId: string): Promise<void> {
	if (!useSettingsStore.getState().pasteTray || !isAgentPty(ptyId)) return;
	if (isHandoffPty(ptyId)) return;
	try {
		const image = await clipboardImage.peek();
		if (image && useSettingsStore.getState().pasteTray && isAgentPty(ptyId)) {
			usePasteTrayStore.getState().add(ptyId, image);
		}
	} catch (err) {
		console.warn("[pasteTray] could not read the clipboard image:", err);
	}
}

/** Empty each tray when its status says so, and free it when its PTY is
 *  gone (pane or Workspace closed, restarted): removing a PTY emits no status
 *  change, and a tray can hold megabytes of images. Started by `App.tsx`, not
 *  at import: this module is imported by `terminalManager`, which loads while
 *  `ptyActivityStore` is still initialising. Returns the unsubscribe. */
export function startPasteTray(): () => void {
	const offStatus = subscribeStatusChange(({ ptyId, prev, next }) => {
		if (clearsTray(prev, next)) usePasteTrayStore.getState().clear(ptyId);
		// A failed image hand-off's message goes when the pane moves on.
		useImageHandoffStore.getState().clearErrorsOfPty(ptyId);
	});
	const offRemoved = usePtyActivityStore.subscribe((s) => {
		const { trays, clear } = usePasteTrayStore.getState();
		for (const ptyId of Object.keys(trays)) {
			if (!s.activities[ptyId]) clear(ptyId);
		}
	});
	return () => {
		offStatus();
		offRemoved();
	};
}

/** Whether the paste shortcut should send the clipboard's image instead of
 *  its text (**Smart image paste**): an agent-mode PTY, the Smart image drop
 *  setting on, and an image with neither text nor copied files (Rust's rule). */
export function shouldSmartPaste(
	agentMode: boolean,
	settingOn: boolean,
	isImagePaste: boolean,
): boolean {
	return agentMode && settingOn && isImagePaste;
}

/** **Smart image paste**: the paste shortcut was pressed in `paneId`, whose
 *  PTY is `ptyId`. If the clipboard holds only an image, send the Agent its
 *  paste keystroke through `send`, a typed-input path: the input bookkeeping
 *  matches a keystroke, and the typed Ctrl+V adds the image to the tray
 *  afterwards, so the paste never waits on thumbnails. An Agent on a remote
 *  Host or in a container gets the image handed off instead, and its path
 *  typed once it is saved there (`terminalImageHandoff.ts`). True when it
 *  sent or started the hand-off. Never throws. */
export async function smartImagePaste(
	paneId: string,
	ptyId: string,
	send: (data: string) => void,
): Promise<boolean> {
	if (!isAgentPty(ptyId) || !useSettingsStore.getState().smartImageDrop) {
		return false;
	}
	let isImagePaste = false;
	try {
		isImagePaste = await clipboardImage.isImagePaste();
	} catch (err) {
		console.warn("[pasteTray] could not read the clipboard:", err);
		return false;
	}
	if (
		!shouldSmartPaste(
			isAgentPty(ptyId),
			useSettingsStore.getState().smartImageDrop,
			isImagePaste,
		)
	) {
		return false;
	}
	const target = handoffTargetForPane(paneId);
	if (target) {
		void handoffToTerminal(paneId, target, { source: "clipboard" }, "paste");
		return true;
	}
	send(CTRL_V);
	return true;
}

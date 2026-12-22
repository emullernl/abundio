/**
 * The terminal side of the **remote and container image hand-off**: a paste
 * or a single dropped image in an agent-mode pane whose Agent cannot reach
 * this computer (`imageHandoff.ts`). The image goes to the Host; once it is
 * saved there, its path is typed at the cursor as a bracketed paste (never
 * submitted) and its thumbnail joins the **Paste tray**. While it travels,
 * the pane shows "Sending image…" (`ImageHandoffCue`); on failure, a plain
 * message, and nothing is typed.
 */
import { useImageHandoffStore } from "../stores/imageHandoffStore";
import { usePasteTrayStore } from "../stores/pasteTrayStore";
import { useSettingsStore } from "../stores/settingsStore";
import { buildDropText, formatDroppedPath } from "./fileDrop";
import type { HandoffTarget } from "./imageHandoff";
import { type HandoffSource, pastedImages } from "./ipc";
import { terminalHandoffMessage } from "./pastedImageErrors";
import { isAgentPty } from "./pasteTray";
import { getTerminal } from "./terminalManager";

/** What a hand-off types: a paste the path alone, a drop the path and a
 *  space (as every drop does). Control characters are stripped. Pure. */
export function handoffText(path: string, gesture: "paste" | "drop"): string {
	return gesture === "drop"
		? buildDropText([path], "agent")
		: formatDroppedPath(path, "agent");
}

/** Hand one image to the Agent in `paneId`. A second gesture while one is
 *  in flight there is ignored. A pane that closed, restarted or left agent
 *  mode meanwhile gets nothing. Never throws. */
export async function handoffToTerminal(
	paneId: string,
	target: HandoffTarget,
	from: HandoffSource,
	gesture: "paste" | "drop",
): Promise<void> {
	const ptyId = getTerminal(paneId)?.ptyId;
	if (!ptyId || !isAgentPty(ptyId)) return;
	const cues = useImageHandoffStore.getState();
	if (!cues.start(paneId, ptyId)) return;
	const stillThere = () => {
		const now = getTerminal(paneId);
		return now && now.ptyId === ptyId && isAgentPty(ptyId) ? now : null;
	};
	try {
		const result = await pastedImages.handoff(
			target.workspaceId,
			target.host,
			from,
		);
		const managed = stillThere();
		if (!managed) return;
		managed.term.paste(handoffText(result.path, gesture));
		if (useSettingsStore.getState().pasteTray) {
			usePasteTrayStore.getState().add(ptyId, result.preview);
		}
	} catch (err) {
		console.warn("[imageHandoff] the image was not sent:", err);
		if (stillThere()) {
			useImageHandoffStore
				.getState()
				.fail(paneId, ptyId, terminalHandoffMessage(err));
			return;
		}
	} finally {
		const cue = useImageHandoffStore.getState().byPane[paneId];
		if (cue?.kind === "sending") useImageHandoffStore.getState().done(paneId);
	}
}

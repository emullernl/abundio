/**
 * The Prompt action side of the **remote and container image hand-off**: an
 * Attachment's Paste from clipboard or Choose file…, for a pane whose Agent cannot reach this
 * computer, sends the image to the Host and attaches the path it was saved
 * at. Its thumbnail joins the **Paste tray** only when the action fires with
 * it (`addHandedOffToTray`), never when it is merely attached or the dialog
 * is cancelled.
 */
import { usePasteTrayStore } from "../stores/pasteTrayStore";
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import { useSettingsStore } from "../stores/settingsStore";
import { handoffTargetForPane } from "./imageHandoff";
import {
	type HandoffSource,
	type ImageHandoff,
	type PastedImage,
	pastedImages,
} from "./ipc";
import { isAgentPty } from "./pasteTray";

/** The hand-off for `paneId`'s attachment field, or `undefined` when its
 *  Agent runs on this computer outside a container (the local route). */
export function promptHandoff(
	paneId: string,
): ((from: HandoffSource) => Promise<ImageHandoff>) | undefined {
	const target = handoffTargetForPane(paneId);
	if (!target) return undefined;
	return (from) => pastedImages.handoff(target.workspaceId, target.host, from);
}

/** The action fired: add the handed-off images it carried to the pane's
 *  tray, when the tray is on and the pane is still an Agent's. */
export function addHandedOffToTray(
	paneId: string,
	handedOff: Record<string, PastedImage>,
): void {
	const previews = Object.values(handedOff);
	if (previews.length === 0 || !useSettingsStore.getState().pasteTray) return;
	const ptyId = usePtyActivityStore.getState().panePtyMap[paneId];
	if (!ptyId || !isAgentPty(ptyId)) return;
	const tray = usePasteTrayStore.getState();
	for (const preview of previews) tray.add(ptyId, preview);
}

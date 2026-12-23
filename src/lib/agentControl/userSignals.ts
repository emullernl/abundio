// Agents speaking to the user about their own pane (ADR-0056): the
// **Attention flag** (`notify`) and the **Progress line** (`progress`), and
// when each ends. Their Host keeps them (ADR-0100); this Window shows them,
// decides about its own desktop notifications, and says what the user saw.

import { useAgentSignalsStore } from "../../stores/agentSignalsStore";
import { useOrchestratorStore } from "../../stores/orchestratorStore";
import {
	subscribeStatusChange,
	usePtyActivityStore,
} from "../../stores/ptyActivityStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { targetPaneId } from "../fleetFocus";
import { agentSignals, type PaneSignals } from "../ipc";
import { isPaneVisible } from "../notificationRouter";
import { onPaneInput } from "../paneInput";
import { findPaneLocation } from "../paneLocation";
import { popUp } from "../popUp";
import { startRestartNews, tellOfRestart } from "../serverRestart";
import {
	addWindowFocusListener,
	getWindowBlurredMs,
	isAppWindowFocused,
	NOTIFICATION_BLUR_THRESHOLD_MS,
} from "../windowFocus";

/** At most one desktop notification per pane in this long. */
export const NOTIFY_POPUP_GAP_MS = 60_000;

/** Whether a `notify` may pop a desktop notification: the pane is out of
 *  sight (as for Waiting), and none came from it in the last minute. Pure. */
export function notifyPopupAllowed(opts: {
	lastPopupAt: number | undefined;
	now: number;
	blurredMs: number | null;
	paneVisible: boolean;
}): boolean {
	if (
		opts.lastPopupAt !== undefined &&
		opts.now - opts.lastPopupAt < NOTIFY_POPUP_GAP_MS
	) {
		return false;
	}
	const away =
		opts.blurredMs !== null && opts.blurredMs >= NOTIFICATION_BLUR_THRESHOLD_MS;
	return away || !opts.paneVisible;
}

const lastPopupAt = new Map<string, number>();

/** Flags this Window (or the page it was before a reload) has shown the
 *  user, by id, so coming back never tells of one twice. */
const SHOWN_KEY = "abundio-shown-flags";
const SHOWN_KEPT = 300;

function shownFlags(): string[] {
	try {
		const list = JSON.parse(sessionStorage.getItem(SHOWN_KEY) ?? "[]");
		return Array.isArray(list) ? list : [];
	} catch {
		return [];
	}
}

function noteShown(ids: string[]): void {
	if (ids.length === 0) return;
	const kept = shownFlags().filter((id) => !ids.includes(id));
	try {
		sessionStorage.setItem(
			SHOWN_KEY,
			JSON.stringify([...kept, ...ids].slice(-SHOWN_KEPT)),
		);
	} catch {
		// Private mode: at worst a flag is told of again.
	}
}

/** What a pane shows changed on its Host. A new flag pops a desktop
 *  notification when the user is elsewhere (at most once a minute per
 *  pane, in each app). Exported for tests. */
export function onSignals(now: PaneSignals): void {
	const before = useAgentSignalsStore.getState().flags[now.paneId]?.id;
	useAgentSignalsStore.getState().take(now);
	const { paneId, flag } = now;
	if (!flag || flag.id === before) return;
	noteShown([flag.id]);
	// Its server's: the restart is told of once, as a whole (ADR-0101).
	if (flag.restart) return;
	const at = Date.now();
	const popup = notifyPopupAllowed({
		lastPopupAt: lastPopupAt.get(paneId),
		now: at,
		blurredMs: getWindowBlurredMs(),
		paneVisible: isPaneVisible(paneId),
	});
	if (popup) {
		lastPopupAt.set(paneId, at);
		sendPanePopup(paneId, `${flag.by}: ${flag.message}`);
	}
}

/** The one notification for the flags raised while no app was connected, or
 *  `null` for none. Pure. */
export function flagSummary(
	flags: readonly { by: string; message: string }[],
): string | null {
	if (flags.length === 0) return null;
	if (flags.length === 1) return `${flags[0].by}: ${flags[0].message}`;
	const names = [...new Set(flags.map((f) => f.by))];
	const shown = names.slice(0, 3).join(", ");
	const more = names.length > 3 ? ` and ${names.length - 3} more` : "";
	return `${flags.length} Agents want your attention: ${shown}${more}`;
}

/** Counts reads of each backend's flags: a newer one wins. */
const reads = new Map<string | null, number>();

/**
 * This Window is on a backend (again): take every flag and Progress line it
 * has for the Profile (`hostId` null: the Window's own backend), and tell of
 * the flags not shown before in one notification.
 */
export async function syncSignals(
	hostId: string | null,
	profileId: string,
): Promise<void> {
	const read = (reads.get(hostId) ?? 0) + 1;
	reads.set(hostId, read);
	let list: PaneSignals[];
	try {
		list = await agentSignals.list(hostId, profileId);
	} catch (e) {
		console.warn("[signals] cannot read what Agents show", e);
		return;
	}
	if (reads.get(hostId) !== read) return;
	const store = useAgentSignalsStore.getState();
	const listed = new Set(list.map((s) => s.paneId));
	const ofThisHost = (paneId: string) => {
		const ws = useWorkspaceStore.getState().findWorkspaceForPane(paneId);
		return !ws || (ws.joined?.hostId ?? null) === hostId;
	};
	for (const paneId of new Set([
		...Object.keys(store.flags),
		...Object.keys(store.progress),
	])) {
		if (!listed.has(paneId) && ofThisHost(paneId)) store.forget(paneId);
	}
	for (const s of list) store.take(s);
	const shown = new Set(shownFlags());
	const fresh = list.flatMap((s) =>
		s.flag && !s.flag.restart && !shown.has(s.flag.id)
			? [{ ...s.flag, paneId: s.paneId }]
			: [],
	);
	noteShown(fresh.map((f) => f.id));
	const text = flagSummary(fresh);
	// One notification for these and for a restart of the Host.
	const show = () => {
		if (!text) return;
		if (fresh.length === 1) sendPanePopup(fresh[0].paneId, text);
		else popUp(text, { type: "pty" });
	};
	tellOfRestart(hostId, text ? { text, show } : null);
}

/** A desktop notification that takes the user to `paneId` when clicked. */
export function sendPanePopup(paneId: string, text: string): void {
	const loc = findPaneLocation(paneId);
	const workspaceName = loc
		? useWorkspaceStore
				.getState()
				.workspaces.find((w) => w.id === loc.workspaceId)?.name
		: undefined;
	popUp(
		workspaceName ? `${workspaceName}: ${text}` : text,
		loc
			? {
					type: "pty",
					paneId,
					workspaceId: loc.workspaceId,
					tabId: loc.tabId,
				}
			: { type: "pty" },
	);
}

function paneOfPty(ptyId: string): string | undefined {
	const map = usePtyActivityStore.getState().panePtyMap;
	for (const [paneId, id] of Object.entries(map))
		if (id === ptyId) return paneId;
	return undefined;
}

/**
 * End flags and Progress lines when they stop meaning anything:
 * - a flag clears when the user engages with its pane: focus moves to it
 *   (with the Window focused), the Window gains focus while it is the target,
 *   or the user types into it; and when a prompt starts the Agent working;
 * - everything about a pane goes when its Agent leaves agent mode.
 * Each is told to the Host, so it goes in every app. Returns the unsubscribe.
 */
export function startSignalClearing(): () => void {
	const store = () => useAgentSignalsStore.getState();
	const clearIfTarget = () => {
		const target = targetPaneId();
		if (target && isAppWindowFocused() && store().flags[target]) {
			store().clearFlag(target);
		}
	};
	const unsubs = [
		useWorkspaceStore.subscribe((s, prev) => {
			if (s.focusedPaneId !== prev.focusedPaneId) clearIfTarget();
		}),
		useWindowUiStore.subscribe((s, prev) => {
			if (
				s.focusedTileId !== prev.focusedTileId ||
				s.fleetConsoleOpen !== prev.fleetConsoleOpen ||
				s.orchestratorViewOpen !== prev.orchestratorViewOpen
			) {
				clearIfTarget();
			}
		}),
		// The Peek taking the keyboard in the Orchestrator view.
		useOrchestratorStore.subscribe((s, prev) => {
			if (
				s.peekFocused !== prev.peekFocused ||
				s.peekPaneId !== prev.peekPaneId
			) {
				clearIfTarget();
			}
		}),
		addWindowFocusListener((focused) => {
			if (focused) clearIfTarget();
		}),
		onPaneInput((paneId) => {
			if (store().flags[paneId]) store().clearFlag(paneId);
		}),
		subscribeStatusChange(({ ptyId, prev, next, attached }) => {
			const paneId = paneOfPty(ptyId);
			if (!paneId) return;
			if (prev.detectionMode === "agent" && next.detectionMode !== "agent") {
				store().clearPane(paneId);
				return;
			}
			// Only learning what it does already, not a new turn.
			if (attached) return;
			// A prompt reached it: it started a new turn.
			if (next.state === "active" && prev.state !== "active") {
				const flag = store().flags[paneId];
				// What its server says of the restart is for the user: the
				// message to go on starts a Turn too.
				if (flag && !flag.restart) store().clearFlag(paneId);
			}
		}),
	];
	return () => {
		for (const u of unsubs) u();
	};
}

/** Follow what Agents show, on every backend, and end it when it stops
 *  meaning anything. Returns the stop. */
export function startSignals(): () => void {
	const unlisten = agentSignals.onChanged(onSignals);
	const stopClearing = startSignalClearing();
	const stopNews = startRestartNews();
	return () => {
		stopNews();
		stopClearing();
		unlisten.then((fn) => fn()).catch(() => {});
	};
}

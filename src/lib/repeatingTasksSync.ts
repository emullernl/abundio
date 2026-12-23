// Keeps this Window's copy of its Profile's **Repeating tasks** up to date,
// and shows what their Host wants the user told (ADR-0103).

import { useJoinedStore } from "../stores/joinedStore";
import { useProfileStore } from "../stores/profileStore";
import {
	OWN_TASKS,
	useRepeatingTasksStore,
} from "../stores/repeatingTasksStore";
import { sendPanePopup } from "./agentControl/userSignals";
import { repeatingApi } from "./ipc";
import { onPaneInput } from "./paneInput";
import { findPaneLocation } from "./paneLocation";
import { popUp } from "./popUp";
import {
	type RepeatingAction,
	type RepeatingNotice,
	type RepeatingTaskInput,
	refusalText,
} from "./repeatingTasks";

/** Counts reads of each backend's tasks: a newer one wins. */
const reads = new Map<string, number>();

function showNotice(n: RepeatingNotice): void {
	if (n.paneId && findPaneLocation(n.paneId)) sendPanePopup(n.paneId, n.text);
	else popUp(n.text, { type: "repeating" });
}

/** Read a backend's tasks (`hostId` null: the Window's own) and show what
 *  it wants the user told; each is told by one app only. */
export async function syncRepeatingTasks(
	hostId: string | null,
	profileId: string,
): Promise<void> {
	const source = hostId ?? OWN_TASKS;
	const read = (reads.get(source) ?? 0) + 1;
	reads.set(source, read);
	const store = useRepeatingTasksStore.getState();
	try {
		const tasks = await repeatingApi.list(hostId, profileId);
		if (reads.get(source) === read) store.take(source, tasks);
	} catch (e) {
		if (reads.get(source) === read) store.fail(source, refusalText(e));
		return;
	}
	const notices = await repeatingApi
		.claimNotices(hostId, profileId)
		.catch(() => []);
	for (const n of notices) showNotice(n);
}

/** Read again the backend with the Host id `fromHost` (none: this
 *  computer's). A remote Window's own backend is a Host too. */
function syncFrom(fromHost: string | null | undefined): void {
	const joined = useJoinedStore
		.getState()
		.entries.find((e) => e.hostId === fromHost);
	if (joined) {
		void syncRepeatingTasks(joined.hostId, joined.remoteProfileId);
		return;
	}
	const { activeProfileId, remote } = useProfileStore.getState();
	if (activeProfileId && (remote?.hostId ?? null) === (fromHost ?? null))
		void syncRepeatingTasks(null, activeProfileId);
}

/** Do something with a task and read its backend's list again. Rejects with
 *  the backend's refusal. */
export async function actOnRepeatingTask(
	hostId: string | null,
	workspaceId: string,
	taskId: string,
	action: RepeatingAction,
): Promise<void> {
	try {
		await repeatingApi.act(workspaceId, taskId, action);
	} finally {
		syncFrom(sourceHost(hostId));
	}
}

/** Make a task, or change the one with `taskId`. */
export async function saveRepeatingTask(
	hostId: string | null,
	workspaceId: string,
	task: RepeatingTaskInput,
	taskId?: string,
): Promise<void> {
	if (taskId) await repeatingApi.update(workspaceId, taskId, task);
	else await repeatingApi.create(workspaceId, task);
	syncFrom(sourceHost(hostId));
}

/** A `null` source is the Window's own backend, which may itself be a Host. */
const sourceHost = (hostId: string | null) =>
	hostId ?? useProfileStore.getState().remote?.hostId ?? null;

/** Follow every backend's tasks. Returns the stop. */
export function startRepeatingTasks(): () => void {
	const unlisten = repeatingApi.onChanged(syncFrom);
	const stopInput = onPaneInput((paneId) =>
		useRepeatingTasksStore.getState().noteNewTurn(paneId),
	);
	// A Host this Profile left takes its tasks with it.
	const stopJoined = useJoinedStore.subscribe((s, prev) => {
		if (s.entries === prev.entries) return;
		for (const e of prev.entries)
			if (!s.entries.some((n) => n.hostId === e.hostId)) {
				reads.set(e.hostId, (reads.get(e.hostId) ?? 0) + 1);
				useRepeatingTasksStore.getState().drop(e.hostId);
			}
	});
	return () => {
		stopInput();
		stopJoined();
		unlisten.then((fn) => fn()).catch(() => {});
	};
}

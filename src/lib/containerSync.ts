/**
 * Keeps `containerStore` in step with the Host (**Container workspaces**,
 * ABIO-16), and does what the Window does about a container:
 *
 * - reads each Workspace's `ContainerInfo` once it is listed;
 * - prepares the container of a Container workspace when it is Opened here
 *   (its panes are refused until it is ready, `containerSpawnBlock`);
 * - starts the refused panes again once their container is ready, or once
 *   the Workspace stops being a Container workspace.
 *
 * Stopping on close is the Host's: the last connected Client to close a
 * Workspace stops its container (`workspace_close`, ADR-0097).
 * Started once per Profile Window (`App.tsx`); returns a stop function.
 */
import { useContainerStore } from "../stores/containerStore";
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { containerSpawnBlock } from "./containerUnavailable";
import { containersApi, profileContainersApi } from "./ipc";
import {
	clearPaneSignals,
	collectLivePanes,
	restartExitedPanes,
	restartWorkspacePtys,
} from "./paneRestart";
import { retryContainerRefusedPanes } from "./terminalManager";
import type { ContainerInfo } from "./types";
import { isOrchestrator } from "./workspaceKind";

/** Shared containers that stopped running while one of their Workspaces is
 *  open here: when they run again, its terminals start again. */
const remade = new Set<string>();

/** Whether a container change stopped a running **Shared container** (the
 *  Workspace's terminals die with it) or started it again. Pure. */
export function sharedContainerTransition(
	prev: ContainerInfo | undefined,
	next: ContainerInfo,
): "stopped" | "running" | null {
	const shared = (next.members?.length ?? 1) > 1;
	if (!shared || !next.enabled) return null;
	if (prev?.phase === "ready" && next.phase !== "ready") return "stopped";
	if (next.phase === "ready" && prev?.phase !== "ready") return "running";
	return null;
}

/** The terminals of `workspaceId` that died with its Shared container, which
 *  is being made again: their exit is no failure (they start again once it
 *  runs), so they show no Error, nor anything their Agents said before. */
export function quietRemadePanes(workspaceId: string): void {
	const statuses = useWorkspaceStore.getState().ptyStatuses;
	for (const p of collectLivePanes(workspaceId)) {
		if (statuses[p.ptyId]?.type === "exited") {
			clearPaneSignals(p.paneId, p.ptyId);
		}
	}
}

/** Whether `id`'s exited terminals are kept quiet: its Shared container is
 *  being made again. Not once that failed: a later exit is then news. */
function quieting(id: string, info: ContainerInfo | undefined): boolean {
	return remade.has(id) && info?.phase !== "failed";
}

/** Test-only: whether `id` waits for its Shared container to run again. */
export function __isRemadeForTests(id: string): boolean {
	return remade.has(id);
}

/** Whether a container change removed the container and its home folder
 *  (Reset container): it had one and now has none. Pure. */
export function homeRemoved(
	prev: ContainerInfo | undefined,
	next: ContainerInfo,
): boolean {
	return !!prev?.enabled && !!prev.container && next.enabled && !next.container;
}

/** Take a `ContainerInfo` and act on it: refused panes start again once
 *  nothing blocks their spawn; a Shared container made again starts its
 *  open members' terminals again here (each Window its own). */
export function takeContainerInfo(info: ContainerInfo): void {
	const prev = useContainerStore.getState().byWorkspace[info.workspaceId];
	useContainerStore.getState().apply(info);
	const id = info.workspaceId;
	const opened = usePtyActivityStore.getState().openedWorkspaceIds.has(id);
	const change = sharedContainerTransition(prev, info);
	if (change === "stopped" && opened) remade.add(id);
	// No longer waiting for it to run again here: closed in this Window,
	// out of a container, or no longer shared (it left the group).
	if (!opened || !info.enabled || (info.members?.length ?? 1) <= 1) {
		remade.delete(id);
	}
	if (quieting(id, info)) quietRemadePanes(id);
	// Its container was removed (a Reset, from any Workspace in it): the
	// Agent sessions were in the home folder that went with it, so a
	// relaunch here must not try to resume them.
	if (homeRemoved(prev, info)) {
		useWorkspaceStore.getState().forgetAgentSessions(id);
	}
	if (containerSpawnBlock(info) === null) {
		void retryContainerRefusedPanes(id);
		if (change === "running" && remade.delete(id) && opened) {
			void restartExitedPanes(id);
		}
	}
}

/** A container change the Window made after its dialog closed failed: say
 *  so where the Workspace shows its container (the Container panel and its
 *  log), since nothing else is left on screen to say it. */
export function reportContainerFailure(workspaceId: string, e: unknown): void {
	const message = e instanceof Error ? e.message : String(e);
	console.warn("[container] change failed", workspaceId, e);
	const store = useContainerStore.getState();
	store.appendLog(workspaceId, `Could not apply the change: ${message}`);
	const info = store.byWorkspace[workspaceId];
	if (info?.enabled) store.apply({ ...info, phase: "failed", message });
}

/** Phases from which opening a Workspace prepares its container. */
const PREPARE_FROM = new Set<ContainerInfo["phase"]>([
	"off",
	"stopped",
	"failed",
	"dockerUnavailable",
	"dockerMissing",
]);

/** Prepare a Container workspace's container, if it is not already
 *  preparing or running. Either way the Host hears that the Workspace is
 *  open: a **Shared container** runs while any of its Workspaces is
 *  (ADR-0084), so a member opened while it runs must count too. */
export async function prepareIfNeeded(workspaceId: string): Promise<void> {
	const info = useContainerStore.getState().byWorkspace[workspaceId];
	if (!info?.enabled) return;
	if (PREPARE_FROM.has(info.phase)) {
		await prepareContainer(workspaceId);
		return;
	}
	try {
		takeContainerInfo(await containersApi.prepare(workspaceId));
	} catch (e) {
		console.warn("[container] cannot mark open", workspaceId, e);
	}
}

/** `container_prepare`, its answer taken; Retry in the Container panel. */
export async function prepareContainer(workspaceId: string): Promise<void> {
	useContainerStore.getState().clearLog(workspaceId);
	try {
		takeContainerInfo(await containersApi.prepare(workspaceId));
	} catch (e) {
		console.warn("[container] cannot prepare", workspaceId, e);
	}
}

/**
 * Workspaces a Profile's **Run all Workspaces in one container** switch
 * moved (ADR-0086): into the **Profile container** (`into`) or out of
 * containers. Each Window restarts the terminals of those open in it,
 * fresh (a session does not cross into or out of a container), and
 * prepares the container of those that moved in.
 */
export async function takeProfileMove(moved: {
	workspaceIds: string[];
	into: boolean;
}): Promise<void> {
	const known = new Set(
		useWorkspaceStore.getState().workspaces.map((w) => w.id),
	);
	for (const id of moved.workspaceIds) {
		if (!known.has(id)) continue;
		try {
			takeContainerInfo(await containersApi.get(id));
		} catch (e) {
			console.warn("[container] cannot read", id, e);
		}
		// Its Agents' sessions stay behind on the other side of the move. A
		// fresh restart forgets them; a Workspace with nothing running, or
		// not Opened here, forgets them now (as `homeRemoved` does): otherwise
		// it would try to resume them when next opened.
		const live =
			usePtyActivityStore.getState().openedWorkspaceIds.has(id) &&
			collectLivePanes(id).length > 0;
		if (live) await restartWorkspacePtys(id, { fresh: true });
		else useWorkspaceStore.getState().forgetAgentSessions(id);
		if (!usePtyActivityStore.getState().openedWorkspaceIds.has(id)) continue;
		if (moved.into) await prepareIfNeeded(id);
	}
}

export function startContainerSync(): () => void {
	const asked = new Set<string>();
	let stopped = false;

	const fetchInfo = async (workspaceId: string): Promise<void> => {
		try {
			const info = await containersApi.get(workspaceId);
			if (stopped || !info) return;
			takeContainerInfo(info);
			if (info.phase === "preparing") {
				const lines = await containersApi.log(workspaceId).catch(() => []);
				if (Array.isArray(lines)) {
					useContainerStore.getState().setLog(workspaceId, lines);
				}
			}
		} catch (e) {
			// A Host without containers (an older server): nothing to show.
			asked.delete(workspaceId);
			console.debug("[container] cannot read", workspaceId, e);
		}
	};

	const syncWorkspaces = () => {
		const { workspaces } = useWorkspaceStore.getState();
		const ids = new Set<string>();
		for (const w of workspaces) {
			if (isOrchestrator(w)) continue;
			ids.add(w.id);
			if (asked.has(w.id)) continue;
			asked.add(w.id);
			void fetchInfo(w.id);
		}
		const store = useContainerStore.getState();
		for (const id of Object.keys(store.byWorkspace)) {
			if (!ids.has(id)) {
				store.forget(id);
				asked.delete(id);
			}
		}
	};

	const onOpened = async (workspaceId: string) => {
		// A new Workspace is marked Opened before it reaches the store's
		// list, so a Workspace not listed yet is still asked about: the Host's
		// answer says whether it runs in a container at all.
		const ws = useWorkspaceStore
			.getState()
			.workspaces.find((w) => w.id === workspaceId);
		if (ws && isOrchestrator(ws)) return;
		if (!useContainerStore.getState().byWorkspace[workspaceId]) {
			asked.add(workspaceId);
			await fetchInfo(workspaceId);
		}
		if (stopped) return;
		await prepareIfNeeded(workspaceId);
	};

	const unlisteners = [
		containersApi.onChanged((info) => takeContainerInfo(info)),
		containersApi.onLog(({ workspaceId, line }) =>
			useContainerStore.getState().appendLog(workspaceId, line),
		),
		containersApi.onPortAsk(({ workspaceId, port }) =>
			useContainerStore.getState().addAsk({ workspaceId, port }),
		),
		containersApi.onPortAnswered(({ workspaceId, port }) =>
			useContainerStore.getState().removeAsk({ workspaceId, port }),
		),
		profileContainersApi.onMoved((moved) => void takeProfileMove(moved)),
	];

	syncWorkspaces();
	const unsubWorkspaces = useWorkspaceStore.subscribe((s, prev) => {
		if (s.workspaces !== prev.workspaces) syncWorkspaces();
		// A terminal can exit after the container said it stopped.
		if (s.ptyStatuses !== prev.ptyStatuses) {
			const infos = useContainerStore.getState().byWorkspace;
			for (const id of remade)
				if (quieting(id, infos[id])) quietRemadePanes(id);
		}
	});

	for (const id of usePtyActivityStore.getState().openedWorkspaceIds) {
		void onOpened(id);
	}
	const unsubOpened = usePtyActivityStore.subscribe((s, prev) => {
		if (s.openedWorkspaceIds === prev.openedWorkspaceIds) return;
		for (const id of s.openedWorkspaceIds) {
			if (!prev.openedWorkspaceIds.has(id)) void onOpened(id);
		}
		// Closed here: nothing of it waits for its container any more.
		for (const id of prev.openedWorkspaceIds) {
			if (!s.openedWorkspaceIds.has(id)) remade.delete(id);
		}
	});

	return () => {
		stopped = true;
		unsubWorkspaces();
		unsubOpened();
		for (const u of unlisteners) {
			u.then((fn) => fn()).catch(() => {});
		}
	};
}

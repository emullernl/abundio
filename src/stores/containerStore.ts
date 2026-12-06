import { create } from "zustand";
import { newForwards } from "../lib/containerInfo";
import { containersApi } from "../lib/ipc";
import type { ContainerInfo, PortForward } from "../lib/types";

/** The most build-log lines kept per Workspace. */
export const CONTAINER_LOG_CAP = 2000;

/** A **Port forward** that just appeared, for the notice. */
export interface ForwardNotice {
	id: number;
	workspaceId: string;
	forward: PortForward;
}

/** A new port the **Port policy** says to ask about (Ask me). */
export interface PortAsk {
	workspaceId: string;
	port: number;
}

/**
 * **Container workspaces** (ABIO-16) as this Window knows them: each
 * Workspace's `ContainerInfo` (from `container_get` and `container-changed`),
 * its build log (`container-log`), the skills copy offer waiting for an
 * answer, and the Port forward notices to show. In memory only; the Host is
 * the authority (`lib/containerSync.ts` feeds this).
 */
interface ContainerState {
	byWorkspace: Record<string, ContainerInfo>;
	logs: Record<string, string[]>;
	notices: ForwardNotice[];
	/** Ports waiting for Forward / Not now / Never, oldest first. */
	asks: PortAsk[];

	/** Take a fresh `ContainerInfo`. A forward it did not have before is
	 *  queued as a notice (not on the first sight of a Workspace, whose
	 *  forwards are old news). */
	apply: (info: ContainerInfo) => void;
	appendLog: (workspaceId: string, line: string) => void;
	setLog: (workspaceId: string, lines: string[]) => void;
	clearLog: (workspaceId: string) => void;
	dismissNotice: (id: number) => void;
	addAsk: (ask: PortAsk) => void;
	/** The port was answered, here or on another Client. */
	removeAsk: (ask: PortAsk) => void;
	forget: (workspaceId: string) => void;
}

let nextNoticeId = 1;

/** Whether two Workspaces run in one container (a **Shared container**,
 *  ADR-0084): its port asks and forwards are shown once, not per member. */
export function sameContainer(
	byWorkspace: Record<string, ContainerInfo>,
	a: string,
	b: string,
): boolean {
	if (a === b) return true;
	const ka = byWorkspace[a]?.groupKey;
	return !!ka && ka === byWorkspace[b]?.groupKey;
}

function capped(lines: string[]): string[] {
	return lines.length > CONTAINER_LOG_CAP
		? lines.slice(lines.length - CONTAINER_LOG_CAP)
		: lines;
}

export const useContainerStore = create<ContainerState>((set, get) => ({
	byWorkspace: {},
	logs: {},
	notices: [],
	asks: [],

	apply: (info) => {
		const prev = get().byWorkspace[info.workspaceId];
		const added = prev ? newForwards(prev.forwards, info.forwards) : [];
		set((s) => ({
			byWorkspace: { ...s.byWorkspace, [info.workspaceId]: info },
			// An ask whose port is no longer waiting for an answer (gone, the
			// container stopped, or answered elsewhere) is dropped.
			asks: s.asks.filter(
				(a) =>
					a.workspaceId !== info.workspaceId ||
					(info.phase === "ready" &&
						info.portPolicy === "ask" &&
						(info.ports ?? []).some(
							(p) => p.port === a.port && p.forwarded === null,
						)),
			),
			notices: added.length
				? [
						...s.notices,
						...added
							.filter(
								(forward) =>
									!s.notices.some(
										(n) =>
											n.forward.containerPort === forward.containerPort &&
											sameContainer(
												{ ...s.byWorkspace, [info.workspaceId]: info },
												n.workspaceId,
												info.workspaceId,
											),
									),
							)
							.map((forward) => ({
								id: nextNoticeId++,
								workspaceId: info.workspaceId,
								forward,
							})),
					]
				: s.notices,
			// A new build starts a new log.
			logs:
				info.phase === "preparing" && prev && prev.phase !== "preparing"
					? { ...s.logs, [info.workspaceId]: [] }
					: s.logs,
		}));
	},

	appendLog: (workspaceId, line) =>
		set((s) => ({
			logs: {
				...s.logs,
				[workspaceId]: capped([...(s.logs[workspaceId] ?? []), line]),
			},
		})),

	setLog: (workspaceId, lines) =>
		set((s) => ({ logs: { ...s.logs, [workspaceId]: capped(lines) } })),

	clearLog: (workspaceId) =>
		set((s) => ({ logs: { ...s.logs, [workspaceId]: [] } })),

	dismissNotice: (id) =>
		set((s) => ({ notices: s.notices.filter((n) => n.id !== id) })),

	addAsk: (ask) =>
		set((s) =>
			s.asks.some(
				(a) =>
					a.port === ask.port &&
					sameContainer(s.byWorkspace, a.workspaceId, ask.workspaceId),
			)
				? s
				: { asks: [...s.asks, ask] },
		),

	removeAsk: (ask) =>
		set((s) => ({
			asks: s.asks.filter(
				(a) =>
					!(
						a.port === ask.port &&
						sameContainer(s.byWorkspace, a.workspaceId, ask.workspaceId)
					),
			),
		})),

	forget: (workspaceId) =>
		set((s) => {
			const byWorkspace = { ...s.byWorkspace };
			const logs = { ...s.logs };
			delete byWorkspace[workspaceId];
			delete logs[workspaceId];
			return {
				byWorkspace,
				logs,
				notices: s.notices.filter((n) => n.workspaceId !== workspaceId),
				asks: s.asks.filter((a) => a.workspaceId !== workspaceId),
			};
		}),
}));

/** One Workspace's container, or `undefined` when it is not known here. */
export function useContainerInfo(
	workspaceId: string | null | undefined,
): ContainerInfo | undefined {
	return useContainerStore((s) =>
		workspaceId ? s.byWorkspace[workspaceId] : undefined,
	);
}

/** Closing a Workspace stops its container (ADR-0071); its PTYs were just
 *  killed. Nothing to do for a Workspace that is not a Container workspace.
 *  Rust stops every container at quit; a closed Window's Workspaces keep
 *  theirs running until then (or until they are opened and closed again). */
export function stopContainerOnClose(workspaceId: string): void {
	const info = useContainerStore.getState().byWorkspace[workspaceId];
	if (!info?.enabled) return;
	containersApi
		.stop(workspaceId)
		.catch((e) => console.warn("[container] cannot stop", workspaceId, e));
}

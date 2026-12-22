import { useMemo } from "react";
import { create } from "zustand";
import { BUILTIN_AGENTS } from "../lib/agents";
import { type HostSettings, resumesSessions } from "../lib/hostSettings";
import { joinedApi, listen } from "../lib/ipc";
import type { CodingAgent } from "../lib/types";
import { useProfileStore } from "./profileStore";
import { useSettingsStore } from "./settingsStore";
import { useWorkspaceStore } from "./workspaceStore";

/**
 * Each Host's Agent list, as its **Host settings** say (ADR-0064, phase
 * 10d-2): a pane recognises, launches, relaunches and names its Agents from
 * the list of its own Workspace's Host. A Workspace of this computer uses the
 * app's own list (`settingsStore.agents`, this computer's Host settings,
 * which Settings edits); a joined Workspace, or any of a remote Window, its
 * Host's, read from it.
 */

/** A Host's Agent list: the built-ins (their definitions are the app's) with
 *  that Host's switches, then its custom Agents. */
export function agentsFromHostSettings(s: HostSettings): CodingAgent[] {
	return [
		...BUILTIN_AGENTS.map((b) => ({ ...b, enabled: !!s.agentSwitches[b.id] })),
		...s.customAgents,
	];
}

interface HostAgentsState {
	/** Host id → its Agent list. */
	byHost: Record<string, CodingAgent[]>;
	/** Host id → its Host settings, as last read. */
	settings: Record<string, HostSettings>;
	/** Hosts whose list in `byHost` is the stand-in (`readHostAgents`), not
	 *  one read from them: the next good read replaces it. */
	fallback: Record<string, true>;
	/** Read a Host's settings (again). `true`: a valid list was read; `false`:
	 *  the read failed or the answer was no Host settings record, and the
	 *  list stays as it was. */
	load: (hostId: string) => Promise<boolean>;
}

const EMPTY: CodingAgent[] = [];
let listening = false;

/** Whether this is a Host settings record (anything else: an older server,
 *  an odd answer). */
function isHostSettings(s: unknown): s is HostSettings {
	const r = s as HostSettings | null;
	return (
		!!r &&
		typeof r === "object" &&
		typeof r.agentSwitches === "object" &&
		r.agentSwitches !== null &&
		Array.isArray(r.customAgents)
	);
}

export const useHostAgentsStore = create<HostAgentsState>((set, get) => ({
	byHost: {},
	settings: {},
	fallback: {},
	load: async (hostId) => {
		if (!listening) {
			listening = true;
			// Some Host's settings changed (the event names none): read each
			// one this Window knows again.
			void listen<HostSettings>("host-settings-changed", () => {
				const known = new Set([
					...Object.keys(get().settings),
					...Object.keys(get().fallback),
				]);
				for (const h of known) void get().load(h);
			}).catch(() => {});
		}
		const s = await joinedApi
			.callOn<HostSettings | null>(hostId, "host_settings_get", {})
			.catch(() => null);
		if (!isHostSettings(s)) return false;
		set((state) => {
			const { [hostId]: _, ...fallback } = state.fallback;
			return {
				settings: { ...state.settings, [hostId]: s },
				byHost: { ...state.byHost, [hostId]: agentsFromHostSettings(s) },
				fallback,
			};
		});
		return true;
	},
}));

/** Waits between tries of `readHostAgents`, growing. */
export const AGENT_LIST_RETRY_MS = [1_000, 3_000];

/** Unreadable answers in a row from a connected Host before the stand-in. */
export const AGENT_LIST_STRIKES = 3;

/**
 * A Host's Agent list, read before that Host's Workspaces are prepared, since
 * their relaunch lines come from it (ABUNDIO-53). "Not read yet" is not
 * "empty": until it is read nothing of that Host's starts.
 *
 * Tries again at growing intervals while `keepTrying()` holds (the Host is
 * connected, and no newer load, Leave or Profile switch took over); once it
 * does not, `null`: the caller stops, and the reconnect path reads again.
 * After `AGENT_LIST_STRIKES` unreadable answers in a row from a Host still
 * connected (damaged settings must not make the Profile unusable), the
 * built-ins, every one switched off, with a warning: a remembered built-in
 * still relaunches, a custom Agent does not. That stand-in is marked
 * `fallback`, so a later good read replaces it.
 */
export async function readHostAgents(
	hostId: string,
	keepTrying: () => boolean,
	retryMs: readonly number[] = AGENT_LIST_RETRY_MS,
	/** While the stand-in is used, whether to keep reading again in the
	 *  background (`rereadStandIn`); by default `keepTrying`. */
	stillShown: () => boolean = keepTrying,
): Promise<CodingAgent[] | null> {
	for (let strike = 1; ; strike++) {
		if (!keepTrying()) return null;
		const ok = await useHostAgentsStore.getState().load(hostId);
		if (ok) return useHostAgentsStore.getState().byHost[hostId] ?? EMPTY;
		if (!keepTrying()) return null;
		if (strike >= AGENT_LIST_STRIKES) {
			console.warn(
				`[agents] cannot read the Agent list of Host ${hostId}; going on with the built-ins, switched off`,
			);
			const standIn = BUILTIN_AGENTS.map((b) => ({ ...b, enabled: false }));
			useHostAgentsStore.setState((state) => ({
				byHost: { ...state.byHost, [hostId]: standIn },
				fallback: { ...state.fallback, [hostId]: true },
			}));
			rereadStandIn(hostId, stillShown);
			return standIn;
		}
		const wait = retryMs[Math.min(strike - 1, retryMs.length - 1)] ?? 0;
		await new Promise((r) => setTimeout(r, wait));
	}
}

/** The Host a Workspace is on, or `null` for this computer. */
export function hostOfWorkspace(
	workspaceId: string | null | undefined,
): string | null {
	const ws = workspaceId
		? useWorkspaceStore.getState().workspaces.find((w) => w.id === workspaceId)
		: undefined;
	return (
		ws?.joined?.hostId ?? useProfileStore.getState().remote?.hostId ?? null
	);
}

/** A Host's Agent list; `null`: this computer's. Empty until read. */
export function agentsForHost(hostId: string | null): CodingAgent[] {
	return hostId
		? (useHostAgentsStore.getState().byHost[hostId] ?? EMPTY)
		: useSettingsStore.getState().agents;
}

/** Whether a Host's relaunched Agents resume their session (**Session
 *  resume**, a Host setting); `null`: this computer's. On until read. */
export function resumeForHost(hostId: string | null): boolean {
	return hostId
		? resumesSessions(useHostAgentsStore.getState().settings[hostId])
		: useSettingsStore.getState().resumeAgentSessions;
}

/** `resumeForHost` for the Host a pane is on. */
export function resumeForPane(paneId: string): boolean {
	const store = useWorkspaceStore.getState();
	return resumeForHost(
		hostOfWorkspace(store.findWorkspaceForPane?.(paneId)?.id),
	);
}

/** `resumeForHost` for the Host a Workspace is on, as a hook. */
export function useResumeForWorkspace(workspaceId: string): boolean {
	const host = useHostOfWorkspace(workspaceId);
	const onHost = useHostAgentsStore((s) =>
		host ? resumesSessions(s.settings[host]) : true,
	);
	const own = useSettingsStore((s) => s.resumeAgentSessions);
	return host ? onHost : own;
}

export function agentsForWorkspace(
	workspaceId: string | null | undefined,
): CodingAgent[] {
	return agentsForHost(hostOfWorkspace(workspaceId));
}

export function agentsForPane(paneId: string): CodingAgent[] {
	const store = useWorkspaceStore.getState();
	return agentsForWorkspace(store.findWorkspaceForPane?.(paneId)?.id);
}

/** `agentsForWorkspace`, as a hook that follows changes. */
export function useAgentsForWorkspace(
	workspaceId: string | null | undefined,
): CodingAgent[] {
	const joinedHost = useWorkspaceStore((s) =>
		workspaceId
			? (s.workspaces.find((w) => w.id === workspaceId)?.joined?.hostId ?? null)
			: null,
	);
	const remoteHost = useProfileStore((s) => s.remote?.hostId ?? null);
	const host = joinedHost ?? remoteHost;
	const hostList = useHostAgentsStore((s) =>
		host ? (s.byHost[host] ?? EMPTY) : EMPTY,
	);
	const own = useSettingsStore((s) => s.agents);
	return host ? hostList : own;
}

/** `useAgentsForWorkspace` for the Workspace a pane is in. */
export function useAgentsForPane(
	paneId: string | null | undefined,
): CodingAgent[] {
	const workspaceId = useWorkspaceStore((s) =>
		paneId ? (s.findWorkspaceForPane(paneId)?.id ?? null) : null,
	);
	return useAgentsForWorkspace(workspaceId);
}

/** Every Agent this Window may meet: this computer's and each Host's, one
 *  per id (names, and "is this a known Agent" checks across Hosts). */
export function allAgents(): CodingAgent[] {
	const seen = new Map<string, CodingAgent>();
	for (const a of useSettingsStore.getState().agents) seen.set(a.id, a);
	for (const list of Object.values(useHostAgentsStore.getState().byHost)) {
		for (const a of list) if (!seen.has(a.id)) seen.set(a.id, a);
	}
	return [...seen.values()];
}

/** `allAgents`, as a hook that follows changes. */
export function useAllAgents(): CodingAgent[] {
	const own = useSettingsStore((s) => s.agents);
	const byHost = useHostAgentsStore((s) => s.byHost);
	// biome-ignore lint/correctness/useExhaustiveDependencies: recomputed when either list changes
	return useMemo(() => allAgents(), [own, byHost]);
}

/** A Host's Agent list as a hook; `null`: this computer's. */
export function useAgentsForHost(hostId: string | null): CodingAgent[] {
	const hostList = useHostAgentsStore((s) =>
		hostId ? (s.byHost[hostId] ?? EMPTY) : EMPTY,
	);
	const own = useSettingsStore((s) => s.agents);
	return hostId ? hostList : own;
}

/** `hostOfWorkspace` as a hook: the Host a Workspace is on, `null` for this
 *  computer. */
export function useHostOfWorkspace(
	workspaceId: string | null | undefined,
): string | null {
	const joinedHost = useWorkspaceStore((s) =>
		workspaceId
			? (s.workspaces.find((w) => w.id === workspaceId)?.joined?.hostId ?? null)
			: null,
	);
	const remoteHost = useProfileStore((s) => s.remote?.hostId ?? null);
	return joinedHost ?? remoteHost;
}

/** How often a Host on the stand-in list is read again. */
export const STAND_IN_REREAD_MS = 30_000;

/** Host → its stand-in re-read timer. */
const rereads = new Map<string, ReturnType<typeof setInterval>>();

/** Stop reading a Host's settings again in the background (Leave, a
 *  Profile switch, another load taking over). */
export function stopStandInReread(hostId: string): void {
	const timer = rereads.get(hostId);
	if (timer !== undefined) clearInterval(timer);
	rereads.delete(hostId);
}

/**
 * A Host on the stand-in (`readHostAgents`) is read again every
 * `STAND_IN_REREAD_MS` while `stillShown()` holds, so its real list (custom
 * Agents, its switches) replaces the stand-in once its settings can be read.
 * Stops on the first good read, or once `stillShown()` no longer holds.
 */
function rereadStandIn(hostId: string, stillShown: () => boolean): void {
	stopStandInReread(hostId);
	const timer = setInterval(() => {
		if (!stillShown() || !useHostAgentsStore.getState().fallback[hostId]) {
			stopStandInReread(hostId);
			return;
		}
		void useHostAgentsStore
			.getState()
			.load(hostId)
			.then((ok) => {
				if (ok && rereads.get(hostId) === timer) stopStandInReread(hostId);
			});
	}, STAND_IN_REREAD_MS);
	rereads.set(hostId, timer);
}

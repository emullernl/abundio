import { create } from "zustand";
import {
	type AgentTurnBucket,
	type AgentTurnRecord,
	type AgentTurnTotals,
	type ModelUsage,
	type TelemetryBucket,
	type TelemetryDimensions,
	type TelemetryWorkspace,
	telemetry,
} from "../lib/ipc";
import { UNKNOWN_WORKSPACE_KEY } from "../lib/telemetryFilter";

/** Statistics overlay data, scoped to one Profile and a `[fromMs, toMs)` window.
 *  All queries are fetched together when the overlay opens, the range or the
 *  **Statistics filter** changes, or the active Profile switches. See ADR-0018. */
export interface TelemetryData {
	/** Date-bucketed series (groupBy "none") — drives the activity chart. */
	timeSeries: AgentTurnBucket[];
	/** Date×agent rows — summed per agent client-side for the agent breakdown.
	 *  Follows only the Workspace filter, so every Agent stays listed. */
	byAgent: AgentTurnBucket[];
	/** Date×workspace rows — summed per workspace for the workspace breakdown.
	 *  Follows only the Agent filter, so every Workspace stays listed. */
	byWorkspace: AgentTurnBucket[];
	/** Tokens per model, largest first. Follows both filters: it is not one. */
	byModel: ModelUsage[];
	/** Overall totals for the summary cards. */
	totals: AgentTurnTotals;
	/** Raw Turns — feed the hour×weekday heatmap (startedAt) and the recent-Turns
	 *  table. For very large ranges this loads every Turn in the window; v1
	 *  accepts that for a personal dataset. */
	turns: AgentTurnRecord[];
	/** What the filter menus list: Agents and Workspaces with Turns in the
	 *  range, ignoring the filter. */
	dimensions: TelemetryDimensions;
}

interface TelemetryState {
	profileId: string | null;
	fromMs: number | null;
	toMs: number | null;
	bucket: TelemetryBucket;
	loading: boolean;
	error: string | null;
	data: TelemetryData | null;

	/** The **Statistics filter**: picked Agent ids and Workspace keys (a
	 *  Workspace id, or `UNKNOWN_WORKSPACE_KEY`). Empty means all. */
	agentIds: string[];
	workspaceIds: string[];
	/** Every Workspace a filter menu has listed since the filter was last
	 *  reset, by key: names a picked Workspace in a range where it has no
	 *  Turns. */
	knownWorkspaces: Record<string, TelemetryWorkspace>;
	/** Whose statistics the filter belongs to (see `load`'s `scope`). */
	filterScope: string | null;

	/** Fetch every query for the given Profile + window + granularity, with
	 *  the current filter. A newer call supersedes an in-flight one (stale
	 *  results are dropped). A `scope` other than the last one's (another
	 *  Profile or Host) first clears the filter. */
	load: (
		profileId: string,
		fromMs: number,
		toMs: number,
		bucket: TelemetryBucket,
		/** A Joined profile's Host; `null`: the Window's own backend. */
		hostId?: string | null,
		/** Whose statistics these are; defaults to the Host and Profile. The
		 *  overlay adds the Window's Active profile, so switching it clears
		 *  the filter even while a Joined profile is shown. */
		scope?: string,
	) => Promise<void>;
	/** Run the last load again, for what was saved since. Nothing before the
	 *  first one, or when the overlay closed. */
	reload: () => void;
	setAgentIds: (ids: string[]) => void;
	setWorkspaceIds: (ids: string[]) => void;
	clearFilters: () => void;
	/** Drop the data and the filter: the overlay closed. */
	clear: () => void;
}

/** Monotonic token so a slow earlier load() can't overwrite a newer one
 *  (e.g. the user switches range twice quickly). */
let loadToken = 0;

/** What the running load asks for, so the same request is not sent twice:
 *  clearing the filter for a new scope makes the overlay ask again. */
let runningRequest: string | null = null;

/** The last menu contents and the Profile, range and Host they are of. They
 *  ignore the filter, so a filter change reuses them. */
let lastDimensions: { key: string; value: TelemetryDimensions } | null = null;

/** The last load's arguments, for `reload`. */
let lastLoad: Parameters<TelemetryState["load"]> | null = null;

const NO_FILTER = {
	agentIds: [] as string[],
	workspaceIds: [] as string[],
	knownWorkspaces: {} as Record<string, TelemetryWorkspace>,
};

export const useTelemetryStore = create<TelemetryState>((set, get) => ({
	profileId: null,
	fromMs: null,
	toMs: null,
	bucket: "day",
	loading: false,
	error: null,
	data: null,
	...NO_FILTER,
	filterScope: null,

	load: async (profileId, fromMs, toMs, bucket, hostId = null, scope) => {
		lastLoad = [profileId, fromMs, toMs, bucket, hostId, scope];
		const nextScope = scope ?? `${hostId ?? ""}|${profileId}`;
		if (get().filterScope !== nextScope) {
			set({ ...NO_FILTER, filterScope: nextScope });
		}
		const { agentIds, workspaceIds } = get();
		const dimensionsKey = JSON.stringify([profileId, fromMs, toMs, hostId]);
		const request = JSON.stringify([
			dimensionsKey,
			bucket,
			nextScope,
			agentIds,
			workspaceIds,
		]);
		if (request === runningRequest) return;
		runningRequest = request;
		const token = ++loadToken;
		set({ profileId, fromMs, toMs, bucket, loading: true, error: null });
		try {
			const [
				timeSeries,
				byAgent,
				byWorkspace,
				byModel,
				totals,
				turns,
				dimensions,
			] = await Promise.all([
				telemetry.buckets(profileId, fromMs, toMs, bucket, "none", hostId, {
					agentIds,
					workspaceIds,
				}),
				// Each breakdown ignores its own filter.
				telemetry.buckets(profileId, fromMs, toMs, bucket, "agent", hostId, {
					workspaceIds,
				}),
				telemetry.buckets(
					profileId,
					fromMs,
					toMs,
					bucket,
					"workspace",
					hostId,
					{ agentIds },
				),
				telemetry.models(profileId, fromMs, toMs, hostId, {
					agentIds,
					workspaceIds,
				}),
				telemetry.totals(profileId, fromMs, toMs, hostId, {
					agentIds,
					workspaceIds,
				}),
				telemetry.listTurns(profileId, fromMs, toMs, hostId, {
					agentIds,
					workspaceIds,
				}),
				lastDimensions?.key === dimensionsKey
					? lastDimensions.value
					: telemetry.dimensions(profileId, fromMs, toMs, hostId),
			]);
			if (token !== loadToken) return; // superseded
			runningRequest = null;
			lastDimensions = { key: dimensionsKey, value: dimensions };
			const knownWorkspaces = { ...get().knownWorkspaces };
			for (const w of dimensions.workspaces) {
				knownWorkspaces[w.id ?? UNKNOWN_WORKSPACE_KEY] = w;
			}
			set({
				data: {
					timeSeries,
					byAgent,
					byWorkspace,
					byModel,
					totals,
					turns,
					dimensions,
				},
				knownWorkspaces,
				loading: false,
			});
		} catch (e) {
			if (token !== loadToken) return;
			runningRequest = null;
			set({ error: String(e), loading: false });
		}
	},

	reload: () => {
		if (!lastLoad) return;
		// Not the request that runs: it may have read before the save.
		runningRequest = null;
		lastDimensions = null;
		void get().load(...lastLoad);
	},

	setAgentIds: (agentIds) => set({ agentIds }),
	setWorkspaceIds: (workspaceIds) => set({ workspaceIds }),
	clearFilters: () => set({ agentIds: [], workspaceIds: [] }),

	clear: () => {
		// Drop a load still running, or it would put its data back.
		loadToken++;
		runningRequest = null;
		lastLoad = null;
		// Reopening reads the menus again: there may be new Turns.
		lastDimensions = null;
		set({
			data: null,
			error: null,
			loading: false,
			...NO_FILTER,
			filterScope: null,
		});
	},
}));

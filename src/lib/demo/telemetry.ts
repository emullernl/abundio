// Demo-mode agent Turn telemetry.
//
// Real telemetry lives in SQLite (populated by agentTurnTracker as agents run);
// demo mode never touches the DB, so we synthesise a deterministic pool of
// Turns for the active demo Profile and aggregate it here the same way the Rust
// `agent_turn_*` queries do. This keeps the Statistics overlay lively in
// `pnpm demo` / `demo:web` without any real agent activity.

import { turnTokens } from "../../components/Statistics/statsCompute";
import type {
	AgentTurnBucket,
	AgentTurnRecord,
	AgentTurnTotals,
	ModelTokens,
	ModelUsage,
	TelemetryDimensions,
	TelemetryFilter,
	TelemetryWorkspace,
} from "../ipc";
import { UNKNOWN_WORKSPACE_KEY } from "../telemetryFilter";
import { ACTIVE_PROFILE_ID, workspaces as demoWorkspaces } from "./fixtures";

// Deterministic PRNG so the demo dataset is stable across reloads (only the
// "now" anchor shifts day-to-day).
function mulberry32(seed: number): () => number {
	let a = seed;
	return () => {
		a |= 0;
		a = (a + 0x6d2b79f5) | 0;
		let t = Math.imul(a ^ (a >>> 15), 1 | a);
		t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
		return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
	};
}

// Claude-heavy weighting so "top agent" reads realistically.
const AGENT_POOL = ["claude", "claude", "claude", "gemini", "copilot"];

/** Per Agent: the model it mostly runs, and one its Subagents run. Gemini CLI's
 *  Turns are not measured, as in the real app. */
const MODELS: Record<string, [string, string]> = {
	claude: ["claude-opus-5-5", "claude-haiku-5-5"],
	copilot: ["gpt-6-luna", "claude-haiku-5-5"],
};

function demoTokens(
	agent: string,
	workingMs: number,
	rnd: () => number,
): ModelTokens[] | null {
	const models = MODELS[agent];
	const [size, side, missed] = [rnd(), rnd(), rnd()];
	if (!models || missed < 0.05) return null;
	const use = (model: string, scale: number): ModelTokens => {
		const output = Math.round((workingMs / 1000) * (25 + size * 30) * scale);
		return {
			model,
			input: Math.round(output * 0.4),
			cacheWrite: Math.round(output * (2 + size * 3)),
			cacheRead: Math.round(output * (30 + size * 40)),
			output,
		};
	};
	const main = use(models[0], 1);
	return side < 0.3 ? [main, use(models[1], side)] : [main];
}

let cache: AgentTurnRecord[] | null = null;

function allTurns(): AgentTurnRecord[] {
	if (cache) return cache;
	const rnd = mulberry32(0xc0ffee);
	const pick = <T>(arr: T[]): T => arr[Math.floor(rnd() * arr.length)];

	const wsPool = demoWorkspaces
		.slice(0, 6)
		.map((w) => ({ id: w.id, name: w.name, path: w.rootFolder }));

	const turns: AgentTurnRecord[] = [];
	const today = new Date();
	today.setHours(0, 0, 0, 0);
	let i = 0;

	for (let d = 49; d >= 0; d--) {
		// ~28% of days have no activity, for streak/heatmap variety.
		if (rnd() < 0.28) continue;
		const sessions = 1 + Math.floor(rnd() * 3);
		for (let s = 0; s < sessions; s++) {
			const ws = pick(wsPool);
			const agent = pick(AGENT_POOL);
			const sessionId = `demo-sess-${d}-${s}`;
			const turnsInSession = 1 + Math.floor(rnd() * 5);
			let hour = 9 + Math.floor(rnd() * 9); // working hours 9–17 start
			let minute = Math.floor(rnd() * 60);

			for (let t = 0; t < turnsInSession && hour <= 22; t++) {
				const started = new Date(today);
				started.setDate(started.getDate() - d);
				started.setHours(hour, minute, Math.floor(rnd() * 60), 0);
				const startedAt = started.getTime();

				const durationMs = Math.round((20 + rnd() * 700) * 1000); // 20s–12m
				const workingMs = Math.round(durationMs * (0.55 + rnd() * 0.37));
				const waitingMs = Math.round((durationMs - workingMs) * rnd() * 0.6);
				const errored = rnd() < 0.06;
				const linesAdded = Math.floor(rnd() * rnd() * 140);
				const linesDeleted = Math.floor(rnd() * rnd() * 45);

				turns.push({
					id: `demo-turn-${i++}`,
					sessionId,
					profileId: ACTIVE_PROFILE_ID,
					workspaceId: ws.id,
					workspacePath: ws.path,
					workspaceName: ws.name,
					agentId: agent,
					ptyId: `demo-pty-${d}-${s}`,
					startedAt,
					endedAt: startedAt + durationMs,
					durationMs,
					workingMs,
					waitingMs,
					endReason: errored
						? "error"
						: t === turnsInSession - 1
							? "session_end"
							: "stop",
					permissionRequestsCount: rnd() < 0.4 ? 1 + Math.floor(rnd() * 2) : 0,
					errorCount: errored ? 1 : 0,
					linesAdded,
					linesDeleted,
					filesChanged: linesAdded > 0 ? 1 + Math.floor(rnd() * 4) : 0,
					gitAddedStart: 0,
					gitDeletedStart: 0,
					gitAddedEnd: linesAdded,
					gitDeletedEnd: linesDeleted,
					createdAt: Math.floor(startedAt / 1000),
				});

				minute += 5 + Math.floor(rnd() * 40);
				hour += Math.floor(minute / 60);
				minute %= 60;
			}
		}
	}
	const tokenRnd = mulberry32(0x70cee5);
	for (const t of turns) {
		t.tokens = demoTokens(t.agentId, t.workingMs ?? 0, tokenRnd);
	}
	cache = turns;
	return turns;
}

function pad2(n: number): string {
	return String(n).padStart(2, "0");
}

/** Local-time bucket key matching the Rust strftime output. */
function bucketKey(ms: number, granularity: string): string {
	const d = new Date(ms);
	const y = d.getFullYear();
	if (granularity === "year") return `${y}`;
	if (granularity === "month") return `${y}-${pad2(d.getMonth() + 1)}`;
	return `${y}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
}

/** Whether a Turn passes a Statistics filter, as Rust's `TurnFilter`. */
function matches(t: AgentTurnRecord, filter: TelemetryFilter): boolean {
	const agents = filter.agentIds ?? [];
	const workspaces = filter.workspaceIds ?? [];
	if (agents.length && !agents.includes(t.agentId)) return false;
	if (
		workspaces.length &&
		!workspaces.includes(t.workspaceId ?? UNKNOWN_WORKSPACE_KEY)
	)
		return false;
	return true;
}

function filtered(
	profileId: string,
	fromMs: number,
	toMs: number,
	filter: TelemetryFilter = {},
): AgentTurnRecord[] {
	return allTurns().filter(
		(t) =>
			t.profileId === profileId &&
			t.startedAt >= fromMs &&
			t.startedAt < toMs &&
			matches(t, filter),
	);
}

function emptyBucket(bucket: string): AgentTurnBucket {
	return {
		bucket,
		agentId: null,
		workspaceId: null,
		workspaceName: null,
		turnCount: 0,
		attributedTurnCount: 0,
		totalDurationMs: 0,
		totalWorkingMs: 0,
		totalWaitingMs: 0,
		totalLinesAdded: 0,
		totalLinesDeleted: 0,
		totalFilesChanged: 0,
		totalPermissionRequests: 0,
		totalErrors: 0,
		tokenTurnCount: 0,
		totalTokensIn: 0,
		totalTokensOut: 0,
		totalTokensCached: 0,
	};
}

export function telemetryBuckets(
	profileId: string,
	fromMs: number,
	toMs: number,
	bucket: string,
	groupBy: string,
	filter: TelemetryFilter = {},
): AgentTurnBucket[] {
	const map = new Map<string, AgentTurnBucket>();
	for (const t of filtered(profileId, fromMs, toMs, filter)) {
		const bk = bucketKey(t.startedAt, bucket);
		const dim =
			groupBy === "agent"
				? t.agentId
				: groupBy === "workspace"
					? (t.workspaceId ?? "")
					: "";
		const key = `${bk}\0${dim}`;
		let b = map.get(key);
		if (!b) {
			b = emptyBucket(bk);
			if (groupBy === "agent") b.agentId = t.agentId;
			if (groupBy === "workspace") {
				b.workspaceId = t.workspaceId;
				b.workspaceName = t.workspaceName;
			}
			map.set(key, b);
		}
		b.turnCount += 1;
		if (t.linesAdded !== null) b.attributedTurnCount += 1;
		b.totalDurationMs += t.durationMs ?? 0;
		b.totalWorkingMs += t.workingMs ?? 0;
		b.totalWaitingMs += t.waitingMs ?? 0;
		b.totalLinesAdded += t.linesAdded ?? 0;
		b.totalLinesDeleted += t.linesDeleted ?? 0;
		b.totalFilesChanged += t.filesChanged ?? 0;
		b.totalPermissionRequests += t.permissionRequestsCount;
		b.totalErrors += t.errorCount;
		const tokens = turnTokens(t);
		if (tokens) {
			b.tokenTurnCount += 1;
			b.totalTokensIn += tokens.in;
			b.totalTokensOut += tokens.out;
			b.totalTokensCached += tokens.cached;
		}
	}
	return [...map.values()].sort((a, b) => a.bucket.localeCompare(b.bucket));
}

export function telemetryTotals(
	profileId: string,
	fromMs: number,
	toMs: number,
	filter: TelemetryFilter = {},
): AgentTurnTotals {
	const rows = filtered(profileId, fromMs, toMs, filter);
	const sessions = new Set<string>();
	const totals: AgentTurnTotals = {
		turnCount: 0,
		attributedTurnCount: 0,
		sessionCount: 0,
		totalDurationMs: 0,
		totalWorkingMs: 0,
		totalWaitingMs: 0,
		totalLinesAdded: 0,
		totalLinesDeleted: 0,
		totalFilesChanged: 0,
		totalPermissionRequests: 0,
		totalErrors: 0,
		longestTurnMs: 0,
		tokenTurnCount: 0,
		totalTokensIn: 0,
		totalTokensOut: 0,
		totalTokensCached: 0,
	};
	for (const t of rows) {
		totals.turnCount += 1;
		if (t.linesAdded !== null) totals.attributedTurnCount += 1;
		if (t.sessionId) sessions.add(t.sessionId);
		totals.totalDurationMs += t.durationMs ?? 0;
		totals.totalWorkingMs += t.workingMs ?? 0;
		totals.totalWaitingMs += t.waitingMs ?? 0;
		totals.totalLinesAdded += t.linesAdded ?? 0;
		totals.totalLinesDeleted += t.linesDeleted ?? 0;
		totals.totalFilesChanged += t.filesChanged ?? 0;
		totals.totalPermissionRequests += t.permissionRequestsCount;
		totals.totalErrors += t.errorCount;
		const tokens = turnTokens(t);
		if (tokens) {
			totals.tokenTurnCount += 1;
			totals.totalTokensIn += tokens.in;
			totals.totalTokensOut += tokens.out;
			totals.totalTokensCached += tokens.cached;
		}
		totals.longestTurnMs = Math.max(totals.longestTurnMs, t.durationMs ?? 0);
	}
	totals.sessionCount = sessions.size;
	return totals;
}

/** As Rust's `agent_turn_models`. */
export function telemetryModels(
	profileId: string,
	fromMs: number,
	toMs: number,
	filter: TelemetryFilter = {},
): ModelUsage[] {
	const map = new Map<string, ModelUsage>();
	for (const t of filtered(profileId, fromMs, toMs, filter)) {
		for (const m of t.tokens ?? []) {
			const sum = map.get(m.model) ?? {
				model: m.model,
				turnCount: 0,
				tokensIn: 0,
				tokensOut: 0,
				tokensCached: 0,
			};
			sum.turnCount += 1;
			sum.tokensIn += m.input + m.cacheWrite;
			sum.tokensOut += m.output;
			sum.tokensCached += m.cacheRead;
			map.set(m.model, sum);
		}
	}
	return [...map.values()].sort(
		(a, b) => b.tokensIn + b.tokensOut - (a.tokensIn + a.tokensOut),
	);
}

export function telemetryListTurns(
	profileId: string,
	fromMs: number,
	toMs: number,
	filter: TelemetryFilter = {},
): AgentTurnRecord[] {
	return filtered(profileId, fromMs, toMs, filter).sort(
		(a, b) => b.startedAt - a.startedAt,
	);
}

/** The Agents and Workspaces with Turns in the window, as Rust's
 *  `agent_turn_dimensions`: a Workspace carries its latest Turn's name. */
export function telemetryDimensions(
	profileId: string,
	fromMs: number,
	toMs: number,
): TelemetryDimensions {
	const agents = new Set<string>();
	const latest = new Map<string, AgentTurnRecord>();
	for (const t of filtered(profileId, fromMs, toMs)) {
		agents.add(t.agentId);
		const key = t.workspaceId ?? UNKNOWN_WORKSPACE_KEY;
		const seen = latest.get(key);
		if (!seen || t.startedAt > seen.startedAt) latest.set(key, t);
	}
	const workspaces: TelemetryWorkspace[] = [...latest.values()]
		.map((t) => ({
			id: t.workspaceId,
			name: t.workspaceName,
			path: t.workspacePath,
		}))
		.sort((a, b) => a.name.localeCompare(b.name));
	return { agents: [...agents].sort(), workspaces };
}

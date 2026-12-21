/**
 * Pure rules for the **Machine load** readout (ADR-0011, its 2026-12-20
 * amendment): which machine the Status bar shows, which machines its popover
 * lists, and what a sample may say.
 *
 * Kept free of React, stores and IPC so it can be unit-tested in isolation.
 */

import type { HostLink } from "../stores/hostLinkStore";
import type { JoinedLink } from "../stores/joinedStore";
import { formatMemoryUsage, formatPercent } from "./metricsFormat";
import type { AppMetrics } from "./types";

/** The sample key for this computer; Hosts are keyed by their host id. */
export const LOCAL_MACHINE = "local";

/** A Host that has sent nothing for this long shows "—", never an old number.
 *  This computer never goes stale (the demo sends its local sample once). */
export const HOST_STALE_MS = 5000;

export type MachineStatus = "Not connected" | "Connecting…" | "Sign in needed";

export interface MachineSample {
	metrics: AppMetrics;
	/** When it was received, ms since the epoch. */
	at: number;
}

/** Check one sample: a Host's is untrusted. Refused unless every number is
 *  finite and the memory total is above zero; CPU is clamped to 0–100 and used
 *  memory to 0–total. */
export function sanitizeSample(raw: unknown): AppMetrics | null {
	if (!raw || typeof raw !== "object") return null;
	const r = raw as Record<string, unknown>;
	const cpu = r.cpuPercent;
	const used = r.memoryUsedBytes;
	const total = r.memoryTotalBytes;
	if (
		typeof cpu !== "number" ||
		typeof used !== "number" ||
		typeof total !== "number"
	)
		return null;
	if (
		!Number.isFinite(cpu) ||
		!Number.isFinite(used) ||
		!Number.isFinite(total)
	)
		return null;
	if (total <= 0) return null;
	return {
		cpuPercent: Math.min(Math.max(cpu, 0), 100),
		memoryUsedBytes: Math.min(Math.max(used, 0), total),
		memoryTotalBytes: total,
	};
}

/** The machine a pushed `app-metrics` payload belongs to: a Host's says
 *  `fromHost`; without it, it is this computer. */
export function parseMetricsEvent(
	payload: unknown,
): { machine: string; metrics: AppMetrics } | null {
	if (!payload || typeof payload !== "object") return null;
	const metrics = sanitizeSample(payload);
	if (!metrics) return null;
	const fromHost = (payload as Record<string, unknown>).fromHost;
	if (fromHost !== undefined) {
		if (typeof fromHost !== "string" || fromHost.length === 0) return null;
		return { machine: fromHost, metrics };
	}
	return { machine: LOCAL_MACHINE, metrics };
}

export interface MachineLoadLine {
	id: string;
	name: string;
	/** A Host, not this computer: the bar marks it with a cloud icon, and its
	 *  sample goes stale after `HOST_STALE_MS`. */
	host: boolean;
	metrics: AppMetrics | null;
	/** Why there are no numbers, when the link says so. */
	status: MachineStatus | null;
}

export interface MachineLoadView {
	/** The machine the bar shows: the Window's Profile's own. */
	bar: MachineLoadLine;
	/** One line per machine in the popover, the bar's own first. */
	lines: MachineLoadLine[];
}

export interface ChooseMachineLoadInput {
	/** False until the Profiles are loaded; the bar shows "—" then, so a
	 *  remote Window never flashes this computer's numbers. */
	profilesLoaded: boolean;
	/** Set when this Window shows a Remote profile. */
	remote: { hostId: string; hostName: string } | null;
	/** Joined profiles in section order. */
	joinedEntries: readonly { hostId: string; hostName: string }[];
	joinedLinks: Record<string, JoinedLink>;
	/** The link of a Remote Window to its Host. */
	hostLink: HostLink;
	samples: Record<string, MachineSample>;
	now: number;
}

/** A Remote profile's Host link: live while `online` or `back`. */
export function remoteHostStatus(link: HostLink): MachineStatus | null {
	if (link.state === "online" || link.state === "back") return null;
	if (link.signIn) return "Sign in needed";
	if (link.retryAt !== null) return "Connecting…";
	return "Not connected";
}

/** A Joined profile's link: `online` is live; `connecting`, or no link yet,
 *  is Connecting. */
export function joinedHostStatus(
	link: JoinedLink | undefined,
): MachineStatus | null {
	if (!link || link.state === "connecting") return "Connecting…";
	if (link.state === "online") return null;
	return link.signIn ? "Sign in needed" : "Not connected";
}

function liveSample(
	samples: Record<string, MachineSample>,
	id: string,
	host: boolean,
	now: number,
): AppMetrics | null {
	const sample = samples[id];
	if (!sample) return null;
	if (host && now - sample.at >= HOST_STALE_MS) return null;
	return sample.metrics;
}

/** Choose the bar's machine and the popover's lines. The Window's own machine
 *  comes first; a Remote Window lists this computer next, a local one lists
 *  each Joined profile's Host after (once per Host). */
export function chooseMachineLoad(
	input: ChooseMachineLoadInput,
): MachineLoadView {
	const {
		profilesLoaded,
		remote,
		joinedEntries,
		joinedLinks,
		hostLink,
		samples,
		now,
	} = input;
	const local: MachineLoadLine = {
		id: LOCAL_MACHINE,
		name: "This computer",
		host: false,
		// This computer never goes stale.
		metrics: profilesLoaded
			? liveSample(samples, LOCAL_MACHINE, false, now)
			: null,
		status: null,
	};

	if (remote) {
		const status = remoteHostStatus(hostLink);
		const hostLine: MachineLoadLine = {
			id: remote.hostId,
			name: remote.hostName,
			host: true,
			metrics:
				profilesLoaded && status === null
					? liveSample(samples, remote.hostId, true, now)
					: null,
			status,
		};
		return { bar: hostLine, lines: [hostLine, local] };
	}

	const lines: MachineLoadLine[] = [local];
	const seen = new Set<string>([LOCAL_MACHINE]);
	for (const entry of joinedEntries) {
		if (seen.has(entry.hostId)) continue;
		seen.add(entry.hostId);
		const status = joinedHostStatus(joinedLinks[entry.hostId]);
		lines.push({
			id: entry.hostId,
			name: entry.hostName,
			host: true,
			metrics:
				profilesLoaded && status === null
					? liveSample(samples, entry.hostId, true, now)
					: null,
			status,
		});
	}
	return { bar: lines[0], lines };
}

/** The readout's accessible label: its machine and its numbers (or "—"). */
export function describeMachineLoad(
	line: Pick<MachineLoadLine, "name" | "metrics" | "status">,
): string {
	if (!line.metrics) {
		const why = line.status ? `, ${line.status}` : "";
		return `${line.name}: CPU —, memory —${why}`;
	}
	const { cpuPercent, memoryUsedBytes, memoryTotalBytes } = line.metrics;
	return `${line.name}: CPU ${formatPercent(cpuPercent)}, memory ${formatMemoryUsage(memoryUsedBytes, memoryTotalBytes)}`;
}

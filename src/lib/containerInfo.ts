/**
 * Pure **Container workspace** (ABIO-16) rules for the UI: how a container's
 * state reads, its mark, its tooltip, new Port forwards, and the Docker
 * context choices.
 */
import type {
	ContainerInfo,
	ContainerPhase,
	DockerContext,
	PortForward,
} from "./types";

/** The state in a few words. */
export function phaseLabel(phase: ContainerPhase): string {
	switch (phase) {
		case "off":
			return "Not made yet";
		case "stopped":
			return "Stopped";
		case "preparing":
			return "Preparing";
		case "ready":
			return "Running";
		case "failed":
			return "Could not start";
		case "dockerUnavailable":
			return "Docker isn't running";
		case "dockerMissing":
			return "Docker isn't installed";
	}
}

export function sourceLabel(source: ContainerInfo["source"]): string | null {
	if (source === "project") return "Project's dev container";
	if (source === "default") return "Default image";
	return null;
}

/** `localhost:5173 → 5173` */
export function forwardLabel(f: PortForward): string {
	return `localhost:${f.localPort} → ${f.containerPort}`;
}

/** Docker itself cannot be used: missing, or not running. */
export function dockerProblem(phase: ContainerPhase): boolean {
	return phase === "dockerUnavailable" || phase === "dockerMissing";
}

/** The container icon's look: absent for a Workspace that is not a
 *  Container workspace. */
export type ContainerMarkTone = "muted" | "busy" | "warning";

export function containerMarkTone(
	info: ContainerInfo | undefined,
): ContainerMarkTone | null {
	if (!info?.enabled) return null;
	if (info.phase === "preparing") return "busy";
	if (dockerProblem(info.phase) || info.phase === "failed") return "warning";
	return "muted";
}

/** The icon's tooltip: name, state, the Workspaces it is shared with
 *  (`others`), forwards, one per line. */
export function containerTooltip(
	info: ContainerInfo,
	others: string[] = [],
): string {
	const lines = [
		`Container${info.container ? `: ${info.container}` : ""}`,
		phaseLabel(info.phase),
	];
	if (others.length > 0) lines.push(`Shared with ${others.join(", ")}`);
	if (info.phase !== "ready" && info.message) lines.push(info.message);
	for (const f of info.forwards) lines.push(forwardLabel(f));
	return lines.join("\n");
}

/** The forwards in `next` that `prev` did not have. */
export function newForwards(
	prev: PortForward[] | undefined,
	next: PortForward[],
): PortForward[] {
	const had = new Set(
		(prev ?? []).map((f) => `${f.containerPort}:${f.localPort}`),
	);
	return next.filter((f) => !had.has(`${f.containerPort}:${f.localPort}`));
}

/** Whether the Workspace's panes give way to the Container panel. */
export function containerPanelShown(info: ContainerInfo | undefined): boolean {
	return !!info?.enabled && (info.phase !== "ready" || !!info.needsRestart);
}

export interface ContextOption {
	/** `""`: the current context. */
	value: string;
	label: string;
	disabled?: boolean;
	hint?: string;
}

/** `REMOTE_CONTEXT_HINT`: why a context on another machine cannot be picked. */
export const REMOTE_CONTEXT_HINT = "Remote engines can't mount your folders";

/** The Docker context picker's choices: the current context first, then
 *  every context, a remote one shown but not selectable. */
export function dockerContextOptions(
	contexts: DockerContext[],
): ContextOption[] {
	const current = contexts.find((c) => c.current);
	const out: ContextOption[] = [
		{
			value: "",
			label: current ? `Current context (${current.name})` : "Current context",
			...(current && !current.local
				? { disabled: true, hint: REMOTE_CONTEXT_HINT }
				: {}),
		},
	];
	for (const c of contexts) {
		out.push({
			value: c.name,
			label: c.name,
			...(c.local ? {} : { disabled: true, hint: REMOTE_CONTEXT_HINT }),
		});
	}
	return out;
}

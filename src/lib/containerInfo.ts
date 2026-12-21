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
		`${info.profileContainer ? "Profile container" : "Container"}${info.container ? `: ${info.container}` : ""}`,
		phaseLabel(info.phase),
	];
	if (others.length > 0) lines.push(`Shared with ${others.join(", ")}`);
	const elsewhere = contextElsewhere(info);
	if (elsewhere) lines.push(`On the Docker context ${elsewhere}`);
	if (info.phase !== "ready" && info.message) lines.push(info.message);
	for (const f of info.forwards) lines.push(forwardLabel(f));
	return lines.join("\n");
}

/** The **Container's context** when it is not the one new containers are
 *  made on (ADR-0085); `null` otherwise, or when either is unknown. */
export function contextElsewhere(
	info: ContainerInfo | undefined,
): string | null {
	const own = info?.dockerContext;
	const inUse = info?.contextInUse;
	return own && inUse && own !== inUse ? own : null;
}

/** Settings ▸ Containers' note under the Docker context picker: which
 *  containers stay on another context than the one new containers are
 *  made on (ADR-0085). `null`: none do, or the one in use is unknown. */
export function contextNote(
	inUse: string | null,
	containers: { workspace: string; context: string }[],
): string | null {
	if (!inUse) return null;
	const byContext = new Map<string, string[]>();
	for (const c of containers) {
		if (c.context === inUse) continue;
		byContext.set(c.context, [
			...(byContext.get(c.context) ?? []),
			c.workspace,
		]);
	}
	if (byContext.size === 0) return null;
	const stay = [...byContext].map(([ctx, names]) => {
		const n = names.length === 1 ? "1 stays" : `${names.length} stay`;
		return `${n} on ${ctx}: ${names.join(", ")}`;
	});
	return `New containers are made on ${inUse}. ${stay.join(". ")}. Reset a workspace's container to move it.`;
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
	/** `""`: the **Automatic context**. */
	value: string;
	label: string;
	disabled?: boolean;
	hint?: string;
}

/** `REMOTE_CONTEXT_HINT`: why a context on another machine cannot be picked. */
export const REMOTE_CONTEXT_HINT = "Remote engines can't mount your folders";

/** The Docker context picker's choices: Automatic first (a local context,
 *  kept once picked, whatever `docker`'s current one becomes), then every
 *  context, a remote one shown but not selectable. */
export function dockerContextOptions(
	contexts: DockerContext[],
): ContextOption[] {
	const auto = contexts.find((c) => c.automatic);
	const out: ContextOption[] = [
		{
			value: "",
			label: auto ? `Automatic (${auto.name})` : "Automatic",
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

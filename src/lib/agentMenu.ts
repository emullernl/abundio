// The **Agent menu**: what right-clicking an **Agent row** offers. Pure; the
// row maps each id to its action.

import type { RestartAgentResult } from "./paneRestart";

export type AgentMenuId =
	| "switch-to"
	| "open-in-fleet"
	| "open-orchestrator"
	| "rename"
	| "copy-handle"
	| "clear-flag"
	| "forget-subagents"
	| "restart"
	| "close";

export type AgentMenuEntry =
	| { id: AgentMenuId; label: string; disabled?: boolean }
	| { separator: true };

/** What a pane of the Orchestrator workspace runs. */
export type OrchestratorRole = "self" | "helper";

/** Drops a Subagent count a lost stop left stuck; also in the pane menu. */
export const FORGET_SUBAGENTS_LABEL = "Forget Running Subagents";

/** The menu's entries. Items that do not apply are left out, not greyed. */
export function agentMenuEntries(opts: {
	handle: string | undefined;
	flagged: boolean;
	/** The Agent has tracked Subagents. */
	subagents: boolean;
	/** Why closing its pane is off (its backend is not connected,
	 *  ADR-0097), or null/undefined when it works. */
	closeOff?: string | null;
	/** The **Orchestrator** itself, or a helper in its Workspace: neither is
	 *  in the Fleet Console, and the Orchestrator keeps its name. */
	orchestrator?: OrchestratorRole;
}): AgentMenuEntry[] {
	const entries: AgentMenuEntry[] = [
		{ id: "switch-to", label: "Switch To" },
		opts.orchestrator
			? { id: "open-orchestrator", label: "Open Orchestrator View" }
			: { id: "open-in-fleet", label: "Open in Fleet Console" },
		{ separator: true },
	];
	if (opts.orchestrator !== "self") {
		entries.push({
			id: "rename",
			label: opts.handle ? "Rename Agent…" : "Name Agent…",
		});
	}
	if (opts.handle) entries.push({ id: "copy-handle", label: "Copy Handle" });
	if (opts.flagged) {
		entries.push({ id: "clear-flag", label: "Clear Attention Flag" });
	}
	if (opts.subagents) {
		entries.push({ id: "forget-subagents", label: FORGET_SUBAGENTS_LABEL });
	}
	entries.push(
		{ separator: true },
		{ id: "restart", label: "Restart Agent…" },
		opts.closeOff
			? { id: "close", label: `Close Pane (${opts.closeOff})`, disabled: true }
			: { id: "close", label: "Close Pane" },
	);
	return entries;
}

/** What to tell the user when a confirmed Restart agent did not happen. */
export function restartProblemText(
	result: RestartAgentResult,
	label: string,
): string | null {
	if (result === "no-pty") {
		return `${label} has no running terminal to restart. Open its Tab and try again.`;
	}
	if (result === "failed") return `${label} could not be restarted.`;
	return null;
}

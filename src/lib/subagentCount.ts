// The **Subagent count**: the small number beside a status icon that says how
// many Subagents the Agent is running (ADR-0022). Pure text helpers.

/** What the number reads: one digit, or `9+`, so it never outgrows the gap
 *  beside the icon. The tooltip has the exact count. */
export function subagentCountLabel(count: number): string {
	return count > 9 ? "9+" : String(count);
}

/** "1 subagent running", "3 subagents running"; "" with none. */
export function subagentsRunning(count: number): string {
	if (count <= 0) return "";
	return `${count} ${count === 1 ? "subagent" : "subagents"} running`;
}

/** The tooltip's line, or "" with no Subagents: "Working · 2 subagents
 *  running", or "Waiting on 2 subagents" once the Agent itself is done. */
export function subagentTooltip(
	statusLabel: string,
	{ count, held }: { count: number; held: boolean },
): string {
	if (count <= 0) return "";
	if (!held) return `${statusLabel} · ${subagentsRunning(count)}`;
	return `Waiting on ${count} ${count === 1 ? "subagent" : "subagents"}`;
}

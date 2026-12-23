import type { RunState } from "../../lib/repeatingTasks";

export const RUN_COLOR: Record<RunState, string> = {
	running: "var(--accent)",
	good: "var(--success, #3fb950)",
	failed: "var(--error)",
	stopped: "var(--fg-secondary)",
	interrupted: "var(--warning, #d99a2b)",
	skipped: "var(--fg-secondary)",
};

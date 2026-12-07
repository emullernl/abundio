/**
 * **Profile containers** (ADR-0086), the pure texts of Settings ▸
 * Containers: a Profile's state line, and what its switch-on confirmation
 * lists.
 */
import { phaseLabel } from "./containerInfo";
import type {
	ProfileContainerState,
	ProfilePlan,
	ProfilePlanWorkspace,
} from "./types";

/** "3 workspaces · Running · colima", or what an empty one waits for. */
export function profileStateLine(s: ProfileContainerState): string {
	if (!s.enabled) return "Off";
	if (s.members.length === 0) {
		return "On · waits for its first workspace";
	}
	const count =
		s.members.length === 1 ? "1 workspace" : `${s.members.length} workspaces`;
	return [count, s.phase ? phaseLabel(s.phase) : null, s.dockerContext]
		.filter(Boolean)
		.join(" · ");
}

/** One moving Workspace's line: "api: 2 terminals restart (Claude 1);
 *  its old container and home folder are deleted". */
export function moveLine(w: ProfilePlanWorkspace): string {
	const parts: string[] = [];
	if (w.terminals > 0) {
		const t = w.terminals === 1 ? "1 terminal" : `${w.terminals} terminals`;
		parts.push(
			w.agents.length
				? `${t} restart (${w.agents.join(", ")})`
				: `${t} restart`,
		);
	}
	if (w.oldContainer) {
		parts.push("its old container and home folder are deleted");
	}
	return parts.length ? `${w.name}: ${parts.join("; ")}` : w.name;
}

/** A left-out Workspace's line: "docs: its folder is missing". */
export function leftOutLine(w: ProfilePlanWorkspace): string {
	return w.reason ? `${w.name}: ${w.reason}` : w.name;
}

/** The confirmation's message for switching on. */
export function enableMessage(plan: ProfilePlan): string {
	const n = plan.moves.length;
	const moves =
		n === 0
			? "No workspace moves now: every workspace already runs in a container."
			: `${n === 1 ? "1 workspace moves" : `${n} workspaces move`} into one Profile container. Their terminals restart there and their agents start fresh; sign in once inside it.`;
	return `${moves} Workspaces that have their own container, or share one, stay as they are. New workspaces go into the Profile container by default.`;
}

/** After switching on: the Workspaces that were meant to move but could not,
 *  as one line, or `null` when every planned move happened. */
export function enableFailureText(
	planned: ProfilePlan,
	done: ProfilePlan | null | undefined,
): string | null {
	const expected = new Set(planned.leftOut.map((w) => w.workspaceId));
	const failed = (done?.leftOut ?? []).filter(
		(w) => !expected.has(w.workspaceId),
	);
	return failed.length
		? `Some workspaces could not move and stay on the host: ${failed.map(leftOutLine).join("; ")}`
		: null;
}

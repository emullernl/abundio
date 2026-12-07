/**
 * **Shared containers** (ADR-0084), the Window's pure rules: which
 * Workspaces a **Run in** picker offers, the colour that marks one
 * container's Workspaces in the sidebar, and what a join, leave or Restart
 * container restarts.
 */
import type { ContainerInfo } from "./types";

/** A Workspace as these rules need it. */
export interface WorkspaceRef {
	id: string;
	name: string;
	profileId: string;
}

/** One live pane, as the confirm lists it. */
export interface PaneRef {
	workspaceId: string;
	/** The Agent it runs, by name; `null`: a shell. */
	agent: string | null;
}

/** The **Run in** value of the **Profile container** (ADR-0086). */
export const PROFILE_CONTAINER = "profile";

/** Whether a Workspace's container is shared with another Workspace. */
export function isShared(info: ContainerInfo | undefined): boolean {
	return !!info?.enabled && (info.members?.length ?? 1) > 1;
}

/** The **Container owner** of a Workspace's container. */
export function ownerOf(info: ContainerInfo): string {
	return info.ownerId ?? info.workspaceId;
}

/**
 * The Workspaces whose container `selfId` can run in: Container workspaces
 * of the same Profile that own their container (joining a member means
 * joining its owner, so only owners are listed), never itself. A Workspace
 * that owns a container others share cannot join one (they would be left
 * behind), so it gets none. The **Profile container** is not listed by its
 * owner: it is its own first entry (`PROFILE_CONTAINER`).
 */
export function runInChoices(
	selfId: string | null,
	profileId: string,
	workspaces: WorkspaceRef[],
	infos: Record<string, ContainerInfo>,
): WorkspaceRef[] {
	const own = selfId ? infos[selfId] : undefined;
	if (own && isShared(own) && ownerOf(own) === selfId) return [];
	return workspaces.filter((w) => {
		if (w.id === selfId || w.profileId !== profileId) return false;
		const info = infos[w.id];
		return !!info?.enabled && ownerOf(info) === w.id && !info.profileContainer;
	});
}

/** The colours that tell one Shared container's Workspaces from another's:
 *  theme variables first, so they follow the theme, then fixed hues that
 *  read on light and dark backgrounds. */
export const GROUP_COLORS = [
	"var(--accent)",
	"#2f9e8f",
	"#c07a2c",
	"#8a63d2",
	"#c2507a",
	"#4a8fd6",
] as const;

/** Whether the **Run in** list offers the Profile container: its Profile's
 *  switch is on (`profileOn`) and a Workspace that owns a container others
 *  share is not asked to leave them. */
export function offersProfileContainer(
	selfId: string | null,
	profileOn: boolean,
	info: ContainerInfo | undefined,
): boolean {
	if (!profileOn) return false;
	if (info?.profileContainer) return true;
	return !(info && isShared(info) && ownerOf(info) === selfId);
}

/** A stable colour for a Shared container (its Docker key survives a
 *  hand-over); `null` for a container of its own, which keeps the plain
 *  icon colour. */
export function groupColor(info: ContainerInfo | undefined): string | null {
	if (!isShared(info) || !info) return null;
	const key = info.groupKey || ownerOf(info);
	let hash = 2166136261;
	for (let i = 0; i < key.length; i++) {
		hash = Math.imul(hash ^ key.charCodeAt(i), 16777619) >>> 0;
	}
	return GROUP_COLORS[hash % GROUP_COLORS.length];
}

/** The names of the other Workspaces in `info`'s container, owner first. */
export function otherMemberNames(
	info: ContainerInfo,
	names: Record<string, string>,
): string[] {
	return (info.members ?? [])
		.filter((id) => id !== info.workspaceId)
		.map((id) => names[id] ?? "a workspace of another window");
}

/** A Workspace whose terminals restart, with the Agents running there. */
export interface RestartImpact {
	workspaceId: string;
	name: string;
	terminals: number;
	agents: string[];
}

/**
 * What restarts when a container is made again: each of `workspaceIds` that
 * has live terminals here, with its running Agents. Workspaces open in no
 * pane of this Window are left out (another Window restarts its own).
 */
export function restartImpact(
	workspaceIds: string[],
	names: Record<string, string>,
	panes: PaneRef[],
): RestartImpact[] {
	const out: RestartImpact[] = [];
	for (const id of workspaceIds) {
		const mine = panes.filter((p) => p.workspaceId === id);
		if (mine.length === 0) continue;
		out.push({
			workspaceId: id,
			name: names[id] ?? id,
			terminals: mine.length,
			agents: mine.flatMap((p) => (p.agent ? [p.agent] : [])),
		});
	}
	return out;
}

/** One line of the confirm's list: "api: 3 terminals (Claude Code, Codex)". */
export function impactLine(i: RestartImpact): string {
	const terminals =
		i.terminals === 1 ? "1 terminal" : `${i.terminals} terminals`;
	return i.agents.length
		? `${i.name}: ${terminals} (${i.agents.join(", ")})`
		: `${i.name}: ${terminals}`;
}

/**
 * Whether the backend that owns a Workspace can be reached right now
 * (ADR-0097): the one test behind every close and remove of a Workspace, a
 * Tab or a pane. Closing changes what runs on that backend (its terminals,
 * its layouts), so it is refused while it is not connected, and the app
 * never says something stopped when it did not.
 *
 * - A remote Window: its Host's link (`isHostOffline`, which also counts
 *   "back on the Host but not caught up").
 * - A Joined profile's Workspace: its Host's link in this Window.
 * - Anything else is on this computer and always reachable.
 */
import { useCallback } from "react";
import { useHostLinkStore } from "../stores/hostLinkStore";
import { type JoinedLink, useJoinedStore } from "../stores/joinedStore";
import { useProfileStore } from "../stores/profileStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import type { HostRef } from "./hostFiles";

/** Why the backend is out of reach, as the user is told, or null. Pure. */
export function unreachableReason(facts: {
	/** A remote Window's Host, and whether its link is `online`. */
	remote: { hostName: string; online: boolean } | null;
	/** The Workspace's Joined profile Host, and its link here. */
	joined: { hostName: string; link: JoinedLink | undefined } | null;
}): string | null {
	if (facts.remote && !facts.remote.online) {
		return `Not connected to ${facts.remote.hostName}`;
	}
	if (facts.joined && facts.joined.link?.state !== "online") {
		return `Not connected to ${facts.joined.hostName}`;
	}
	return null;
}

function joinedFacts(
	hostId: string | undefined,
	links: Record<string, JoinedLink>,
	entries: { hostId: string; hostName: string }[],
): { hostName: string; link: JoinedLink | undefined } | null {
	if (!hostId) return null;
	return {
		hostName: entries.find((e) => e.hostId === hostId)?.hostName ?? hostId,
		link: links[hostId],
	};
}

/** Why the backend of `workspaceId` cannot be reached now, or null. */
export function workspaceUnreachable(
	workspaceId: string | null | undefined,
): string | null {
	const remote = useProfileStore.getState().remote;
	const online = useHostLinkStore.getState().link.state === "online";
	const ws = workspaceId
		? useWorkspaceStore.getState().workspaces.find((w) => w.id === workspaceId)
		: undefined;
	const { links, entries } = useJoinedStore.getState();
	return unreachableReason({
		remote: remote ? { hostName: remote.hostName, online } : null,
		joined: joinedFacts(ws?.joined?.hostId, links, entries),
	});
}

/** The **Host** a Workspace is on: its Joined profile's, else the Window's own
 *  in a **Remote profile**. Null: this computer. Never told from a path, which
 *  may exist on both machines. */
export function useWorkspaceHost(workspaceId: string): HostRef | null {
	const remote = useProfileStore((s) => s.remote);
	const joinedId = useWorkspaceStore(
		(s) => s.workspaces.find((w) => w.id === workspaceId)?.joined?.hostId,
	);
	const joinedName = useJoinedStore(
		(s) => s.entries.find((e) => e.hostId === joinedId)?.hostName,
	);
	if (joinedId) return { id: joinedId, name: joinedName ?? joinedId };
	return remote ? { id: remote.hostId, name: remote.hostName } : null;
}

/** `workspaceUnreachable` for the Workspace holding a Tab. */
export function tabUnreachable(tabId: string): string | null {
	const ws = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.tabs.some((t) => t.id === tabId));
	return workspaceUnreachable(ws?.id);
}

/** `workspaceUnreachable` for the Workspace holding a pane. */
export function paneUnreachable(paneId: string): string | null {
	return workspaceUnreachable(
		useWorkspaceStore.getState().findWorkspaceForPane(paneId)?.id,
	);
}

/** `workspaceUnreachable`, kept current: for disabling a close or remove
 *  control and showing why. */
export function useWorkspaceUnreachable(
	workspaceId: string | null | undefined,
): string | null {
	const remote = useProfileStore((s) => s.remote);
	const online = useHostLinkStore((s) => s.link.state === "online");
	const hostId = useWorkspaceStore((s) =>
		workspaceId
			? s.workspaces.find((w) => w.id === workspaceId)?.joined?.hostId
			: undefined,
	);
	const link = useJoinedStore((s) => (hostId ? s.links[hostId] : undefined));
	const hostName = useJoinedStore((s) =>
		hostId ? s.entries.find((e) => e.hostId === hostId)?.hostName : undefined,
	);
	return unreachableReason({
		remote: remote ? { hostName: remote.hostName, online } : null,
		joined: hostId ? { hostName: hostName ?? hostId, link } : null,
	});
}

/** `workspaceUnreachable` for any Workspace, as a function that changes
 *  whenever a link does: for a list with a close control per row. */
export function useReachability(): (
	workspaceId: string | null | undefined,
) => string | null {
	const remote = useProfileStore((s) => s.remote);
	const linkState = useHostLinkStore((s) => s.link.state);
	const links = useJoinedStore((s) => s.links);
	const entries = useJoinedStore((s) => s.entries);
	// biome-ignore lint/correctness/useExhaustiveDependencies: the links are read through workspaceUnreachable; listed so the function changes with them
	return useCallback(
		(workspaceId: string | null | undefined) =>
			workspaceUnreachable(workspaceId),
		[remote, linkState, links, entries],
	);
}

/** `useWorkspaceUnreachable` for the Workspace holding a pane. */
export function usePaneUnreachable(
	paneId: string | null | undefined,
): string | null {
	const workspaceId = useWorkspaceStore((s) =>
		paneId ? s.findWorkspaceForPane(paneId)?.id : undefined,
	);
	return useWorkspaceUnreachable(workspaceId);
}

/** `useWorkspaceUnreachable` for the Workspace holding a Tab. */
export function useTabUnreachable(
	tabId: string | null | undefined,
): string | null {
	const workspaceId = useWorkspaceStore((s) =>
		tabId
			? s.workspaces.find((w) => w.tabs.some((t) => t.id === tabId))?.id
			: undefined,
	);
	return useWorkspaceUnreachable(workspaceId);
}

/** The error a refused close or remove throws: its message is the reason. */
export class UnreachableError extends Error {}

/** Throw when the backend of `workspaceId` cannot be reached. */
export function assertWorkspaceReachable(
	workspaceId: string | null | undefined,
): void {
	const reason = workspaceUnreachable(workspaceId);
	if (reason) throw new UnreachableError(reason);
}

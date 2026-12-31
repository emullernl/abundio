import { Cloud } from "lucide-react";
import { useJoinedStore } from "../stores/joinedStore";
import { useWorkspaceStore } from "../stores/workspaceStore";

/** The Host a Joined profile's Workspace is on, by name; `null` for one of
 *  this Window's own (phase 10). */
export function useJoinedHostName(
	workspaceId: string | null | undefined,
): string | null {
	const hostId = useWorkspaceStore((s) =>
		workspaceId
			? (s.workspaces.find((w) => w.id === workspaceId)?.joined?.hostId ?? null)
			: null,
	);
	return useJoinedStore((s) =>
		hostId
			? (s.entries.find((e) => e.hostId === hostId)?.hostName ?? hostId)
			: null,
	);
}

/**
 * The cloud-and-name look shared by the **Host chip** (a Joined profile's
 * Workspace) and the **Host label** on a **Host-account PR** (ADR-0095).
 */
export function HostBadge({
	host,
	title,
	testId,
	canShrink = false,
}: {
	host: string;
	title: string;
	testId?: string;
	/** Give way, down to the cloud, where the line is short of room (an Agent
	 *  row). After the Control badge, before the handle: see `ControlBadge`. */
	canShrink?: boolean;
}) {
	return (
		<span
			className="inline-flex items-center rounded"
			data-testid={testId}
			title={title}
			style={{
				gap: 3,
				padding: "0 4px",
				fontSize: 10,
				lineHeight: "14px",
				color: "var(--fg-secondary)",
				border: "1px solid var(--border)",
				maxWidth: 110,
				...(canShrink
					? { flexShrink: 1e5, minWidth: 19, overflow: "hidden" }
					: { flexShrink: 0 }),
			}}
		>
			<Cloud size={9} style={{ flexShrink: 0 }} />
			<span className="truncate">{host}</span>
		</span>
	);
}

/**
 * The **Host chip** (docs/plans/remote-hosts.md phase 10): `☁ host` beside
 * anything of a Joined profile's Workspace (an Agent row, a Fleet tile, a
 * Navigator row), so it is never taken for one of this Window's own. Draws
 * nothing for this Window's own Workspaces.
 */
export function HostChip({
	workspaceId,
	canShrink,
}: {
	workspaceId: string | null | undefined;
	/** See `HostBadge`. */
	canShrink?: boolean;
}) {
	const host = useJoinedHostName(workspaceId);
	if (!host) return null;
	return (
		<HostBadge
			host={host}
			title={`On ${host}`}
			testId="host-chip"
			canShrink={canShrink}
		/>
	);
}

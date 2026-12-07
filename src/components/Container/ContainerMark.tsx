import { Container } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import {
	type ContainerMarkTone,
	containerMarkTone,
	containerTooltip,
} from "../../lib/containerInfo";
import { groupColor, otherMemberNames } from "../../lib/sharedContainer";
import {
	useContainerInfo,
	useContainerStore,
} from "../../stores/containerStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";

const TONE_COLOR: Record<ContainerMarkTone, string> = {
	muted: "var(--fg-secondary)",
	busy: "var(--accent)",
	warning: "var(--warning)",
};

/**
 * The container icon of a **Container workspace** (ABIO-16): after its name
 * in the Workspace list, and in each of its panes' title bars. Muted while
 * it runs, the accent while it is prepared, amber when it cannot start.
 * Draws nothing for any other Workspace. The tooltip says which container,
 * its state and its Port forwards.
 */
export function ContainerMark({
	workspaceId,
	size = 11,
	style,
}: {
	workspaceId: string | null | undefined;
	size?: number;
	style?: React.CSSProperties;
}) {
	const info = useContainerInfo(workspaceId);
	const tone = containerMarkTone(info);
	const others = useWorkspaceStore(
		useShallow((s) =>
			info
				? otherMemberNames(
						info,
						Object.fromEntries(s.workspaces.map((w) => [w.id, w.name])),
					)
				: [],
		),
	);
	if (!info || !tone) return null;
	const title = containerTooltip(info, others);
	// A **Shared container**'s Workspaces share a colour (ADR-0084) while
	// it runs; the busy and warning tones still win.
	const group = tone === "muted" ? groupColor(info) : null;
	return (
		<span
			data-container-mark={tone}
			data-container-group={group ? info.groupKey : undefined}
			role="img"
			aria-label={title}
			title={title}
			className="inline-flex flex-shrink-0 items-center"
			style={{
				color: group ?? TONE_COLOR[tone],
				opacity: tone === "muted" && !group ? 0.75 : 1,
				...style,
			}}
		>
			<Container size={size} strokeWidth={2} />
		</span>
	);
}

/** Any Container workspace known here: the panes only look theirs up then. */
function useAnyContainerWorkspace(): boolean {
	return useContainerStore((s) => {
		for (const id in s.byWorkspace) if (s.byWorkspace[id].enabled) return true;
		return false;
	});
}

function PaneMarkInner({ paneId }: { paneId: string }) {
	const workspaceId = useWorkspaceStore(
		(s) => s.findWorkspaceForPane(paneId)?.id,
	);
	return <ContainerMark workspaceId={workspaceId} style={{ marginRight: 5 }} />;
}

/** `ContainerMark` for the Workspace a pane belongs to. */
export function PaneContainerMark({ paneId }: { paneId: string }) {
	if (!useAnyContainerWorkspace()) return null;
	return <PaneMarkInner paneId={paneId} />;
}

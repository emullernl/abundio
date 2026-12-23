import { RotateCw, X } from "lucide-react";
import { findPaneLocation, switchToPane } from "../lib/paneLocation";
import {
	notStartedText,
	restartTitle,
	splitNeedsYou,
} from "../lib/serverRestart";
import { isOrchestrator } from "../lib/workspaceKind";
import { useJoinedStore } from "../stores/joinedStore";
import { useProfileStore } from "../stores/profileStore";
import {
	type RestartNotice,
	useServerRestartStore,
} from "../stores/serverRestartStore";
import { useWindowUiStore } from "../stores/windowUiStore";
import { useWorkspaceStore } from "../stores/workspaceStore";

/**
 * What a Host did after its server restarted (ADR-0101): a small notice that
 * stays until it is closed, with the panes that need the user. Only panes of
 * the Profiles this Window shows are listed; the others are counted.
 */
export function ServerRestartNotice() {
	const notices = useServerRestartStore((s) => s.notices);
	if (notices.length === 0) return null;
	return (
		<div
			className="fixed z-[60] flex flex-col gap-2"
			style={{ right: 16, bottom: 40, width: "min(420px, calc(100vw - 32px))" }}
		>
			{notices.map((n) => (
				<Notice key={n.restart.id} notice={n} />
			))}
		</div>
	);
}

/** Go to a pane that needs the user. One closed meanwhile is nowhere. */
function goTo(paneId: string): void {
	if (!findPaneLocation(paneId)) return;
	const workspace = useWorkspaceStore.getState().findWorkspaceForPane(paneId);
	// The Orchestrator lives only in its own view (ADR-0057).
	if (isOrchestrator(workspace))
		useWindowUiStore.getState().setOrchestratorViewOpen(true);
	else switchToPane(paneId);
}

function Notice({ notice }: { notice: RestartNotice }) {
	const { hostId, hostName, restart } = notice;
	const own = useProfileStore((s) => s.activeProfileId);
	const joined = useJoinedStore(
		(s) => s.entries.find((e) => e.hostId === hostId)?.remoteProfileId,
	);
	const profile = hostId === null ? own : joined;
	const { here, elsewhere } = splitNeedsYou(
		restart,
		new Set(profile ? [profile] : []),
	);
	const lines = [
		...elsewhere.map((e) => ({
			key: e.profileId,
			text: `${e.count} more in ${e.profileName}`,
		})),
		...restart.notStarted.map((n) => ({
			key: `not-${n.workspaceId}-${n.why}`,
			text: notStartedText(n, false),
		})),
		...restart.retrying.map((n) => ({
			key: `retry-${n.workspaceId}`,
			text: notStartedText(n, true),
		})),
	];
	return (
		<div
			role="status"
			className="flex gap-3 rounded-lg"
			style={{
				padding: "10px 10px 12px 14px",
				backgroundColor: "var(--bg-secondary)",
				border: "1px solid var(--border)",
				boxShadow: "0 12px 32px rgba(0,0,0,0.45)",
				fontSize: 12,
				color: "var(--fg-primary)",
			}}
		>
			<RotateCw
				size={15}
				style={{ flexShrink: 0, marginTop: 2, color: "var(--accent)" }}
			/>
			<div className="flex flex-col flex-1 min-w-0 gap-1">
				<span style={{ lineHeight: 1.5 }}>
					{restartTitle(hostName, restart, Date.now())}
				</span>
				<div
					className="flex flex-col overflow-y-auto"
					style={{ maxHeight: 220 }}
				>
					{here.map((n) => (
						<button
							key={n.paneId}
							type="button"
							className="flex flex-col rounded-md text-left hover:bg-[var(--bg-tertiary)]"
							style={{ padding: "5px 8px", marginLeft: -8 }}
							title={`Go to ${n.name}`}
							onClick={() => goTo(n.paneId)}
						>
							<span className="truncate" style={{ maxWidth: "100%" }}>
								{n.name} in {n.workspaceName}
							</span>
							<span style={{ fontSize: 11, color: "var(--fg-secondary)" }}>
								{n.why}
							</span>
						</button>
					))}
					{lines.map((l) => (
						<span
							key={l.key}
							style={{
								padding: "4px 0",
								fontSize: 11,
								color: "var(--fg-secondary)",
							}}
						>
							{l.text}
						</span>
					))}
				</div>
			</div>
			<button
				type="button"
				aria-label="Close"
				className="self-start rounded-md hover:bg-[var(--bg-tertiary)]"
				style={{ flexShrink: 0, padding: 4 }}
				onClick={() => useServerRestartStore.getState().close(restart.id)}
			>
				<X size={13} />
			</button>
		</div>
	);
}

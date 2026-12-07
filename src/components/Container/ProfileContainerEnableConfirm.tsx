import {
	enableMessage,
	leftOutLine,
	moveLine,
} from "../../lib/profileContainer";
import type { ProfilePlan } from "../../lib/types";
import { ConfirmDialog } from "../ConfirmDialog";

const listStyle = {
	gap: 2,
	marginTop: 8,
	paddingLeft: 16,
	fontSize: 12,
	listStyle: "disc",
	color: "var(--fg-secondary)",
} as const;

/**
 * The one confirmation before a Profile's **Run all Workspaces in one
 * container** switch goes on (ADR-0086): what moves, what restarts, what is
 * deleted and what is left out. Settings ▸ Containers and the New Workspace
 * dialog both ask with it.
 */
export function ProfileContainerEnableConfirm({
	profileName,
	plan,
	onCancel,
	onConfirm,
}: {
	profileName: string;
	plan: ProfilePlan;
	onCancel: () => void;
	onConfirm: () => void;
}) {
	return (
		<ConfirmDialog
			title={`Run all of ${profileName}'s workspaces in one container?`}
			message={enableMessage(plan)}
			confirmLabel="Turn on"
			onCancel={onCancel}
			onConfirm={onConfirm}
			details={
				<div data-profile-plan>
					{plan.moves.length > 0 && (
						<ul className="flex flex-col" style={listStyle}>
							{plan.moves.map((w) => (
								<li key={w.workspaceId}>{moveLine(w)}</li>
							))}
						</ul>
					)}
					{plan.leftOut.length > 0 && (
						<>
							<p
								style={{
									fontSize: 12,
									marginTop: 10,
									color: "var(--fg-primary)",
								}}
							>
								Left out, still on the host:
							</p>
							<ul className="flex flex-col" style={listStyle}>
								{plan.leftOut.map((w) => (
									<li key={w.workspaceId}>{leftOutLine(w)}</li>
								))}
							</ul>
						</>
					)}
				</div>
			}
		/>
	);
}

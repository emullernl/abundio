import {
	enableMessage,
	leftOutLine,
	moveLine,
} from "../../lib/profileContainer";
import type { ProfilePlan } from "../../lib/types";
import { ConfirmDialog } from "../ConfirmDialog";

const panelStyle = {
	gap: 14,
	width: "100%",
	marginTop: 18,
	padding: "12px 14px",
	textAlign: "left",
	borderRadius: 8,
	border: "1px solid var(--border)",
	backgroundColor: "var(--bg-primary)",
} as const;

const headingStyle = {
	fontSize: 12,
	fontWeight: 600,
	color: "var(--fg-primary)",
} as const;

const listStyle = {
	gap: 6,
	marginTop: 6,
	paddingLeft: 18,
	fontSize: 12,
	lineHeight: 1.45,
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
				(plan.moves.length > 0 || plan.leftOut.length > 0) && (
					<div data-profile-plan className="flex flex-col" style={panelStyle}>
						{plan.moves.length > 0 && (
							<div>
								<p style={headingStyle}>Moves into the container</p>
								<ul className="flex flex-col" style={listStyle}>
									{plan.moves.map((w) => (
										<li key={w.workspaceId}>{moveLine(w)}</li>
									))}
								</ul>
							</div>
						)}
						{plan.leftOut.length > 0 && (
							<div>
								<p style={headingStyle}>Left out, still on the host</p>
								<ul className="flex flex-col" style={listStyle}>
									{plan.leftOut.map((w) => (
										<li key={w.workspaceId}>{leftOutLine(w)}</li>
									))}
								</ul>
							</div>
						)}
					</div>
				)
			}
		/>
	);
}

import { containersApi } from "../../lib/ipc";
import { useContainerStore } from "../../stores/containerStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { ConfirmDialog } from "../ConfirmDialog";

/**
 * Asked once per container, when the Host offers it (`container-skills-offer`,
 * ABIO-16): copy the user's own agent skills in? Either answer goes back to
 * the Host, which remembers it. One offer at a time, oldest first.
 */
export function SkillsOfferDialog() {
	const workspaceId = useContainerStore((s) => s.skillsOffers[0]);
	const name = useWorkspaceStore(
		(s) => s.workspaces.find((w) => w.id === workspaceId)?.name,
	);
	const container = useContainerStore((s) =>
		workspaceId ? s.byWorkspace[workspaceId]?.container : null,
	);
	if (!workspaceId) return null;
	const answer = (copy: boolean) => {
		useContainerStore.getState().answerSkills(workspaceId);
		containersApi
			.skillsAnswer(workspaceId, copy)
			.catch((e) => console.warn("[container] cannot answer skills", e));
	};
	return (
		<ConfirmDialog
			title="Copy your agent skills into this container?"
			message="This container starts with no skills of yours. Copying takes the skills in ~/.agents/skills and Claude Code's skills folder."
			details={
				<>
					<dl
						data-skills-target
						className="grid"
						style={{
							marginTop: 10,
							gridTemplateColumns: "max-content 1fr",
							columnGap: 12,
							rowGap: 4,
							fontSize: 12,
							maxWidth: 320,
						}}
					>
						<dt style={{ color: "var(--fg-secondary)" }}>Workspace</dt>
						<dd
							className="min-w-0 break-all"
							style={{ color: "var(--fg-primary)" }}
						>
							{name ?? "Unknown workspace"}
						</dd>
						<dt style={{ color: "var(--fg-secondary)" }}>Container</dt>
						<dd
							className="min-w-0 break-all"
							style={{
								color: "var(--fg-primary)",
								fontFamily: "var(--font-mono)",
								fontSize: 11.5,
							}}
						>
							{container ?? "Not made yet"}
						</dd>
					</dl>
					<p
						style={{
							marginTop: 10,
							fontSize: 12,
							lineHeight: 1.5,
							color: "var(--fg-secondary)",
							maxWidth: 320,
						}}
					>
						You can copy them again later from Workspace settings ▸ Container.
					</p>
				</>
			}
			confirmLabel="Copy skills"
			cancelLabel="Not now"
			onConfirm={() => answer(true)}
			onCancel={() => answer(false)}
		/>
	);
}

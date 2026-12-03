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
			message={`The container of “${name ?? "this workspace"}” starts with no skills of yours. Copying takes the skills in ~/.agents/skills and Claude Code's skills folder.`}
			details={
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
			}
			confirmLabel="Copy skills"
			cancelLabel="Not now"
			onConfirm={() => answer(true)}
			onCancel={() => answer(false)}
		/>
	);
}

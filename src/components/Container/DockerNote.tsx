import { TriangleAlert } from "lucide-react";
import { useEffect, useState } from "react";
import { containersApi } from "../../lib/ipc";
import type { DockerCheck } from "../../lib/types";

/** The Host's Docker, asked when `active` turns true (the Run in container
 *  switch is shown on, or about to be). `null` until it answers, and when
 *  it cannot be asked: no note is better than a wrong one. */
export function useDockerCheck(
	profileId: string | null,
	hostId: string | null,
	active: boolean,
): DockerCheck | null {
	const [check, setCheck] = useState<DockerCheck | null>(null);
	useEffect(() => {
		if (!active || !profileId) return;
		let live = true;
		containersApi
			.dockerCheck(profileId, hostId)
			.then((c) => live && setCheck(c))
			.catch(() => live && setCheck(null));
		return () => {
			live = false;
		};
	}, [active, profileId, hostId]);
	return active ? check : null;
}

/** What the note says, or `null` when Docker is ready. */
export function dockerNoteText(check: DockerCheck | null): {
	title: string;
	body: string;
} | null {
	if (!check || (check.installed && check.running)) return null;
	if (!check.installed) {
		return {
			title: "Docker isn't installed",
			body: "Install Docker Desktop, Colima or OrbStack. Until then this workspace's terminals won't start.",
		};
	}
	return {
		title: "Docker isn't running",
		body: "Start Docker Desktop, Colima or OrbStack before opening this workspace, or its terminals won't start.",
	};
}

/** The note beside the Run in container switch when Docker can't be used. */
export function DockerNote({ check }: { check: DockerCheck | null }) {
	const text = dockerNoteText(check);
	if (!text) return null;
	return (
		<div
			role="note"
			className="flex rounded-md"
			style={{
				gap: 8,
				padding: "8px 10px",
				fontSize: 12,
				lineHeight: 1.45,
				color: "var(--fg-primary)",
				backgroundColor: "color-mix(in srgb, var(--warning) 10%, transparent)",
				border: "1px solid color-mix(in srgb, var(--warning) 30%, transparent)",
			}}
		>
			<TriangleAlert
				size={14}
				aria-hidden
				style={{ color: "var(--warning)", flexShrink: 0, marginTop: 1 }}
			/>
			<span>
				<strong style={{ fontWeight: 600 }}>{text.title}.</strong> {text.body}
			</span>
		</div>
	);
}

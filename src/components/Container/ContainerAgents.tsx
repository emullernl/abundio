import { LoaderCircle } from "lucide-react";
import { useEffect, useState } from "react";
import { BUILTIN_AGENTS } from "../../lib/agents";
import { takeContainerInfo } from "../../lib/containerSync";
import { containersApi } from "../../lib/ipc";
import type { AgentVersion, ContainerInfo } from "../../lib/types";
import { useContainerStore } from "../../stores/containerStore";
import { secondaryButtonClass } from "../PromptActions/fieldStyles";

const EMPTY: string[] = [];

type Load =
	| { kind: "loading" }
	| { kind: "failed"; error: string }
	| { kind: "loaded"; versions: AgentVersion[] };

/** A built-in Agent's name, from its id. */
export function agentName(id: string): string {
	return BUILTIN_AGENTS.find((a) => a.id === id)?.name ?? id;
}

/**
 * Workspace settings ▸ Container, while the container runs (ABIO-16): each
 * Agent turned on with its version inside, and **Update Agents**, which
 * installs their newest releases there. Read again when an update ends.
 */
export function ContainerAgents({
	workspaceId,
	info,
}: {
	workspaceId: string;
	info: ContainerInfo;
}) {
	const updating = !!info.agentsUpdating;
	const [load, setLoad] = useState<Load>({ kind: "loading" });
	const [error, setError] = useState<string | null>(null);
	const log = useContainerStore((s) => s.logs[workspaceId] ?? EMPTY);
	const lastLine = log.length > 0 ? log[log.length - 1] : null;

	useEffect(() => {
		if (updating) return;
		let live = true;
		setLoad({ kind: "loading" });
		containersApi
			.agentVersions(workspaceId)
			.then((versions) => live && setLoad({ kind: "loaded", versions }))
			.catch((e) => live && setLoad({ kind: "failed", error: String(e) }));
		return () => {
			live = false;
		};
	}, [workspaceId, updating]);

	const update = async () => {
		setError(null);
		try {
			takeContainerInfo(await containersApi.updateAgents(workspaceId));
		} catch (e) {
			setError(String(e));
		}
	};

	const failure = error ?? (updating ? null : (info.agentsMessage ?? null));

	return (
		<div data-container-agents className="flex flex-col" style={{ gap: 8 }}>
			<span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>Agents</span>
			{load.kind === "loading" && !updating && (
				<span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
					Reading versions…
				</span>
			)}
			{load.kind === "failed" && (
				<span style={{ fontSize: 12, color: "var(--warning)" }}>
					{load.error}
				</span>
			)}
			{load.kind === "loaded" && load.versions.length === 0 && (
				<span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
					No Agents are turned on in Settings.
				</span>
			)}
			{load.kind === "loaded" && load.versions.length > 0 && (
				<dl
					className="grid"
					style={{
						gridTemplateColumns: "minmax(88px, max-content) 1fr",
						rowGap: 4,
						columnGap: 12,
						fontSize: 12,
						opacity: updating ? 0.5 : 1,
					}}
				>
					{load.versions.map((v) => (
						<div key={v.agent} className="contents" data-agent={v.agent}>
							<dt style={{ color: "var(--fg-primary)" }}>
								{agentName(v.agent)}
							</dt>
							<dd
								className="min-w-0 break-all"
								style={{
									fontFamily: v.version ? "var(--font-mono)" : undefined,
									fontSize: v.version ? 11.5 : 12,
									color: v.version ? "var(--fg-secondary)" : "var(--warning)",
								}}
							>
								{v.version ?? "Not installed"}
							</dd>
						</div>
					))}
				</dl>
			)}
			<div className="flex items-center min-w-0" style={{ gap: 8 }}>
				<button
					type="button"
					disabled={updating}
					onClick={() => void update()}
					className={`${secondaryButtonClass} rounded-md inline-flex items-center flex-shrink-0`}
					style={{ padding: "6px 12px", fontSize: 12, gap: 6 }}
				>
					{updating && (
						<LoaderCircle
							size={12}
							className="animate-spin motion-reduce:animate-none"
						/>
					)}
					{updating ? "Updating Agents…" : "Update Agents"}
				</button>
				{updating && lastLine && (
					<span
						role="status"
						className="truncate min-w-0"
						style={{
							fontSize: 11,
							fontFamily: "var(--font-mono)",
							color: "var(--fg-secondary)",
						}}
						title={lastLine}
					>
						{lastLine}
					</span>
				)}
			</div>
			{failure && (
				<span role="alert" style={{ fontSize: 12, color: "var(--error)" }}>
					Update Agents failed: {failure}
				</span>
			)}
			<span
				style={{ fontSize: 11, lineHeight: 1.45, color: "var(--fg-secondary)" }}
			>
				Installs each Agent's newest release in this container. A container made
				or reset in a new week gets the newest releases too.
			</span>
		</div>
	);
}

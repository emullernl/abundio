import { useState } from "react";
import {
	dockerProblem,
	phaseLabel,
	sourceLabel,
} from "../../lib/containerInfo";
import { prepareIfNeeded, takeContainerInfo } from "../../lib/containerSync";
import { containersApi } from "../../lib/ipc";
import { collectLivePanes, restartWorkspacePtys } from "../../lib/paneRestart";
import type { McpReport } from "../../lib/types";
import { useContainerInfo } from "../../stores/containerStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { ConfirmDialog } from "../ConfirmDialog";
import { secondaryButtonClass } from "../PromptActions/fieldStyles";
import { Toggle } from "../Settings/primitives";
import { agentName, ContainerAgents } from "./ContainerAgents";
import { ContainerFirewall, ContainerPorts } from "./ContainerNetwork";
import { DockerfilesLink } from "./DockerfilesDialog";
import { DockerNote, useDockerCheck } from "./DockerNote";

/** The confirm text for moving running terminals in or out. */
export function switchConfirmText(
	count: number,
	on: boolean,
): { title: string; message: string } {
	const terminals = count === 1 ? "1 terminal" : `${count} terminals`;
	return {
		title: `Restart ${terminals} ${on ? "inside" : "outside"} the container?`,
		message: "Agents start a fresh conversation.",
	};
}

type Pending = { kind: "reset" };

/**
 * Switch a Workspace into or out of its container: what Workspace settings
 * does when the user presses Done (not when the switch is flipped). Live
 * terminals restart blocked until the container runs, then start inside it
 * on their own (`retryContainerRefusedPanes`).
 */
export async function applyContainerSwitch(
	workspaceId: string,
	on: boolean,
	restart: boolean,
): Promise<void> {
	takeContainerInfo(await containersApi.setEnabled(workspaceId, on));
	// Its Agents' sessions stay on the side they were made on.
	useWorkspaceStore.getState().forgetAgentSessions(workspaceId);
	if (restart) await restartWorkspacePtys(workspaceId, { fresh: true });
	const opened = usePtyActivityStore
		.getState()
		.openedWorkspaceIds.has(workspaceId);
	if (on && opened) await prepareIfNeeded(workspaceId);
}

/**
 * Workspace settings ▸ Container (ABIO-16): whether the Workspace is a
 * **Container workspace**, its container's state, **Reset container** and
 * the Copy my skills and Copy my MCP servers switches (on by default; see
 * **Shared MCP servers**, ADR-0075), and Copy now. The three switches are
 * drafts (`draftEnabled`, `draftCopySkills`, `draftCopyMcp`): the dialog
 * applies them on
 * Done, restarting live terminals after asking; their Agents start afresh,
 * since a session does not cross into or out of a container.
 */
export function ContainerSettingsSection({
	workspaceId,
	draftEnabled,
	onDraftEnabled,
	draftCopySkills,
	onDraftCopySkills,
	draftCopyMcp,
	onDraftCopyMcp,
}: {
	workspaceId: string;
	/** The switch as the user left it; `undefined`: as it is. */
	draftEnabled?: boolean;
	onDraftEnabled: (on: boolean) => void;
	/** The Copy my skills switch as the user left it; `undefined`: as it is. */
	draftCopySkills?: boolean;
	onDraftCopySkills: (copy: boolean) => void;
	/** The Copy my MCP servers switch as the user left it. */
	draftCopyMcp?: boolean;
	onDraftCopyMcp: (copy: boolean) => void;
}) {
	const info = useContainerInfo(workspaceId);
	const opened = usePtyActivityStore((s) =>
		s.openedWorkspaceIds.has(workspaceId),
	);
	const [pending, setPending] = useState<Pending | null>(null);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const [copied, setCopied] = useState(false);

	const enabled = !!info?.enabled;
	const shown = draftEnabled ?? enabled;
	const changing = !!info && shown !== enabled;
	const profileId = useWorkspaceStore(
		(s) => s.workspaces.find((w) => w.id === workspaceId)?.profileId ?? null,
	);
	// A Joined profile's Workspace: its Host's Docker.
	const hostId = useWorkspaceStore(
		(s) =>
			s.workspaces.find((w) => w.id === workspaceId)?.joined?.hostId ?? null,
	);
	// Asked while the switch is off too: the note says so before it is on.
	// Once on, the container's own state says it (below).
	const docker = useDockerCheck(profileId, hostId, !!info && !enabled);
	const noDocker = !!info && dockerProblem(info.phase);

	const run = async (work: () => Promise<void>) => {
		setBusy(true);
		setError(null);
		try {
			await work();
		} catch (e) {
			setError(String(e));
		} finally {
			setBusy(false);
		}
	};

	const reset = () =>
		run(async () => {
			takeContainerInfo(await containersApi.reset(workspaceId));
			// The sessions were in the home folder just removed.
			useWorkspaceStore.getState().forgetAgentSessions(workspaceId);
			if (!opened) return;
			// Its terminals ran in the container just removed.
			if (collectLivePanes(workspaceId).length > 0) {
				await restartWorkspacePtys(workspaceId, { fresh: true });
			}
			await prepareIfNeeded(workspaceId);
		});

	const copyNow = () =>
		run(async () => {
			await containersApi.copyNow(workspaceId);
			setCopied(true);
		});

	const source = sourceLabel(info?.source ?? null);
	const ready = info?.phase === "ready";

	return (
		<div className="flex flex-col" style={{ gap: 16 }}>
			<div
				className="flex items-center rounded-lg"
				style={{
					gap: 12,
					padding: "10px 12px",
					border: "1px solid var(--border)",
					backgroundColor: "var(--bg-primary)",
				}}
			>
				<Toggle
					checked={shown}
					onChange={onDraftEnabled}
					ariaLabel="Run in container"
					disabled={busy || !info}
				/>
				<div className="flex flex-col min-w-0" style={{ gap: 2 }}>
					<span style={{ fontSize: 13, color: "var(--fg-primary)" }}>
						Run in container
					</span>
					<span
						style={{
							fontSize: 11,
							lineHeight: 1.4,
							color: "var(--fg-secondary)",
						}}
					>
						Terminals and agents run in a Docker container that sees only this
						folder, its own home folder and Abundio. The explorer, git and notes
						stay here.
					</span>
				</div>
			</div>

			{changing && (
				<span
					data-container-pending
					role="status"
					style={{ fontSize: 12, color: "var(--fg-primary)" }}
				>
					{shown
						? "The workspace moves into its container when you press Done."
						: "The workspace leaves its container when you press Done."}
				</span>
			)}

			{info && !enabled && <DockerNote check={docker} />}

			{!info && (
				<span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
					This workspace's host can't run containers.
				</span>
			)}

			{info && enabled && (
				<>
					<dl
						className="grid"
						style={{
							gridTemplateColumns: "88px 1fr",
							rowGap: 8,
							columnGap: 12,
							fontSize: 12,
						}}
					>
						<Row label="State">
							<span
								style={{
									color:
										info.phase === "failed" || noDocker
											? "var(--warning)"
											: "var(--fg-primary)",
								}}
							>
								{phaseLabel(info.phase)}
								{info.phase !== "ready" && info.message && (
									<span style={{ color: "var(--fg-secondary)" }}>
										{" "}
										— {info.message}
									</span>
								)}
							</span>
						</Row>
						{info.container && (
							<Row label="Container" mono>
								{info.container}
							</Row>
						)}
						{source && <Row label="Source">{source}</Row>}
						{info.image && (
							<Row label="Image" mono>
								{info.image}
							</Row>
						)}
						{(info.image ||
							info.phase === "preparing" ||
							info.phase === "failed") && (
							<Row label="Dockerfile">
								<DockerfilesLink workspaceId={workspaceId} />
							</Row>
						)}
					</dl>

					{ready && <ContainerAgents workspaceId={workspaceId} info={info} />}

					<ContainerFirewall info={info} />
					<ContainerPorts info={info} />

					<div
						data-copy-skills
						className="flex items-center rounded-lg"
						style={{
							gap: 12,
							padding: "10px 12px",
							border: "1px solid var(--border)",
							backgroundColor: "var(--bg-primary)",
						}}
					>
						<Toggle
							checked={draftCopySkills ?? info.copySkills}
							onChange={onDraftCopySkills}
							ariaLabel="Copy my skills into the container"
							disabled={busy}
						/>
						<div className="flex flex-col min-w-0" style={{ gap: 2 }}>
							<span style={{ fontSize: 13, color: "var(--fg-primary)" }}>
								Copy my skills into the container
							</span>
							<span
								style={{
									fontSize: 11,
									lineHeight: 1.4,
									color: "var(--fg-secondary)",
								}}
							>
								Each time it starts, the skills in ~/.agents/skills and Claude
								Code's skills folder are copied in, so updates here reach it.
							</span>
						</div>
					</div>

					<div
						data-copy-mcp
						className="flex items-center rounded-lg"
						style={{
							gap: 12,
							padding: "10px 12px",
							border: "1px solid var(--border)",
							backgroundColor: "var(--bg-primary)",
						}}
					>
						<Toggle
							checked={draftCopyMcp ?? info.copyMcp ?? true}
							onChange={onDraftCopyMcp}
							ariaLabel="Copy my MCP servers into the container"
							disabled={busy}
						/>
						<div className="flex flex-col min-w-0" style={{ gap: 2 }}>
							<span style={{ fontSize: 13, color: "var(--fg-primary)" }}>
								Copy my MCP servers into the container
							</span>
							<span
								style={{
									fontSize: 11,
									lineHeight: 1.4,
									color: "var(--fg-secondary)",
								}}
							>
								Each time it starts, every Agent's MCP servers here (and Claude
								Code's for this folder) are copied in, with the keys in their
								settings, so code in the container can read them. A server you
								signed in to in the browser needs signing in again inside.
								Turning this off removes what was copied.
							</span>
						</div>
					</div>

					{(info.copyMcp ?? true) && info.mcp && (
						<McpReportView report={info.mcp} />
					)}

					{info.newerImage && (
						<div
							role="note"
							className="rounded-md"
							style={{
								padding: "8px 10px",
								fontSize: 12,
								lineHeight: 1.45,
								color: "var(--fg-primary)",
								backgroundColor:
									"color-mix(in srgb, var(--accent) 10%, transparent)",
								border:
									"1px solid color-mix(in srgb, var(--accent) 25%, transparent)",
							}}
						>
							A newer image is available. Reset container to use it.
						</div>
					)}

					<div className="flex items-center" style={{ gap: 8 }}>
						<button
							type="button"
							disabled={busy || noDocker}
							title={
								noDocker
									? "Available once Docker is installed and running"
									: undefined
							}
							onClick={() => setPending({ kind: "reset" })}
							className={`${secondaryButtonClass} rounded-md`}
							style={{ padding: "6px 12px", fontSize: 12 }}
						>
							Reset container
						</button>
						<button
							type="button"
							disabled={busy || !ready}
							title={ready ? undefined : "Available while the container runs"}
							onClick={() => void copyNow()}
							className={`${secondaryButtonClass} rounded-md`}
							style={{ padding: "6px 12px", fontSize: 12 }}
						>
							Copy now
						</button>
						{copied && (
							<span
								role="status"
								style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}
							>
								Copied.
							</span>
						)}
					</div>
				</>
			)}

			{info && (
				<span
					style={{
						fontSize: 11,
						lineHeight: 1.45,
						color: "var(--fg-secondary)",
					}}
				>
					Besides what its firewall allows, the container reaches Abundio and no
					other program on this computer. Sign in to each Agent once inside:
					logins are never copied in or out.
				</span>
			)}

			{error && (
				<span role="alert" style={{ fontSize: 12, color: "var(--error)" }}>
					{error}
				</span>
			)}

			{pending?.kind === "reset" && (
				<ConfirmDialog
					title="Reset container?"
					message="This removes the container and its home folder: anything installed there, agent sessions and copied skills. Your project folder is never touched. It is built again the next time this workspace opens."
					confirmLabel="Reset container"
					confirmVariant="danger"
					onConfirm={() => {
						setPending(null);
						void reset();
					}}
					onCancel={() => setPending(null)}
				/>
			)}
		</div>
	);
}

/** "Copied 6 MCP servers", and each one left out with its reason. */
export function McpReportView({ report }: { report: McpReport }) {
	const n = report.copied.length;
	const problems = report.skipped.length + report.errors.length;
	return (
		<div
			data-mcp-report
			className="flex flex-col"
			style={{ gap: 4, fontSize: 12 }}
		>
			<span style={{ color: "var(--fg-secondary)" }}>
				{n === 0
					? "No MCP servers copied."
					: `Copied ${n} MCP server${n === 1 ? "" : "s"}: ${report.copied
							.map((s) => `${s.name} (${agentName(s.agent)})`)
							.join(", ")}.`}
			</span>
			{problems > 0 && (
				<details>
					<summary
						style={{ cursor: "pointer", color: "var(--warning)" }}
					>{`${problems} not copied`}</summary>
					<ul
						className="flex flex-col"
						style={{ gap: 2, paddingLeft: 16, marginTop: 4 }}
					>
						{report.skipped.map((s) => (
							<li
								key={`${s.agent}/${s.name}`}
								data-mcp-skipped={s.name}
								style={{ color: "var(--fg-secondary)" }}
							>
								<span style={{ color: "var(--fg-primary)" }}>{s.name}</span> (
								{agentName(s.agent)}): {s.reason}
							</li>
						))}
						{report.errors.map((e) => (
							<li key={e} style={{ color: "var(--error)" }}>
								{e}
							</li>
						))}
					</ul>
				</details>
			)}
		</div>
	);
}

function Row({
	label,
	mono,
	children,
}: {
	label: string;
	mono?: boolean;
	children: React.ReactNode;
}) {
	return (
		<>
			<dt style={{ color: "var(--fg-secondary)" }}>{label}</dt>
			<dd
				className="min-w-0 break-all"
				style={{
					color: "var(--fg-primary)",
					fontFamily: mono ? "var(--font-mono)" : undefined,
					fontSize: mono ? 11.5 : 12,
				}}
			>
				{children}
			</dd>
		</>
	);
}

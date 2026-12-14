import { useState } from "react";
import { useProfileContainer } from "../../hooks/useProfileContainer";
import { useWorkWorkspaces } from "../../hooks/useWorkWorkspaces";
import {
	contextElsewhere,
	dockerProblem,
	phaseLabel,
	sourceLabel,
} from "../../lib/containerInfo";
import { prepareIfNeeded, takeContainerInfo } from "../../lib/containerSync";
import { containersApi } from "../../lib/ipc";
import { collectLivePanes, restartWorkspacePtys } from "../../lib/paneRestart";
import {
	groupColor,
	isShared,
	offersProfileContainer,
	otherMemberNames,
	ownerOf,
	PROFILE_CONTAINER,
	runInChoices,
} from "../../lib/sharedContainer";
import type { ContainerInfo, McpReport } from "../../lib/types";
import {
	useContainerInfo,
	useContainerStore,
} from "../../stores/containerStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { ConfirmDialog } from "../ConfirmDialog";
import { secondaryButtonClass } from "../PromptActions/fieldStyles";
import { Toggle } from "../Settings/primitives";
import { agentName, ContainerAgents } from "./ContainerAgents";
import { ContainerFirewall, ContainerPorts } from "./ContainerNetwork";
import { DockerfilesLink } from "./DockerfilesDialog";
import { DockerNote, useDockerCheck } from "./DockerNote";
import { type RunInChoice, RunInPicker } from "./RunInPicker";
import { SharedRestartConfirm } from "./SharedRestartConfirm";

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
 * Move a Workspace into another Workspace's container (`ownerId`) or out to
 * a container of its own (`null`): what Workspace settings does on Done when
 * **Run in** changed (ADR-0084). Its live terminals restart there, fresh.
 */
export async function applyRunIn(
	workspaceId: string,
	ownerId: string | null,
): Promise<void> {
	takeContainerInfo(
		ownerId === PROFILE_CONTAINER
			? await containersApi.joinProfile(workspaceId, true)
			: await containersApi.setSharedWith(workspaceId, ownerId),
	);
	// Its sessions were in a home folder it no longer uses.
	useWorkspaceStore.getState().forgetAgentSessions(workspaceId);
	const opened = usePtyActivityStore
		.getState()
		.openedWorkspaceIds.has(workspaceId);
	if (!opened) return;
	if (collectLivePanes(workspaceId).length > 0) {
		await restartWorkspacePtys(workspaceId, { fresh: true });
	}
	await prepareIfNeeded(workspaceId);
}

/** The **Run in** draft as `applyRunIn` takes it: "" and "leave" leave. */
export function runInTarget(draft: string): string | null {
	return draft === "" || draft === "leave" ? null : draft;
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
	draftRunIn,
	onDraftRunIn = () => {},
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
	/** The **Run in** choice as the user left it; `undefined`: as it is. */
	draftRunIn?: string;
	onDraftRunIn?: (value: string | undefined) => void;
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

	// **Shared containers** (ADR-0084).
	const work = useWorkWorkspaces();
	const infos = useContainerStore((s) => s.byWorkspace);
	const names: Record<string, string> = {};
	for (const w of work) names[w.id] = w.name;
	const shared = isShared(info);
	const owner = info ? ownerOf(info) : workspaceId;
	const isOwner = owner === workspaceId;
	const others = info ? otherMemberNames(info, names) : [];
	const choices = runInChoices(
		workspaceId,
		profileId ?? "",
		work
			.filter((w) => (w.joined?.hostId ?? null) === hostId)
			.map((w) => ({ id: w.id, name: w.name, profileId: w.profileId ?? "" })),
		infos,
	);
	// **Profile container** (ADR-0086): listed first, by that name.
	const profileState = useProfileContainer(profileId, hostId);
	const inProfile = !!info?.profileContainer;
	const offerProfile = offersProfileContainer(
		workspaceId,
		!!profileState?.enabled,
		info,
	);
	const runInCurrent = inProfile
		? PROFILE_CONTAINER
		: shared && !isOwner
			? owner
			: "";
	const runInValue = draftRunIn ?? runInCurrent;
	// Who else is in a container, for its line in the picker.
	const membersNote = (i: ContainerInfo | undefined, except: string) => {
		const names_ = (i?.members ?? [])
			.filter((id) => id !== except && id !== workspaceId)
			.map((id) => names[id] ?? "a workspace of another window");
		return names_.length ? `also ${names_.join(", ")}` : undefined;
	};
	const newContainer = { container: null, color: null };
	// Its owner's info, when this Window shows that Workspace.
	const profileOwnerInfo = inProfile
		? info
		: Object.values(infos).find(
				(i) =>
					i.profileContainer &&
					ownerOf(i) === i.workspaceId &&
					work.some((w) => w.id === i.workspaceId && w.profileId === profileId),
			);
	const profileMembers = (profileState?.members ?? []).filter(
		(n) => n !== names[workspaceId],
	);
	const runInOptions: RunInChoice[] = [
		...(offerProfile
			? [
					{
						value: PROFILE_CONTAINER,
						title: "Profile container",
						container: profileOwnerInfo?.container ?? null,
						context:
							profileOwnerInfo?.dockerContext ?? profileState?.dockerContext,
						note: profileMembers.length
							? `with ${profileMembers.join(", ")}`
							: "every workspace of this profile by default",
						color: groupColor(profileOwnerInfo),
					},
				]
			: []),
		...(shared && !isOwner && !inProfile
			? [
					{
						value: owner,
						title: `${names[owner] ?? "Another workspace"}'s container`,
						container: info?.container ?? null,
						context: info?.dockerContext,
						note: membersNote(info, owner),
						color: groupColor(info),
					},
				]
			: []),
		{
			value: "",
			...(inProfile
				? { title: "A container of its own", ...newContainer }
				: shared && isOwner
					? {
							title: "Its own container, shared",
							container: info?.container ?? null,
							context: info?.dockerContext,
							note: `with ${others.join(", ")}`,
							color: groupColor(info),
						}
					: shared || !enabled
						? { title: "A container of its own", ...newContainer }
						: {
								title: "Its own container",
								container: info?.container ?? null,
								context: info?.dockerContext,
								color: null,
							}),
		},
		...(shared && isOwner && !inProfile
			? [
					{
						value: "leave",
						title: "A new container of its own",
						...newContainer,
					},
				]
			: []),
		...choices
			.filter((w) => w.id !== owner)
			.map((w) => ({
				value: w.id,
				title: `${w.name}'s container`,
				container: infos[w.id]?.container ?? null,
				context: infos[w.id]?.dockerContext,
				note: membersNote(infos[w.id], w.id),
				color: groupColor(infos[w.id]),
			})),
	];
	const chooseRunIn = (value: string) =>
		onDraftRunIn(value === runInCurrent ? undefined : value);
	const runInPending =
		draftRunIn === undefined
			? null
			: runInTarget(draftRunIn) === null
				? `The workspace leaves the ${inProfile ? "Profile" : "shared"} container when you press Done.`
				: draftRunIn === PROFILE_CONTAINER
					? "The workspace moves into the Profile container when you press Done."
					: `The workspace moves into ${names[draftRunIn] ?? "that workspace"}'s container when you press Done.`;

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

			{info && shown && (shared || runInOptions.length > 1) && (
				<div data-run-in className="flex flex-col" style={{ gap: 6 }}>
					<span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
						Run in
					</span>
					<RunInPicker
						choices={runInOptions}
						value={runInValue}
						onChange={chooseRunIn}
						disabled={busy}
					/>
					{shared && (
						<span
							data-shared-with
							style={{
								fontSize: 11.5,
								lineHeight: 1.45,
								color: "var(--fg-secondary)",
							}}
						>
							{inProfile ? "In the Profile container with" : "Shared with"}{" "}
							{others.join(", ")}. Its firewall, port forwards and copy switches
							apply to all of them, from any of their settings.
							{info.ownSetupUnused &&
								" This workspace's own dev container setup is not used while it shares."}
						</span>
					)}
					{info.needsRestart && (
						<span
							role="status"
							style={{ fontSize: 12, color: "var(--warning)" }}
						>
							The container was made before this workspace joined. Restart it
							from this workspace's panel to add its folder.
						</span>
					)}
				</div>
			)}

			{info && shown && !shared && runInOptions.length === 1 && (
				<span
					data-run-in-hint
					style={{
						fontSize: 11.5,
						lineHeight: 1.45,
						color: "var(--fg-secondary)",
					}}
				>
					To share a container with another workspace of this profile, turn on
					Run in container for that workspace first.
				</span>
			)}

			{runInPending && shown && (
				<span
					data-run-in-pending
					role="status"
					style={{ fontSize: 12, color: "var(--fg-primary)" }}
				>
					{runInPending}
				</span>
			)}

			{changing && !(runInPending && shown) && (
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
						{info.dockerContext && (
							<Row label="Docker">
								<span data-docker-context>
									{info.dockerContext}
									{contextElsewhere(info) && (
										<span style={{ color: "var(--fg-secondary)" }}>
											{" "}
											(new containers are made on {info.contextInUse}; Reset
											container to move it)
										</span>
									)}
								</span>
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
								Each time it starts, the skills in ~/.agents/skills, and in
								Claude Code's and Lumo Code's own skills folders, are copied in,
								so updates here reach it.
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
					message={`This removes the container and its home folder${shared ? `, for every workspace in it (this one, ${others.join(", ")})` : ""}: anything installed there, agent sessions and copied skills. Your project ${shared ? "folders are" : "folder is"} never touched. It is built again${info?.contextInUse ? ` on ${info.contextInUse}` : ""} the next time this workspace opens.`}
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

/**
 * The confirm Workspace settings shows on Done when **Run in** changed: what
 * joining another Workspace's container, or leaving a shared one, deletes,
 * changes and restarts (ADR-0084).
 */
export function RunInConfirm({
	workspaceId,
	draft,
	onConfirm,
	onCancel,
}: {
	workspaceId: string;
	draft: string;
	onConfirm: () => void;
	onCancel: () => void;
}) {
	const info = useContainerInfo(workspaceId);
	const infos = useContainerStore((s) => s.byWorkspace);
	const work = useWorkWorkspaces();
	const names: Record<string, string> = {};
	for (const w of work) names[w.id] = w.name;
	const enabled = !!info?.enabled;
	const shared = isShared(info);
	const target = runInTarget(draft);
	const self = work.find((w) => w.id === workspaceId);
	// The Profile container's owner, when this Window knows it: of this
	// Workspace's own Profile and Host.
	const profileOwner =
		target === PROFILE_CONTAINER
			? (Object.values(infos).find((i) => {
					const w = work.find((x) => x.id === i.workspaceId);
					return (
						i.profileContainer &&
						ownerOf(i) === i.workspaceId &&
						w?.profileId === self?.profileId &&
						(w?.joined?.hostId ?? null) === (self?.joined?.hostId ?? null)
					);
				})?.workspaceId ?? null)
			: null;
	const ownerId = target === PROFILE_CONTAINER ? profileOwner : target;

	if (target === null) {
		const isOwner = info ? ownerOf(info) === workspaceId : true;
		const others = info ? otherMemberNames(info, names) : [];
		const which = info?.profileContainer ? "Profile" : "shared";
		const passesOn = info?.profileContainer
			? others.length
				? ""
				: ", which waits for the next workspace"
			: isOwner
				? `, which passes on to ${others[0] ?? "the others"}`
				: "";
		return (
			<SharedRestartConfirm
				title={`Leave the ${which} container?`}
				message={`This workspace gets a new container of its own, built when it next starts, with the same firewall and port forwards. Its terminals restart there and its agents start fresh: their sessions and sign-ins stay in the ${which} container${passesOn}. The others keep running.`}
				confirmLabel="Leave container"
				workspaceIds={[workspaceId]}
				names={names}
				onConfirm={onConfirm}
				onCancel={onCancel}
			/>
		);
	}

	const name =
		target === PROFILE_CONTAINER
			? "the Profile"
			: (names[ownerId ?? ""] ?? "that workspace");
	const ownerInfo = ownerId ? infos[ownerId] : undefined;
	const firewallDiffers =
		enabled &&
		!!ownerInfo &&
		JSON.stringify(ownerInfo.firewall ?? null) !==
			JSON.stringify(info?.firewall ?? null);
	const remade = ownerInfo?.phase === "ready";
	return (
		<SharedRestartConfirm
			title={
				target === PROFILE_CONTAINER
					? "Run in the Profile container?"
					: `Run in ${name}'s container?`
			}
			message={[
				enabled && !shared
					? "This workspace's own container and its home folder are deleted: anything installed there, sign-ins and agent sessions."
					: null,
				`Its terminals then run in ${target === PROFILE_CONTAINER ? "the Profile container" : `${name}'s container`}${ownerInfo?.container ? ` (${ownerInfo.container})` : ""}, which sees this folder too.`,
				firewallDiffers
					? `It uses ${name}'s firewall and port forwards instead of its own.`
					: null,
				remade
					? "That container is made again with this folder, so the terminals below restart. Agents in it resume their sessions; this workspace's agents start fresh."
					: null,
			]
				.filter(Boolean)
				.join(" ")}
			confirmLabel="Join container"
			confirmVariant={enabled && !shared ? "danger" : "default"}
			workspaceIds={[
				workspaceId,
				...(remade && ownerInfo
					? (ownerInfo.members ?? [ownerInfo.workspaceId])
					: []),
			]}
			names={names}
			onConfirm={onConfirm}
			onCancel={onCancel}
		/>
	);
}

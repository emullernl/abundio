import { AnimatePresence, motion, useReducedMotion } from "framer-motion";
import { Boxes, CornerDownLeft } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useProfileContainer } from "../hooks/useProfileContainer";
import { useWorkWorkspaces } from "../hooks/useWorkWorkspaces";
import {
	FallbackAgentIcon,
	getAgentIconComponent,
	TerminalBrandIcon,
} from "../lib/agentIcons";
import {
	type FolderCheck,
	profileContainersApi,
	workspaces as workspacesApi,
} from "../lib/ipc";
import { enableFailureText } from "../lib/profileContainer";
import { LOCAL_MACHINE, lastPart, usedFolderNames } from "../lib/remoteFolders";
import {
	groupColor,
	PROFILE_CONTAINER,
	runInChoices,
} from "../lib/sharedContainer";
import type { CodingAgent, ProfilePlan } from "../lib/types";
import { folderVerdict } from "../lib/workspaceFolder";
import { isOrchestrator } from "../lib/workspaceKind";
import { useContainerStore } from "../stores/containerStore";
import {
	useAgentsForHost,
	useAgentsForWorkspace,
} from "../stores/hostAgentsStore";
import { useJoinedStore } from "../stores/joinedStore";
import { fallbackProfileId, useProfileStore } from "../stores/profileStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { DockerNote, useDockerCheck } from "./Container/DockerNote";
import { ProfileContainerEnableConfirm } from "./Container/ProfileContainerEnableConfirm";
import { RunInPicker } from "./Container/RunInPicker";
import { FolderBrowser } from "./FolderPicker";
import type { LaunchChoice } from "./LaunchPicker";
import {
	primaryButtonClass,
	secondaryButtonClass,
} from "./PromptActions/fieldStyles";
import { Select } from "./PromptActions/Select";
import { Toggle } from "./Settings/primitives";

interface NewWorkspaceDialogProps {
	isOpen: boolean;
	onClose: () => void;
	onSubmit: (args: {
		name: string;
		folderPath: string;
		choice: LaunchChoice;
		/** A Joined profile to make it in, on its Host; `null`: this Window's
		 *  own Profile (phase 10e). */
		location: { hostId: string; profileId: string } | null;
		/** A **Container workspace** from the start (ABIO-16). */
		container: boolean;
		/** Run in this Workspace's container (**Shared container**,
		 *  ADR-0084); `null`: a container of its own. */
		containerOwner: string | null;
		/** The **Recent folders** key of the machine it is on (ABIO-29). */
		machine: string;
	}) => void;
}

interface Option {
	key: string;
	label: string;
	commandHint: string;
	choice: LaunchChoice;
}

/** Tiles per row in the Launch with grid. */
const GRID_COLUMNS = 4;

export function NewWorkspaceDialog({
	isOpen,
	onClose,
	onSubmit,
}: NewWorkspaceDialogProps) {
	// Where it goes (phase 10e): this Window's own Profile, or a Joined
	// profile whose Host is connected. "" is the Window's own.
	const joinedEntries = useJoinedStore((s) => s.entries);
	const joinedLinks = useJoinedStore((s) => s.links);
	const locations = joinedEntries.filter(
		(e) => joinedLinks[e.hostId]?.state === "online",
	);
	const [locationHost, setLocationHost] = useState("");
	const location = locations.find((e) => e.hostId === locationHost) ?? null;
	/** A Remote profile's Window lives on its Host: it browses there. */
	const remote = useProfileStore((s) => s.remote);
	const showLocation = locations.length > 0 && !remote;
	// The machine the Folder picker browses, as Recent folders know it.
	const machine = location?.hostId ?? remote?.hostId ?? LOCAL_MACHINE;
	// The Agents of where it goes: the Window's own, or that Host's.
	const ownAgents = useAgentsForWorkspace(null);
	const locationAgents = useAgentsForHost(location?.hostId ?? null);
	const agents = location ? locationAgents : ownAgents;
	const containerRef = useRef<HTMLDivElement>(null);
	const gridRef = useRef<HTMLDivElement>(null);
	const locationRef = useRef<HTMLButtonElement>(null);

	// Folders already holding a Workspace of the Profile it goes into.
	const workspaces = useWorkspaceStore((s) => s.workspaces);
	const used = useMemo(
		() =>
			usedFolderNames(
				workspaces.filter(
					(w) =>
						!isOrchestrator(w) &&
						(location ? w.joined?.hostId === location.hostId : !w.joined),
				),
			),
		[workspaces, location],
	);

	const [name, setName] = useState("");
	const [folderPath, setFolderPath] = useState("");
	// What the chosen folder meets: another Workspace of this Profile there,
	// an Orchestrator folder, other Profiles' Workspaces.
	const [check, setCheck] = useState<FolderCheck | null>(null);
	const verdict = folderVerdict(check);
	useEffect(() => {
		setCheck(null);
		if (!folderPath) return;
		let live = true;
		workspacesApi
			.folderCheck(
				folderPath,
				location?.remoteProfileId ?? fallbackProfileId(),
				location?.hostId ?? null,
			)
			.then((c) => live && setCheck(c))
			.catch(() => {});
		return () => {
			live = false;
		};
	}, [folderPath, location?.remoteProfileId, location?.hostId]);
	const [selectedIndex, setSelectedIndex] = useState(0);
	const [container, setContainer] = useState(false);
	// "": a container of its own; else the Workspace whose container it joins.
	const [containerOwner, setContainerOwner] = useState("");
	const containerInfos = useContainerStore((s) => s.byWorkspace);
	// Never a Removing worktree, nor the Orchestrator.
	const work = useWorkWorkspaces();
	const runIn = useMemo(
		() =>
			runInChoices(
				null,
				"profile",
				work
					.filter((w) =>
						location ? w.joined?.hostId === location.hostId : !w.joined,
					)
					.map((w) => ({ id: w.id, name: w.name, profileId: "profile" })),
				containerInfos,
			),
		[work, location, containerInfos],
	);
	const joining = runIn.find((w) => w.id === containerOwner) ?? null;
	const joiningInfo = joining ? containerInfos[joining.id] : undefined;
	// **Profile container** (ADR-0086): while its Profile's switch is on, a
	// new Workspace goes into it unless the user picks otherwise.
	const [profileReload, setProfileReload] = useState(0);
	const reduceMotion = useReducedMotion();
	const profileState = useProfileContainer(
		isOpen ? (location?.remoteProfileId ?? fallbackProfileId()) : null,
		location?.hostId ?? null,
		profileReload,
	);
	const profileOn = !!profileState?.enabled;
	const intoProfile = profileOn && containerOwner === PROFILE_CONTAINER;
	// Whether the user changed the container choice: then the default no
	// longer follows the Profile's switch.
	const containerTouchedRef = useRef(false);
	useEffect(() => {
		if (!isOpen || containerTouchedRef.current) return;
		setContainer(profileOn);
		setContainerOwner(profileOn ? PROFILE_CONTAINER : "");
	}, [isOpen, profileOn]);
	// Turning the Profile's switch on from here (ADR-0086): the same one
	// confirmation as Settings ▸ Containers, then this Workspace goes in too.
	const [profilePlan, setProfilePlan] = useState<ProfilePlan | null>(null);
	const [profileBusy, setProfileBusy] = useState(false);
	const [profileNote, setProfileNote] = useState<string | null>(null);
	const askProfileContainer = () => {
		if (!profileState) return;
		setProfileBusy(true);
		setProfileNote(null);
		profileContainersApi
			.plan(profileState.profileId, location?.hostId ?? null)
			.then(setProfilePlan)
			.catch((e) => setProfileNote(String(e)))
			.finally(() => setProfileBusy(false));
	};
	const turnOnProfileContainer = async (plan: ProfilePlan) => {
		if (!profileState) return;
		setProfilePlan(null);
		setProfileBusy(true);
		try {
			const done = await profileContainersApi.enable(
				profileState.profileId,
				location?.hostId ?? null,
			);
			setProfileNote(enableFailureText(plan, done));
			containerTouchedRef.current = false;
		} catch (e) {
			setProfileNote(String(e));
		} finally {
			setProfileBusy(false);
			setProfileReload((n) => n + 1);
		}
	};
	const chooseContainer = (on: boolean) => {
		containerTouchedRef.current = true;
		setContainer(on);
	};
	const chooseContainerOwner = (value: string) => {
		containerTouchedRef.current = true;
		setContainerOwner(value);
	};
	// Asked once the switch is on: whether this Host can run containers.
	const docker = useDockerCheck(
		location?.remoteProfileId ?? fallbackProfileId(),
		location?.hostId ?? null,
		container,
	);
	// Whether the user typed the Name: then a new pick leaves it alone.
	const nameDirtyRef = useRef(false);

	const options: Option[] = useMemo(() => {
		const list: Option[] = [
			{
				key: "__terminal__",
				label: "Terminal",
				commandHint: "shell",
				choice: { kind: "terminal" },
			},
		];
		for (const agent of agents.filter((a) => a.enabled)) {
			list.push({
				key: agent.id,
				label: agent.name,
				commandHint: [agent.command, ...(agent.args ?? [])].join(" "),
				choice: { kind: "agent", agent },
			});
		}
		return list;
	}, [agents]);

	// Reset state on open
	useEffect(() => {
		if (isOpen) {
			setName("");
			setFolderPath("");
			setSelectedIndex(0);
			setContainer(false);
			setContainerOwner("");
			containerTouchedRef.current = false;
			setProfilePlan(null);
			setProfileNote(null);
			setLocationHost("");
			nameDirtyRef.current = false;
			// With a Location to ask, it takes focus; else the Folder picker
			// does (its autoFocus). Either way focus is inside the dialog, so
			// its keys never reach the terminal behind it.
			requestAnimationFrame(() => {
				if (locationRef.current) locationRef.current.focus();
				else if (!containerRef.current?.contains(document.activeElement)) {
					containerRef.current?.focus();
				}
			});
		}
	}, [isOpen]);

	const isValid =
		name.trim().length > 0 &&
		folderPath.length > 0 &&
		!verdict.blocked &&
		selectedIndex >= 0 &&
		selectedIndex < options.length;

	const submit = () => {
		if (!isValid) return;
		const opt = options[selectedIndex];
		onSubmit({
			name: name.trim(),
			folderPath,
			choice: opt.choice,
			location: location
				? { hostId: location.hostId, profileId: location.remoteProfileId }
				: null,
			container,
			containerOwner:
				container && intoProfile
					? PROFILE_CONTAINER
					: container && joining
						? joining.id
						: null,
			machine,
		});
		onClose();
	};

	/** The Folder picker's pick: the Name follows it until the user types. */
	const takeFolder = useCallback((path: string | null) => {
		setFolderPath(path ?? "");
		if (!nameDirtyRef.current) setName(path ? lastPart(path) : "");
	}, []);

	const moveTile = (to: number) => {
		const i = Math.max(0, Math.min(options.length - 1, to));
		setSelectedIndex(i);
		gridRef.current
			?.querySelector<HTMLButtonElement>(`[data-tile-index="${i}"]`)
			?.focus();
	};

	const onGridKeyDown = (e: React.KeyboardEvent) => {
		const step: Record<string, number> = {
			ArrowLeft: -1,
			ArrowRight: 1,
			ArrowUp: -GRID_COLUMNS,
			ArrowDown: GRID_COLUMNS,
		};
		const d = step[e.key];
		if (d === undefined) return;
		e.preventDefault();
		moveTile(selectedIndex + d);
	};

	const onContainerKeyDown = (e: React.KeyboardEvent) => {
		// Keystrokes never reach the terminal behind the dialog.
		e.stopPropagation();
		if (e.key === "Escape") {
			onClose();
			return;
		}
		if (e.key === "Enter") {
			// A button other than a Launch tile does its own thing on Enter.
			const t = e.target as HTMLElement;
			if (t.tagName === "BUTTON" && !t.dataset.tileIndex) return;
			e.preventDefault();
			submit();
		}
	};

	const selected = options[selectedIndex];

	return (
		<>
			<AnimatePresence>
				{isOpen && (
					<motion.div
						role="presentation"
						className="fixed inset-0 z-[200] flex items-center justify-center"
						initial={{ opacity: 0 }}
						animate={{ opacity: 1 }}
						exit={{ opacity: 0 }}
						transition={{ duration: 0.15 }}
						style={{
							backgroundColor: "rgba(0,0,0,0.55)",
							backdropFilter: "var(--dialog-backdrop-filter)",
							WebkitBackdropFilter: "var(--dialog-backdrop-filter)",
						}}
						onClick={onClose}
					>
						<motion.div
							ref={containerRef}
							role="dialog"
							aria-label="Create a workspace"
							tabIndex={-1}
							className="rounded-2xl overflow-hidden flex flex-col outline-none"
							initial={{ opacity: 0, scale: 0.96, y: 12 }}
							animate={{ opacity: 1, scale: 1, y: 0 }}
							exit={{ opacity: 0, scale: 0.96, y: 12 }}
							transition={{ duration: 0.18, ease: [0.2, 0, 0, 1] }}
							style={{
								width: 560,
								maxWidth: "calc(100vw - 32px)",
								maxHeight: "calc(100vh - 32px)",
								backgroundColor: "var(--bg-secondary)",
								border: "1px solid var(--border)",
								boxShadow:
									"0 40px 80px rgba(0,0,0,0.55), 0 0 0 1px rgba(255,255,255,0.04) inset",
							}}
							onClick={(e) => e.stopPropagation()}
							onKeyDown={onContainerKeyDown}
						>
							{/* Header */}
							<div
								className="flex flex-col"
								style={{ padding: "24px 32px 16px 32px" }}
							>
								<h2
									style={{
										color: "var(--fg-primary)",
										fontSize: 19,
										fontWeight: 600,
										letterSpacing: "-0.01em",
										lineHeight: 1.2,
									}}
								>
									Create a workspace
								</h2>
							</div>

							{/* Form body */}
							<div
								className="flex flex-col overflow-y-auto"
								style={{
									padding: "18px 32px 20px 32px",
									gap: 16,
									borderTop: "1px solid var(--border)",
								}}
							>
								{/* Location: only with Joined profiles to choose from */}
								{showLocation && (
									<div className="flex flex-col" style={{ gap: 6 }}>
										<span style={fieldLabelStyle}>Location</span>
										<Select
											ref={locationRef}
											aria-label="Location"
											value={locationHost}
											options={[
												{ value: "", label: "This computer" },
												...locations.map((e) => ({
													value: e.hostId,
													label: `☁ ${e.hostName} · ${e.remoteProfileName}`,
												})),
											]}
											onChange={(v) => {
												// A folder of one machine means nothing on another:
												// the picker starts over there (it is keyed by host).
												setLocationHost(v);
												takeFolder(null);
											}}
										/>
									</div>
								)}

								{/* Folder */}
								<div className="flex flex-col" style={{ gap: 6 }}>
									<span style={fieldLabelStyle}>Folder</span>
									<FolderBrowser
										key={machine}
										hostId={location?.hostId ?? null}
										machine={machine}
										used={used}
										onPick={takeFolder}
										autoFocus={!showLocation}
									/>
									{verdict.message && (
										<div
											role={verdict.blocked ? "alert" : "note"}
											data-testid="folder-verdict"
											className="flex items-center"
											style={{
												gap: 8,
												fontSize: 12,
												color: verdict.blocked
													? "var(--error)"
													: "var(--fg-secondary)",
											}}
										>
											<span>{verdict.message}</span>
											{verdict.open && (
												<button
													type="button"
													className={secondaryButtonClass}
													style={{
														fontSize: 11,
														padding: "2px 8px",
														borderRadius: 5,
													}}
													onClick={() => {
														const id = verdict.open?.id;
														onClose();
														if (id) {
															useWorkspaceStore
																.getState()
																.beginWorkspaceSwitch(id);
														}
													}}
												>
													Open {verdict.open.name}
												</button>
											)}
										</div>
									)}
								</div>

								{/* Name */}
								<div className="flex flex-col" style={{ gap: 6 }}>
									<label htmlFor="nw-name" style={fieldLabelStyle}>
										Name
									</label>
									<input
										id="nw-name"
										type="text"
										value={name}
										placeholder="Named after the folder"
										onChange={(e) => {
											nameDirtyRef.current = e.target.value.length > 0;
											setName(e.target.value);
										}}
										style={inputStyle}
									/>
								</div>

								{/* Where its terminals run (ABIO-16) */}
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
										checked={container}
										onChange={chooseContainer}
										ariaLabel="Run in container"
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
											Terminals and agents run in a Docker container that sees
											only this folder. Uses the project's dev container if it
											has one.
										</span>
									</div>
								</div>

								{container && profileState && !profileOn && (
									<motion.div
										data-profile-container-offer
										className="flex items-center rounded-lg"
										initial={reduceMotion ? false : { opacity: 0, y: -4 }}
										animate={{ opacity: 1, y: 0 }}
										transition={{ duration: 0.2, ease: [0.2, 0, 0, 1] }}
										style={{
											gap: 12,
											padding: "10px 12px",
											border:
												"1px solid color-mix(in srgb, var(--accent) 45%, var(--border))",
											backgroundColor:
												"color-mix(in srgb, var(--accent) 9%, var(--bg-primary))",
										}}
									>
										<span
											aria-hidden
											className="flex items-center justify-center rounded-md"
											style={{
												width: 30,
												height: 30,
												flexShrink: 0,
												color: "var(--accent)",
												backgroundColor:
													"color-mix(in srgb, var(--accent) 18%, transparent)",
											}}
										>
											<Boxes size={17} strokeWidth={1.75} />
										</span>
										<div
											className="flex flex-col flex-1 min-w-0"
											style={{ gap: 2 }}
										>
											<span
												style={{
													fontSize: 12.5,
													fontWeight: 600,
													color: "var(--fg-primary)",
												}}
											>
												{`Put every workspace of profile '${profileState.profileName}' in one container`}
											</span>
											<span
												style={{
													fontSize: 11,
													lineHeight: 1.4,
													color: "var(--fg-secondary)",
												}}
											>
												Agents sign in once, and tools and services are shared
												by all your workspaces.
											</span>
										</div>
										<button
											type="button"
											className={`${primaryButtonClass} rounded-md`}
											style={{
												flexShrink: 0,
												fontSize: 12,
												height: 26,
												padding: "0 12px",
												color: "white",
												backgroundColor: "var(--accent)",
											}}
											disabled={profileBusy}
											onClick={askProfileContainer}
										>
											{profileBusy ? "Checking…" : "Turn on…"}
										</button>
									</motion.div>
								)}
								{container && profileNote && (
									<span
										role="alert"
										style={{ fontSize: 11, color: "var(--error)" }}
									>
										{profileNote}
									</span>
								)}

								{container && (runIn.length > 0 || profileOn) && (
									<div data-run-in className="flex flex-col" style={{ gap: 6 }}>
										<span style={fieldLabelStyle}>Run in</span>
										<RunInPicker
											value={
												intoProfile
													? PROFILE_CONTAINER
													: joining
														? joining.id
														: ""
											}
											onChange={chooseContainerOwner}
											choices={[
												...(profileOn
													? [
															{
																value: PROFILE_CONTAINER,
																title: "Profile container",
																container: null,
																context: profileState?.dockerContext,
																note: profileState?.members.length
																	? `with ${profileState.members.join(", ")}`
																	: "every workspace of this profile by default",
															},
														]
													: []),
												{
													value: "",
													title: "A container of its own",
													container: null,
												},
												...runIn.map((w) => {
													const i = containerInfos[w.id];
													const also = (i?.members ?? [])
														.filter((id) => id !== w.id)
														.map(
															(id) =>
																work.find((x) => x.id === id)?.name ??
																"a workspace of another window",
														);
													return {
														value: w.id,
														title: `${w.name}'s container`,
														container: i?.container ?? null,
														context: i?.dockerContext,
														note: also.length
															? `also ${also.join(", ")}`
															: undefined,
														color: groupColor(i),
													};
												}),
											]}
										/>
										{intoProfile && (
											<span
												data-profile-container-note
												style={{
													fontSize: 11,
													lineHeight: 1.4,
													color: "var(--fg-secondary)",
												}}
											>
												{profileState?.phase === "ready"
													? "It shares the Profile container's tools, sign-ins and services. That container is running: restart it from this workspace's panel to add this folder."
													: "It shares the Profile container's tools, sign-ins and services, and sees this folder too."}
											</span>
										)}
										{joining && !intoProfile && (
											<span
												style={{
													fontSize: 11,
													lineHeight: 1.4,
													color: "var(--fg-secondary)",
												}}
											>
												{joiningInfo?.phase === "ready"
													? `It shares ${joining.name}'s tools, sign-ins and services. That container is made again with this folder, so the terminals of every workspace in it restart; agents resume their sessions.`
													: `It shares ${joining.name}'s tools, sign-ins and services, and sees this folder too.`}
											</span>
										)}
									</div>
								)}

								{container && <DockerNote check={docker} />}

								{/* Launch with */}
								<div className="flex flex-col" style={{ gap: 6 }}>
									<span style={fieldLabelStyle}>Launch with</span>
									<div
										ref={gridRef}
										role="radiogroup"
										aria-label="Launch with"
										className="grid"
										style={{
											gridTemplateColumns: `repeat(${GRID_COLUMNS}, minmax(0, 1fr))`,
											gap: 6,
										}}
										onKeyDown={onGridKeyDown}
									>
										{options.map((opt, idx) => {
											const isTerminal = opt.choice.kind === "terminal";
											const isSelected = idx === selectedIndex;
											const AgentBrand =
												opt.choice.kind === "agent"
													? getAgentIconComponent(
															(opt.choice.agent as CodingAgent).id,
														)
													: undefined;
											return (
												// biome-ignore lint/a11y/useSemanticElements: a tile, not a native radio
												<button
													type="button"
													key={opt.key}
													role="radio"
													aria-checked={isSelected}
													data-tile-index={idx}
													tabIndex={isSelected ? 0 : -1}
													title={opt.label}
													onClick={() => setSelectedIndex(idx)}
													onDoubleClick={() => {
														setSelectedIndex(idx);
														submit();
													}}
													className={`flex flex-col items-center justify-center rounded-lg cursor-pointer transition-colors ${
														isSelected ? "" : "hover:bg-[var(--bg-tertiary)]"
													}`}
													style={{
														height: 62,
														gap: 5,
														padding: "0 6px",
														backgroundColor: isSelected
															? "color-mix(in srgb, var(--accent) 16%, var(--bg-primary))"
															: "var(--bg-primary)",
														border: `1px solid ${
															isSelected
																? "color-mix(in srgb, var(--accent) 60%, var(--border))"
																: "var(--border)"
														}`,
														color: isSelected
															? "var(--fg-primary)"
															: "var(--fg-secondary)",
													}}
												>
													{isTerminal ? (
														<TerminalBrandIcon size={22} />
													) : AgentBrand ? (
														<AgentBrand size={20} />
													) : (
														<FallbackAgentIcon
															size={18}
															strokeWidth={1.8}
															style={{ color: "var(--fg-secondary)" }}
														/>
													)}
													<span
														className="truncate"
														style={{
															fontSize: 11.5,
															fontWeight: 550,
															maxWidth: "100%",
														}}
													>
														{opt.label}
													</span>
												</button>
											);
										})}
									</div>
									{selected && (
										<span
											className="truncate"
											data-testid="launch-command"
											style={{
												fontSize: 11,
												color: "var(--fg-secondary)",
												fontFamily:
													"var(--font-mono, ui-monospace, SFMono-Regular, monospace)",
											}}
										>
											$ {selected.commandHint}
										</span>
									)}
								</div>
							</div>

							{/* Footer */}
							<div
								className="flex items-center"
								style={{
									padding: "12px 20px 12px 28px",
									gap: 22,
									borderTop: "1px solid var(--border)",
									backgroundColor:
										"color-mix(in srgb, var(--bg-primary) 55%, var(--bg-secondary))",
									color: "var(--fg-secondary)",
									fontSize: 11,
								}}
							>
								<span className="flex items-center" style={{ gap: 6 }}>
									<kbd style={kbdStyle}>Esc</kbd>
									<span style={{ marginLeft: 2 }}>Close</span>
								</span>
								<span className="flex items-center" style={{ gap: 6 }}>
									<kbd style={kbdStyle}>↑</kbd>
									<kbd style={kbdStyle}>↓</kbd>
									<span style={{ marginLeft: 2 }}>Folders</span>
								</span>
								<button
									type="button"
									onClick={submit}
									disabled={!isValid}
									className="flex items-center transition-opacity"
									style={{
										marginLeft: "auto",
										gap: 8,
										padding: "7px 14px",
										borderRadius: 6,
										backgroundColor: isValid
											? "var(--accent)"
											: "color-mix(in srgb, var(--accent) 30%, transparent)",
										color: "#fff",
										fontSize: 12,
										fontWeight: 600,
										letterSpacing: "0.01em",
										cursor: isValid ? "pointer" : "not-allowed",
										opacity: isValid ? 1 : 0.6,
										border: "none",
									}}
								>
									<span>Create</span>
									<CornerDownLeft size={13} />
								</button>
							</div>
						</motion.div>
					</motion.div>
				)}
			</AnimatePresence>
			{isOpen && profilePlan && profileState && (
				<ProfileContainerEnableConfirm
					profileName={profileState.profileName}
					plan={profilePlan}
					onCancel={() => setProfilePlan(null)}
					onConfirm={() => void turnOnProfileContainer(profilePlan)}
				/>
			)}
		</>
	);
}

const fieldLabelStyle: React.CSSProperties = {
	fontSize: 10.5,
	fontWeight: 600,
	letterSpacing: "0.1em",
	textTransform: "uppercase",
	color: "var(--fg-secondary)",
};

const inputStyle: React.CSSProperties = {
	width: "100%",
	height: 36,
	padding: "0 12px",
	borderRadius: 8,
	border: "1px solid var(--border)",
	backgroundColor: "var(--bg-primary)",
	color: "var(--fg-primary)",
	fontSize: 13,
	outline: "none",
};

const kbdStyle: React.CSSProperties = {
	display: "inline-flex",
	alignItems: "center",
	justifyContent: "center",
	minWidth: 20,
	height: 20,
	padding: "0 6px",
	borderRadius: 5,
	border: "1px solid var(--border)",
	backgroundColor: "var(--bg-tertiary)",
	color: "var(--fg-primary)",
	fontSize: 10,
	fontFamily: "var(--font-mono, ui-monospace, SFMono-Regular, monospace)",
	boxShadow: "0 1px 0 rgba(0,0,0,0.35), inset 0 -1px 0 rgba(0,0,0,0.25)",
};

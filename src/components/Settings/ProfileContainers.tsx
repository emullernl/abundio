import { useCallback, useEffect, useState } from "react";
import { containersApi, profileContainersApi } from "../../lib/ipc";
import {
	enableMessage,
	leftOutLine,
	moveLine,
	profileStateLine,
} from "../../lib/profileContainer";
import type {
	DockerCheck,
	ProfileContainerOff,
	ProfileContainerState,
	ProfilePlan,
} from "../../lib/types";
import { ConfirmDialog } from "../ConfirmDialog";
import { dockerNoteText } from "../Container/DockerNote";
import { SectionLabel, Toggle } from "./primitives";

/** How the block reaches its Host: this computer, or the picked one. */
export interface ProfileContainerCalls {
	list: () => Promise<ProfileContainerState[]>;
	plan: (profileId: string) => Promise<ProfilePlan>;
	enable: (profileId: string) => Promise<ProfilePlan>;
	disable: (profileId: string, mode: ProfileContainerOff) => Promise<string[]>;
	dockerCheck: (profileId: string) => Promise<DockerCheck>;
}

export const localProfileContainerCalls: ProfileContainerCalls = {
	list: () => profileContainersApi.list(),
	plan: (id) => profileContainersApi.plan(id),
	enable: (id) => profileContainersApi.enable(id),
	disable: (id, mode) => profileContainersApi.disable(id, mode),
	dockerCheck: (id) => containersApi.dockerCheck(id),
};

const listStyle = {
	gap: 2,
	marginTop: 8,
	paddingLeft: 16,
	fontSize: 12,
	listStyle: "disc",
	color: "var(--fg-secondary)",
} as const;

type Pending =
	| { kind: "on"; profile: ProfileContainerState; plan: ProfilePlan }
	| { kind: "off"; profile: ProfileContainerState };

/**
 * Settings ▸ Containers: **Run all Workspaces in one container**, one switch
 * per Profile of this Host (ADR-0086). Switching on asks first, listing the
 * Workspaces that move and the terminals that restart; switching off asks
 * whether to keep the container as an ordinary shared one or take everything
 * out and delete it.
 */
export function ProfileContainers({ calls }: { calls: ProfileContainerCalls }) {
	const [profiles, setProfiles] = useState<ProfileContainerState[] | null>(
		null,
	);
	const [docker, setDocker] = useState<DockerCheck | null>(null);
	const [pending, setPending] = useState<Pending | null>(null);
	const [offMode, setOffMode] = useState<ProfileContainerOff>("keep");
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string | null>(null);

	const load = useCallback(async () => {
		try {
			const list = await calls.list();
			setProfiles(Array.isArray(list) ? list : []);
			setError(null);
			const first = list[0]?.profileId;
			if (first) {
				calls
					.dockerCheck(first)
					.then(setDocker)
					.catch(() => setDocker(null));
			}
		} catch (e) {
			setProfiles([]);
			setError(String(e));
		}
	}, [calls]);

	useEffect(() => {
		void load();
		const off = profileContainersApi.onChanged(() => void load());
		return () => {
			void off.then((f) => f());
		};
	}, [load]);

	const run = async (work: () => Promise<string | null>) => {
		setBusy(true);
		setError(null);
		let note: string | null = null;
		try {
			note = await work();
		} catch (e) {
			note = String(e);
		} finally {
			setBusy(false);
			setPending(null);
			await load();
			if (note) setError(note);
		}
	};

	/** Switch on, and say which Workspaces could not move after all. */
	const enable = async (p: ProfileContainerState, planned: ProfilePlan) => {
		const done = await calls.enable(p.profileId);
		const expected = new Set(planned.leftOut.map((w) => w.workspaceId));
		const failed = (done?.leftOut ?? []).filter(
			(w) => !expected.has(w.workspaceId),
		);
		return failed.length
			? `Some workspaces could not move and stay on the host: ${failed.map(leftOutLine).join("; ")}`
			: null;
	};

	const flip = (p: ProfileContainerState, on: boolean) => {
		setError(null);
		if (!on) {
			setOffMode("keep");
			setPending({ kind: "off", profile: p });
			return;
		}
		setBusy(true);
		calls
			.plan(p.profileId)
			.then((plan) => setPending({ kind: "on", profile: p, plan }))
			.catch((e) => setError(String(e)))
			.finally(() => setBusy(false));
	};

	const dockerText = dockerNoteText(docker);

	return (
		<div data-profile-containers className="flex-shrink-0">
			<SectionLabel>Run all workspaces in one container</SectionLabel>
			<p
				style={{
					fontSize: 12,
					color: "var(--fg-secondary)",
					marginBottom: 12,
					lineHeight: 1.5,
					maxWidth: 520,
				}}
			>
				Every workspace of a profile runs in one Profile container, so agents
				sign in once and tools, sign-ins and services are shared. New workspaces
				go into it by default. A workspace can still get a container of its own,
				or none, in its settings.
			</p>
			{dockerText && (
				<p
					role="status"
					style={{
						fontSize: 12,
						color: "var(--warning)",
						marginBottom: 10,
						maxWidth: 520,
					}}
				>
					{dockerText.title}: containers won't start until it runs.
				</p>
			)}
			<div className="flex flex-col" style={{ gap: 6, maxWidth: 560 }}>
				{(profiles ?? []).map((p) => (
					<div
						key={p.profileId}
						data-profile-container-row
						className="flex items-center rounded-lg"
						style={{
							gap: 12,
							padding: "10px 12px",
							border: "1px solid var(--border)",
							backgroundColor: "var(--bg-primary)",
						}}
					>
						<Toggle
							checked={p.enabled}
							onChange={(on) => flip(p, on)}
							ariaLabel={`Run all of ${p.profileName}'s workspaces in one container`}
							disabled={busy}
						/>
						<div className="flex flex-col min-w-0" style={{ gap: 2 }}>
							<span style={{ fontSize: 13, color: "var(--fg-primary)" }}>
								{p.profileName}
							</span>
							<span style={{ fontSize: 11, color: "var(--fg-secondary)" }}>
								{profileStateLine(p)}
							</span>
						</div>
					</div>
				))}
				{profiles && profiles.length === 0 && !error && (
					<span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
						This host has no profiles.
					</span>
				)}
			</div>
			{error && (
				<span role="alert" style={{ fontSize: 11.5, color: "var(--error)" }}>
					{error}
				</span>
			)}

			{pending?.kind === "on" && (
				<ConfirmDialog
					title={`Run all of ${pending.profile.profileName}'s workspaces in one container?`}
					message={enableMessage(pending.plan)}
					confirmLabel="Turn on"
					onCancel={() => setPending(null)}
					onConfirm={() =>
						void run(() => enable(pending.profile, pending.plan))
					}
					details={
						<div data-profile-plan>
							{pending.plan.moves.length > 0 && (
								<ul className="flex flex-col" style={listStyle}>
									{pending.plan.moves.map((w) => (
										<li key={w.workspaceId}>{moveLine(w)}</li>
									))}
								</ul>
							)}
							{pending.plan.leftOut.length > 0 && (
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
										{pending.plan.leftOut.map((w) => (
											<li key={w.workspaceId}>{leftOutLine(w)}</li>
										))}
									</ul>
								</>
							)}
						</div>
					}
				/>
			)}

			{pending?.kind === "off" && (
				<ConfirmDialog
					title={`Stop running ${pending.profile.profileName}'s workspaces in one container?`}
					message="New workspaces no longer go into the Profile container. What happens to it and the workspaces in it?"
					confirmLabel="Turn off"
					confirmVariant={offMode === "removeAll" ? "danger" : "default"}
					onCancel={() => setPending(null)}
					onConfirm={() =>
						void run(async () => {
							await calls.disable(pending.profile.profileId, offMode);
							return null;
						})
					}
					details={
						<div
							role="radiogroup"
							aria-label="What happens to the Profile container"
							className="flex flex-col"
							style={{ gap: 8, marginTop: 10, fontSize: 12 }}
						>
							<OffChoice
								checked={offMode === "keep"}
								onChoose={() => setOffMode("keep")}
								title="Keep it as a shared container"
								body="Its workspaces stay in it and nothing restarts. From its next rebuild it is built like any shared container: from its first workspace's dev container setup, if that has one. An empty one is deleted."
							/>
							<OffChoice
								checked={offMode === "removeAll"}
								onChoose={() => setOffMode("removeAll")}
								title="Take every workspace out and delete it"
								body="Their terminals restart on the host and agents start fresh. The container and its home folder, with its sign-ins, are deleted."
							/>
						</div>
					}
				/>
			)}
		</div>
	);
}

function OffChoice({
	checked,
	onChoose,
	title,
	body,
}: {
	checked: boolean;
	onChoose: () => void;
	title: string;
	body: string;
}) {
	return (
		// biome-ignore lint/a11y/useSemanticElements: a row, not a native radio
		<button
			type="button"
			role="radio"
			aria-checked={checked}
			onClick={onChoose}
			className="flex flex-col text-left rounded-md"
			style={{
				gap: 2,
				padding: "8px 10px",
				border: `1px solid ${checked ? "var(--accent)" : "var(--border)"}`,
				backgroundColor: "var(--bg-primary)",
			}}
		>
			<span style={{ color: "var(--fg-primary)" }}>{title}</span>
			<span style={{ color: "var(--fg-secondary)", lineHeight: 1.4 }}>
				{body}
			</span>
		</button>
	);
}

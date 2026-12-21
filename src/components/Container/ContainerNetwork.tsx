import { useCallback, useEffect, useState } from "react";
import {
	allowBlocked,
	blockedWhen,
	PORT_POLICIES,
	withDefaults,
} from "../../lib/containerFirewall";
import { takeContainerInfo } from "../../lib/containerSync";
import { containersApi } from "../../lib/ipc";
import type {
	BlockedSite,
	ContainerInfo,
	Firewall,
	PortPolicy,
} from "../../lib/types";
import { useSettingsStore } from "../../stores/settingsStore";
import { secondaryButtonClass } from "../PromptActions/fieldStyles";
import { Select } from "../PromptActions/Select";
import { Toggle } from "../Settings/primitives";
import { FirewallEditor } from "./FirewallEditor";

/** The built-in Agents switched on, for the sites they always reach: the
 *  container's Host's, which a remote Host sends with the container (an
 *  older one does not: then this Window's). */
function useEnabledAgents(info: ContainerInfo): string[] {
	const agents = useSettingsStore((s) => s.agents);
	return (
		info.firewallAgents ??
		agents.filter((a) => a.builtin && a.enabled).map((a) => a.id)
	);
}

/**
 * Workspace settings ▸ Container ▸ Firewall (ADR-0077): the Host's default
 * or the Workspace's own **Container firewall**, and the **Blocked sites**
 * with a one-click way to let each in. Changes apply at once, to a running
 * container too.
 */
export function ContainerFirewall({ info }: { info: ContainerInfo }) {
	const agents = useEnabledAgents(info);
	const [error, setError] = useState<string | null>(null);
	const [busy, setBusy] = useState(false);
	const firewall = withDefaults(info.firewall);
	const own = !!info.firewallOwn;

	const save = async (next: Firewall | null) => {
		setBusy(true);
		setError(null);
		try {
			takeContainerInfo(
				await containersApi.setFirewall(info.workspaceId, next),
			);
		} catch (e) {
			setError(String(e));
		} finally {
			setBusy(false);
		}
	};

	return (
		<section
			data-container-firewall
			className="flex flex-col rounded-lg"
			style={{
				gap: 12,
				padding: "12px 12px 14px",
				border: "1px solid var(--border)",
				backgroundColor: "var(--bg-primary)",
			}}
		>
			<div className="flex items-center justify-between" style={{ gap: 12 }}>
				<span style={{ fontSize: 13, color: "var(--fg-primary)" }}>
					Firewall
				</span>
				<div
					className="flex items-center"
					style={{ gap: 8, fontSize: 12, color: "var(--fg-secondary)" }}
				>
					Use this computer's default
					<Toggle
						checked={!own}
						disabled={busy}
						ariaLabel="Use this computer's default firewall"
						onChange={(useDefault) => void save(useDefault ? null : firewall)}
					/>
				</div>
			</div>
			{own ? (
				<FirewallEditor
					firewall={firewall}
					agents={agents}
					disabled={busy}
					onChange={(next) => void save(next)}
				/>
			) : (
				<span
					style={{
						fontSize: 11.5,
						lineHeight: 1.45,
						color: "var(--fg-secondary)",
					}}
				>
					{firewall.mode === "open"
						? "Open: the container reaches any site."
						: firewall.mode === "block"
							? `Block list: ${firewall.block.length} site${firewall.block.length === 1 ? "" : "s"} blocked.`
							: "Allow list: only the sites the default allows."}{" "}
					Change the default in Settings ▸ Containers, or switch this off to
					give this workspace its own.
				</span>
			)}
			{firewall.mode !== "open" && info.phase === "ready" && (
				<BlockedSites
					workspaceId={info.workspaceId}
					firewall={firewall}
					canAllow={own}
					onAllow={(next) => void save(next)}
				/>
			)}
			{error && (
				<span role="alert" style={{ fontSize: 11.5, color: "var(--error)" }}>
					{error}
				</span>
			)}
		</section>
	);
}

/** The sites the container asked for and was refused, newest first. */
function BlockedSites({
	workspaceId,
	firewall,
	canAllow,
	onAllow,
}: {
	workspaceId: string;
	firewall: Firewall;
	/** Only a Workspace's own firewall is changed from here. */
	canAllow: boolean;
	onAllow: (next: Firewall) => void;
}) {
	const [sites, setSites] = useState<BlockedSite[] | null>(null);
	const load = useCallback(() => {
		containersApi
			.blockedSites(workspaceId)
			.then((list) => setSites(Array.isArray(list) ? list : []))
			.catch(() => setSites([]));
	}, [workspaceId]);
	useEffect(() => {
		load();
		const t = setInterval(load, 5000);
		return () => clearInterval(t);
	}, [load]);
	const now = Math.floor(Date.now() / 1000);
	const shown = (sites ?? []).filter((s) => allowBlocked(firewall, s.name));
	return (
		<div data-blocked-sites className="flex flex-col" style={{ gap: 6 }}>
			<span style={{ fontSize: 12, color: "var(--fg-primary)" }}>
				Recently blocked
			</span>
			{shown.length === 0 ? (
				<span style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}>
					Nothing blocked since the container started.
				</span>
			) : (
				<ul className="flex flex-col" style={{ gap: 4 }}>
					{shown.slice(0, 12).map((s) => {
						const next = allowBlocked(firewall, s.name);
						return (
							<li
								key={s.name}
								data-blocked={s.name}
								className="flex items-center"
								style={{ gap: 10, fontSize: 12 }}
							>
								<span
									className="truncate"
									style={{
										fontFamily: "var(--font-mono)",
										color: "var(--fg-primary)",
										minWidth: 0,
									}}
								>
									{s.name}
								</span>
								<span
									className="flex-shrink-0"
									style={{ fontSize: 11, color: "var(--fg-secondary)" }}
								>
									{blockedWhen(s, now)}
								</span>
								{canAllow && next && (
									<button
										type="button"
										onClick={() => onAllow(next)}
										className={`${secondaryButtonClass} rounded flex-shrink-0`}
										style={{
											padding: "2px 10px",
											fontSize: 11.5,
											marginLeft: "auto",
										}}
									>
										Allow
									</button>
								)}
							</li>
						);
					})}
				</ul>
			)}
		</div>
	);
}

/**
 * Workspace settings ▸ Container ▸ Ports: the **Port policy** for new ports
 * and a switch for each port the container listens on. A switch acts at
 * once; off also closes the port's open connections.
 */
export function ContainerPorts({ info }: { info: ContainerInfo }) {
	const [error, setError] = useState<string | null>(null);
	const policy: PortPolicy = info.portPolicy ?? "forward";
	const ports = info.ports ?? [];
	const local = new Map(
		info.forwards.map((f) => [f.containerPort, f.localPort]),
	);
	const act = async (work: () => Promise<ContainerInfo>) => {
		setError(null);
		try {
			takeContainerInfo(await work());
		} catch (e) {
			setError(String(e));
		}
	};
	const hint = PORT_POLICIES.find((p) => p.value === policy)?.hint;
	return (
		<section
			data-container-ports
			className="flex flex-col rounded-lg"
			style={{
				gap: 10,
				padding: "12px 12px 14px",
				border: "1px solid var(--border)",
				backgroundColor: "var(--bg-primary)",
			}}
		>
			<span style={{ fontSize: 13, color: "var(--fg-primary)" }}>Ports</span>
			<div className="flex items-center" style={{ gap: 10 }}>
				<span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
					New ports
				</span>
				<div style={{ width: 220 }}>
					<Select
						value={policy}
						options={PORT_POLICIES.map((p) => ({
							value: p.value,
							label: p.label,
						}))}
						onChange={(v) =>
							void act(() =>
								containersApi.setPortPolicy(info.workspaceId, v as PortPolicy),
							)
						}
					/>
				</div>
			</div>
			{hint && (
				<span style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}>
					{hint}
				</span>
			)}
			{info.phase !== "ready" ? (
				<span style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}>
					Ports show while the container runs.
				</span>
			) : ports.length === 0 ? (
				<span style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}>
					Nothing in the container listens on a port yet.
				</span>
			) : (
				<ul className="flex flex-col" style={{ gap: 6 }}>
					{ports.map((p) => {
						const lp = local.get(p.port);
						return (
							<li
								key={p.port}
								data-port={p.port}
								className="flex items-center"
								style={{ gap: 10, fontSize: 12 }}
							>
								<Toggle
									checked={p.forwarded === true}
									ariaLabel={`Forward port ${p.port}`}
									onChange={(on) =>
										void act(() =>
											containersApi.setPort(info.workspaceId, p.port, on),
										)
									}
								/>
								<span
									style={{
										fontFamily: "var(--font-mono)",
										color: "var(--fg-primary)",
									}}
								>
									{p.port}
								</span>
								<span style={{ fontSize: 11, color: "var(--fg-secondary)" }}>
									{p.forwarded === null
										? "Waiting for your answer"
										: p.forwarded
											? lp
												? `localhost:${lp}`
												: "Forwarded"
											: "Not reachable from here"}
								</span>
							</li>
						);
					})}
				</ul>
			)}
			{error && (
				<span role="alert" style={{ fontSize: 11.5, color: "var(--error)" }}>
					{error}
				</span>
			)}
		</section>
	);
}

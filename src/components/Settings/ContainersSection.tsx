import { useEffect, useState } from "react";
import type { HostCall } from "../../lib/commands";
import { withDefaults } from "../../lib/containerFirewall";
import { contextNote, dockerContextOptions } from "../../lib/containerInfo";
import { containersApi } from "../../lib/ipc";
import type { ContextUsage, DockerContext, Firewall } from "../../lib/types";
import { useSettingsHostStore } from "../../stores/settingsHostStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { FirewallEditor } from "../Container/FirewallEditor";
import { Select } from "../PromptActions/Select";
import { PerHostSection } from "./PerHostSection";
import {
	localProfileContainerCalls,
	type ProfileContainerCalls,
	ProfileContainers,
} from "./ProfileContainers";
import { SectionLabel } from "./primitives";

/**
 * The **Docker context** picker (ABIO-16): which Docker engine this Host's
 * Container workspaces use. `null` is the **Automatic context**. A context on
 * another machine is listed but cannot be picked.
 */
export function DockerContextPicker({
	value,
	onChange,
	listContexts,
	loadUsage,
}: {
	value: string | null;
	onChange: (name: string | null) => void;
	listContexts: () => Promise<DockerContext[]>;
	/** Which containers are on which context, for the note (ADR-0085). */
	loadUsage?: () => Promise<ContextUsage>;
}) {
	const [contexts, setContexts] = useState<DockerContext[] | null>(null);
	const [usage, setUsage] = useState<ContextUsage | null>(null);
	useEffect(() => {
		let live = true;
		loadUsage?.()
			.then((u) => live && setUsage(u))
			.catch(() => {});
		return () => {
			live = false;
		};
	}, [loadUsage]);
	const [error, setError] = useState<string | null>(null);
	useEffect(() => {
		let live = true;
		listContexts()
			.then((list) => live && setContexts(Array.isArray(list) ? list : []))
			.catch((e) => {
				if (!live) return;
				setContexts([]);
				setError(String(e));
			});
		return () => {
			live = false;
		};
	}, [listContexts]);

	const options = dockerContextOptions(contexts ?? []);
	// Where a new container is made: the choice, else the Automatic one.
	const inUse =
		value ?? contexts?.find((c) => c.automatic)?.name ?? usage?.inUse ?? null;
	const note = usage ? contextNote(inUse, usage.containers) : null;
	// A saved context that is gone still shows, so the choice is not lost.
	if (value && !options.some((o) => o.value === value)) {
		options.push({ value, label: value, hint: "Not found" });
	}
	return (
		<div className="flex flex-col" style={{ gap: 8, maxWidth: 420 }}>
			<Select
				value={value ?? ""}
				options={options}
				onChange={(v) => onChange(v || null)}
			/>
			{note && (
				<span
					data-context-note
					style={{
						fontSize: 11.5,
						lineHeight: 1.45,
						color: "var(--fg-secondary)",
					}}
				>
					{note}
				</span>
			)}
			{error && (
				<span style={{ fontSize: 11.5, color: "var(--warning)" }}>
					Docker could not be asked for its contexts: {error}
				</span>
			)}
		</div>
	);
}

function Explanation() {
	return (
		<p
			style={{
				fontSize: 12,
				color: "var(--fg-secondary)",
				marginBottom: 12,
				lineHeight: 1.5,
			}}
		>
			The Docker engine that runs this host's container workspaces. It has to
			run on this host, because the container mounts the workspace folder.
		</p>
	);
}

function AlwaysOn() {
	return (
		<div className="flex-shrink-0">
			<SectionLabel>Always on</SectionLabel>
			<p
				style={{
					fontSize: 12,
					color: "var(--fg-secondary)",
					lineHeight: 1.5,
					maxWidth: 520,
				}}
			>
				Every container workspace has a network fence: its container reaches
				Abundio, but no other program on this host or its local network unless
				its firewall opens a port. Agents sign in once inside each container;
				logins are never copied in or out.
			</p>
		</div>
	);
}

/**
 * The Host's default **Container firewall** (ADR-0077): every Container
 * workspace without its own follows it, running ones at once.
 */
export function DefaultFirewall({
	load,
	save,
}: {
	load: () => Promise<Firewall>;
	save: (f: Firewall) => Promise<Firewall>;
}) {
	const [firewall, setFirewall] = useState<Firewall | null>(null);
	const [error, setError] = useState<string | null>(null);
	const [busy, setBusy] = useState(false);
	const agents = useSettingsStore((s) => s.agents);
	useEffect(() => {
		let live = true;
		load()
			.then((f) => live && setFirewall(withDefaults(f)))
			.catch((e) => live && setError(String(e)));
		return () => {
			live = false;
		};
	}, [load]);
	const change = async (next: Firewall) => {
		setBusy(true);
		setError(null);
		try {
			setFirewall(withDefaults(await save(next)));
		} catch (e) {
			setError(String(e));
		} finally {
			setBusy(false);
		}
	};
	return (
		<div data-default-firewall className="flex-shrink-0">
			<SectionLabel>Firewall</SectionLabel>
			<p
				style={{
					fontSize: 12,
					color: "var(--fg-secondary)",
					marginBottom: 12,
					lineHeight: 1.5,
					maxWidth: 520,
				}}
			>
				What container workspaces may reach on the internet. A workspace can
				have its own in Workspace settings ▸ Container. Changes reach running
				containers at once.
			</p>
			{firewall && (
				<div style={{ maxWidth: 560 }}>
					<FirewallEditor
						firewall={firewall}
						agents={agents
							.filter((a) => a.builtin && a.enabled)
							.map((a) => a.id)}
						disabled={busy}
						onChange={(next) => void change(next)}
					/>
				</div>
			)}
			{error && (
				<span role="alert" style={{ fontSize: 11.5, color: "var(--error)" }}>
					{error}
				</span>
			)}
		</div>
	);
}

const listLocal = () => containersApi.dockerContexts();
const usageLocal = () => containersApi.contextUsage();
const loadLocalFirewall = () => containersApi.defaultFirewall();
const saveLocalFirewall = (f: Firewall) => containersApi.setDefaultFirewall(f);
const loadHostFirewall = () =>
	useSettingsHostStore.getState().call<Firewall>("container_default_firewall");
const saveHostFirewall = (firewall: Firewall) =>
	useSettingsHostStore
		.getState()
		.call<Firewall>("container_set_default_firewall", { firewall });

function LocalContainers() {
	const value = useSettingsStore((s) => s.dockerContext);
	const setDockerContext = useSettingsStore((s) => s.setDockerContext);
	return (
		<div className="flex flex-col gap-4 flex-shrink-0">
			<ProfileContainers calls={localProfileContainerCalls} />
			<div className="flex-shrink-0">
				<SectionLabel>Docker context</SectionLabel>
				<Explanation />
				<DockerContextPicker
					value={value}
					onChange={setDockerContext}
					listContexts={listLocal}
					loadUsage={usageLocal}
				/>
			</div>
			<DefaultFirewall load={loadLocalFirewall} save={saveLocalFirewall} />
			<AlwaysOn />
		</div>
	);
}

const listOnHost = () =>
	useSettingsHostStore.getState().call<DockerContext[]>("docker_contexts");
const usageOnHost = () =>
	useSettingsHostStore.getState().call<ContextUsage>("container_context_usage");

const hostCall = <T,>(...call: HostCall) =>
	useSettingsHostStore.getState().call<T>(...call);
const hostProfileContainerCalls: ProfileContainerCalls = {
	list: () => hostCall("profile_container_list"),
	plan: (profileId) => hostCall("profile_container_plan", { profileId }),
	enable: (profileId) => hostCall("profile_container_enable", { profileId }),
	disable: (profileId, mode) =>
		hostCall("profile_container_disable", { profileId, mode }),
	dockerCheck: (profileId) => hostCall("docker_check", { profileId }),
};

function HostContainers() {
	const settings = useSettingsHostStore((s) => s.settings);
	if (!settings) return null;
	return (
		<div className="flex flex-col gap-4 flex-shrink-0">
			<ProfileContainers calls={hostProfileContainerCalls} />
			<div className="flex-shrink-0">
				<SectionLabel>Docker context</SectionLabel>
				<Explanation />
				<DockerContextPicker
					value={settings.dockerContext ?? null}
					onChange={(name) =>
						void useSettingsHostStore
							.getState()
							.update((s) => ({ ...s, dockerContext: name }))
					}
					listContexts={listOnHost}
					loadUsage={usageOnHost}
				/>
			</div>
			<DefaultFirewall load={loadHostFirewall} save={saveHostFirewall} />
			<AlwaysOn />
		</div>
	);
}

/** Settings ▸ Containers: a Host setting (ADR-0064), this computer's or
 *  the picked Host's. */
export function ContainersSection() {
	return (
		<div className="flex flex-col gap-4 flex-1 min-h-0 overflow-y-auto">
			<PerHostSection local={<LocalContainers />} host={<HostContainers />} />
		</div>
	);
}

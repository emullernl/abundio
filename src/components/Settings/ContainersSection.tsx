import { useEffect, useState } from "react";
import { dockerContextOptions } from "../../lib/containerInfo";
import { containersApi } from "../../lib/ipc";
import type { DockerContext } from "../../lib/types";
import { useSettingsHostStore } from "../../stores/settingsHostStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { Select } from "../PromptActions/Select";
import { PerHostSection } from "./PerHostSection";
import { SectionLabel } from "./primitives";

/**
 * The **Docker context** picker (ABIO-16): which Docker engine this Host's
 * Container workspaces use. `null` is the current context. A context on
 * another machine is listed but cannot be picked.
 */
export function DockerContextPicker({
	value,
	onChange,
	listContexts,
}: {
	value: string | null;
	onChange: (name: string | null) => void;
	listContexts: () => Promise<DockerContext[]>;
}) {
	const [contexts, setContexts] = useState<DockerContext[] | null>(null);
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
				Every container workspace has a network fence: its container reaches the
				internet and Abundio, but no other program on this host. And agents
				share their sign-in: a login inside a container and on the host is kept
				the same, whichever is newer.
			</p>
		</div>
	);
}

const listLocal = () => containersApi.dockerContexts();

function LocalContainers() {
	const value = useSettingsStore((s) => s.dockerContext);
	const setDockerContext = useSettingsStore((s) => s.setDockerContext);
	return (
		<div className="flex flex-col gap-4 flex-shrink-0">
			<div className="flex-shrink-0">
				<SectionLabel>Docker context</SectionLabel>
				<Explanation />
				<DockerContextPicker
					value={value}
					onChange={setDockerContext}
					listContexts={listLocal}
				/>
			</div>
			<AlwaysOn />
		</div>
	);
}

const listOnHost = () =>
	useSettingsHostStore.getState().call<DockerContext[]>("docker_contexts");

function HostContainers() {
	const settings = useSettingsHostStore((s) => s.settings);
	if (!settings) return null;
	return (
		<div className="flex flex-col gap-4 flex-shrink-0">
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
				/>
			</div>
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

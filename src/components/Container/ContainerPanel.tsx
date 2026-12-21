import { ChevronRight, Container, LoaderCircle } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useShallow } from "zustand/react/shallow";
import { sourceLabel } from "../../lib/containerInfo";
import { prepareContainer, takeContainerInfo } from "../../lib/containerSync";
import { containersApi } from "../../lib/ipc";
import type { ContainerInfo, WorkspaceWithTabs } from "../../lib/types";
import { useContainerStore } from "../../stores/containerStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { primaryButtonClass } from "../PromptActions/fieldStyles";
import { DockerfilesLink } from "./DockerfilesDialog";
import { SharedRestartConfirm } from "./SharedRestartConfirm";

const EMPTY: string[] = [];

/** What the panel says for each state that is not `ready`. */
function copyFor(info: ContainerInfo): {
	title: string;
	body: string | null;
	action: string | null;
	tone: "busy" | "warning" | "muted";
} {
	if (info.phase === "ready" && info.needsRestart) {
		return {
			title: "Restart the shared container",
			body: "This workspace joined its shared container while it was running, so the container can't see this folder yet. Restarting makes it again with this folder; the terminals of every workspace in it restart, and agents resume their sessions.",
			action: "Restart container",
			tone: "muted",
		};
	}
	switch (info.phase) {
		case "preparing":
			return {
				title: "Preparing container…",
				body: "Terminals open here once it is running. The first time can take a few minutes while the image is built.",
				action: null,
				tone: "busy",
			};
		case "failed":
			return {
				title: "The container could not start",
				body: info.message,
				action: "Retry",
				tone: "warning",
			};
		case "dockerMissing":
			return {
				title: "Docker isn't installed",
				body: "This workspace's terminals run in a Docker container. Install Docker Desktop, Colima or OrbStack, start it, then retry.",
				action: "Retry",
				tone: "warning",
			};
		case "dockerUnavailable":
			return {
				title: "Docker isn't running",
				body:
					info.message ??
					"Start Docker Desktop, Colima or your Docker engine, then retry.",
				action: "Retry",
				tone: "warning",
			};
		default:
			return {
				title: "Container stopped",
				body: "Start it to open this workspace's terminals.",
				action: "Start container",
				tone: "muted",
			};
	}
}

/**
 * Shown in place of a **Container workspace**'s panes while its container is
 * not ready (ABIO-16): preparing (with the build log), failed (the reason,
 * the log, Retry) or Docker not running (Retry). Like `MissingFolderPanel`,
 * but the Workspace is Opened: its panes wait underneath, refused, and start
 * on their own once the container runs.
 */
export function ContainerPanel({
	workspace,
	info,
}: {
	workspace: WorkspaceWithTabs;
	info: ContainerInfo;
}) {
	const log = useContainerStore((s) => s.logs[workspace.id] ?? EMPTY);
	const copy = copyFor(info);
	const [logOpen, setLogOpen] = useState(info.phase === "failed");
	const [retrying, setRetrying] = useState(false);
	useEffect(() => {
		if (info.phase === "failed") setLogOpen(true);
	}, [info.phase]);

	const [confirmRestart, setConfirmRestart] = useState(false);
	const names = useWorkspaceStore(
		useShallow((s) =>
			Object.fromEntries(s.workspaces.map((w) => [w.id, w.name])),
		),
	);
	const retry = async () => {
		if (info.needsRestart) {
			setConfirmRestart(true);
			return;
		}
		setRetrying(true);
		await prepareContainer(workspace.id);
		setRetrying(false);
	};
	const restart = async () => {
		setConfirmRestart(false);
		setRetrying(true);
		try {
			takeContainerInfo(await containersApi.restart(workspace.id));
		} catch (e) {
			console.warn("[container] cannot restart", workspace.id, e);
		}
		setRetrying(false);
	};

	const source = sourceLabel(info.source);
	const lastLine = log.length > 0 ? log[log.length - 1] : null;
	const iconColor =
		copy.tone === "busy"
			? "var(--accent)"
			: copy.tone === "warning"
				? "var(--warning)"
				: "var(--fg-secondary)";

	return (
		<div
			data-container-panel={info.phase}
			className="absolute inset-0 flex items-center justify-center overflow-hidden"
			style={{
				zIndex: 5,
				padding: "0 16px",
				background: "var(--ambient-glow-top), var(--bg-primary)",
			}}
		>
			<div
				className="flex flex-col items-center text-center max-w-full"
				style={{ gap: 12, width: 560 }}
			>
				<span className="relative inline-flex" style={{ color: iconColor }}>
					<Container size={36} strokeWidth={1.75} />
				</span>
				<div
					className="font-medium flex items-center"
					style={{ fontSize: 16, color: "var(--fg-primary)", gap: 8 }}
					role="status"
				>
					{info.phase === "preparing" && (
						<LoaderCircle
							size={14}
							className="animate-spin motion-reduce:animate-none"
							style={{ color: "var(--accent)" }}
						/>
					)}
					{copy.title}
				</div>
				{(info.container || source) && (
					<div
						className="max-w-full truncate"
						style={{
							fontSize: 12,
							fontFamily: "var(--font-mono)",
							color: "var(--fg-secondary)",
						}}
						title={info.image ?? undefined}
					>
						{[info.container, source].filter(Boolean).join("  ·  ")}
					</div>
				)}
				{copy.body && (
					<p
						className="break-words"
						style={{
							fontSize: 12.5,
							lineHeight: 1.55,
							color: "var(--fg-secondary)",
							maxWidth: 440,
						}}
					>
						{copy.body}
					</p>
				)}

				{log.length > 0 && (
					<div className="flex flex-col w-full" style={{ gap: 6 }}>
						<button
							type="button"
							aria-expanded={logOpen}
							onClick={() => setLogOpen((o) => !o)}
							className="flex items-center self-center text-[var(--fg-secondary)] hover:text-[var(--fg-primary)] transition-colors"
							style={{ gap: 4, fontSize: 11.5 }}
						>
							<ChevronRight
								size={12}
								style={{
									transform: logOpen ? "rotate(90deg)" : "none",
									transition: "transform 120ms ease-out",
								}}
							/>
							{logOpen ? "Hide log" : "Show log"}
						</button>
						{logOpen ? (
							<LogTail lines={log} />
						) : (
							lastLine && (
								<div
									className="truncate"
									style={{
										fontSize: 11,
										fontFamily: "var(--font-mono)",
										color: "var(--fg-secondary)",
										opacity: 0.8,
									}}
								>
									{lastLine}
								</div>
							)
						)}
					</div>
				)}

				{(info.phase === "preparing" || info.phase === "failed") && (
					<div style={{ fontSize: 11.5 }}>
						<DockerfilesLink
							workspaceId={workspace.id}
							label="View the Dockerfiles"
						/>
					</div>
				)}

				{copy.action && (
					<div className="flex" style={{ gap: 8, marginTop: 4 }}>
						<button
							type="button"
							disabled={retrying}
							onClick={() => void retry()}
							className={`${primaryButtonClass} rounded-md font-medium`}
							style={{
								padding: "7px 14px",
								fontSize: 12.5,
								background: "var(--accent)",
								color: "var(--bg-primary)",
							}}
						>
							{retrying ? "Starting…" : copy.action}
						</button>
					</div>
				)}
				{confirmRestart && (
					<SharedRestartConfirm
						title="Restart the shared container?"
						message="It is made again with every workspace's folder. Installs, sign-ins and its home folder stay; these terminals restart and agents resume their sessions."
						confirmLabel="Restart container"
						workspaceIds={info.members ?? [workspace.id]}
						names={names}
						onConfirm={() => void restart()}
						onCancel={() => setConfirmRestart(false)}
					/>
				)}
			</div>
		</div>
	);
}

/** The build log, scrolled to its end as lines come in unless the user has
 *  scrolled up to read. */
function LogTail({ lines }: { lines: string[] }) {
	const ref = useRef<HTMLPreElement>(null);
	const pinned = useRef(true);
	// biome-ignore lint/correctness/useExhaustiveDependencies: scroll on each new line
	useEffect(() => {
		const el = ref.current;
		if (el && pinned.current) el.scrollTop = el.scrollHeight;
	}, [lines]);
	return (
		<pre
			ref={ref}
			data-container-log
			onScroll={(e) => {
				const el = e.currentTarget;
				pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 8;
			}}
			className="w-full text-left overflow-auto rounded-lg"
			style={{
				height: 240,
				padding: "10px 12px",
				fontSize: 11,
				lineHeight: 1.5,
				fontFamily: "var(--font-mono)",
				color: "var(--fg-secondary)",
				backgroundColor:
					"color-mix(in srgb, var(--bg-secondary) 80%, transparent)",
				border: "1px solid var(--border)",
				whiteSpace: "pre-wrap",
				wordBreak: "break-all",
			}}
		>
			{lines.join("\n")}
		</pre>
	);
}

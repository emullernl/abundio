import {
	ArrowUpRight,
	ChevronDown,
	ChevronRight,
	type LucideIcon,
	Pause,
	Pencil,
	Play,
	SkipForward,
	Square,
	Trash2,
} from "lucide-react";
import { useState } from "react";
import { FallbackAgentIcon, getAgentIconComponent } from "../../lib/agentIcons";
import { fleetConsoleShowing } from "../../lib/fleetFocus";
import { findPaneLocation, switchToPane } from "../../lib/paneLocation";
import {
	limitsText,
	MOOD_LABEL,
	momentText,
	nextText,
	originText,
	type RepeatingAction,
	type RepeatingTask,
	RUN_LABEL,
	refusalText,
	scheduleText,
	type TaskMood,
	taskMood,
} from "../../lib/repeatingTasks";
import { actOnRepeatingTask } from "../../lib/repeatingTasksSync";
import { useAgentsForWorkspace } from "../../stores/hostAgentsStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { ConfirmDialog } from "../ConfirmDialog";
import { RunList } from "./RunList";
import { RUN_COLOR } from "./runColor";

const MOOD_COLOR: Record<TaskMood, string> = {
	running: "var(--accent)",
	waiting: "var(--warning, #d99a2b)",
	active: "var(--success, #3fb950)",
	paused: "var(--fg-secondary)",
	ended: "var(--fg-secondary)",
};

/** One **Repeating task** in the overview: how it is doing, what can be done
 *  with it, and its past Runs. */
export function RepeatingTaskCard({
	task,
	hostId,
	offline,
	workspaceName,
	now,
}: {
	task: RepeatingTask;
	hostId: string | null;
	/** Its Host is not connected: shown as last known, nothing can be done. */
	offline: boolean;
	workspaceName: string;
	now: number;
}) {
	const [expanded, setExpanded] = useState(false);
	const [deleting, setDeleting] = useState(false);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const agents = useAgentsForWorkspace(task.workspaceId);
	// Drawn again when the Run's pane comes or goes.
	useWorkspaceStore((s) => s.workspaces);

	const agent = agents.find((a) => a.id === task.agentId);
	const Icon = getAgentIconComponent(task.agentId);
	const mood = taskMood(task);
	const origin = originText(task);
	const running = task.lastRun?.state === "running";
	const paneId = task.lastRun?.paneId ?? task.targetPaneId;
	const reachable = !!paneId && !!findPaneLocation(paneId);

	const act = async (action: RepeatingAction) => {
		setBusy(true);
		setError(null);
		try {
			await actOnRepeatingTask(hostId, task.workspaceId, task.id, action);
		} catch (e) {
			setError(refusalText(e));
		} finally {
			setBusy(false);
		}
	};
	const goToAgent = () => {
		if (!paneId) return;
		useWindowUiStore.getState().setRepeatingTasksOpen(false);
		switchToPane(paneId);
	};
	const edit = () =>
		useWindowUiStore.getState().requestNewTask({
			workspaceId: task.workspaceId,
			fromFleet: fleetConsoleShowing(),
			repeating: task,
		});
	const off = busy || offline;

	return (
		<article
			aria-label={task.name}
			className="rounded-lg"
			style={{
				border: "1px solid var(--border)",
				backgroundColor: "var(--bg-secondary)",
				opacity: offline ? 0.65 : 1,
			}}
		>
			<div
				className="flex flex-wrap items-start"
				style={{ padding: "12px 14px", gap: "10px 14px" }}
			>
				<span
					className="shrink-0"
					style={{ marginTop: 2 }}
					title={agent?.name ?? task.agentId}
				>
					{Icon ? <Icon size={18} /> : <FallbackAgentIcon size={17} />}
				</span>
				<div
					className="flex flex-col"
					style={{ flex: "1 1 280px", minWidth: 0, gap: 4 }}
				>
					<div className="flex items-center" style={{ gap: 8, minWidth: 0 }}>
						<span
							className="truncate"
							title={task.input}
							style={{
								fontSize: 13.5,
								fontWeight: 600,
								color: "var(--fg-primary)",
							}}
						>
							{task.name}
						</span>
						<span
							className="shrink-0 whitespace-nowrap"
							data-mood={mood}
							style={{
								fontSize: 10.5,
								fontWeight: 600,
								padding: "2px 7px",
								borderRadius: 999,
								color: MOOD_COLOR[mood],
								border: `1px solid color-mix(in srgb, ${MOOD_COLOR[mood]} 45%, transparent)`,
							}}
						>
							{MOOD_LABEL[mood]}
						</span>
					</div>
					<div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
						{workspaceName} · {agent?.name ?? task.agentId} ·{" "}
						{scheduleText(task.schedule)}
					</div>
					<div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
						{nextText(task, now)} · {limitsText(task, now)}
					</div>
					{task.lastRun && !running && (
						<div style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
							Last run {momentText(task.lastRun.startedAt, now)}:{" "}
							<span
								style={{
									color: RUN_COLOR[task.lastRun.state],
									fontWeight: 600,
								}}
							>
								{RUN_LABEL[task.lastRun.state].toLowerCase()}
							</span>
							{task.lastRun.reason && ` — ${task.lastRun.reason}`}
						</div>
					)}
					{origin && (
						<div
							className="break-words"
							style={{ fontSize: 12, color: "var(--fg-secondary)" }}
						>
							{origin}
						</div>
					)}
				</div>
				<div
					role="toolbar"
					aria-label={`Actions for ${task.name}`}
					className="flex flex-wrap items-center"
					style={{ gap: 4 }}
				>
					{reachable && (
						<ActionButton
							icon={ArrowUpRight}
							label="Go to agent"
							onClick={goToAgent}
						/>
					)}
					{running ? (
						<ActionButton
							icon={Square}
							label="Stop run"
							disabled={off}
							onClick={() => void act("stop")}
						/>
					) : (
						task.state !== "ended" && (
							<ActionButton
								icon={SkipForward}
								label="Run now"
								disabled={off}
								onClick={() => void act("runNow")}
							/>
						)
					)}
					{task.state === "active" ? (
						<ActionButton
							icon={Pause}
							label="Pause"
							disabled={off}
							onClick={() => void act("pause")}
						/>
					) : (
						<ActionButton
							icon={Play}
							label="Resume"
							disabled={off}
							onClick={() => void act("resume")}
						/>
					)}
					<ActionButton
						icon={Pencil}
						label="Edit"
						disabled={off}
						onClick={edit}
					/>
					<ActionButton
						icon={Trash2}
						label="Delete"
						disabled={off}
						onClick={() => setDeleting(true)}
					/>
				</div>
			</div>

			{error && (
				<div
					role="alert"
					style={{
						padding: "0 14px 10px 46px",
						fontSize: 12,
						color: "var(--error)",
					}}
				>
					{error}
				</div>
			)}

			<button
				type="button"
				aria-expanded={expanded}
				onClick={() => setExpanded((v) => !v)}
				className="w-full flex items-center text-[var(--fg-secondary)] hover:text-[var(--fg-primary)]"
				style={{
					gap: 5,
					padding: "7px 14px",
					fontSize: 11.5,
					cursor: "pointer",
					borderTop: "1px solid var(--border)",
				}}
			>
				{expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
				Runs
			</button>
			{expanded && <RunList task={task} now={now} />}

			{deleting && (
				<ConfirmDialog
					title="Delete repeating task"
					message={`Delete “${task.name}” and its past runs?${
						running
							? " The run going on now continues as an ordinary agent."
							: ""
					}`}
					confirmLabel="Delete"
					confirmVariant="danger"
					onConfirm={() => {
						setDeleting(false);
						void act("delete");
					}}
					onCancel={() => setDeleting(false)}
				/>
			)}
		</article>
	);
}

function ActionButton({
	icon: Icon,
	label,
	disabled,
	onClick,
}: {
	icon: LucideIcon;
	label: string;
	disabled?: boolean;
	onClick: () => void;
}) {
	return (
		<button
			type="button"
			title={label}
			aria-label={label}
			disabled={disabled}
			onClick={onClick}
			className="flex items-center justify-center rounded-md bg-transparent text-[var(--fg-secondary)] enabled:hover:bg-[var(--bg-tertiary)] enabled:hover:text-[var(--fg-primary)] disabled:opacity-40 disabled:cursor-default"
			style={{ width: 28, height: 28, border: "none", cursor: "pointer" }}
		>
			<Icon size={14} />
		</button>
	);
}

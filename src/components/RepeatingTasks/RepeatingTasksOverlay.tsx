import { Plus, Repeat, X } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { hasOverlay } from "../../hooks/useEscapeKey";
import { useShortcutLabel } from "../../hooks/useShortcutLabel";
import { openNewTask } from "../../lib/openNewTask";
import { useJoinedStore } from "../../stores/joinedStore";
import { useProfileStore } from "../../stores/profileStore";
import {
	OWN_TASKS,
	useRepeatingTasksStore,
} from "../../stores/repeatingTasksStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { secondaryButtonClass } from "../PromptActions/fieldStyles";
import { NothingListed } from "./NothingListed";
import { RepeatingTaskCard } from "./RepeatingTaskCard";
import { TaskListControls } from "./TaskListControls";
import {
	filterSections,
	livePicks,
	sortTasks,
	type TaskSection,
	taskWorkspaceOptions,
	workspaceName,
} from "./taskList";

/** How often the countdowns and running times are drawn again. */
const TICK_MS = 10_000;

/**
 * The overview of every **Repeating task** of the Profile (ADR-0103), those
 * on its joined Hosts included: a view over the Workspace stack, as the
 * Statistics overlay is.
 */
export function RepeatingTasksOverlay({ topOffset }: { topOffset: number }) {
	const open = useWindowUiStore((s) => s.repeatingTasksOpen);
	return open ? <Overview topOffset={topOffset} /> : null;
}

function Overview({ topOffset }: { topOffset: number }) {
	const toggleKey = useShortcutLabel("toggle-repeating-tasks");
	const setOpen = useWindowUiStore((s) => s.setRepeatingTasksOpen);
	const bySource = useRepeatingTasksStore((s) => s.bySource);
	const errors = useRepeatingTasksStore((s) => s.errors);
	const joined = useJoinedStore((s) => s.entries);
	const links = useJoinedStore((s) => s.links);
	const workspaces = useWorkspaceStore((s) => s.workspaces);
	const ownHost = useProfileStore((s) => s.remote?.hostName);
	const picked = useWindowUiStore((s) => s.repeatingTasksWorkspaceIds);
	const setPicked = useWindowUiStore((s) => s.setRepeatingTasksWorkspaceIds);
	const sort = useSettingsStore((s) => s.repeatingTasksSort);
	const setSort = useSettingsStore((s) => s.setRepeatingTasksSort);

	const [now, setNow] = useState(() => Date.now());
	useEffect(() => {
		const timer = setInterval(() => setNow(Date.now()), TICK_MS);
		return () => clearInterval(timer);
	}, []);
	// A change is drawn against the time it came at.
	// biome-ignore lint/correctness/useExhaustiveDependencies: runs for each new list
	useEffect(() => setNow(Date.now()), [bySource]);

	// As in the Statistics overlay: capture phase, and an open menu or dialog
	// goes first.
	useEffect(() => {
		const onKey = (e: KeyboardEvent) => {
			if (e.key === "Escape" && !hasOverlay()) {
				e.stopPropagation();
				setOpen(false);
			}
		};
		window.addEventListener("keydown", onKey, true);
		return () => window.removeEventListener("keydown", onKey, true);
	}, [setOpen]);

	const sections = useMemo<TaskSection[]>(
		() => [
			{
				source: OWN_TASKS,
				hostId: null,
				title: null,
				machine: ownHost ?? "This computer",
				offline: false,
				error: errors[OWN_TASKS],
				tasks: bySource[OWN_TASKS] ?? [],
			},
			...joined.map((e) => ({
				source: e.hostId,
				hostId: e.hostId,
				title: `${e.hostName} · ${e.remoteProfileName}`,
				machine: e.hostName,
				offline: links[e.hostId]?.state !== "online",
				error: errors[e.hostId],
				tasks: bySource[e.hostId] ?? [],
			})),
		],
		[bySource, errors, joined, links, ownHost],
	);
	const options = useMemo(
		() => taskWorkspaceOptions(sections, workspaces),
		[sections, workspaces],
	);
	// A picked Workspace whose last task went is no pick any more, also not
	// once it has tasks again. This relies on a Host that is away keeping the
	// tasks last read from it: only leaving it takes them out of the store.
	const live = livePicks(sections, picked);
	const gone = live.length !== picked.length;
	useEffect(() => {
		if (gone) setPicked(livePicks(sections, picked));
	}, [gone, sections, picked, setPicked]);
	// However the overview closes, its filter goes with it.
	useEffect(() => () => setPicked([]), [setPicked]);
	const clearFilter = () => setPicked([]);

	const nameOf = (id: string) => workspaceName(workspaces, id);
	const shown = filterSections(sections, live);

	return (
		<div
			style={{
				position: "absolute",
				top: topOffset,
				left: 0,
				right: 0,
				bottom: 0,
				zIndex: 30,
				display: "flex",
				flexDirection: "column",
				background: "var(--ambient-glow-top), var(--bg-primary)",
			}}
		>
			<header
				style={{
					display: "flex",
					flexWrap: "wrap",
					alignItems: "center",
					gap: 10,
					padding: "12px 18px",
					borderBottom: "1px solid var(--border)",
					flexShrink: 0,
				}}
			>
				<Repeat size={16} style={{ color: "var(--accent)", flexShrink: 0 }} />
				<h2
					style={{ fontSize: 14, fontWeight: 600, color: "var(--fg-primary)" }}
				>
					Repeating tasks
				</h2>
				{options.length > 0 && (
					<TaskListControls
						options={options}
						picked={live}
						onPick={setPicked}
						sort={sort}
						onSort={setSort}
					/>
				)}
				<button
					type="button"
					onClick={() => openNewTask()}
					className={secondaryButtonClass}
					style={{
						marginLeft: "auto",
						height: 28,
						padding: "0 10px",
						borderRadius: 6,
						fontSize: 12,
						whiteSpace: "nowrap",
					}}
				>
					<Plus size={13} />
					New task
				</button>
				<button
					type="button"
					onClick={() => setOpen(false)}
					aria-label="Close repeating tasks"
					title={toggleKey ? `Close (Esc · ${toggleKey})` : "Close (Esc)"}
					className="flex items-center justify-center rounded-md shrink-0 bg-transparent text-[var(--fg-secondary)] hover:bg-[var(--bg-tertiary)] hover:text-[var(--fg-primary)]"
					style={{ width: 28, height: 28, border: "none", cursor: "pointer" }}
				>
					<X size={16} />
				</button>
			</header>

			<div style={{ flex: 1, minHeight: 0, overflowY: "auto" }}>
				<div
					style={{
						maxWidth: 960,
						margin: "0 auto",
						padding: "20px 18px 40px",
						display: "flex",
						flexDirection: "column",
						gap: 22,
					}}
				>
					{shown.length === 0 && (
						<NothingListed filtered={live.length > 0} onClear={clearFilter} />
					)}
					{shown.map((s) => (
						<section
							key={s.source}
							aria-label={s.title ?? "This profile"}
							className="flex flex-col"
							style={{ gap: 10 }}
						>
							{s.title && (
								<h3
									style={{
										fontSize: 12,
										fontWeight: 600,
										color: "var(--fg-secondary)",
									}}
								>
									☁ {s.title}
									{s.offline && " · not connected"}
								</h3>
							)}
							{s.error && (
								<div
									role="alert"
									style={{ fontSize: 12, color: "var(--error)" }}
								>
									Couldn’t read these tasks: {s.error}
								</div>
							)}
							{sortTasks(s.tasks, sort, nameOf, now).map((t) => (
								<RepeatingTaskCard
									key={t.id}
									task={t}
									hostId={s.hostId}
									offline={s.offline}
									workspaceName={nameOf(t.workspaceId)}
									now={now}
								/>
							))}
						</section>
					))}
				</div>
			</div>
		</div>
	);
}

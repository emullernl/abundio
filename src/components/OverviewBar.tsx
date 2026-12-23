import {
	AlertTriangle,
	BarChart3,
	Check,
	Circle,
	Eye,
	GitPullRequest,
	Grid2x2,
	HelpCircle,
	LayoutGrid,
	type LucideIcon,
	Network,
	Repeat,
} from "lucide-react";
import {
	type ComponentType,
	type CSSProperties,
	memo,
	type ReactNode,
} from "react";
import { useOrchestratorBadge } from "../hooks/useOrchestratorBadge";
import { useShortcutLabel, withShortcut } from "../hooks/useShortcutLabel";
import { subagentsRunning } from "../lib/subagentCount";
import type { DotStatus, StatusCounts } from "../stores/ptyActivityStore";
import { AgentStatusIcon, ShellChevronGlyph } from "./AgentStatusIcon";

// Matches the sidebar's WORKSPACES header height so the bar's bottom border
// sits on the same horizontal line as the sidebar header's border-bottom.
export const OVERVIEW_BAR_HEIGHT = 40;

export interface OverviewBarProps {
	/** Workspaces activated this session and still open. */
	openedWorkspaces: number;
	/** Total workspaces in the sidebar. */
	totalWorkspaces: number;
	/** Agents at rest (post-acknowledgement). */
	idleAgents: number;
	/** Agents mid-turn. */
	workingAgents: number;
	/** Agents blocked on user input. Tile hidden when `showAgentWaiting` is false. */
	waitingAgents: number;
	/** Agents that finished a turn and have not been acknowledged. */
	readyAgents: number;
	/** Agents whose last turn failed. */
	errorAgents: number;
	/** How many Subagents the Agents in each state run together: the number on
	 *  that state's icon. */
	subagentsByState: StatusCounts;
	/** Shell-mode PTYs at rest. */
	idleShells: number;
	/** Shell-mode PTYs running a command. */
	workingShells: number;
	/** Shell-mode PTYs whose last command errored. */
	errorShells: number;
	/** PRs in the **Active profile**'s repositories where the user is a requested
	 *  reviewer. Profile-scoped, not account-wide — see ADR-0028. */
	reviewRequestedPrs: number;
	/** The user's own open PRs in the Active profile's repositories. */
	myOpenPrs: number;
	/** Whether the profile's repository set has been resolved yet. Before it has,
	 *  both PR tiles render dimmed rather than showing a hard 0. */
	prRepoSlugsResolved: boolean;
	/** Whether automatic PR polling is enabled. When false the PR tiles render
	 *  dimmed with an explanatory tooltip rather than a misleading live count. */
	prPollingEnabled: boolean;
	/**
	 * When false, the Waiting agent tile is hidden. Driven by
	 * `settingsStore.agentHooksEnabled` — without hooks, the Waiting state
	 * can't be detected, so showing the tile would be misleading.
	 */
	showAgentWaiting: boolean;
	/** Whether the Statistics overlay is currently open (drives the toggle's
	 *  active styling). */
	statisticsOpen: boolean;
	/** Open/close the Statistics overlay. The bar's one navigation affordance —
	 *  it reveals a view, it does not mutate workspace state. See ADR-0018. */
	onToggleStatistics: () => void;
	/** Whether the Repeating tasks overview is on screen (ADR-0103). */
	repeatingTasksOpen: boolean;
	onToggleRepeatingTasks: () => void;
	/** Whether the Fleet Console is on screen (drives the toggle's styling). */
	fleetConsoleOpen: boolean;
	/** Show/hide the Fleet Console. Navigation only, like Statistics: it
	 *  switches view and never mutates workspace state. See ADR-0040. */
	onToggleFleetConsole: () => void;
	/** Whether the Orchestrator view is on screen (ADR-0057). */
	orchestratorViewOpen: boolean;
	onToggleOrchestratorView: () => void;
}

const TILE_WIDTH = 44;
const TILE_HEIGHT = 24;
const GLYPH_SIZE = 12;
const GLYPH_STROKE = 2.5;
const NUMBER_FONT_SIZE = 13;
const SECTION_TITLE_FONT_SIZE = 7;
// Gap between the section title and its row of tiles.
const SECTION_TITLE_GAP = 3;
// Gap between adjacent sections in the bar.
const SECTION_GAP = 14;

/** Tile face shows up to two digits; everything past 99 collapses to "99+".
 *  Tooltips keep the real count. */
function formatTileCount(n: number): string {
	return n > 99 ? "99+" : String(n);
}

// Silver for the two "no state" tiles (Workspaces, Idle). A neutral cool
// grey distinct from --fg-secondary, evoking a polished metal indicator.
const SILVER = "rgb(176 188 204)";
const ACCENT_COLOR = "var(--accent)";

/**
 * Working-state still glyph: same broken double-ring as AgentStatusIcon's
 * amber spinner, no rotation. Used as the zero-count fallback so the
 * Working tile shape stays consistent whether the bar is animating or not.
 */
function BrokenRingGlyph({
	size = GLYPH_SIZE,
	strokeWidth = GLYPH_STROKE,
	style,
}: {
	size?: number;
	strokeWidth?: number;
	style?: CSSProperties;
}) {
	return (
		<svg
			width={size}
			height={size}
			viewBox="0 0 24 24"
			fill="none"
			aria-hidden="true"
			style={style}
		>
			<circle
				cx="12"
				cy="12"
				r="10"
				stroke="currentColor"
				strokeWidth={strokeWidth}
				strokeLinecap="round"
				strokeDasharray="15.71 47.12"
			/>
			<circle
				cx="12"
				cy="12"
				r="10"
				stroke="currentColor"
				strokeWidth={strokeWidth}
				strokeLinecap="round"
				strokeDasharray="15.71 47.12"
				transform="rotate(180 12 12)"
			/>
		</svg>
	);
}

type GlyphComponent = ComponentType<{
	size?: number;
	strokeWidth?: number;
	style?: CSSProperties;
}>;

export const OverviewBar = memo(function OverviewBar(props: OverviewBarProps) {
	const fleetKey = useShortcutLabel("toggle-fleet-console");
	const statsKey = useShortcutLabel("toggle-statistics-overlay");
	const repeatingKey = useShortcutLabel("toggle-repeating-tasks");
	const orchestratorKey = useShortcutLabel("toggle-orchestrator-view");
	const orchestratorBadge = useOrchestratorBadge();
	const {
		openedWorkspaces,
		totalWorkspaces,
		idleAgents,
		workingAgents,
		waitingAgents,
		readyAgents,
		errorAgents,
		subagentsByState,
		idleShells,
		workingShells,
		errorShells,
		reviewRequestedPrs,
		myOpenPrs,
		prRepoSlugsResolved,
		prPollingEnabled,
		showAgentWaiting,
		statisticsOpen,
		onToggleStatistics,
		repeatingTasksOpen,
		onToggleRepeatingTasks,
		fleetConsoleOpen,
		onToggleFleetConsole,
		orchestratorViewOpen,
		onToggleOrchestratorView,
	} = props;

	return (
		<div
			data-overview-bar
			className="flex items-center select-none overflow-x-auto overflow-y-hidden"
			style={{
				height: OVERVIEW_BAR_HEIGHT,
				backgroundColor: "var(--bg-secondary)",
				borderBottom: "1px solid var(--border)",
				paddingLeft: 10,
				paddingRight: 10,
				paddingTop: 2,
				paddingBottom: 2,
				gap: SECTION_GAP,
				scrollbarWidth: "none",
			}}
		>
			<Section title="Workspaces">
				<WorkspaceTile opened={openedWorkspaces} total={totalWorkspaces} />
			</Section>

			<Section title="Agents">
				<AgentTile
					kind="idle"
					count={idleAgents}
					subagents={subagentsByState.idle}
				/>
				<AgentTile
					kind="working"
					count={workingAgents}
					subagents={subagentsByState.working}
				/>
				{showAgentWaiting && (
					<AgentTile
						kind="waiting"
						count={waitingAgents}
						subagents={subagentsByState.waiting}
					/>
				)}
				<AgentTile
					kind="ready"
					count={readyAgents}
					subagents={subagentsByState.ready}
				/>
				<AgentTile
					kind="error"
					count={errorAgents}
					subagents={subagentsByState.error}
				/>
			</Section>

			<Section title="Terminals">
				<ShellTile kind="idle" count={idleShells} />
				<ShellTile kind="working" count={workingShells} />
				<ShellTile kind="error" count={errorShells} />
			</Section>

			<Section title="Pull requests">
				<PrTile
					kind="review"
					count={reviewRequestedPrs}
					enabled={prPollingEnabled}
					resolved={prRepoSlugsResolved}
				/>
				<PrTile
					kind="mine"
					count={myOpenPrs}
					enabled={prPollingEnabled}
					resolved={prRepoSlugsResolved}
				/>
			</Section>

			{/* Right-aligned: the bar's navigation affordances — the Fleet Console,
			    Repeating tasks and the Statistics overlay. Pushed to the far edge with
			    margin-left:auto. */}
			<div
				className="flex items-center"
				style={{ marginLeft: "auto", paddingLeft: SECTION_GAP, gap: 6 }}
			>
				<ViewToggle
					open={orchestratorViewOpen}
					onClick={onToggleOrchestratorView}
					title={withShortcut(
						orchestratorBadge
							? `Orchestrator — ask about every agent in this profile\n${orchestratorBadge.tooltip}`
							: "Orchestrator — ask about every agent in this profile",
						orchestratorKey,
					)}
					icon={Network}
					badge={orchestratorBadge?.status}
					badgeSubagents={orchestratorBadge?.subagents}
				/>
				<ViewToggle
					open={fleetConsoleOpen}
					onClick={onToggleFleetConsole}
					title={withShortcut(
						"Fleet Console — every agent in this window",
						fleetKey,
					)}
					icon={Grid2x2}
				/>
				<ViewToggle
					open={repeatingTasksOpen}
					onClick={onToggleRepeatingTasks}
					title={withShortcut(
						"Repeating tasks — what your agents run again and again",
						repeatingKey,
					)}
					icon={Repeat}
				/>
				<ViewToggle
					open={statisticsOpen}
					onClick={onToggleStatistics}
					title={withShortcut(
						"Statistics — agent activity for this profile",
						statsKey,
					)}
					icon={BarChart3}
				/>
			</div>
		</div>
	);
});

function ViewToggle({
	open,
	onClick,
	title,
	icon: Icon,
	badge,
	badgeSubagents = 0,
}: {
	open: boolean;
	onClick: () => void;
	title: string;
	icon: LucideIcon;
	/** A status icon over the button's corner (the **Orchestrator badge**). */
	badge?: DotStatus;
	badgeSubagents?: number;
}) {
	return (
		<button
			type="button"
			onClick={onClick}
			title={title}
			aria-label={title}
			aria-pressed={open}
			className="relative flex items-center justify-center flex-shrink-0"
			style={{
				width: 34,
				height: TILE_HEIGHT,
				borderRadius: 5,
				border: `1px solid ${open ? "var(--accent)" : "var(--border)"}`,
				backgroundColor: open ? "var(--bg-tertiary)" : "transparent",
				color: open ? "var(--accent)" : "var(--fg-secondary)",
				cursor: "pointer",
				transition: "color 160ms ease-out, border-color 160ms ease-out",
			}}
		>
			<Icon size={14} strokeWidth={2.25} style={{ flexShrink: 0 }} />
			{badge && (
				<span
					data-testid="view-toggle-badge"
					data-status={badge}
					className="absolute flex items-center justify-center"
					style={{
						top: -5,
						right: -5,
						width: 15,
						height: 15,
						borderRadius: 8,
						background: "var(--bg-primary)",
						pointerEvents: "none",
					}}
				>
					<AgentStatusIcon
						status={badge}
						size={11}
						subagents={badgeSubagents}
					/>
				</span>
			)}
		</button>
	);
}

function Section({ title, children }: { title: string; children: ReactNode }) {
	return (
		<div
			className="flex flex-col flex-shrink-0"
			style={{ gap: SECTION_TITLE_GAP }}
		>
			<div
				style={{
					fontSize: SECTION_TITLE_FONT_SIZE,
					textTransform: "uppercase",
					letterSpacing: "0.12em",
					color: "var(--fg-secondary)",
					fontWeight: 400,
					lineHeight: 1,
					paddingLeft: 2,
					whiteSpace: "nowrap",
				}}
			>
				{title}
			</div>
			<div className="flex items-center" style={{ gap: 4 }}>
				{children}
			</div>
		</div>
	);
}

interface TileShellProps {
	glyph: ReactNode;
	active: boolean;
	title: string;
	primary: number;
}

function TileShell({ glyph, active, title, primary }: TileShellProps) {
	return (
		<div
			title={title}
			className="flex items-center justify-center flex-shrink-0"
			style={{
				width: TILE_WIDTH,
				height: TILE_HEIGHT,
				backgroundColor: "var(--bg-tertiary)",
				borderRadius: 5,
				gap: 4,
				opacity: active ? 1 : 0.4,
				transition: "opacity 220ms ease-out",
			}}
		>
			<span
				style={{
					fontFamily: "var(--font-mono)",
					fontSize: NUMBER_FONT_SIZE,
					fontVariantNumeric: "tabular-nums",
					color: active ? "var(--fg-primary)" : "var(--fg-secondary)",
					fontWeight: 600,
					lineHeight: 1,
					letterSpacing: "-0.03em",
				}}
			>
				{formatTileCount(primary)}
			</span>
			{glyph}
		</div>
	);
}

function staticGlyph(Icon: GlyphComponent | LucideIcon, color: string) {
	return (
		<Icon
			size={GLYPH_SIZE}
			strokeWidth={GLYPH_STROKE}
			style={{ color, flexShrink: 0 }}
		/>
	);
}

function WorkspaceTile({ opened, total }: { opened: number; total: number }) {
	// Mute the tile whenever nothing is warm — even if workspaces exist in
	// the sidebar but none are opened, the bar has nothing live to report.
	const active = opened > 0;
	const title =
		total === 0
			? "No workspaces yet"
			: `${opened} of ${total} workspace${total === 1 ? "" : "s"} opened`;
	return (
		<TileShell
			glyph={staticGlyph(LayoutGrid, active ? SILVER : "var(--fg-secondary)")}
			active={active}
			primary={opened}
			title={title}
		/>
	);
}

type AgentKind = "idle" | "working" | "waiting" | "ready" | "error";

interface AgentDef {
	/** Used at zero count, or for idle (which is never animated). */
	StaticGlyph: GlyphComponent | LucideIcon;
	/** Solid colour for static rendering. */
	color: string;
	/**
	 * When the count is > 0 and this is set, render `AgentStatusIcon` to
	 * get the per-pane indicator's animated, glowing glyph. Identical shape,
	 * colour, and motion as the per-pane indicator. `null` for Idle — at-rest
	 * doesn't animate.
	 */
	animatedStatus: DotStatus | null;
	label: string;
	description: string;
}

const AGENT_DEFINITIONS: Record<AgentKind, AgentDef> = {
	idle: {
		StaticGlyph: Circle,
		color: "rgb(52 211 153)", // emerald-400 — matches AgentStatusIcon "green"
		animatedStatus: "green",
		label: "Idle",
		description: "agent at rest",
	},
	working: {
		StaticGlyph: BrokenRingGlyph,
		color: "rgb(251 191 36)", // amber-400
		animatedStatus: "amber",
		label: "Working",
		description: "agent mid-turn",
	},
	waiting: {
		StaticGlyph: HelpCircle,
		color: "rgb(56 189 248)", // sky-400
		animatedStatus: "skyblue",
		label: "Waiting",
		description: "blocked on your input",
	},
	ready: {
		StaticGlyph: Check,
		color: "rgb(192 132 252)", // purple-400
		animatedStatus: "purple",
		label: "Ready",
		description: "finished a turn — needs acknowledgement",
	},
	error: {
		StaticGlyph: AlertTriangle,
		color: "rgb(244 63 94)", // rose-500
		animatedStatus: "red",
		label: "Error",
		description: "last turn failed",
	},
};

/**
 * Renders a tile for any PTY-derived state count (agent OR shell). The
 * glyph + animation come from `AGENT_DEFINITIONS[agentKind]`; the tooltip
 * comes from the caller. Sharing the glyph-selection branch keeps the
 * visual vocabulary drift-resistant — agent and shell tiles can't get
 * out of sync if one of them gets an animation tweak later.
 */
function StateTile({
	agentKind,
	count,
	subagents = 0,
	title,
}: {
	agentKind: AgentKind;
	count: number;
	subagents?: number;
	title: string;
}) {
	const def = AGENT_DEFINITIONS[agentKind];
	const active = count > 0;
	const glyph =
		active && def.animatedStatus !== null ? (
			<AgentStatusIcon
				status={def.animatedStatus}
				size={GLYPH_SIZE}
				subagents={subagents}
			/>
		) : (
			staticGlyph(def.StaticGlyph, active ? def.color : "var(--fg-secondary)")
		);
	return (
		<TileShell glyph={glyph} active={active} primary={count} title={title} />
	);
}

function AgentTile({
	kind,
	count,
	subagents,
}: {
	kind: AgentKind;
	count: number;
	subagents: number;
}) {
	const def = AGENT_DEFINITIONS[kind];
	const extra = subagents > 0 ? ` · ${subagentsRunning(subagents)}` : "";
	return (
		<StateTile
			agentKind={kind}
			count={count}
			subagents={subagents}
			title={`${def.label} agents — ${def.description} (${count})${extra}`}
		/>
	);
}

type ShellKind = "idle" | "working" | "error";

/**
 * Shell tiles reuse the agent definitions' glyph + colour for Idle and Error,
 * but the Working tile diverges: shells use the breathing triple-chevron
 * glyph (matching the per-pane indicator), not the agent spinner. Shells
 * never reach Ready — see ADR-0009.
 */
const SHELL_DEFINITIONS: Record<
	ShellKind,
	{ agentKind: AgentKind; label: string; description: string }
> = {
	idle: {
		agentKind: "idle",
		label: "Idle terminals",
		description: "shell at rest",
	},
	working: {
		agentKind: "working",
		label: "Busy terminals",
		description: "running a command",
	},
	error: {
		agentKind: "error",
		label: "Error terminals",
		description: "last command failed",
	},
};

// Shell-Working uses cyan, not amber — distinct from agent-Working to convey
// "neutral throughput" rather than "attention-needed". See ADR-0009.
const SHELL_WORKING_COLOR = "rgb(34 211 238)"; // cyan-400

function ShellTile({ kind, count }: { kind: ShellKind; count: number }) {
	const shellDef = SHELL_DEFINITIONS[kind];
	const title = `${shellDef.label} — ${shellDef.description} (${count})`;
	if (kind === "working") {
		const active = count > 0;
		const glyph = (
			<span
				style={{
					color: active ? SHELL_WORKING_COLOR : "var(--fg-secondary)",
					display: "inline-flex",
					flexShrink: 0,
					animation: active
						? "shell-running-breathe 1.6s ease-in-out infinite"
						: undefined,
				}}
			>
				<ShellChevronGlyph size={GLYPH_SIZE} />
			</span>
		);
		return (
			<TileShell glyph={glyph} active={active} primary={count} title={title} />
		);
	}
	return (
		<StateTile agentKind={shellDef.agentKind} count={count} title={title} />
	);
}

type PrKind = "review" | "mine";

const PR_DEFINITIONS: Record<
	PrKind,
	{ Glyph: LucideIcon; label: string; description: string }
> = {
	review: {
		Glyph: Eye,
		label: "Review requested",
		description: "PRs awaiting your review in this profile's repos",
	},
	mine: {
		Glyph: GitPullRequest,
		label: "My open PRs",
		description: "your open PRs in this profile's repos",
	},
};

function PrTile({
	kind,
	count,
	enabled,
	resolved,
}: {
	kind: PrKind;
	count: number;
	enabled: boolean;
	/** Whether this Profile's repository set is known yet. Until it is, the count
	 *  is structurally 0 and would read as "nothing to do" — dim it instead. */
	resolved: boolean;
}) {
	const def = PR_DEFINITIONS[kind];
	// When polling is off — or the profile's repos aren't resolved yet — never
	// read as a live count: render dimmed with an explanatory tooltip
	// (ADR-0019, ADR-0028).
	const active = enabled && resolved && count > 0;
	return (
		<TileShell
			glyph={staticGlyph(
				def.Glyph,
				active ? ACCENT_COLOR : "var(--fg-secondary)",
			)}
			active={active}
			primary={count}
			title={
				!enabled
					? `${def.label} — PR polling is off (enable in Settings)`
					: !resolved
						? `${def.label} — resolving this profile's repositories…`
						: `${def.label} — ${def.description} (${count})`
			}
		/>
	);
}

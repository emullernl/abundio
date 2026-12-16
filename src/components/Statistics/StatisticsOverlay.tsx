import { BarChart3, Info, X } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { hasOverlay } from "../../hooks/useEscapeKey";
import { useShortcutLabel } from "../../hooks/useShortcutLabel";
import { telemetry } from "../../lib/ipc";
import { useJoinedStore } from "../../stores/joinedStore";
import { useProfileStore } from "../../stores/profileStore";
import { useTelemetryStore } from "../../stores/telemetryStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { Select } from "../PromptActions/Select";
import { StatsActivityChart } from "./StatsActivityChart";
import { StatsAgentBreakdown } from "./StatsAgentBreakdown";
import { StatsFilterMenu } from "./StatsFilterMenu";
import { StatsHeatmap } from "./StatsHeatmap";
import { StatsModelBreakdown } from "./StatsModelBreakdown";
import { CONTROL_HEIGHT, StatsRangeControls } from "./StatsRangeControls";
import { StatsSummaryCards } from "./StatsSummaryCards";
import { StatsTurnsTable } from "./StatsTurnsTable";
import { StatsWorkspaceBreakdown } from "./StatsWorkspaceBreakdown";
import { aggregateBy, densifyBuckets } from "./statsCompute";
import {
	agentOptions,
	emptyState,
	pickedOnly,
	toggleKey as toggleFilterKey,
	workspaceOptions,
} from "./statsFilter";
import { computeRange, type StatsPeriod } from "./statsRange";

/** Animations + reduced-motion fallback, scoped to the overlay. */
const OVERLAY_STYLES = `
@keyframes stats-overlay-in { from { opacity: 0; transform: translateY(8px); } to { opacity: 1; transform: none; } }
@keyframes stats-reveal { from { opacity: 0; transform: translateY(6px); } to { opacity: 1; transform: none; } }
@keyframes stats-bar-grow { from { transform: scaleY(0); } to { transform: scaleY(1); } }
@keyframes stats-bar-grow-x { from { transform: scaleX(0); } to { transform: scaleX(1); } }
.stats-overlay-in { animation: stats-overlay-in 180ms ease-out; }
.stats-reveal { animation: stats-reveal 280ms ease-out both; }
.stats-bar-grow { transform-origin: bottom; animation: stats-bar-grow 420ms cubic-bezier(0.2,0.7,0.3,1) both; }
.stats-bar-grow-x { transform-origin: left; animation: stats-bar-grow-x 420ms cubic-bezier(0.2,0.7,0.3,1) both; }
@media (prefers-reduced-motion: reduce) {
  .stats-overlay-in, .stats-reveal, .stats-bar-grow, .stats-bar-grow-x { animation: none; }
}
`;

/** Several Turns may end together: read once for all of them. */
const TOKENS_SAVED_DELAY_MS = 300;

export function StatisticsOverlay({ topOffset }: { topOffset: number }) {
	const toggleKey = useShortcutLabel("toggle-statistics-overlay");
	const open = useWindowUiStore((s) => s.statisticsOverlayOpen);
	const setOpen = useWindowUiStore((s) => s.setStatisticsOverlayOpen);
	const activeProfileId = useProfileStore((s) => s.activeProfileId);
	const profileName = useProfileStore(
		(s) => s.profiles.find((p) => p.id === s.activeProfileId)?.name,
	);

	// Whose statistics: this Window's Profile, or a Joined profile's, read
	// from its Host, where its turns are recorded ("" is this Window's own).
	const joinedEntries = useJoinedStore((s) => s.entries);
	const [pickedHost, setPickedHost] = useState("");
	const picked = joinedEntries.find((e) => e.hostId === pickedHost) ?? null;
	const statsProfileId = picked ? picked.remoteProfileId : activeProfileId;

	const [period, setPeriod] = useState<StatsPeriod>("month");
	const [offset, setOffset] = useState(0);
	// Freeze "now" while the overlay is open so the range doesn't drift between
	// renders; refreshed each time it reopens.
	const [now, setNow] = useState(() => Date.now());
	useEffect(() => {
		if (open) setNow(Date.now());
	}, [open]);

	// Esc closes the overlay. Capture phase so it beats xterm's own handlers.
	// This runs before `useEscapeKey`'s listener on `document`, so it leaves the
	// key to an open menu (the filter menus, the Profile picker).
	useEffect(() => {
		if (!open) return;
		const onKey = (e: KeyboardEvent) => {
			if (e.key === "Escape" && !hasOverlay()) {
				e.stopPropagation();
				setOpen(false);
			}
		};
		window.addEventListener("keydown", onKey, true);
		return () => window.removeEventListener("keydown", onKey, true);
	}, [open, setOpen]);

	const range = useMemo(
		() => computeRange(period, offset, now),
		[period, offset, now],
	);

	const data = useTelemetryStore((s) => s.data);
	const loading = useTelemetryStore((s) => s.loading);
	const error = useTelemetryStore((s) => s.error);
	const load = useTelemetryStore((s) => s.load);
	const clear = useTelemetryStore((s) => s.clear);

	// The Statistics filter: kept across range changes, cleared on close
	// (here) and when whose statistics these are changes (`load`'s scope).
	const agentIds = useTelemetryStore((s) => s.agentIds);
	const workspaceIds = useTelemetryStore((s) => s.workspaceIds);
	const knownWorkspaces = useTelemetryStore((s) => s.knownWorkspaces);
	const setAgentIds = useTelemetryStore((s) => s.setAgentIds);
	const setWorkspaceIds = useTelemetryStore((s) => s.setWorkspaceIds);
	const clearFilters = useTelemetryStore((s) => s.clearFilters);
	const filterActive = agentIds.length > 0 || workspaceIds.length > 0;

	useEffect(() => {
		if (!open) clear();
	}, [open, clear]);

	// A Turn's tokens are saved a little after it ended: show them then.
	const reload = useTelemetryStore((s) => s.reload);
	useEffect(() => {
		if (!open) return;
		let timer: ReturnType<typeof setTimeout> | undefined;
		const unlisten = telemetry.onTokensSaved(() => {
			clearTimeout(timer);
			timer = setTimeout(reload, TOKENS_SAVED_DELAY_MS);
		});
		return () => {
			clearTimeout(timer);
			unlisten.then((fn) => fn()).catch(() => {});
		};
	}, [open, reload]);

	// biome-ignore lint/correctness/useExhaustiveDependencies: `load` reads the filter from the store; it is listed so a filter change loads again
	useEffect(() => {
		if (!open || !statsProfileId) return;
		// A Joined profile's are on its Host, named by it: its id alone may
		// be this Window's own Profile's (the seeded Default id).
		const hostId = picked?.hostId ?? null;
		load(
			statsProfileId,
			range.fromMs,
			range.toMs,
			range.bucket,
			hostId,
			`${activeProfileId ?? ""}|${hostId ?? ""}|${statsProfileId}`,
		);
	}, [
		open,
		activeProfileId,
		statsProfileId,
		picked?.hostId,
		range.fromMs,
		range.toMs,
		range.bucket,
		agentIds,
		workspaceIds,
		load,
	]);

	const agentMenu = useMemo(
		() => agentOptions(data?.dimensions.agents ?? [], agentIds),
		[data, agentIds],
	);
	const workspaceMenu = useMemo(
		() =>
			workspaceOptions(
				data?.dimensions.workspaces ?? [],
				workspaceIds,
				knownWorkspaces,
			),
		[data, workspaceIds, knownWorkspaces],
	);

	const timeSeries = useMemo(
		() =>
			data
				? densifyBuckets(
						data.timeSeries,
						range.fromMs,
						range.toMs,
						range.bucket,
					)
				: [],
		[data, range.fromMs, range.toMs, range.bucket],
	);
	const byAgent = useMemo(
		() => (data ? aggregateBy(data.byAgent, "agent") : []),
		[data],
	);
	const byWorkspace = useMemo(
		() => (data ? aggregateBy(data.byWorkspace, "workspace") : []),
		[data],
	);
	// The top-Agent card counts the fully filtered Turns: the Agent breakdown
	// ignores the Agent filter, so narrow it to the picked Agents here.
	const filteredAgents = useMemo(
		() => pickedOnly(byAgent, agentIds),
		[byAgent, agentIds],
	);
	const topAgent = filteredAgents[0] ?? null;
	const topAgentShare = useMemo(() => {
		const total = filteredAgents.reduce((s, a) => s + a.workingMs, 0);
		return topAgent && total ? topAgent.workingMs / total : 0;
	}, [filteredAgents, topAgent]);

	if (!open) return null;

	const changePeriod = (p: StatsPeriod) => {
		setPeriod(p);
		setOffset(0);
	};

	const empty =
		data && !loading ? emptyState(data.totals.turnCount, filterActive) : "none";

	return (
		<div
			className="stats-overlay-in"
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
			{/* biome-ignore lint/security/noDangerouslySetInnerHtml: static, no user data */}
			<style dangerouslySetInnerHTML={{ __html: OVERLAY_STYLES }} />

			{/* Header: whose statistics, and close, which stays in this corner
			    however narrow the Window is. */}
			<header
				style={{
					display: "flex",
					alignItems: "center",
					gap: 10,
					padding: "12px 18px 0",
					flexShrink: 0,
				}}
			>
				<BarChart3
					size={16}
					style={{ color: "var(--accent)", flexShrink: 0 }}
				/>
				<h2
					style={{
						fontSize: 14,
						fontWeight: 600,
						color: "var(--fg-primary)",
					}}
				>
					Statistics
				</h2>
				{joinedEntries.length > 0 ? (
					<Select
						aria-label="Profile"
						value={picked ? picked.hostId : ""}
						options={[
							{ value: "", label: profileName ?? "This profile" },
							...joinedEntries.map((e) => ({
								value: e.hostId,
								label: `☁ ${e.hostName} · ${e.remoteProfileName}`,
							})),
						]}
						onChange={setPickedHost}
						className="rounded-md border border-[var(--border)] bg-[var(--bg-secondary)] hover:bg-[var(--bg-tertiary)]"
						style={{
							height: CONTROL_HEIGHT,
							maxWidth: 260,
							paddingLeft: 10,
							fontSize: 12,
						}}
					/>
				) : (
					profileName && (
						<span
							className="truncate"
							style={{ fontSize: 12, color: "var(--fg-secondary)" }}
						>
							{profileName}
						</span>
					)
				)}
				<button
					type="button"
					onClick={() => setOpen(false)}
					aria-label="Close statistics"
					title={toggleKey ? `Close (Esc · ${toggleKey})` : "Close (Esc)"}
					className="flex items-center justify-center rounded-md shrink-0 bg-transparent text-[var(--fg-secondary)] hover:bg-[var(--bg-tertiary)] hover:text-[var(--fg-primary)]"
					style={{
						marginLeft: "auto",
						width: CONTROL_HEIGHT,
						height: CONTROL_HEIGHT,
						border: "none",
						cursor: "pointer",
					}}
				>
					<X size={16} />
				</button>
			</header>

			{/* Toolbar: what is counted on the left, when on the right. Too narrow
			    for both, the second group moves below, still at the left edge. */}
			<div
				role="toolbar"
				aria-label="Filters and period"
				style={{
					display: "flex",
					flexWrap: "wrap",
					alignItems: "center",
					justifyContent: "space-between",
					gap: "8px 16px",
					padding: "10px 18px 12px",
					borderBottom: "1px solid var(--border)",
					flexShrink: 0,
				}}
			>
				<div
					style={{
						display: "flex",
						flexWrap: "wrap",
						alignItems: "center",
						gap: 8,
					}}
				>
					<StatsFilterMenu
						name="agents"
						options={agentMenu}
						picked={agentIds}
						onChange={setAgentIds}
					/>
					<StatsFilterMenu
						name="workspaces"
						options={workspaceMenu}
						picked={workspaceIds}
						onChange={setWorkspaceIds}
					/>
					{filterActive && <ClearFiltersButton onClick={clearFilters} />}
				</div>
				<StatsRangeControls
					period={period}
					onPeriodChange={changePeriod}
					offset={offset}
					onOffsetChange={setOffset}
					range={range}
				/>
			</div>

			{/* Body */}
			<div style={{ flex: 1, minHeight: 0, overflowY: "auto" }}>
				<div
					style={{
						maxWidth: 1120,
						margin: "0 auto",
						padding: "20px 18px 40px",
						display: "flex",
						flexDirection: "column",
						gap: 22,
					}}
				>
					{error ? (
						<Centered>Couldn’t load statistics: {error}</Centered>
					) : !data && loading ? (
						<Centered>Loading…</Centered>
					) : empty === "no-match" ? (
						<Centered>
							No agent activity for this filter in {range.label.toLowerCase()}.
							<div style={{ marginTop: 12 }}>
								<ClearFiltersButton onClick={clearFilters} />
							</div>
						</Centered>
					) : empty === "no-activity" ? (
						<Centered>
							No agent activity in {profileName ?? "this profile"} for{" "}
							{range.label.toLowerCase()}.
							<div
								style={{
									fontSize: 12,
									marginTop: 8,
									color: "var(--fg-secondary)",
								}}
							>
								Run an agent in a workspace and its turns will appear here.
							</div>
						</Centered>
					) : data ? (
						<>
							<StatsSummaryCards
								totals={data.totals}
								topAgentId={topAgent?.key ?? null}
								topAgentShare={topAgentShare}
							/>
							<StatsActivityChart
								buckets={timeSeries}
								granularity={range.bucket}
							/>
							<div
								style={{
									display: "grid",
									gridTemplateColumns: "repeat(auto-fit, minmax(300px, 1fr))",
									gap: 22,
								}}
							>
								<StatsAgentBreakdown
									agents={byAgent}
									picked={agentIds}
									onToggle={(id) => setAgentIds(toggleFilterKey(agentIds, id))}
								/>
								<StatsWorkspaceBreakdown
									workspaces={byWorkspace}
									picked={workspaceIds}
									onToggle={(key) =>
										setWorkspaceIds(toggleFilterKey(workspaceIds, key))
									}
								/>
								<StatsModelBreakdown models={data.byModel} />
							</div>
							<StatsHeatmap
								turns={data.turns}
								now={now}
								longestTurnMs={data.totals.longestTurnMs}
								rangeLabel={range.label}
							/>
							<StatsTurnsTable
								turns={data.turns}
								now={now}
								resetKey={[
									activeProfileId,
									picked?.hostId,
									statsProfileId,
									period,
									offset,
									...agentIds,
									"/",
									...workspaceIds,
								].join("|")}
								profileName={profileName}
								rangeLabel={range.label}
							/>
							<Disclaimer />
						</>
					) : null}
				</div>
			</div>
		</div>
	);
}

function ClearFiltersButton({ onClick }: { onClick: () => void }) {
	return (
		<button
			type="button"
			onClick={onClick}
			className="rounded-md bg-transparent text-[var(--accent)] hover:bg-[var(--bg-tertiary)]"
			style={{
				height: CONTROL_HEIGHT,
				padding: "0 8px",
				fontSize: 12,
				border: "none",
				cursor: "pointer",
				whiteSpace: "nowrap",
			}}
		>
			Clear filters
		</button>
	);
}

function Disclaimer() {
	return (
		<div
			style={{
				display: "flex",
				alignItems: "flex-start",
				gap: 8,
				padding: "11px 13px",
				borderRadius: 8,
				border: "1px solid var(--border)",
				backgroundColor: "var(--bg-secondary)",
				color: "var(--fg-secondary)",
				fontSize: 11.5,
				lineHeight: 1.5,
			}}
		>
			<Info size={14} style={{ flexShrink: 0, marginTop: 1, opacity: 0.7 }} />
			<span>
				These figures are estimates, not exact measurements. Abundio observes
				agents from the outside, so timings are approximate and some activity —
				like lines changed in folders that aren’t git repositories — can’t be
				counted. Tokens come from the agents’ own session files; a turn that
				can’t be read completely is left out as “not measured”. Treat the
				numbers as a rough guide to trends, not precise totals.
			</span>
		</div>
	);
}

function Centered({ children }: { children: React.ReactNode }) {
	return (
		<div
			style={{
				display: "flex",
				flexDirection: "column",
				alignItems: "center",
				justifyContent: "center",
				textAlign: "center",
				minHeight: 280,
				color: "var(--fg-primary)",
				fontSize: 14,
			}}
		>
			{children}
		</div>
	);
}

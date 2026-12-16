import {
	ArrowDown,
	ArrowUp,
	ChevronFirst,
	ChevronLast,
	ChevronLeft,
	ChevronRight,
	Download,
} from "lucide-react";
import { useMemo, useState } from "react";
import { isDemoMode } from "../../lib/demo";
import { saveDialog } from "../../lib/desktop";
import { type AgentTurnRecord, fs } from "../../lib/ipc";
import { SectionTitle } from "./StatsActivityChart";
import { GROUP_CLASS, GROUP_STYLE, StepButton } from "./StatsRangeControls";
import {
	agentLabel,
	formatCompactCount,
	formatCount,
	formatDuration,
	turnModels,
	turnsToCsv,
	turnTokens,
} from "./statsCompute";
import {
	DEFAULT_TURNS_SORT,
	nextSort,
	pageOf,
	sortTurns,
	startedLabel,
	type TurnsColumn,
} from "./turnsTable";

// Each row is a grid of its own, so no column may depend on its text: the
// columns would not line up in a narrow window.
const GRID =
	"minmax(62px, 1.1fr) minmax(0, 1fr) minmax(0, 1.4fr) minmax(0, 1.3fr) minmax(40px, 0.7fr) minmax(58px, 0.7fr) minmax(72px, 0.9fr) minmax(136px, 1.2fr)";

const COLUMNS: { id: TurnsColumn; label: string; right?: boolean }[] = [
	{ id: "started", label: "Started" },
	{ id: "agent", label: "Agent" },
	{ id: "model", label: "Model" },
	{ id: "workspace", label: "Workspace" },
	{ id: "wall", label: "Wall" },
	{ id: "working", label: "Working" },
	{ id: "lines", label: "Lines", right: true },
	{ id: "tokens", label: "Tokens", right: true },
];

function slugify(s: string): string {
	return s
		.toLowerCase()
		.replace(/[^a-z0-9]+/g, "-")
		.replace(/^-+|-+$/g, "");
}

/** Browser <a download> fallback. Works in the demo/web build; WKWebView in the
 *  packaged app ignores programmatic anchor downloads, so the native path below
 *  is used there instead. */
function downloadViaBlob(csv: string, filename: string) {
	const blob = new Blob([csv], { type: "text/csv;charset=utf-8" });
	const url = URL.createObjectURL(blob);
	const a = document.createElement("a");
	a.href = url;
	a.download = filename;
	document.body.appendChild(a);
	a.click();
	a.remove();
	URL.revokeObjectURL(url);
}

/** Save `turns` as CSV. In the packaged app this opens a native save dialog and
 *  writes the chosen file; in the demo/web build it triggers a browser
 *  download. */
async function exportTurnsCsv(turns: AgentTurnRecord[], filename: string) {
	const csv = turnsToCsv(turns);
	if (isDemoMode()) {
		downloadViaBlob(csv, filename);
		return;
	}
	const path = await saveDialog({
		defaultPath: filename,
		filters: [{ name: "CSV", extensions: ["csv"] }],
	});
	if (!path) return; // user cancelled the dialog
	await fs.writeFile(path, csv);
}

/** A Turn's tokens in and out; the exact numbers and the models on hover. */
function TurnTokens({ turn }: { turn: AgentTurnRecord }) {
	const tokens = turnTokens(turn);
	const style = {
		textAlign: "right",
		fontFamily: "var(--font-mono)",
		fontSize: 11,
		whiteSpace: "nowrap",
	} as const;
	if (!tokens) {
		return (
			<span style={{ ...style, color: "var(--fg-secondary)", opacity: 0.7 }}>
				not measured
			</span>
		);
	}
	const title = [
		`${formatCount(tokens.in)} in, ${formatCount(tokens.out)} out, ${formatCount(tokens.cached)} cached`,
		...turnModels(turn),
	].join("\n");
	return (
		<span title={title} style={{ ...style, color: "var(--fg-primary)" }}>
			{formatCompactCount(tokens.in)}
			<span style={{ color: "var(--fg-secondary)" }}> in </span>
			{formatCompactCount(tokens.out)}
			<span style={{ color: "var(--fg-secondary)" }}> out</span>
		</span>
	);
}

/** The model that used most of a Turn's tokens and how many more there were;
 *  all of them on hover. */
function TurnModel({ turn }: { turn: AgentTurnRecord }) {
	const models = turnModels(turn);
	if (models.length === 0) {
		return (
			<span
				title="Not measured"
				style={{ color: "var(--fg-secondary)", opacity: 0.7 }}
			>
				—
			</span>
		);
	}
	return (
		<span
			title={models.join("\n")}
			style={{
				display: "flex",
				gap: 5,
				minWidth: 0,
				color: "var(--fg-secondary)",
			}}
		>
			<span className="truncate">{models[0]}</span>
			{models.length > 1 && (
				<span style={{ flexShrink: 0, opacity: 0.7 }}>
					+{models.length - 1}
				</span>
			)}
		</span>
	);
}

/** Every Turn in the range that matches the filter, sorted by any column and
 *  shown a page at a time. */
export function StatsTurnsTable({
	turns,
	now,
	resetKey,
	profileName,
	rangeLabel,
}: {
	turns: AgentTurnRecord[];
	/** "Now" as the overlay sees it: dates of another year show their year. */
	now: number;
	/** What the list is of (Profile, range and filter). Another one goes back
	 *  to the first page and keeps the sort. */
	resetKey: string;
	profileName?: string;
	rangeLabel?: string;
}) {
	const [sort, setSort] = useState(DEFAULT_TURNS_SORT);
	const [wanted, setWanted] = useState({ key: resetKey, page: 0 });
	const sorted = useMemo(() => sortTurns(turns, sort), [turns, sort]);
	const { page, lastPage, start, end } = pageOf(
		sorted.length,
		wanted.key === resetKey ? wanted.page : 0,
	);
	const rows = sorted.slice(start, end);
	const goTo = (p: number) => setWanted({ key: resetKey, page: p });
	const sortBy = (column: TurnsColumn) => {
		setSort(nextSort(sort, column));
		goTo(0);
	};

	const onExport = () => {
		const parts = [
			"abundio-turns",
			profileName && slugify(profileName),
			rangeLabel && slugify(rangeLabel),
		].filter(Boolean);
		exportTurnsCsv(sorted, `${parts.join("-")}.csv`).catch((err) => {
			console.error("Failed to export turns CSV", err);
		});
	};

	return (
		<section style={{ display: "flex", flexDirection: "column", gap: 12 }}>
			<div
				style={{
					display: "flex",
					alignItems: "center",
					gap: 12,
				}}
			>
				<SectionTitle>Turns</SectionTitle>
				<button
					type="button"
					onClick={onExport}
					disabled={turns.length === 0}
					title={`Export all ${turns.length.toLocaleString()} turns in this range to CSV`}
					style={{
						display: "flex",
						alignItems: "center",
						gap: 6,
						marginLeft: "auto",
						fontSize: 11,
						padding: "4px 10px",
						borderRadius: 6,
						border: "1px solid var(--border)",
						backgroundColor: "var(--bg-secondary)",
						color: "var(--fg-secondary)",
						cursor: turns.length === 0 ? "default" : "pointer",
						opacity: turns.length === 0 ? 0.4 : 1,
					}}
				>
					<Download size={13} />
					Export CSV
				</button>
			</div>
			<div
				style={{
					border: "1px solid var(--border)",
					borderRadius: 8,
					backgroundColor: "var(--bg-secondary)",
					overflow: "hidden",
				}}
			>
				<div
					style={{
						display: "grid",
						gridTemplateColumns: GRID,
						gap: 10,
						padding: "5px 14px",
						borderBottom: "1px solid var(--border)",
					}}
				>
					{COLUMNS.map((c) => {
						const active = sort.column === c.id;
						const Arrow = sort.descending ? ArrowDown : ArrowUp;
						return (
							<div
								key={c.id}
								style={{
									display: "flex",
									justifyContent: c.right ? "flex-end" : "flex-start",
									minWidth: 0,
								}}
							>
								<button
									type="button"
									onClick={() => sortBy(c.id)}
									aria-label={
										active
											? `${c.label}, sorted ${sort.descending ? "descending" : "ascending"}`
											: `Sort by ${c.label}`
									}
									className={`flex items-center gap-1 rounded bg-transparent hover:text-[var(--fg-primary)] ${
										active
											? "text-[var(--fg-primary)]"
											: "text-[var(--fg-secondary)]"
									}`}
									style={{
										padding: "4px 0",
										border: "none",
										cursor: "pointer",
										fontSize: 11,
										fontWeight: active ? 600 : 400,
									}}
								>
									{c.label}
									{active && <Arrow size={11} aria-hidden="true" />}
								</button>
							</div>
						);
					})}
				</div>
				{rows.length === 0 ? (
					<div
						style={{
							padding: "14px",
							color: "var(--fg-secondary)",
							fontSize: 12,
						}}
					>
						No turns in this range
					</div>
				) : (
					rows.map((t) => (
						<div
							key={t.id}
							style={{
								display: "grid",
								gridTemplateColumns: GRID,
								gap: 10,
								padding: "8px 14px",
								fontSize: 11.5,
								borderTop:
									"1px solid color-mix(in srgb, var(--border) 55%, transparent)",
								fontVariantNumeric: "tabular-nums",
								alignItems: "center",
							}}
						>
							<span
								style={{
									color: "var(--fg-secondary)",
									fontFamily: "var(--font-mono)",
									fontSize: 11,
								}}
							>
								{startedLabel(t.startedAt, now)}
							</span>
							<span style={{ color: "var(--fg-primary)" }}>
								{agentLabel(t.agentId)}
							</span>
							<TurnModel turn={t} />
							<span
								title={t.workspacePath}
								style={{
									color: "var(--fg-secondary)",
									overflow: "hidden",
									textOverflow: "ellipsis",
									whiteSpace: "nowrap",
								}}
							>
								{t.workspaceName || "—"}
							</span>
							<span
								style={{
									color: "var(--fg-secondary)",
									fontFamily: "var(--font-mono)",
									fontSize: 11,
								}}
							>
								{formatDuration(t.durationMs ?? 0)}
							</span>
							<span
								style={{
									color: "var(--fg-primary)",
									fontFamily: "var(--font-mono)",
									fontSize: 11,
								}}
							>
								{formatDuration(t.workingMs ?? 0)}
							</span>
							<span
								style={{
									textAlign: "right",
									fontFamily: "var(--font-mono)",
									fontSize: 11,
								}}
							>
								{t.linesAdded === null || t.linesDeleted === null ? (
									<span style={{ color: "var(--fg-secondary)", opacity: 0.7 }}>
										unmeasured
									</span>
								) : (
									<>
										<span style={{ color: "rgb(124 196 144)" }}>
											+{t.linesAdded}
										</span>{" "}
										<span style={{ color: "rgb(244 113 116)" }}>
											−{t.linesDeleted}
										</span>
									</>
								)}
							</span>
							<TurnTokens turn={t} />
						</div>
					))
				)}
			</div>
			{lastPage > 0 && (
				<div
					style={{
						display: "flex",
						alignItems: "center",
						justifyContent: "flex-end",
						gap: 10,
					}}
				>
					<span
						aria-live="polite"
						style={{
							fontSize: 12,
							color: "var(--fg-secondary)",
							fontVariantNumeric: "tabular-nums",
						}}
					>
						{(start + 1).toLocaleString()}–{end.toLocaleString()} of{" "}
						{sorted.length.toLocaleString()}
					</span>
					<div className={GROUP_CLASS} style={GROUP_STYLE}>
						<StepButton
							label="First page"
							onClick={() => goTo(0)}
							disabled={page === 0}
						>
							<ChevronFirst size={15} />
						</StepButton>
						<StepButton
							label="Previous page"
							onClick={() => goTo(page - 1)}
							disabled={page === 0}
						>
							<ChevronLeft size={15} />
						</StepButton>
						<StepButton
							label="Next page"
							onClick={() => goTo(page + 1)}
							disabled={page === lastPage}
						>
							<ChevronRight size={15} />
						</StepButton>
						<StepButton
							label="Last page"
							onClick={() => goTo(lastPage)}
							disabled={page === lastPage}
						>
							<ChevronLast size={15} />
						</StepButton>
					</div>
				</div>
			)}
		</section>
	);
}

import { ChevronLeft, ChevronRight } from "lucide-react";
import { STATS_PERIODS, type StatsPeriod, type StatsRange } from "./statsRange";

/** Every control in the overlay's header and toolbar has this height. */
export const CONTROL_HEIGHT = 28;

/** A bordered group of joined buttons. */
export const GROUP_CLASS =
	"flex items-center rounded-md border border-[var(--border)] bg-[var(--bg-secondary)]";
export const GROUP_STYLE = { height: CONTROL_HEIGHT, padding: 2 } as const;

export function StatsRangeControls({
	period,
	onPeriodChange,
	offset,
	onOffsetChange,
	range,
}: {
	period: StatsPeriod;
	onPeriodChange: (p: StatsPeriod) => void;
	offset: number;
	onOffsetChange: (o: number) => void;
	range: StatsRange;
}) {
	return (
		<div
			style={{
				display: "flex",
				flexWrap: "wrap",
				alignItems: "center",
				gap: 8,
			}}
		>
			{/* The stepper comes first, so the segments stay put when "All",
			    which has nothing to step through, hides it. */}
			{range.steppable && (
				<div className={GROUP_CLASS} style={GROUP_STYLE}>
					<StepButton
						onClick={() => onOffsetChange(offset - 1)}
						label="Previous"
					>
						<ChevronLeft size={15} />
					</StepButton>
					<span
						style={{
							minWidth: 92,
							padding: "0 4px",
							textAlign: "center",
							fontSize: 12,
							whiteSpace: "nowrap",
							color: "var(--fg-primary)",
							fontVariantNumeric: "tabular-nums",
						}}
					>
						{range.label}
					</span>
					<StepButton
						onClick={() => offset < 0 && onOffsetChange(offset + 1)}
						label="Next"
						disabled={offset >= 0}
					>
						<ChevronRight size={15} />
					</StepButton>
				</div>
			)}
			<div className={GROUP_CLASS} style={{ ...GROUP_STYLE, gap: 2 }}>
				{STATS_PERIODS.map((p) => {
					const active = p.id === period;
					return (
						<button
							key={p.id}
							type="button"
							aria-pressed={active}
							onClick={() => onPeriodChange(p.id)}
							className={`rounded ${
								active
									? "bg-[var(--accent)] text-[var(--bg-primary)]"
									: "bg-transparent text-[var(--fg-secondary)] hover:bg-[var(--bg-tertiary)] hover:text-[var(--fg-primary)]"
							}`}
							style={{
								height: "100%",
								fontSize: 12,
								padding: "0 11px",
								border: "none",
								cursor: "pointer",
								fontWeight: active ? 600 : 400,
							}}
						>
							{p.label}
						</button>
					);
				})}
			</div>
		</div>
	);
}

export function StepButton({
	children,
	onClick,
	label,
	disabled,
}: {
	children: React.ReactNode;
	onClick: () => void;
	label: string;
	disabled?: boolean;
}) {
	return (
		<button
			type="button"
			onClick={onClick}
			disabled={disabled}
			aria-label={label}
			className="flex items-center justify-center rounded bg-transparent text-[var(--fg-secondary)] enabled:hover:bg-[var(--bg-tertiary)] enabled:hover:text-[var(--fg-primary)]"
			style={{
				width: 24,
				height: "100%",
				border: "none",
				cursor: disabled ? "default" : "pointer",
				opacity: disabled ? 0.35 : 1,
			}}
		>
			{children}
		</button>
	);
}

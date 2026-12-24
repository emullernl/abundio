import type { CSSProperties, ReactNode } from "react";
import {
	type IntervalUnit,
	localTimeZone,
	type RepeatEnds,
	type RepeatForm,
	type RepeatKind,
	WEEKDAYS,
	withEnds,
} from "../../lib/repeatingTasks";
import { Select } from "../PromptActions/Select";

const KINDS: { value: RepeatKind; label: string }[] = [
	{ value: "none", label: "Once" },
	{ value: "interval", label: "On an interval" },
	{ value: "times", label: "At set times" },
	{ value: "backToBack", label: "Back-to-back" },
];

const ENDS: { value: RepeatEnds; label: string }[] = [
	{ value: "never", label: "Never" },
	{ value: "date", label: "On a date" },
];

const UNITS: { value: IntervalUnit; label: string }[] = [
	{ value: "minutes", label: "minutes" },
	{ value: "hours", label: "hours" },
	{ value: "days", label: "days" },
];

const inputStyle: CSSProperties = {
	height: 30,
	padding: "0 9px",
	fontSize: 12.5,
	borderRadius: 6,
	color: "var(--fg-primary)",
	backgroundColor: "var(--bg-primary)",
	border: "1px solid var(--border)",
	outline: "none",
	colorScheme: "var(--color-scheme)",
};

/**
 * The **Repeat** part of New task (ADR-0103): once, or as one of the three
 * schedules with its limits. `canStop` false hides "Once": a Repeating task
 * being changed keeps repeating.
 */
export function RepeatFields({
	form,
	canStop,
	onChange,
}: {
	form: RepeatForm;
	canStop: boolean;
	onChange: (form: RepeatForm) => void;
}) {
	const set = (change: Partial<RepeatForm>) => onChange({ ...form, ...change });
	const kinds = canStop ? KINDS : KINDS.filter((k) => k.value !== "none");
	return (
		<div className="flex flex-col" style={{ gap: 12 }}>
			<Segmented
				label="Repeat"
				options={kinds}
				value={form.kind}
				onChange={(kind) => set({ kind })}
			/>

			{form.kind === "interval" && (
				<Line>
					Every
					<input
						aria-label="Every"
						inputMode="numeric"
						value={form.every}
						onChange={(e) => set({ every: e.target.value })}
						style={{ ...inputStyle, width: 64 }}
					/>
					<Select
						aria-label="Interval unit"
						value={form.unit}
						options={UNITS}
						onChange={(unit) => set({ unit: unit as IntervalUnit })}
						width={110}
						style={inputStyle}
					/>
					<Hint>
						From one start to the next. The first run starts right away.
					</Hint>
				</Line>
			)}

			{form.kind === "backToBack" && (
				<Line>
					Pause of
					<input
						aria-label="Pause in minutes"
						inputMode="numeric"
						placeholder="0"
						value={form.pause}
						onChange={(e) => set({ pause: e.target.value })}
						style={{ ...inputStyle, width: 64 }}
					/>
					minutes
					<Hint>
						After each run ends, then the next starts. The first starts right
						away.
					</Hint>
				</Line>
			)}

			{form.kind === "times" && (
				<div className="flex flex-col" style={{ gap: 8 }}>
					<fieldset
						aria-label="Weekdays"
						className="flex flex-wrap"
						style={{ gap: 5, border: "none" }}
					>
						{WEEKDAYS.map(({ day, short, name }) => {
							const on = form.days.includes(day);
							return (
								<button
									key={day}
									type="button"
									aria-pressed={on}
									aria-label={name}
									onClick={() =>
										set({
											days: on
												? form.days.filter((d) => d !== day)
												: [...form.days, day],
										})
									}
									className={
										on
											? "text-[var(--fg-primary)]"
											: "text-[var(--fg-secondary)] hover:text-[var(--fg-primary)] hover:bg-[var(--bg-tertiary)]"
									}
									style={{
										height: 28,
										minWidth: 44,
										padding: "0 8px",
										borderRadius: 6,
										fontSize: 12,
										cursor: "pointer",
										border: `1px solid ${on ? "var(--accent)" : "var(--border)"}`,
										background: on
											? "color-mix(in srgb, var(--accent) 14%, transparent)"
											: undefined,
									}}
								>
									{short}
								</button>
							);
						})}
					</fieldset>
					<Line>
						at
						<input
							type="time"
							aria-label="Time"
							placeholder="HH:MM"
							value={form.time}
							onChange={(e) => set({ time: e.target.value })}
							style={{ ...inputStyle, width: 110 }}
						/>
						<Hint>
							{form.timeZone === localTimeZone()
								? "In this computer’s time zone, also when the task runs on a host elsewhere."
								: `In the ${form.timeZone} time zone.`}
						</Hint>
					</Line>
				</div>
			)}

			{form.kind !== "none" && (
				<>
					<div
						className="grid"
						style={{ gridTemplateColumns: "1fr 1fr", gap: 10 }}
					>
						<Field label="Stop after (runs)">
							<input
								aria-label="Maximum number of runs"
								inputMode="numeric"
								placeholder="No limit"
								value={form.maxRuns}
								onChange={(e) => set({ maxRuns: e.target.value })}
								style={{ ...inputStyle, width: "100%" }}
							/>
						</Field>
						<Field label="Longest run (minutes)">
							<input
								aria-label="Time limit per run in minutes"
								inputMode="numeric"
								placeholder="No limit"
								value={form.timeLimit}
								onChange={(e) => set({ timeLimit: e.target.value })}
								style={{ ...inputStyle, width: "100%" }}
							/>
						</Field>
					</div>
					<Field label="Ends">
						<div
							className="grid items-center"
							style={{ gridTemplateColumns: "1fr 1fr", gap: 10 }}
						>
							<Segmented
								label="Ends"
								options={ENDS}
								value={form.ends}
								onChange={(ends) => onChange(withEnds(form, ends, Date.now()))}
							/>
							{/* Only for an end: WebKit draws today in an empty date field,
							    which reads as an end that is set. */}
							{form.ends === "date" && (
								<div className="flex" style={{ gap: 6 }}>
									<input
										type="date"
										aria-label="End date"
										placeholder="YYYY-MM-DD"
										value={form.endDate}
										onChange={(e) => set({ endDate: e.target.value })}
										style={{ ...inputStyle, flex: "1.4 1 0", minWidth: 0 }}
									/>
									<input
										type="time"
										aria-label="End time"
										placeholder="HH:MM"
										value={form.endTime}
										onChange={(e) => set({ endTime: e.target.value })}
										style={{ ...inputStyle, flex: "1 1 0", minWidth: 0 }}
									/>
								</div>
							)}
						</div>
					</Field>
				</>
			)}
		</div>
	);
}

/** One choice out of a few, as a row of equal parts. */
function Segmented<T extends string>({
	label,
	options,
	value,
	onChange,
}: {
	label: string;
	options: { value: T; label: string }[];
	value: T;
	onChange: (value: T) => void;
}) {
	return (
		<div
			role="radiogroup"
			aria-label={label}
			className="grid rounded-lg"
			style={{
				gridTemplateColumns: `repeat(${options.length}, 1fr)`,
				gap: 4,
				padding: 4,
				backgroundColor: "var(--bg-primary)",
				border: "1px solid var(--border)",
			}}
		>
			{options.map((o) => {
				const selected = o.value === value;
				return (
					// biome-ignore lint/a11y/useSemanticElements: a segmented control, drawn as the ones around it
					<button
						key={o.value}
						type="button"
						role="radio"
						aria-checked={selected}
						onClick={() => onChange(o.value)}
						className={`rounded-md transition-colors ${
							selected
								? "text-[var(--fg-primary)]"
								: "text-[var(--fg-secondary)] hover:text-[var(--fg-primary)] hover:bg-[var(--bg-tertiary)]"
						}`}
						style={{
							height: 28,
							fontSize: 12,
							fontWeight: selected ? 600 : 400,
							cursor: "pointer",
							background: selected
								? "color-mix(in srgb, var(--accent) 16%, transparent)"
								: undefined,
							boxShadow: selected ? "inset 0 0 0 1px var(--accent)" : undefined,
						}}
					>
						{o.label}
					</button>
				);
			})}
		</div>
	);
}

function Line({ children }: { children: ReactNode }) {
	return (
		<div
			className="flex flex-wrap items-center"
			style={{ gap: 8, fontSize: 12.5, color: "var(--fg-primary)" }}
		>
			{children}
		</div>
	);
}

function Hint({ children }: { children: ReactNode }) {
	return (
		<span style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}>
			{children}
		</span>
	);
}

function Field({ label, children }: { label: string; children: ReactNode }) {
	return (
		<div className="flex flex-col" style={{ gap: 4, minWidth: 0 }}>
			<span
				className="truncate"
				style={{ fontSize: 11, color: "var(--fg-secondary)" }}
			>
				{label}
			</span>
			{children}
		</div>
	);
}

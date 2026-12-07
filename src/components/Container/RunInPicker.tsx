import { Container } from "lucide-react";
import { useEffect, useRef, useState } from "react";

/** One choice of the **Run in** picker (ADR-0084). */
export interface RunInChoice {
	value: string;
	/** What the Workspace runs in: "Its own container", "api's container". */
	title: string;
	/** The container's Docker name, or what happens when there is none yet. */
	container: string | null;
	/** The Docker context it is on (ADR-0085). */
	context?: string | null;
	/** What else is said about it: the Workspaces already in it. */
	note?: string;
	/** The shared container's colour, as its icon in the sidebar has it. */
	color?: string | null;
}

/** Rows shown before the list scrolls inside itself. */
export const RUN_IN_VISIBLE_ROWS = 5;
/** Rows from which a filter box is shown above the list. */
export const RUN_IN_FILTER_FROM = 7;
/** One row's height with its gap, for the list's height limit. */
const ROW_HEIGHT = 52;

/** Whether a choice matches the filter: its title or its container name. */
export function runInMatches(c: RunInChoice, query: string): boolean {
	const q = query.trim().toLowerCase();
	if (!q) return true;
	return (
		c.title.toLowerCase().includes(q) ||
		(c.container ?? "").toLowerCase().includes(q)
	);
}

/**
 * **Run in**: which container a Container workspace's terminals run in, as a
 * list of choices with each container's name, so the user sees which one
 * they pick. Arrow keys move between them, like a radio group.
 */
export function RunInPicker({
	choices,
	value,
	onChange,
	disabled,
}: {
	choices: RunInChoice[];
	value: string;
	onChange: (value: string) => void;
	disabled?: boolean;
}) {
	const groupRef = useRef<HTMLDivElement>(null);
	const [query, setQuery] = useState("");
	const filtering = choices.length >= RUN_IN_FILTER_FROM;
	// The selected row stays listed whatever the filter says.
	const shown = filtering
		? choices.filter((c) => c.value === value || runInMatches(c, query))
		: choices;
	const index = Math.max(
		0,
		shown.findIndex((c) => c.value === value),
	);
	// The current choice is in view when the list opens, however long.
	useEffect(() => {
		groupRef.current
			?.querySelector<HTMLElement>('[aria-checked="true"]')
			?.scrollIntoView?.({ block: "nearest" });
	}, []);
	const onKeyDown = (e: React.KeyboardEvent) => {
		const step =
			e.key === "ArrowDown" || e.key === "ArrowRight"
				? 1
				: e.key === "ArrowUp" || e.key === "ArrowLeft"
					? -1
					: 0;
		if (!step || disabled) return;
		e.preventDefault();
		const next = (index + step + shown.length) % shown.length;
		onChange(shown[next].value);
		groupRef.current
			?.querySelector<HTMLElement>(`[data-run-in-index="${next}"]`)
			?.focus();
	};
	return (
		<div className="flex flex-col" style={{ gap: 6 }}>
			{filtering && (
				<input
					type="search"
					aria-label="Filter containers"
					placeholder="Filter by workspace or container name"
					value={query}
					onChange={(e) => setQuery(e.target.value)}
					className="rounded-md outline-none focus:border-[var(--accent)]"
					style={{
						padding: "6px 10px",
						fontSize: 12,
						color: "var(--fg-primary)",
						backgroundColor: "var(--bg-primary)",
						border: "1px solid var(--border)",
					}}
				/>
			)}
			<div
				ref={groupRef}
				role="radiogroup"
				aria-label="Run in"
				data-run-in-list
				className="flex flex-col"
				style={{
					gap: 6,
					maxHeight: RUN_IN_VISIBLE_ROWS * ROW_HEIGHT - 6,
					overflowY: "auto",
				}}
				onKeyDown={onKeyDown}
			>
				{shown.map((c, i) => {
					const selected = i === index;
					return (
						// biome-ignore lint/a11y/useSemanticElements: a row, not a native radio
						<button
							type="button"
							key={c.value}
							role="radio"
							aria-checked={selected}
							data-run-in-index={i}
							data-run-in-value={c.value}
							tabIndex={selected ? 0 : -1}
							disabled={disabled}
							onClick={() => onChange(c.value)}
							className={`flex flex-shrink-0 items-center rounded-lg text-left transition-colors ${
								selected ? "" : "enabled:hover:bg-[var(--bg-tertiary)]"
							} enabled:cursor-pointer disabled:opacity-60`}
							style={{
								gap: 10,
								padding: "8px 12px",
								backgroundColor: selected
									? "color-mix(in srgb, var(--accent) 14%, var(--bg-primary))"
									: "var(--bg-primary)",
								border: `1px solid ${
									selected
										? "color-mix(in srgb, var(--accent) 60%, var(--border))"
										: "var(--border)"
								}`,
							}}
						>
							<span
								aria-hidden
								className="flex flex-shrink-0 items-center justify-center rounded-full"
								style={{
									width: 14,
									height: 14,
									border: `1.5px solid ${selected ? "var(--accent)" : "var(--fg-secondary)"}`,
								}}
							>
								{selected && (
									<span
										className="rounded-full"
										style={{
											width: 6,
											height: 6,
											backgroundColor: "var(--accent)",
										}}
									/>
								)}
							</span>
							<span
								aria-hidden
								className="inline-flex flex-shrink-0"
								style={{ color: c.color ?? "var(--fg-secondary)" }}
							>
								<Container size={14} strokeWidth={2} />
							</span>
							<span className="flex min-w-0 flex-col" style={{ gap: 2 }}>
								<span style={{ fontSize: 13, color: "var(--fg-primary)" }}>
									{c.title}
								</span>
								<span
									className="truncate"
									style={{
										fontSize: 11,
										color: "var(--fg-secondary)",
									}}
								>
									{c.container ? (
										<span className="font-mono">{c.container}</span>
									) : (
										"A new container, built when it starts"
									)}
									{c.container && c.context && ` on ${c.context}`}
									{c.note && ` · ${c.note}`}
								</span>
							</span>
						</button>
					);
				})}
			</div>
		</div>
	);
}

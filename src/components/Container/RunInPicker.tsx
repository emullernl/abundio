import { Container } from "lucide-react";
import { useRef } from "react";

/** One choice of the **Run in** picker (ADR-0084). */
export interface RunInChoice {
	value: string;
	/** What the Workspace runs in: "Its own container", "api's container". */
	title: string;
	/** The container's Docker name, or what happens when there is none yet. */
	container: string | null;
	/** What else is said about it: the Workspaces already in it. */
	note?: string;
	/** The shared container's colour, as its icon in the sidebar has it. */
	color?: string | null;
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
	const index = Math.max(
		0,
		choices.findIndex((c) => c.value === value),
	);
	const onKeyDown = (e: React.KeyboardEvent) => {
		const step =
			e.key === "ArrowDown" || e.key === "ArrowRight"
				? 1
				: e.key === "ArrowUp" || e.key === "ArrowLeft"
					? -1
					: 0;
		if (!step || disabled) return;
		e.preventDefault();
		const next = (index + step + choices.length) % choices.length;
		onChange(choices[next].value);
		groupRef.current
			?.querySelector<HTMLElement>(`[data-run-in-index="${next}"]`)
			?.focus();
	};
	return (
		<div
			ref={groupRef}
			role="radiogroup"
			aria-label="Run in"
			className="flex flex-col"
			style={{ gap: 6 }}
			onKeyDown={onKeyDown}
		>
			{choices.map((c, i) => {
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
						className={`flex items-center rounded-lg text-left transition-colors ${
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
								{c.note && ` · ${c.note}`}
							</span>
						</span>
					</button>
				);
			})}
		</div>
	);
}

import { useMemo } from "react";
import { isMac, isWindows } from "../../lib/platform";
import {
	REDUCE_TRANSPARENCY_CHOICES,
	type ReduceTransparencyChoice,
} from "../../lib/reduceTransparency";
import { themeList } from "../../lib/themes";
import { useSettingsStore } from "../../stores/settingsStore";
import { SectionLabel, ToggleRow } from "./primitives";
import { ThemeCard } from "./ThemeCard";

export function ThemeSection() {
	const currentTheme = useSettingsStore((s) => s.theme);
	const setTheme = useSettingsStore((s) => s.setTheme);
	const focusSweep = useSettingsStore((s) => s.focusSweep);
	const setFocusSweep = useSettingsStore((s) => s.setFocusSweep);
	const reduceTransparency = useSettingsStore((s) => s.reduceTransparency);
	const setReduceTransparency = useSettingsStore(
		(s) => s.setReduceTransparency,
	);
	const systemReduceTransparency = useSettingsStore(
		(s) => s.systemReduceTransparency,
	);

	const darkThemes = useMemo(
		() => themeList().filter((t) => t.variant === "dark"),
		[],
	);
	const lightThemes = useMemo(
		() => themeList().filter((t) => t.variant === "light"),
		[],
	);

	return (
		<div className="flex-1 min-h-0 overflow-y-auto flex flex-col gap-5">
			<div>
				<SectionLabel>Dark</SectionLabel>
				<div
					className="grid gap-3"
					style={{ gridTemplateColumns: "repeat(2, 1fr)" }}
				>
					{darkThemes.map((theme) => (
						<ThemeCard
							key={theme.name}
							theme={theme}
							isActive={theme.name === currentTheme}
							onSelect={() => setTheme(theme.name)}
						/>
					))}
				</div>
			</div>
			<div>
				<SectionLabel>Light</SectionLabel>
				<div
					className="grid gap-3"
					style={{ gridTemplateColumns: "repeat(2, 1fr)" }}
				>
					{lightThemes.map((theme) => (
						<ThemeCard
							key={theme.name}
							theme={theme}
							isActive={theme.name === currentTheme}
							onSelect={() => setTheme(theme.name)}
						/>
					))}
				</div>
			</div>
			<div>
				<SectionLabel>Transparency</SectionLabel>
				<ReduceTransparencyRow
					choice={reduceTransparency}
					onChange={setReduceTransparency}
					systemReduces={systemReduceTransparency}
				/>
			</div>
			<div>
				<SectionLabel>Focus Sweep</SectionLabel>
				<ToggleRow
					checked={focusSweep}
					onChange={setFocusSweep}
					label="Sweep the border of a pane when it gains focus"
					description="In a tab with more than one pane, a short accent-coloured arc runs once around the pane that gains focus, so you can see where focus landed. With reduced motion turned on in your system settings, the border lights up and fades instead."
				/>
			</div>
		</div>
	);
}

const CHOICE_LABELS: Record<ReduceTransparencyChoice, string> = {
	system: "System",
	on: "On",
	off: "Off",
};

/** What the System choice follows on this computer, in words. */
export function systemReduceTransparencyNote(
	systemReduces: boolean | null,
): string {
	if (isMac) {
		if (systemReduces === null) return "Follows macOS's Reduce transparency.";
		return systemReduces
			? "macOS's Reduce transparency is on, so transparency is reduced."
			: "macOS's Reduce transparency is off, so the effects are shown.";
	}
	if (isWindows) {
		if (systemReduces === null) return "Follows Windows' Transparency effects.";
		return systemReduces
			? "Windows' Transparency effects are off, so transparency is reduced."
			: "Windows' Transparency effects are on, so the effects are shown.";
	}
	return "This system has no such option, so System means Off.";
}

/** **Reduce transparency** (ADR-0087): System / On / Off, side by side. */
export function ReduceTransparencyRow({
	choice,
	onChange,
	systemReduces,
}: {
	choice: ReduceTransparencyChoice;
	onChange: (choice: ReduceTransparencyChoice) => void;
	systemReduces: boolean | null;
}) {
	return (
		<div
			className="flex flex-col gap-2 rounded-lg"
			style={{
				padding: "10px 12px",
				backgroundColor: "var(--bg-primary)",
				border: "1px solid var(--border)",
			}}
		>
			<div className="flex items-center gap-3">
				<div className="flex-1 min-w-0">
					<div
						style={{
							fontSize: 13,
							color: "var(--fg-primary)",
							lineHeight: 1.3,
						}}
					>
						Reduce transparency
					</div>
					<div
						style={{
							fontSize: 11,
							color: "var(--fg-secondary)",
							marginTop: 2,
							lineHeight: 1.4,
						}}
					>
						Show solid backgrounds instead of the accent glow, see-through
						terminals and blurred dialog backdrops. Lighter on the GPU. Works
						with every theme.
					</div>
				</div>
				<div
					role="radiogroup"
					aria-label="Reduce transparency"
					className="flex shrink-0 rounded-md overflow-hidden"
					style={{ border: "1px solid var(--border)" }}
				>
					{REDUCE_TRANSPARENCY_CHOICES.map((c, i) => {
						const selected = c === choice;
						return (
							// biome-ignore lint/a11y/useSemanticElements: a segmented control, not a form of radio inputs
							<button
								key={c}
								type="button"
								role="radio"
								aria-checked={selected}
								onClick={() => onChange(c)}
								className={
									selected
										? "bg-[var(--accent)] text-[var(--bg-primary)]"
										: "bg-transparent text-[var(--fg-secondary)] hover:bg-[var(--bg-tertiary)] hover:text-[var(--fg-primary)]"
								}
								style={{
									padding: "4px 12px",
									fontSize: 12,
									borderLeft: i === 0 ? "none" : "1px solid var(--border)",
									cursor: "pointer",
								}}
							>
								{CHOICE_LABELS[c]}
							</button>
						);
					})}
				</div>
			</div>
			{choice === "system" && (
				<div
					data-testid="reduce-transparency-system-note"
					style={{
						fontSize: 11,
						color: "var(--fg-secondary)",
						lineHeight: 1.4,
					}}
				>
					{systemReduceTransparencyNote(systemReduces)}
				</div>
			)}
		</div>
	);
}

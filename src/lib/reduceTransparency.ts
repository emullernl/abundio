/**
 * **Reduce transparency** (ADR-0087): the pure rules and the one place that
 * marks the document with the effective value.
 *
 * While in effect, the root element carries `data-reduce-transparency`, and
 * `globals.css` turns the **Ambient glow** and the dialog backdrop blur off
 * under it. Terminals get the theme's solid background through
 * `terminalSettingsBridge` (see `settingsStore`).
 */

export type ReduceTransparencyChoice = "system" | "on" | "off";

export const REDUCE_TRANSPARENCY_CHOICES: readonly ReduceTransparencyChoice[] =
	["system", "on", "off"];

export function isReduceTransparencyChoice(
	value: unknown,
): value is ReduceTransparencyChoice {
	return value === "system" || value === "on" || value === "off";
}

/**
 * Whether transparency is reduced, from the user's choice and what the
 * computer asks. `system` is `null` until the computer has answered (and in
 * the browser demo): then System means off, like Linux.
 */
export function effectiveReduceTransparency(
	choice: ReduceTransparencyChoice,
	system: boolean | null,
): boolean {
	if (choice === "on") return true;
	if (choice === "off") return false;
	return system === true;
}

export const REDUCE_TRANSPARENCY_ATTRIBUTE = "data-reduce-transparency";

/** Mark (or unmark) the document. Safe to repeat. */
export function applyReduceTransparencyAttribute(reduce: boolean): void {
	if (typeof document === "undefined") return;
	const root = document.documentElement;
	if (reduce) root.setAttribute(REDUCE_TRANSPARENCY_ATTRIBUTE, "");
	else root.removeAttribute(REDUCE_TRANSPARENCY_ATTRIBUTE);
}

/**
 * The computer's last answer, remembered on this device so a window opens
 * with the right look before Rust has answered again. Not a setting: it is
 * never synced or shown as a choice.
 */
const SYSTEM_KEY = "abundio-system-reduce-transparency";

export function readRememberedSystemValue(): boolean | null {
	try {
		const raw = localStorage.getItem(SYSTEM_KEY);
		return raw === "true" ? true : raw === "false" ? false : null;
	} catch {
		return null;
	}
}

export function rememberSystemValue(value: boolean): void {
	try {
		localStorage.setItem(SYSTEM_KEY, String(value));
	} catch {
		// Storage can be unavailable; the next window just asks Rust.
	}
}

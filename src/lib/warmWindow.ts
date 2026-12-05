/**
 * Whether this Window keeps its **Warm Tabs** (ADR-0080).
 *
 * The browser's WebGL context limit may be shared by every Window, so a Window
 * the user has left gives its Warm Tabs up. Not at once: a quick trip to
 * another app and back would otherwise drop up to 11 contexts and rebuild them
 * (~85 ms each) every time. They go only after the Window has stayed
 * unfocused for WARM_DROP_DELAY_MS, and come back as soon as it is focused.
 */

/** How long a Window must stay unfocused before it gives its Warm Tabs up. */
export const WARM_DROP_DELAY_MS = 5000;

export interface Timers {
	set(fn: () => void, ms: number): unknown;
	clear(handle: unknown): void;
}

const realTimers: Timers = {
	set: (fn, ms) => setTimeout(fn, ms),
	clear: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

export interface WarmWindowGate {
	/** Whether Warm Tabs are kept now. */
	warm(): boolean;
	/** Report a Window focus change. */
	focusChanged(focused: boolean): void;
}

/** `onChange` runs whenever `warm()` changes. */
export function createWarmWindowGate(
	initiallyFocused: boolean,
	onChange: () => void,
	delayMs = WARM_DROP_DELAY_MS,
	timers: Timers = realTimers,
): WarmWindowGate {
	let warm = initiallyFocused;
	let timer: unknown;
	const cancel = () => {
		if (timer !== undefined) timers.clear(timer);
		timer = undefined;
	};
	return {
		warm: () => warm,
		focusChanged(focused) {
			cancel();
			if (focused) {
				if (!warm) {
					warm = true;
					onChange();
				}
				return;
			}
			if (!warm) return;
			timer = timers.set(() => {
				timer = undefined;
				warm = false;
				onChange();
			}, delayMs);
		},
	};
}

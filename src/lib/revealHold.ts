/**
 * Keeping a terminal hidden until it is ready to be seen (ADR-0080).
 *
 * Two things hide a terminal for a moment: projection, while it is fitted into
 * a new container, and a renderer change (WebGL loaded or disposed), while the
 * new renderer has not drawn yet — xterm's two renderers place glyphs slightly
 * differently, so showing the change would make the text jump. Each takes a
 * **hold**; the terminal is shown again when the last one is released.
 *
 * Pure apart from the callbacks it is given, so jsdom can test it.
 */

/** The longest a renderer change keeps a pane hidden, so a pane whose new
 *  renderer never draws (a refused context, a pane scrolled off screen) is
 *  never stuck blank. */
export const REVEAL_TIMEOUT_MS = 200;

/** A safety limit for a pane on screen hidden while it waits for its WebGL
 *  context. The reconcile step that loads it normally ends the wait first (it
 *  shows a pane it could not load at once), so this only fires when that step
 *  never runs. It must outlast a slow switch: a timer that fires before the
 *  step shows the DOM renderer first, which is the jump this prevents. */
export const PENDING_LOAD_TIMEOUT_MS = 1000;

export interface RevealHolds {
	/** Hide until the returned release is called. Releasing twice is harmless. */
	hold(): () => void;
	/** Whether any hold is still out. */
	held(): boolean;
	/** Run `fn` once nothing holds the terminal: now, or at the reveal. */
	whenRevealed(fn: () => void): void;
}

/**
 * `apply(true)` when the first hold is taken, `apply(false)` and then
 * `onReveal` when the last one is released.
 */
export function createRevealHolds(
	apply: (hidden: boolean) => void,
	onReveal: () => void = () => {},
): RevealHolds {
	let count = 0;
	let waiting: Array<() => void> = [];

	const reveal = () => {
		apply(false);
		onReveal();
		const fns = waiting;
		waiting = [];
		for (const fn of fns) fn();
	};

	return {
		hold() {
			if (count++ === 0) apply(true);
			let released = false;
			return () => {
				if (released) return;
				released = true;
				if (--count === 0) reveal();
			};
		},
		held: () => count > 0,
		whenRevealed(fn) {
			if (count === 0) fn();
			else waiting.push(fn);
		},
	};
}

export interface RenderSource {
	/** Subscribe to the terminal's next renders (xterm's `onRender`). */
	onRender(fn: () => void): { dispose(): void };
}

export interface Timers {
	set(fn: () => void, ms: number): unknown;
	clear(handle: unknown): void;
}

const realTimers: Timers = {
	set: (fn, ms) => setTimeout(fn, ms),
	clear: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

/**
 * Hide the terminal across a renderer change: call this right after the
 * change, and it is shown again at its first render since, or after
 * `timeoutMs`, whichever comes first.
 */
export function holdUntilRendered(
	holds: RevealHolds,
	source: RenderSource,
	timeoutMs = REVEAL_TIMEOUT_MS,
	timers: Timers = realTimers,
): void {
	const release = holds.hold();
	let done = false;
	let sub: { dispose(): void } | undefined;
	let timer: unknown;
	const finish = () => {
		if (done) return;
		done = true;
		sub?.dispose();
		if (timer !== undefined) timers.clear(timer);
		release();
	};
	sub = source.onRender(finish);
	if (done) {
		sub.dispose();
		return;
	}
	timer = timers.set(finish, timeoutMs);
}

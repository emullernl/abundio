import { memo, useCallback, useEffect, useRef } from "react";
import { fleetConsoleShowing } from "../../lib/fleetFocus";
import { perfMeasure } from "../../lib/perfMarks";
import { getTarget, onTargetChange } from "../../lib/portalRegistry";
import { needsPtyResizeOnProject } from "../../lib/projectionResize";
import {
	beginResizeFilter,
	createTerminal,
	destroyTerminal,
	ensurePtySpawned,
	ensureWebglLoaded,
	getTerminal,
	holdReveal,
	isPtySpawned,
	markProgramRedrawNeeded,
	markSettled,
	resizePtyToTerminal,
	whenRevealed,
} from "../../lib/terminalManager";
import { getTheme } from "../../lib/themes";
import { useSettingsStore } from "../../stores/settingsStore";
import "@xterm/xterm/css/xterm.css";

interface Props {
	paneId: string;
	ptyId: string;
	cwd: string;
}

/** How long a pane's size must hold still before the terminal refits and its
 *  PTY is resized. Long enough to ride out a divider drag, short enough that
 *  the refit follows the release without a visible lag. */
const RESIZE_SETTLE_MS = 150;

export const TerminalInstance = memo(function TerminalInstance({
	paneId,
	ptyId,
	cwd,
}: Props) {
	const stableRef = useRef<HTMLDivElement>(null);
	const ptyIdRef = useRef(ptyId);
	// `cwd` is only consumed at PTY spawn time. After that, the shell tracks
	// its own working directory and reports changes via the cwd_change shell-
	// integration event. Hold it in a ref instead of letting it gate the
	// effect — otherwise every `cd` stamps a new cwd into the layout
	// (`stampCwdOnPane`), the prop changes, the effect re-runs, projectInto
	// re-projects, and the visibility-hidden flicker during projection drops
	// keyboard focus from the textarea in WKWebView. That's how the cursor
	// was going hollow on every cd.
	const cwdRef = useRef(cwd);
	const destroyTimerRef = useRef<ReturnType<typeof setTimeout>>(undefined);
	const resizeObserverRef = useRef<ResizeObserver | null>(null);
	const resizeTimerRef = useRef<ReturnType<typeof setTimeout>>(undefined);
	const rafRef = useRef<number | null>(null);
	// The hold the current projection keeps on the terminal until it has
	// painted (`revealHold.ts`); released by the next projection or a retract.
	const projectionHoldRef = useRef<(() => void) | null>(null);

	const releaseProjectionHold = useCallback(() => {
		projectionHoldRef.current?.();
		projectionHoldRef.current = null;
	}, []);

	const cleanupResizeObserver = useCallback(() => {
		clearTimeout(resizeTimerRef.current);
		if (rafRef.current !== null) {
			cancelAnimationFrame(rafRef.current);
			rafRef.current = null;
		}
		resizeObserverRef.current?.disconnect();
		resizeObserverRef.current = null;
	}, []);

	const projectInto = useCallback(
		(id: string, target: HTMLDivElement) => {
			const managed = getTerminal(id);
			if (!managed) return;

			const termEl = managed.term.element;
			const projectStart = performance.now();

			// Moving the element below drops keyboard focus (so did the retract
			// before it); hiding it does not, since that uses opacity. Focus is
			// handed back on reveal (`projectionFocus.ts`, applied by the
			// terminal manager whenever a terminal is revealed).

			// Hide terminal during projection to prevent flicker from
			// fit/restore/resize. A renderer change meanwhile (WebGL loaded
			// below) holds it hidden longer, until the new renderer has drawn,
			// so the text never jumps into place (ADR-0080).
			// The new hold first, so releasing the old one is no reveal.
			const releaseHold = holdReveal(id);
			releaseProjectionHold();
			projectionHoldRef.current = releaseHold;

			if (termEl && termEl.parentElement !== target) {
				target.appendChild(termEl);
				// Moved into another container: its program may need to redraw.
				markProgramRedrawNeeded(id);
			}

			// Set up ResizeObserver BEFORE fitting so the first callback (fired
			// once the browser has computed flexbox layout) drives the initial fit.
			// This avoids calling fit() synchronously before the container has its
			// real dimensions, which caused terminals to not use their full width.
			let initialised = false;
			cleanupResizeObserver();
			resizeObserverRef.current = new ResizeObserver(() => {
				if (target.offsetWidth === 0 || target.offsetHeight === 0) return;
				if (rafRef.current !== null) return;
				rafRef.current = requestAnimationFrame(() => {
					rafRef.current = null;

					if (!initialised) {
						// First callback — container now has real dimensions
						initialised = true;
						const prevCols = managed.term.cols;
						const prevRows = managed.term.rows;
						const fitStart = performance.now();
						managed.fitAddon.fit();
						perfMeasure("abundio:fit", fitStart, id);
						const gridChanged =
							managed.term.cols !== prevCols || managed.term.rows !== prevRows;
						// Retry WebGL loading now that the terminal is in a visible,
						// sized container. The first attempt during createTerminal
						// runs while the canvas is still 0×0 offscreen, which some
						// browsers refuse — if that failed, xterm silently fell back
						// to its DOM renderer and we'd see wrong glyph metrics.
						ensureWebglLoaded(id);
						// Deferred-spawn path: for new PTYs, spawn is postponed
						// until the terminal is projected into a real-sized
						// container so the shell never observes a size change.
						// For PTYs already spawned (reconnection or workspace
						// switch), fall back to the original resize-on-project
						// behavior under a filterResets grace window — unless the
						// grid is the size the PTY already has, the usual case for a
						// switch: then the program sees no resize and has nothing to
						// redraw, so there is nothing to filter either. (A
						// reconnection is sized by initPty, once its listeners are up.)
						if (!isPtySpawned(id)) {
							ensurePtySpawned(id);
						} else if (
							managed.ptyId &&
							needsPtyResizeOnProject({
								gridChanged,
								sizedBefore: managed.ptySized,
							})
						) {
							beginResizeFilter(id);
							resizePtyToTerminal(managed);
						}
						// Reveal after the browser has painted the settled content
						requestAnimationFrame(() => {
							// Its own hold: a newer projection may have replaced it.
							if (projectionHoldRef.current === releaseHold) {
								projectionHoldRef.current = null;
							}
							releaseHold();
							markSettled(id);
							whenRevealed(id, () =>
								perfMeasure("abundio:project", projectStart, id),
							);
						});
						return;
					}

					// Subsequent callbacks — a divider drag or window resize. Both the
					// xterm refit and the PTY resize wait until the size has been
					// still for RESIZE_SETTLE_MS: refitting on every frame of a drag
					// reflows the text continuously, and each settle point the PTY
					// saw made the program redraw for a size the user was only
					// passing through. The container clips meanwhile.
					// Resized or shown again: its program may need to redraw.
					markProgramRedrawNeeded(id);
					clearTimeout(resizeTimerRef.current);
					resizeTimerRef.current = setTimeout(() => {
						if (target.offsetWidth === 0 || target.offsetHeight === 0) return;
						// Hidden behind the Fleet Console: its size changed only
						// because the sidebars collapsed for the Console, and it
						// changes back when the Console closes. Refitting here
						// would reflow the program twice for nothing; skipped, the
						// refit on close finds the size unchanged and leaves the
						// PTY alone. A real window resize meanwhile is caught then.
						if (
							fleetConsoleShowing() &&
							!target.closest("[data-fleet-console]")
						) {
							return;
						}
						const prevCols = managed.term.cols;
						const prevRows = managed.term.rows;
						managed.fitAddon.fit();
						// Only send PTY resize when grid dimensions actually changed
						if (
							managed.ptyId &&
							(managed.term.cols !== prevCols || managed.term.rows !== prevRows)
						) {
							resizePtyToTerminal(managed);
						}
					}, RESIZE_SETTLE_MS);
				});
			});
			resizeObserverRef.current.observe(target);
		},
		[cleanupResizeObserver, releaseProjectionHold],
	);

	const retract = useCallback(
		(id: string, fallback: HTMLDivElement | null) => {
			cleanupResizeObserver();
			releaseProjectionHold();
			const managed = getTerminal(id);
			if (!managed || !fallback) return;
			const termEl = managed.term.element;
			if (termEl && termEl.parentElement !== fallback) {
				fallback.appendChild(termEl);
			}
		},
		[cleanupResizeObserver, releaseProjectionHold],
	);

	useEffect(() => {
		if (!stableRef.current) return;

		// Cancel any pending deferred destroy from a previous cleanup (StrictMode
		// unmounts and immediately remounts — the terminal should survive that).
		clearTimeout(destroyTimerRef.current);

		let cancelled = false;

		const init = async () => {
			if (cancelled || !stableRef.current) return;

			// Only create if not already existing (survives StrictMode remount)
			if (!getTerminal(paneId)) {
				const {
					terminalFontFamily,
					fontSize,
					terminalScrollback,
					theme: themeName,
				} = useSettingsStore.getState();
				const currentTheme = getTheme(themeName);
				await createTerminal(
					paneId,
					ptyIdRef.current,
					cwdRef.current,
					stableRef.current,
					{
						fontSize,
						fontFamily: terminalFontFamily,
						scrollback: terminalScrollback,
						theme: currentTheme.terminal,
					},
				);
			}

			if (cancelled) return;

			// Project into current target if one is already registered
			const target = getTarget(paneId);
			if (target) projectInto(paneId, target);

			// Listen for future target changes (split/close causes placeholder remount)
			const unsubscribe = onTargetChange(paneId, (el) => {
				if (cancelled) return;
				if (el) {
					projectInto(paneId, el);
				} else {
					retract(paneId, stableRef.current);
				}
			});

			return unsubscribe;
		};

		let unsubscribe: (() => void) | undefined;
		init().then((unsub) => {
			if (cancelled && unsub) {
				unsub();
			} else {
				unsubscribe = unsub;
			}
		});

		return () => {
			cancelled = true;
			unsubscribe?.();
			cleanupResizeObserver();
			releaseProjectionHold();
			// Defer destruction so StrictMode's immediate remount can cancel it.
			// On real unmount the timeout fires and the terminal is destroyed.
			destroyTimerRef.current = setTimeout(() => destroyTerminal(paneId), 0);
		};
		// ptyId and cwd intentionally excluded — they're initial values captured
		// in refs (ptyIdRef / cwdRef). Including ptyId would cause a
		// destroy+recreate cycle when initPty writes the generated UUID back to
		// the layout store. Including cwd would cause every `cd` (which stamps a
		// new cwd onto the layout) to tear down the effect and re-project the
		// terminal, briefly toggling visibility:hidden — which drops keyboard
		// focus from the textarea in WKWebView and shows the unfocused cursor.
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [
		paneId,
		projectInto,
		retract,
		cleanupResizeObserver,
		releaseProjectionHold,
	]);

	return (
		<div
			ref={stableRef}
			style={{
				position: "fixed",
				left: "-9999px",
				visibility: "hidden",
				width: 0,
				height: 0,
			}}
		/>
	);
});

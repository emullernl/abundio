import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { SerializeAddon } from "@xterm/addon-serialize";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { type ITerminalOptions, type ITheme, Terminal } from "@xterm/xterm";
import { useContainerStore } from "../stores/containerStore";
import { agentsForPane, hostOfWorkspace } from "../stores/hostAgentsStore";
import { isNotConnectedError } from "../stores/hostLinkStore";
import { useOrchestratorStore } from "../stores/orchestratorStore";
import {
	hasActiveSubagent,
	noteCancelCheckOutput,
	peekPreErrorState,
	touchLastOutput,
	usePtyActivityStore,
} from "../stores/ptyActivityStore";
import { useSettingsStore } from "../stores/settingsStore";
import { useWindowUiStore } from "../stores/windowUiStore";
import { useWorkspaceGitStore } from "../stores/workspaceGitStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { classifyShellExit, recordThresholdHit } from "./activityGate";
import { setShellIntegrationSeen } from "./agentControl/integrationSeen";
import { type HookTransition, routeHookEvent } from "./agentHookMap";
import {
	activityAction,
	applyAgentExit,
	applySessionEnd,
	isSessionEnd,
	noteSessionEnd,
} from "./agentModeEvents";
import { agentSessionIdFrom } from "./agentSessionId";
import { matchTitleToAgent } from "./agents";
import {
	NO_TITLE_TRACK,
	shownTitle,
	TITLE_TURN_END_GRACE_MS,
	type TitleTrack,
	titleChange,
	titleGraceEnded,
} from "./agentTitleMap";
import { currentWindowLabel } from "./appWindow";
import { writeClipboardText } from "./clipboard";
import {
	containerSpawnBlock,
	containerUnavailableReason,
} from "./containerUnavailable";
import { openExternal } from "./desktop";
import { fleetTiles } from "./fleetConsole";
import {
	fleetGridPaneIds,
	orchestratorViewShowing,
	targetPaneId,
} from "./fleetFocus";
import { outsideWorkspaceView } from "./hiddenAgentStart";
import { startUnlessShown } from "./hiddenSpawn";
import { agentHooks, type HookNotice, pty, statusApi } from "./ipc";
import { folderMissingReason } from "./missingFolder";
import {
	decrstOutcome,
	decsetOutcome,
	type MouseBadgeState,
	mouseBadgeStateFor,
	mouseTransitionSequence,
	needsMouseSync,
	nextMouseBlockFor,
} from "./mouseReporting";
import { taskSetupFailed } from "./newTask";
import { parseOsc52 } from "./osc52";
import { publishPaneFontSize } from "./paneFontSize";
import { notePaneInput } from "./paneInput";
import { collectPaneIds, containsPane, parseTabLayout } from "./paneTree";
import { CTRL_V, noteTypedCtrlV, smartImagePaste } from "./pasteTray";
import {
	type PendingTask,
	setPendingAgent,
	setPendingTask,
	takePendingAgent,
	takePendingTask,
} from "./pendingAgentRegistry";
import { isMac } from "./platform";
import { shouldRefocusAfterProjection } from "./projectionFocus";
import { trackPtyResize } from "./projectionResize";
import { stripControlChars } from "./promptActions";
import { resyncSnapshot } from "./ptyResync";
import {
	createRevealHolds,
	holdUntilRendered,
	PENDING_LOAD_TIMEOUT_MS,
	type RevealHolds,
} from "./revealHold";
import { ShellIntegrationParser } from "./shellIntegration";
import { shiftEnterSequence } from "./shiftEnter";
import { registerSnapshot, unregisterSnapshot } from "./snapshotRegistry";
import { isCancelKey } from "./statusReducer";
import { isRustStatusAuthority } from "./statusSync";
import { installFileLinkProvider } from "./terminalFileLinks";
import {
	alternateScreenBefore,
	isAlternateScreenOutput,
	scanAlternateScreen,
	shouldStripResets,
	stripResetSequences,
} from "./terminalResetFilter";
import { registerTerminalSettings } from "./terminalSettingsBridge";
import { modifiedNavKeySequence } from "./terminalWordJump";
import { terminalThemeFor } from "./themeUtils";
import { typedLine } from "./typedLine";
import type { PaneNode } from "./types";
import {
	type BudgetTabs,
	budgetInputsChanged,
	createTabPaneIdsCache,
	MAX_WEBGL_CONTEXTS,
	mayRetryWebgl,
	noteContextLoss,
	noteViewedTab,
	panesToFreeFor,
	pickWebglBudget,
	sameBudgetTabs,
	type TabRef,
	webglLoadStep,
	webglReconcilePlan,
} from "./webglBudget";
import { addWindowFocusListener } from "./windowFocus";
import { inheritSourceWorkspaceId } from "./worktreeGrouping";
import { createWriteBatcher, type WriteBatcher } from "./writeBatcher";

/**
 * Agent ids we've already asked Rust to ensure-provision this session. The
 * manual-typing detection path (`command_start`) fires on every agent command,
 * so this avoids a redundant IPC + config read on every launch. Cleared only by
 * a process restart, which is fine — startup provisioning re-covers everything.
 */
const ensuredAgentsThisSession = new Set<string>();

/** OpenCode 1.x PTYs whose last turn was cancelled — see `openCodeCancelGate`. */
const openCodeCancelledPtys = new Set<string>();

/** Per PTY: what to do with a hook Rust applied (`agent-hook-applied`). One
 *  Window-wide listener, started with the first terminal. */
const hookNoticeHandlers = new Map<string, (n: HookNotice) => void>();
let hookNoticesHeard = false;
function hearHookNotices(): void {
	if (hookNoticesHeard || !isRustStatusAuthority()) return;
	hookNoticesHeard = true;
	void pty.onHookApplied((n) => {
		if (n.dropped) {
			console.debug("[abundio:hook] dropped", n.dropped, n.agent, n.ptyId);
		}
		hookNoticeHandlers.get(n.ptyId)?.(n);
	});
}

/**
 * True when xterm `onData` carries a terminal-reported focus or mouse event
 * rather than a genuine keypress. Apps that enable focus/mouse reporting make
 * the terminal emit these on focus or click — they must NOT count as the user
 * "answering" a waiting agent prompt.
 */
export function isReportSequence(data: string): boolean {
	if (isFocusReport(data)) return true;
	// SGR mouse (\x1b[<…M/m) and legacy X10 mouse (\x1b[M…)
	if (data.startsWith("\x1b[<") || data.startsWith("\x1b[M")) return true;
	return false;
}

/**
 * `\x1b[I` (focus-in) / `\x1b[O` (focus-out) — emitted by xterm when the
 * terminal element gains or loses focus, *if* the running app has enabled
 * DECSET 1004 focus reporting. Prompt frameworks like Powerlevel10k turn
 * 1004 on so they can re-render the prompt when focus changes — but they
 * (or their ZLE bindings) sometimes fail to consume the reports, leaving
 * the bytes to be inserted into the line editor where they render as
 * `^[[I` / `^[[O` before the next prompt redraw clobbers them. Filtering
 * these reports from the PTY input stream removes the visible artifact at
 * the cost of breaking focus-driven features in TUI apps (vim's autoread,
 * some IDE-like terminals). Mouse reports are deliberately kept — vim's
 * mouse mode and similar still work.
 */
function isFocusReport(data: string): boolean {
	return data === "\x1b[I" || data === "\x1b[O";
}

/** CSS generic family keywords — these have no @font-face and must never be
 *  passed to FontFaceSet.load() / .check() as the family to await on. */
const CSS_GENERIC_FAMILIES =
	/^(monospace|serif|sans-serif|cursive|fantasy|system-ui|ui-monospace|ui-serif|ui-sans-serif|ui-rounded|emoji|math|fangsong)$/i;

/** Attempt to load the WebGL renderer addon on a managed terminal. Idempotent:
 *  if webglAddon is already set, this is a no-op. On failure, logs the error
 *  (previously swallowed) so we can see when the browser refuses to create a
 *  WebGL context — e.g. the per-page context limit (~16) or creation on a 0×0
 *  hidden canvas. On silent fall-through xterm keeps its DOM renderer, which
 *  has different glyph metrics and looks like the wrong font. */
function tryLoadWebgl(managed: ManagedTerminal, retries = 3): void {
	if (managed.webglAddon || managed.webglGaveUp || retries <= 0) return;
	if (liveWebglContexts >= MAX_WEBGL_CONTEXTS) {
		if (!loggedWebglCap) {
			loggedWebglCap = true;
			console.debug(
				`[abundio] WebGL context cap reached (${MAX_WEBGL_CONTEXTS}); further panes render on xterm's DOM renderer.`,
			);
		}
		return;
	}
	try {
		const webgl = new WebglAddon();
		webgl.onContextLoss(() => {
			// A loss on an addon this pane no longer holds was already counted
			// out by whoever dropped it.
			if (managed.webglAddon !== webgl) return;
			releaseWebglAddon(webgl);
			managed.webglAddon = null;
			liveWebglContexts--;
			// Now on the DOM renderer: hidden until it has drawn (ADR-0080).
			holdUntilRendered(managed.reveal, managed.term);
			const { losses, giveUp } = noteContextLoss(
				managed.webglLosses,
				Date.now(),
			);
			managed.webglLosses = losses;
			if (giveUp) {
				managed.webglGaveUp = true;
				console.warn(
					`[abundio] WebGL context lost ${losses.length} times within a minute; pane ${managed.paneId} stays on the DOM renderer.`,
				);
				return;
			}
			// Only retry for a pane that is still supposed to hold a context.
			// A loss usually means the browser evicted us to satisfy someone
			// else's request, and retrying then just evicts them back — the two
			// panes trade the same context forever (visible as a permanently
			// blank canvas plus an endless "Too many active WebGL contexts"
			// log). Staying on the DOM renderer is the correct outcome there;
			// the reconciler hands this pane a context again if it becomes one
			// of the panes the budget covers.
			if (!webglBudget.has(managed.paneId)) return;
			requestAnimationFrame(() => tryLoadWebgl(managed, retries - 1));
		});
		managed.term.loadAddon(webgl);
		managed.webglAddon = webgl;
		liveWebglContexts++;
	} catch (err) {
		console.warn(
			"[abundio] WebGL renderer failed to load; xterm will fall back to DOM renderer (glyph metrics will look off).",
			err,
		);
		// Not hidden again while waiting for a context that keeps failing
		// (a GPU blocklist, no WebGL at all): it would blink on every store
		// update. Cleared by the GPU setting and by the next projection.
		managed.webglFailed = true;
		return;
	}
	managed.webglFailed = false;
	// The renderer changed: hidden until WebGL has drawn, or the text would
	// jump into place (ADR-0080). That hold takes over from the wait for the
	// context.
	holdUntilRendered(managed.reveal, managed.term);
	releasePendingLoad(managed);
}

/**
 * Hide every pane on screen that has no WebGL context yet, in the same update
 * that put it on screen, so the browser never paints it with the DOM renderer
 * first (ADR-0080). A pane already projected while its Workspace or Tab was
 * hidden is shown again without a new projection, so projection's own hold
 * does not cover it. Released when its context loads (the render hold takes
 * over), when the reconcile cannot give it one, or, should the reconcile never
 * run, after PENDING_LOAD_TIMEOUT_MS.
 */
function holdOnScreenWithoutWebgl(): void {
	if (!webglEnabled) return;
	for (const paneId of webglOnScreen) {
		const managed = instances.get(paneId);
		if (
			!managed ||
			managed.webglAddon ||
			managed.webglFailed ||
			managed.webglGaveUp ||
			managed.pendingLoad
		) {
			continue;
		}
		const release = managed.reveal.hold();
		const timer = setTimeout(
			() => releasePendingLoad(managed),
			PENDING_LOAD_TIMEOUT_MS,
		);
		managed.pendingLoad = () => {
			clearTimeout(timer);
			release();
		};
	}
}

function releasePendingLoad(managed: ManagedTerminal): void {
	const release = managed.pendingLoad;
	managed.pendingLoad = null;
	release?.();
}

/** Pane ids the reconciler has decided may hold a WebGL context, newest
 *  decision wins. Empty until the first store update, which is fine: the cap in
 *  tryLoadWebgl is what actually bounds context creation, and this set only
 *  decides who is worth retrying after a loss. */
let webglBudget: ReadonlySet<string> = new Set();

/** The part of `webglBudget` on screen (`pickWebglBudget`). */
let webglOnScreen: ReadonlySet<string> = new Set();

/** Live WebGL contexts in this window, maintained by tryLoadWebgl/unloadWebgl
 *  rather than counted, so the reconcile loop stays linear and the number is
 *  cheap enough to read from the debug overlay. */
let liveWebglContexts = 0;

/** Live WebGL contexts across every terminal in this window. Exported so the
 *  debug overlay can show whether the cap is binding — a refused context is
 *  otherwise indistinguishable from everything working, since the pane keeps
 *  rendering on xterm's DOM renderer. */
export function webglContextCount(): number {
	return liveWebglContexts;
}

/** How many times this Window has computed the WebGL budget, for the debug
 *  overlay: it should grow by a handful per switch, not on every keystroke,
 *  status change or divider move. */
let budgetRecomputes = 0;
export function webglBudgetRecomputeCount(): number {
	return budgetRecomputes;
}

/** Logged once per session, not per refusal: at the cap this fires on every
 *  reconcile, and the interesting part is that the ceiling was reached at all
 *  — chiefly to check whether MAX_WEBGL_CONTEXTS is right for WKWebView, whose
 *  own limit is undocumented. */
let loggedWebglCap = false;

/** Master switch for GPU rendering, mirrored from the persisted
 *  `gpuAccelerationEnabled` setting. While false, ensureWebglLoaded is a no-op
 *  and every terminal uses xterm's DOM renderer. Defaults to true; the settings
 *  store calls setWebglEnabled(false) on rehydration if the user disabled it. */
let webglEnabled = true;

/** Bring the live WebGL contexts in line with `webglBudget`: dispose what fell
 *  out of the budget, then hand the freed slots to what is in it, in the
 *  budget's own priority order.
 *
 *  The two passes are load-bearing. Interleaving them — walking `instances`
 *  once and loading or unloading each pane as it comes — refuses every promoted
 *  pane while the cap is still saturated by panes this same loop has yet to
 *  dispose, and `instances` is in creation order, which has nothing to do with
 *  priority. Switching to a workspace whose panes hold no contexts could end
 *  with zero live contexts and the visible workspace entirely on the DOM
 *  renderer, with nothing scheduled to correct it. See `webglReconcilePlan`.
 *
 *  This is the single gate the callers of ensureWebglLoaded lean on: they may
 *  spend a slot on a pane the budget doesn't cover, and the next reconcile
 *  takes it back. */
function reconcileWebgl(maxLoads = Number.POSITIVE_INFINITY): boolean {
	const loaded = loadedWebglPanes();
	const budget: ReadonlySet<string> = webglEnabled ? webglBudget : new Set();
	const { toUnload, toLoad } = webglReconcilePlan(loaded, budget);
	for (const paneId of toUnload) unloadWebgl(paneId);
	// Straight to the loader: the budget was just computed by the caller.
	const { now, more } = webglLoadStep(
		toLoad,
		(paneId) => {
			const managed = instances.get(paneId);
			return (
				managed !== undefined && !managed.webglAddon && !managed.webglGaveUp
			);
		},
		maxLoads,
		webglEnabled ? webglOnScreen : new Set(),
	);
	let refused = false;
	for (const paneId of now) {
		const managed = instances.get(paneId) as ManagedTerminal;
		tryLoadWebgl(managed);
		if (!managed.webglAddon) refused = true;
	}
	// A pane on screen still waiting for a context it did not get (the cap,
	// a refused canvas) is shown on the DOM renderer rather than kept blank.
	for (const paneId of webglOnScreen) {
		const managed = instances.get(paneId);
		if (managed && !managed.webglAddon) releasePendingLoad(managed);
	}
	// More to load? Not after a refusal (the cap, or a canvas the browser
	// won't give a context yet): stepping again would retry it every frame
	// forever. The next store change, or projection, tries again instead.
	return !refused && more;
}

/** Flip GPU rendering on/off and reconcile every live terminal: enabling loads
 *  a WebGL context on each budgeted pane, disabling disposes them all. Called
 *  by the settings store when the user toggles GPU acceleration.
 *
 *  Re-enabling goes through the reconciler rather than looping `instances`
 *  directly: with more panes than the cap allows, `instances` order would hand
 *  the slots to whichever terminals were created first — quite possibly all
 *  background ones — and nothing would correct it, since flipping this setting
 *  doesn't touch the workspace store the reconciler subscribes to. */
export function setWebglEnabled(enabled: boolean): void {
	if (webglEnabled === enabled) return;
	webglEnabled = enabled;
	for (const managed of instances.values()) {
		managed.webglFailed = false;
		managed.webglGaveUp = false;
		managed.webglLosses = [];
	}
	reconcileWebgl();
}

/** Ensure the WebGL renderer is loaded on a terminal. The store subscription
 *  below is the authoritative gate that decides which panes get WebGL; this
 *  function trusts its caller and just no-ops if the addon is already present,
 *  the pane isn't tracked, or the window is already at MAX_WEBGL_CONTEXTS.
 *  The actual WebGL context creation may still fail
 *  silently for a 0×0 / offscreen container — projectInto retries once the
 *  container is sized. */
export function ensureWebglLoaded(paneId: string): void {
	if (!webglEnabled) return;
	const managed = instances.get(paneId);
	if (!managed || managed.webglAddon) return;
	// Projection asks for a context on its own, often after the reconcile that
	// followed the change it belongs to (a Fleet tile mounts after the store
	// update that opened the Console). Ask the policy fresh, or a pane outside
	// the budget would keep a context until the next reconcile.
	webglBudget = computeWebglBudget();
	// Whatever else this changed (a Fleet tile that must give its context up)
	// is left to the reconcile, after the paint.
	scheduleWebglReconcile();
	if (!webglBudget.has(paneId)) return;
	// A new projection tries again even after a failure, and after giving
	// up once the losses have stopped for a while.
	managed.webglFailed = false;
	if (managed.webglGaveUp && mayRetryWebgl(managed.webglLosses, Date.now())) {
		managed.webglGaveUp = false;
		managed.webglLosses = [];
	}
	// The panes being left still hold the cap until the deferred reconcile:
	// free them now, or this visible pane is refused and drawn on the DOM
	// renderer first (ADR-0080).
	for (const id of panesToFreeFor(paneId, loadedWebglPanes(), webglBudget)) {
		unloadWebgl(id);
	}
	tryLoadWebgl(managed);
}

/** Panes holding a live WebGL context now. */
function loadedWebglPanes(): Set<string> {
	const loaded = new Set<string>();
	for (const [paneId, managed] of instances) {
		if (managed.webglAddon) loaded.add(paneId);
	}
	return loaded;
}

/** Dispose this pane's WebGL addon and free its GPU context. The terminal,
 *  PTY, and scrollback all keep running — only the GPU canvas is detached.
 *  A later ensureWebglLoaded() call will recreate it. The terminal is hidden
 *  until the DOM renderer has drawn (ADR-0080), unless `hide` is false. */
export function unloadWebgl(paneId: string, { hide = true } = {}): void {
	const managed = instances.get(paneId);
	const addon = managed?.webglAddon;
	if (!managed || !addon) return;
	// Clear the field before disposing, so a context loss that disposal might
	// raise synchronously finds the addon already gone and does not count it
	// out a second time.
	managed.webglAddon = null;
	liveWebglContexts--;
	releaseWebglAddon(addon);
	if (hide) holdUntilRendered(managed.reveal, managed.term);
}

/**
 * Dispose a WebGL addon and give its context back to the browser at once.
 *
 * `dispose()` only removes the canvas: the browser keeps counting its context
 * against its own limit (16 in WebKit) until garbage collection, so after a
 * few switches it can count more than `liveWebglContexts` does, and drop the
 * oldest — possibly a visible pane's. Losing the context explicitly frees the
 * slot now. In that order: after `dispose()` the addon's own context-loss
 * listener is gone, so this is not mistaken for a loss. Reaches into the
 * addon's private renderer (as Orca and Dash do); if that ever moves, this
 * degrades to a plain dispose.
 */
let loggedNoGlHandle = false;

function releaseWebglAddon(addon: WebglAddon): void {
	let gl: WebGL2RenderingContext | undefined;
	try {
		gl = (addon as unknown as { _renderer?: { _gl?: WebGL2RenderingContext } })
			._renderer?._gl;
	} catch {
		// No context to free; dispose still detaches the canvas.
	}
	if (!gl && !loggedNoGlHandle) {
		loggedNoGlHandle = true;
		console.debug(
			"[abundio] WebGL addon has no `_renderer._gl`; disposed contexts now wait for garbage collection. Check releaseWebglAddon after an @xterm/addon-webgl upgrade.",
		);
	}
	addon.dispose();
	try {
		gl?.getExtension("WEBGL_lose_context")?.loseContext();
	} catch {
		// Already lost.
	}
}

/** Hide a terminal until the returned release is called (projection holds it
 *  while fitting). See `revealHold.ts`. */
export function holdReveal(paneId: string): () => void {
	const managed = instances.get(paneId);
	return managed ? managed.reveal.hold() : () => {};
}

/** Run `fn` once nothing hides the terminal any more. */
export function whenRevealed(paneId: string, fn: () => void): void {
	const managed = instances.get(paneId);
	if (managed) managed.reveal.whenRevealed(fn);
	else fn();
}

/** On every reveal: hiding a focused terminal drops its focus, so hand it
 *  back by the projection rule (`projectionFocus.ts`). */
function refocusOnReveal(paneId: string, term: Terminal): void {
	const termEl = term.element;
	if (!termEl || typeof document === "undefined") return;
	if (
		shouldRefocusAfterProjection({
			isTarget: targetPaneId() === paneId,
			active: document.activeElement,
			body: document.body,
			termEl,
		})
	) {
		term.focus();
	}
}

/** Strip the comma-separated fallback list and any quotes from a CSS font-family
 *  value, returning the primary family name. e.g.
 *    "'Hack Nerd Font Mono', monospace" → "Hack Nerd Font Mono"
 *  Returns null if the primary family is a CSS generic (which has no @font-face)
 *  or if the value is empty. */
export function primaryFontFamily(fontFamily: string): string | null {
	const first = fontFamily
		.split(",")[0]
		?.trim()
		.replace(/^['"]|['"]$/g, "");
	if (!first) return null;
	if (CSS_GENERIC_FAMILIES.test(first)) return null;
	return first;
}

function setPtyIdInLayout(
	node: PaneNode,
	targetPaneId: string,
	ptyId: string,
): PaneNode {
	if (node.type === "terminal") {
		return node.id === targetPaneId ? { ...node, ptyId } : node;
	}
	if (node.type !== "split") return node;
	return {
		...node,
		first: setPtyIdInLayout(node.first, targetPaneId, ptyId),
		second: setPtyIdInLayout(node.second, targetPaneId, ptyId),
	};
}

export interface ManagedTerminal {
	paneId: string;
	term: Terminal;
	fitAddon: FitAddon;
	searchAddon: SearchAddon;
	serializeAddon: SerializeAddon;
	/** Active WebGL addon, if loaded — used to clear the texture atlas after
	 *  font/theme changes so glyphs are re-rasterized with the new settings. */
	webglAddon: WebglAddon | null;
	/** What keeps the terminal hidden for a moment: projection, and a
	 *  renderer change until the new renderer has drawn (ADR-0080). */
	reveal: RevealHolds;
	/** Releases the hold taken while this pane is on screen waiting for its
	 *  WebGL context (`holdOnScreenWithoutWebgl`). */
	pendingLoad: (() => void) | null;
	/** The last attempt to load WebGL threw; such a pane is not hidden while
	 *  it waits for a context (`holdOnScreenWithoutWebgl`). */
	webglFailed: boolean;
	/** When this pane lost its WebGL context recently (`noteContextLoss`). */
	webglLosses: number[];
	/** Lost its context too often: stays on the DOM renderer until the GPU
	 *  setting is toggled. */
	webglGaveUp: boolean;
	ptyId: string;
	cleanup: (() => void) | null;
	/** Scrollback data loaded from disk, waiting to be written. For new PTYs this
	 *  is written as the first chunk of flushStartupBuffer so it lands in xterm's
	 *  write queue before the shell's startup output — effectively "prepending"
	 *  scrollback above the live shell prompt without any race where shell reset
	 *  sequences could wipe restored content. For reconnections it's written
	 *  immediately after listeners are registered. */
	restoreData: string | Uint8Array | null;
	/** Whether `restoreData` belongs to a PTY that is still running — a
	 *  switch-away and back, where the log replays live output arriving late
	 *  rather than a dead session's history. Read only while `restoring` is set.
	 *  See the mouse hooks: getting this wrong drops the mouse for a program
	 *  that never went anywhere. */
	restoreIsLive: boolean;
	/** True while replaying saved scrollback — suppresses forwarding xterm query responses to the PTY */
	restoring: boolean;
	/** True until the terminal receives its first focus — suppresses activity tracking during shell startup */
	suppressActivity: boolean;
	/** True while the terminal has keyboard focus — keeps dot in idle (green) state */
	focused: boolean;
	/** Timestamp of last user input — used to suppress activity tracking for echoed characters */
	lastInputAt: number;
	/** Accumulated output bytes since last idle — used to filter out small outputs like prompt redraws */
	bytesSinceIdle: number;
	/** Timestamps of recent byte-threshold crossings — activity fires only after
	 *  ACTIVITY_HIT_COUNT crossings within ACTIVITY_HIT_WINDOW_MS, so a single
	 *  burst of output is no longer enough to flip the dot to active. */
	thresholdHitTimes: number[];
	/** Timestamp of last output chunk — used to reset accumulation after inactivity gap */
	lastOutputChunkAt: number;
	/** True once initPty has completed — used by TerminalLoader to hide the spinner */
	ready: boolean;
	/** True once the terminal has been projected, fit, and painted — loader waits for this */
	settled: boolean;
	/** Buffers PTY output during shell startup so reset sequences can be stripped from the
	 *  complete buffer before writing. Null when the grace period has ended. */
	startupBuffer: Uint8Array[] | null;
	/** Set to true once tryFlushStartup has scheduled its flush so re-entrant calls are ignored */
	startupFlushScheduled: boolean;
	/** When true, strip terminal reset sequences from PTY output inline (used during resize grace periods).
	 *  Agents and alternate-screen programs are exempt — see `shouldStripResets`. */
	filterResets: boolean;
	/** Handle for the pending filterResets=false timer so consecutive calls to
	 *  beginResizeFilter can cancel the previous timer and properly extend the
	 *  window instead of clobbering it. */
	filterResetsTimer: ReturnType<typeof setTimeout> | null;
	/** True once the shell's first precmd/command_end has fired — shell init is complete */
	startupShellReady: boolean;
	/** Shell integration has reported in this PTY (a prompt, a command or a
	 *  cwd). `abundio pane run` types only into a shell it can see is at its
	 *  prompt, which takes this. */
	shellIntegrationSeen: boolean;
	/** A **New task** spawn whose Agent has not started yet. Such a pane has no
	 *  startup buffer (its `-c` shell never prints a prompt, so the buffer would
	 *  only drain at the safety timeout), and the task script's `command_start`
	 *  ends any reset filtering, so the Agent's first frame arrives intact. */
	awaitingTaskStart: boolean;
	/** Rust refused this pane's spawn for a **Missing folder** (ADR-0053):
	 *  there is no PTY behind `ptyId`, so input is dropped instead of being
	 *  written to an id Rust never spawned. Cleared by the next spawn. */
	refused: boolean;
	/** The refusal was a **Container workspace**'s container not being ready
	 *  (ABIO-16): the Workspace and folder to retry in once it is. Cleared by
	 *  the next spawn. */
	containerRefusal: { workspaceId: string; cwd: string } | null;
	/** A typed agent launch (after the startup flush) whose Agent has not
	 *  started yet. The pane is already in agent mode, but until the Agent's
	 *  `command_start` the output is still the shell's, so the reset filter keeps
	 *  cleaning it. Cleared on that `command_start`, or when the filter window
	 *  ends, so it can never exempt the Agent's own redraws later. */
	awaitingTypedAgentStart: boolean;
	/** What this agent session's titles have said (**Title status**, ADR-0047;
	 *  `agentTitleMap` `titleChange`). Where Rust is the authority it reads the
	 *  titles itself (`title_status.rs`) and this stays empty. */
	titleTrack: TitleTrack;
	/** The grace window after the title ended a Turn, waiting for the
	 *  turn-finished hook before calling it a cancel or failure. */
	titleTurnEndTimer: ReturnType<typeof setTimeout> | null;
	/** Output chunks waiting to be written to xterm as one batch. See
	 *  `writeBatcher.ts` for why a frame alone cannot be trusted to drain it. */
	writes: WriteBatcher;
	/** Alternate-screen state after the bytes queued in `writes`, kept up to
	 *  date in `scheduleWrite` so each chunk is scanned once. Only meaningful
	 *  while the queue is non-empty — see `altScreenBeforeChunk`. */
	queuedAltScreen: boolean;
	/** Mouse modes this pane's program has asked for and not withdrawn — whether
	 *  or not we granted them. Populated from every DECSET we see, emptied by the
	 *  matching DECRSTs. Two jobs: it is what a replay re-asserts when the pane
	 *  stops blocking (a program asks once and never again), and its contents
	 *  drive the mouse badge. Cleared on PTY restart — it describes a program,
	 *  and after a restart that program is gone. See ADR-0031. */
	wantedMouseModes: Set<number>;
	/** Non-zero while a synthetic DECRST sweep from applyMouseBlock is in flight,
	 *  so the DECRST hook doesn't mistake our own writes for the program
	 *  releasing the mouse and wipe the replay set. */
	sweepingMouseModes: number;
	/** Deferred PTY init closure. Populated by createTerminal, consumed by the
	 *  first projectInto callback (via ensurePtySpawned). We spawn the PTY at
	 *  the real target dimensions rather than the xterm default 80×24 so the
	 *  shell never sees a size change — this avoids PSReadLine on Windows
	 *  emitting a resize-driven repaint whose absolute cursor positioning
	 *  lands the caret on the wrong row after restored scrollback is applied. */
	deferredInit: (() => void) | null;
	/** The PTY was last sent this terminal's rows and columns, and that resize
	 *  did not fail. Lets a projection at an unchanged grid skip the resize
	 *  (`needsPtyResizeOnProject`). Every PTY resize goes through
	 *  `trackPtyResize`, which clears it on failure. */
	ptySized: boolean;
}

const instances = new Map<string, ManagedTerminal>();

// Per-pane revision counters + listener set so React components can subscribe
// to "my pane's ManagedTerminal changed" without falling back to global
// store subscriptions. Bumped only at lifecycle transitions, never on output.
const paneRevisions = new Map<string, number>();
const paneListeners = new Map<string, Set<() => void>>();

export function getPaneRevision(paneId: string): number {
	return paneRevisions.get(paneId) ?? 0;
}

export function subscribePaneRevision(
	paneId: string,
	listener: () => void,
): () => void {
	let set = paneListeners.get(paneId);
	if (!set) {
		set = new Set();
		paneListeners.set(paneId, set);
	}
	set.add(listener);
	return () => {
		const s = paneListeners.get(paneId);
		if (!s) return;
		s.delete(listener);
		if (s.size === 0) paneListeners.delete(paneId);
	};
}

function bumpPaneRevision(paneId: string): void {
	paneRevisions.set(paneId, (paneRevisions.get(paneId) ?? 0) + 1);
	const set = paneListeners.get(paneId);
	if (!set) return;
	for (const l of set) l();
}

/** Master switch for refusing mouse reporting, mirrored from the persisted
 *  `blockMouseReporting` setting. Supplies the default for every pane; a pane
 *  whose `mouseBlockOverride` is set ignores it. Defaults to false, matching
 *  PERSISTED_DEFAULTS — the settings store pushes the persisted value on
 *  rehydration. See ADR-0031. */
let blockMouseReportingGlobally = false;

/** Panes whose mouse badge has been clicked, and the answer it was given.
 *  Keyed by paneId rather than held on the ManagedTerminal, because the pane
 *  outlives its terminal: switching workspaces disposes the xterm instance
 *  while the PTY keeps running in the background (ADR-0020), and coming back to
 *  find the program's mouse silently revoked would be the opposite of what the
 *  click meant. Dropped by teardownTerminal, when the pane is really gone. */
const paneMouseOverrides = new Map<string, boolean>();

/** Whether this pane currently refuses to hand the mouse to its program: its
 *  own override if it has one, otherwise the global setting. */
function isBlocked(managed: ManagedTerminal): boolean {
	return paneMouseOverrides.get(managed.paneId) ?? blockMouseReportingGlobally;
}

/** What the pane's mouse badge should show. Read through `subscribePaneRevision`
 *  — the hooks below bump the revision whenever any of this changes. */
export function mouseBadgeState(paneId: string): MouseBadgeState {
	const managed = instances.get(paneId);
	if (!managed) return "none";
	return mouseBadgeStateFor(
		managed.term.modes.mouseTrackingMode,
		managed.wantedMouseModes,
	);
}

/** Register the DECSET/DECRST hooks. Both stay registered for the terminal's
 *  whole life and read the block state at call time — nothing is added or
 *  disposed when the setting changes.
 *
 *  That matters for more than tidiness. The DECSET hook returning `false` lets
 *  xterm's own handler run, so the same hook that refuses the mouse also
 *  *observes* the program taking it, which is what keeps `wantedMouseModes`
 *  (and therefore the badge and the replay) correct in an unblocked pane. */
function installMouseReportingHooks(managed: ManagedTerminal): void {
	const { term } = managed;

	term.parser.registerCsiHandler({ prefix: "?", final: "h" }, (params) => {
		const { handled, record } = decsetOutcome(params, {
			blocked: isBlocked(managed),
			replayingHistory: managed.restoring && !managed.restoreIsLive,
		});
		// Only bump when the set actually grew. Programs re-assert their mouse
		// modes constantly — fzf, vim and shell prompts toggle 1002/1006 around
		// every invocation — and each bump re-renders every subscriber for the
		// pane.
		let changed = false;
		for (const m of record) {
			if (!managed.wantedMouseModes.has(m)) {
				managed.wantedMouseModes.add(m);
				changed = true;
			}
		}
		if (changed) bumpPaneRevision(managed.paneId);
		return handled;
	});

	// DECRST is never swallowed — see MOUSE_MODES_OFF_SEQUENCE for why the
	// asymmetry is load-bearing. This hook only watches, so it always returns
	// false and xterm applies the disable as usual.
	term.parser.registerCsiHandler({ prefix: "?", final: "l" }, (params) => {
		const { forget } = decrstOutcome(params, {
			replayingHistory: managed.restoring && !managed.restoreIsLive,
			sweeping: managed.sweepingMouseModes > 0,
		});
		let changed = false;
		for (const m of forget) {
			if (managed.wantedMouseModes.delete(m)) changed = true;
		}
		if (changed) bumpPaneRevision(managed.paneId);
		return false;
	});
}

/** Carry a program's OSC 52 clipboard writes through to the real clipboard.
 *
 *  xterm.js ships no handler for this, so without one a TUI's "copy" is parsed
 *  and dropped: Copilot CLI and Claude Code both print "copied to clipboard"
 *  the moment they emit the sequence, and neither can learn it went nowhere.
 *
 *  Returns true either way, refusals included — there is no fallback handler
 *  that should get a look at it. */
function installClipboardHook(managed: ManagedTerminal): void {
	managed.term.parser.registerOscHandler(52, (data) => {
		const action = parseOsc52(data, { restoring: managed.restoring });
		if (action.kind === "write") {
			void writeClipboardText(action.text).catch((err) => {
				// Never swallowed. The bug this hook exists to fix was "the program
				// says copied and nothing lands, with nothing anywhere to say so";
				// an empty catch would rebuild it one layer down, leaving a repeat
				// report indistinguishable from the sequence never arriving.
				console.warn("[osc52] clipboard write failed", err);
			});
		} else {
			// `read-refused` especially: that is the one case where a program may
			// sit waiting for a reply that is never coming, and this line is what
			// makes a hang report legible.
			console.debug(`[osc52] ignored: ${action.reason}`);
		}
		return true;
	});
}

/** Write the transition into xterm: sweep the mouse off, or replay what the
 *  pane refused. Never reaches the PTY — the program is not told, because
 *  there is no sequence that would tell it. */
function applyMouseBlock(managed: ManagedTerminal, blocked: boolean): void {
	const seq = mouseTransitionSequence(blocked, managed.wantedMouseModes);
	if (!seq) {
		bumpPaneRevision(managed.paneId);
		return;
	}
	// The sweep guard spans only the parse of this one write, and xterm preserves
	// write order, so the sole thing it can mis-attribute is a DECRST the program
	// itself queued inside that window — leaving one stale entry in the replay
	// set, which the next DECRST or a PTY restart clears.
	if (blocked) managed.sweepingMouseModes++;
	managed.term.write(seq, () => {
		if (blocked) managed.sweepingMouseModes--;
		// THE bump that matters, and it has to be this one. `term.write` is
		// asynchronous, so the badge reads `mouseTrackingMode` before xterm has
		// parsed a line of this — meaning a pane that was just handed the mouse
		// still looks blocked. Both directions need it, not just the sweep: the
		// badge is the only feedback the click has.
		bumpPaneRevision(managed.paneId);
	});
	// Not redundant with the above: this one repaints anything reading the pane's
	// answer rather than xterm's state, without waiting for the write to land.
	bumpPaneRevision(managed.paneId);
}

/** Bring xterm's live mouse state into line with a pane's answer.
 *
 *  Driven by what xterm is ACTUALLY doing, not by what the answer used to be. A
 *  mixed DECSET fails open (ADR-0031), so a pane can be nominally blocking and
 *  reporting at the same time — and that pane still needs its sweep. Comparing
 *  against the previous answer would call it unchanged and do nothing, leaving
 *  the badge's one job undone. */
function syncMouseState(managed: ManagedTerminal, blocked: boolean): void {
	const reporting = managed.term.modes.mouseTrackingMode !== "none";
	if (needsMouseSync(blocked, reporting)) applyMouseBlock(managed, blocked);
	else bumpPaneRevision(managed.paneId);
}

/** Point this pane at an explicit answer, overriding the global setting. */
export function setPaneMouseBlocked(paneId: string, blocked: boolean): void {
	// An answer that agrees with the setting is not an override. Storing it would
	// make a badge round-trip — click, click again — silently detach the pane
	// from Settings forever, since setMouseReportingBlocked skips any pane
	// holding one. "Flip it back" should mean what it looks like.
	if (blocked === blockMouseReportingGlobally) {
		paneMouseOverrides.delete(paneId);
	} else {
		paneMouseOverrides.set(paneId, blocked);
	}
	const managed = instances.get(paneId);
	if (managed) syncMouseState(managed, blocked);
}

/** The mouse badge's click. Flips what the badge SHOWS, which is not always the
 *  same as flipping the setting: a pane whose mixed DECSET slipped through
 *  displays "reporting" while its answer is still "blocked", and the label the
 *  user just read said "Click to block it here". Honour the label. */
export function togglePaneMouseBlocked(paneId: string): void {
	if (!instances.has(paneId)) return;
	setPaneMouseBlocked(paneId, nextMouseBlockFor(mouseBadgeState(paneId)));
}

/** Flip the global setting and bring every pane that still follows it into
 *  line. Panes carrying their own override are left alone — that is the whole
 *  point of an override. Called by the settings store.
 *
 *  Unblocking replays, rather than waiting for programs to re-ask: they will
 *  not. Without that, unticking the box in Settings would appear to do nothing
 *  until every running TUI was restarted. */
export function setMouseReportingBlocked(blocked: boolean): void {
	if (blockMouseReportingGlobally === blocked) return;
	blockMouseReportingGlobally = blocked;
	for (const managed of instances.values()) {
		if (paneMouseOverrides.has(managed.paneId)) continue;
		syncMouseState(managed, blocked);
	}
}

// Background activity listeners for PTYs whose terminals have been destroyed (workspace switch)
// These keep tracking activity so workspace/tab dots update for inactive workspaces
const backgroundTrackers = new Map<
	string,
	{ unlistenOutput: () => void; unlistenStatus: () => void }
>();

let ACTIVITY_BYTE_THRESHOLD = 1024;

export function getActivityByteThreshold(): number {
	return ACTIVITY_BYTE_THRESHOLD;
}

export function setActivityByteThreshold(n: number): void {
	ACTIVITY_BYTE_THRESHOLD = Math.max(1, Math.round(n));
	// Rust runs the heuristic where it is the authority (phase 6d-5).
	if (isRustStatusAuthority()) {
		statusApi.setByteThreshold(ACTIVITY_BYTE_THRESHOLD).catch((e) => {
			if (!isNotConnectedError(e))
				console.warn("[status] Rust did not take the threshold", e);
		});
	}
}
// Output is ignored for INPUT_GATE_MS after the last keystroke to suppress
// echoed characters and prompt redraws. If no output arrives for
// INACTIVITY_RESET_MS the byte counter resets, filtering out slow trickle
// noise (cursor blinks, periodic status output) that never builds into
// sustained activity.
export const INPUT_GATE_MS = 2000;
export const INACTIVITY_RESET_MS = 3000;

async function startBackgroundTracking(ptyId: string) {
	if (backgroundTrackers.has(ptyId)) return;
	// Invariant (ADR-0020): a live tracker must have a matching panePtyMap entry,
	// or teardownTerminal can't reach it to stop it. Guard in dev only.
	if (import.meta.env.DEV) {
		const { panePtyMap } = usePtyActivityStore.getState();
		if (!Object.values(panePtyMap).includes(ptyId)) {
			console.warn(
				`[terminalManager] background tracker for ptyId ${ptyId} has no ` +
					`panePtyMap entry — teardownTerminal cannot reach it (ADR-0020).`,
			);
		}
	}
	let bgBytesSinceIdle = 0;
	let bgThresholdHitTimes: number[] = [];
	let bgLastOutputChunkAt = 0;
	// Background trackers only need byte counts for activity thresholds, and
	// where Rust is the authority it counts them itself (phase 6d-5): no need
	// to hear the output at all.
	const unlistenOutput = isRustStatusAuthority()
		? () => {}
		: await pty.onOutput(ptyId, (data) => {
				// Only run byte accumulation for agent-mode PTYs
				const entry = usePtyActivityStore.getState().activities[ptyId];
				if (entry?.detectionMode !== "agent") return;
				const now = Date.now();
				noteCancelCheckOutput(ptyId, now);
				if (
					bgLastOutputChunkAt &&
					now - bgLastOutputChunkAt > INACTIVITY_RESET_MS
				) {
					bgBytesSinceIdle = 0;
					// See foreground path: hit history is pruned by its own sliding
					// window, not by the byte-counter's inactivity gap.
				}
				bgLastOutputChunkAt = now;
				bgBytesSinceIdle += data.length;

				if (entry?.state === "active") {
					touchLastOutput(ptyId, now);
				} else if (bgBytesSinceIdle >= ACTIVITY_BYTE_THRESHOLD) {
					bgBytesSinceIdle = 0;
					const result = recordThresholdHit(bgThresholdHitTimes, now);
					bgThresholdHitTimes = result.hitTimes;
					if (result.fire) {
						usePtyActivityStore.getState().recordOutput(ptyId);
					}
				}
			});
	const unlistenStatus = await pty.onStatus(ptyId, (status) => {
		// Rust sees the exit first and its status arrives as `status-updates`
		// (phase 6d); only tests and the demo record it here.
		if (status.type === "exited" && !isRustStatusAuthority()) {
			// Telemetry finalizes this Turn as a pty_exit off the StatusChange cause
			// (recordExitSuccess/recordError below) — no inline call needed.
			const actStore = usePtyActivityStore.getState();
			if (status.code !== 0 && status.code !== null) {
				actStore.recordError(ptyId);
			} else {
				actStore.recordExitSuccess(ptyId);
			}
		}
		useWorkspaceStore.getState().setPtyStatus(ptyId, status);
	});
	backgroundTrackers.set(ptyId, { unlistenOutput, unlistenStatus });
}

function stopBackgroundTracking(ptyId: string) {
	const tracker = backgroundTrackers.get(ptyId);
	if (tracker) {
		tracker.unlistenOutput();
		tracker.unlistenStatus();
		backgroundTrackers.delete(ptyId);
	}
}

/** Queue a chunk for batched writing to xterm.js. Chunks queued together are
 *  concatenated and written in a single term.write() call, which xterm
 *  processes more efficiently than many small writes. */
function scheduleWrite(managed: ManagedTerminal, chunk: Uint8Array): void {
	managed.queuedAltScreen = scanAlternateScreen(
		chunk,
		altScreenBeforeChunk(managed),
	).after;
	managed.writes.push(chunk);
}

/** Whether the screen is alternate in front of the next chunk to be queued. */
function altScreenBeforeChunk(managed: ManagedTerminal): boolean {
	return alternateScreenBefore({
		queueEmpty: managed.writes.isEmpty(),
		bufferIsAlternate: managed.term.buffer.active.type === "alternate",
		queued: managed.queuedAltScreen,
	});
}

// When the OS window regains focus, the browser doesn't automatically
// re-focus the element that had focus before — so xterm stays in its
// unfocused (outlined) cursor state until the user clicks back into the
// terminal. Restore the focus that the windowing system took from us:
// look at `focusedPaneId` (the pane the user last focused inside Abundio)
// and call `term.focus()` on its terminal, if any.
//
// Only terminal panes are in `instances`, so file/preview/diff panes are
// naturally skipped — we don't yank focus toward the terminal from a
// non-terminal pane the user was actually editing in.
addWindowFocusListener((focused) => {
	if (!focused) return;
	// Don't steal focus from a modal/input the user is actively typing in
	// (settings font search, command palette, file quickopen, workspace
	// rename, confirm dialogs). `focusedPaneId` is the last terminal pane
	// the user focused, not what's focused *right now* — without this guard,
	// alt-tabbing back to the app yanks focus out from under an open input.
	// xterm's own helper textarea isn't an <input> / <textarea>, so this
	// guard skips the steal without blocking the legitimate "user was in a
	// terminal" case.
	const active = document.activeElement;
	const isInteractiveInput =
		active instanceof HTMLInputElement ||
		active instanceof HTMLTextAreaElement ||
		(active instanceof HTMLElement && active.isContentEditable);
	if (isInteractiveInput) return;
	// The Focused tile while the Fleet Console is on screen: the Workspace
	// view's Focused pane is behind it, and may be a shell that is not a tile
	// at all — keystrokes would go to a terminal nobody can see.
	const focusedPaneId = targetPaneId();
	if (!focusedPaneId) return;
	const managed = instances.get(focusedPaneId);
	if (!managed) return;
	managed.term.focus();
	// Re-assert on the next frame in case the browser was still mid-transition
	// when the Tauri focus event fired and ignored our first focus() call.
	requestAnimationFrame(() => managed.term.focus());
});

// Deferred subscription — runs after all modules are initialized.
// Guard against the case where the module context is torn down before the
// timer fires (e.g. in the Vitest jsdom environment after a test finishes).
setTimeout(() => {
	if (!useWorkspaceStore?.subscribe || !useWindowUiStore?.subscribe) return;
	useWorkspaceStore.subscribe((state, prev) => {
		// No early return when no workspace is active: terminals can still be
		// live — a Workspace opened from the Fleet Console before any was
		// activated — and they need their activity entries (the Overview bar,
		// status icons and the Console's agent-mode membership all read them)
		// and a WebGL budget like any other.
		syncFocusFlags();
		// PTY statuses, focus and search change far more often than anything
		// the budget reads.
		if (!budgetInputsChanged(state, prev)) return;
		// Only the Workspace list changed: skip it unless a Tab or its pane
		// ids did. A divider drag replaces the list on every move.
		if (
			state.activeWorkspaceId === prev.activeWorkspaceId &&
			state.activeTabByWorkspace === prev.activeTabByWorkspace &&
			lastBudgetTabs &&
			sameBudgetTabs(budgetWorkspaces(state.workspaces), lastBudgetTabs)
		) {
			return;
		}
		webglBudget = computeWebglBudget();
		holdOnScreenWithoutWebgl();

		// Then WebGL, in its own pass. Panes that lost their place in the budget
		// give their contexts up before the panes that gained one ask for them,
		// which is the only order that works once the cap binds — and it also
		// covers orphans (a paneId still in `instances` but no longer in any
		// opened workspace's layout; rare, a tear-down race).
		//
		// After the switch has painted, not inside it: building a context
		// compiles shaders and costs tens of milliseconds per pane (ADR-0041
		// measured ~85 ms for one, ~260 ms for eight), and doing it in the
		// store update held the new Workspace or Tab off the screen until every
		// context was ready. Meanwhile those panes draw with the DOM renderer.
		scheduleWebglReconcile();
	});
	// The budget only counts Opened workspaces, and opening or closing one
	// may not touch the Workspace store at all.
	usePtyActivityStore?.subscribe?.((state, prev) => {
		if (state.openedWorkspaceIds === prev.openedWorkspaceIds) return;
		webglBudget = computeWebglBudget();
		holdOnScreenWithoutWebgl();
		scheduleWebglReconcile();
	});
	// The focus flags follow the Focused tile while the Console is on screen
	// and the Peek while it has the keyboard in the Orchestrator view
	// (`targetPaneId`), so they must also move when those do, or when either
	// view opens or closes.
	useWindowUiStore.subscribe((state, prev) => {
		if (
			state.focusedTileId !== prev.focusedTileId ||
			state.fleetConsoleOpen !== prev.fleetConsoleOpen ||
			state.orchestratorViewOpen !== prev.orchestratorViewOpen ||
			state.statisticsOverlayOpen !== prev.statisticsOverlayOpen
		) {
			syncFocusFlags();
		}
	});
	useOrchestratorStore?.subscribe?.((state, prev) => {
		if (
			state.peekFocused !== prev.peekFocused ||
			state.peekPaneId !== prev.peekPaneId
		) {
			syncFocusFlags();
		}
		// The Peek goes first in the budget (ADR-0080).
		if (state.peekPaneId !== prev.peekPaneId) {
			webglBudget = computeWebglBudget();
			holdOnScreenWithoutWebgl();
			scheduleWebglReconcile();
		}
	});
	// The Fleet Console and the Orchestrator view shape the budget while on
	// screen: opening or closing either, Statistics covering them, and moving
	// the spotlight all change which terminals may hold a context.
	useWindowUiStore.subscribe((state, prev) => {
		if (
			state.fleetConsoleOpen === prev.fleetConsoleOpen &&
			state.orchestratorViewOpen === prev.orchestratorViewOpen &&
			state.statisticsOverlayOpen === prev.statisticsOverlayOpen &&
			state.spotlightTileId === prev.spotlightTileId
		) {
			return;
		}
		// After the view change has painted, not inside it: disposing and
		// creating contexts swaps renderers on every pane involved, and doing
		// that in the click's own frame is what kept the Console from
		// appearing at all until the swaps were done. Panes now on screen
		// without a context are hidden meanwhile.
		webglBudget = computeWebglBudget();
		holdOnScreenWithoutWebgl();
		scheduleWebglReconcile();
	});
}, 0);

let reconcileFrame: number | null = null;

/** Reconcile WebGL two frames from now — after the change that asked for it
 *  has painted — creating at most one context per step, then step again until
 *  the budget is met. Coalesced: any number of requests before the step runs
 *  (a burst of switches, opening the Console then spotlighting a tile) cost one
 *  step, and each step re-reads the budget, so it always serves the latest
 *  view rather than the one that scheduled it. */
function scheduleWebglReconcile(): void {
	if (reconcileFrame !== null) return;
	reconcileFrame = requestAnimationFrame(() => {
		reconcileFrame = requestAnimationFrame(() => {
			reconcileFrame = null;
			webglBudget = computeWebglBudget();
			if (reconcileWebgl(1)) scheduleWebglReconcile();
		});
	});
}

/** Forget a pane's **Title status** — a new agent session, or none. (Rust
 *  forgets its own when the PTY's Agent or mode changes.) */
function resetTitleStatus(managed: ManagedTerminal): void {
	managed.titleTrack = NO_TITLE_TRACK;
	if (managed.titleTurnEndTimer) {
		clearTimeout(managed.titleTurnEndTimer);
		managed.titleTurnEndTimer = null;
	}
}

/** Mark which terminal is the one receiving input — the Focused tile in the
 *  Fleet Console, the Focused pane otherwise (`targetPaneId`) — for cursor
 *  blink, activity suppression and restore handling; and make sure every live
 *  PTY has an activity entry (grey → green). */
function syncFocusFlags(): void {
	const target = targetPaneId();
	const activityStore = usePtyActivityStore.getState();
	for (const [paneId, managed] of instances) {
		managed.focused = target === paneId;
		managed.term.options.cursorBlink = managed.focused;
		// On every sync, not only when focus arrives: the pane being looked at
		// stays acknowledged as updates come in (unchanged from before).
		if (managed.focused) {
			managed.suppressActivity = false;
			if (managed.ptyId) activityStore.markIdle(managed.ptyId);
		}
		if (managed.ptyId) activityStore.initPty(managed.ptyId);
	}
}

// The Tab on screen, and the Tabs viewed before it, most recent first — the
// candidates for **Warm Tabs** (ADR-0080). Updated as the budget is computed.
let visibleTab: TabRef | null = null;
let recentTabs: readonly TabRef[] = [];

// The Fleet tiles by the Console's own rule, kept while its inputs are the
// same objects: the budget is computed on every store change and projection,
// and `fleetTiles` parses every layout.
let tileMemo: {
	workspaces: unknown;
	opened: unknown;
	activities: unknown;
	panePtyMap: unknown;
	paneIds: string[];
} | null = null;

function agentTilePaneIds(
	workspaces: Parameters<typeof fleetTiles>[0]["workspaces"],
	act: ReturnType<typeof usePtyActivityStore.getState>,
): string[] {
	if (
		tileMemo &&
		tileMemo.workspaces === workspaces &&
		tileMemo.opened === act.openedWorkspaceIds &&
		tileMemo.activities === act.activities &&
		tileMemo.panePtyMap === act.panePtyMap
	) {
		return tileMemo.paneIds;
	}
	const paneIds = fleetTiles({
		workspaces,
		sidebarOrder: [],
		openedWorkspaceIds: act.openedWorkspaceIds,
		activities: act.activities,
		panePtyMap: act.panePtyMap,
	}).map((tile) => tile.paneId);
	tileMemo = {
		workspaces,
		opened: act.openedWorkspaceIds,
		activities: act.activities,
		panePtyMap: act.panePtyMap,
		paneIds,
	};
	return paneIds;
}

const tabPaneIds = createTabPaneIdsCache((layoutJson) => {
	const layout = parseTabLayout(layoutJson);
	return layout ? collectPaneIds(layout) : [];
});

/** Every Workspace's Tabs with their pane ids, for the budget. */
/** The Tabs the budget was last computed from (`sameBudgetTabs`). */
let lastBudgetTabs: BudgetTabs[] | null = null;

function budgetWorkspaces(
	workspaces: ReturnType<typeof useWorkspaceStore.getState>["workspaces"],
) {
	const live = new Set<string>();
	const result = workspaces.map((workspace) => ({
		id: workspace.id,
		tabs: workspace.tabs.map((tab) => {
			live.add(tab.id);
			return { id: tab.id, paneIds: tabPaneIds.get(tab.id, tab.layoutJson) };
		}),
	}));
	tabPaneIds.retain(live);
	return result;
}

/** Which panes should hold a WebGL context right now. Policy and its reasons
 *  live in `webglBudget.ts` / ADR-0080; panes outside it render on xterm's DOM
 *  renderer. */
function computeWebglBudget(): Set<string> {
	budgetRecomputes++;
	const state = useWorkspaceStore.getState();
	const { activeWorkspaceId, activeTabByWorkspace } = state;
	const tabId = activeWorkspaceId
		? activeTabByWorkspace[activeWorkspaceId]
		: undefined;
	const now =
		activeWorkspaceId && tabId
			? { workspaceId: activeWorkspaceId, tabId }
			: null;
	if (
		now &&
		(visibleTab?.workspaceId !== now.workspaceId ||
			visibleTab?.tabId !== now.tabId)
	) {
		visibleTab = now;
		recentTabs = noteViewedTab(recentTabs, now);
	}

	const ui = useWindowUiStore.getState();
	const act = usePtyActivityStore.getState();
	const fleetShowing = ui.fleetConsoleOpen && !ui.statisticsOverlayOpen;
	let fleetConsole: {
		spotlightPaneId: string | null;
		tilePaneIds: ReadonlySet<string>;
	} | null = null;
	if (fleetShowing) {
		// The grid as drawn, plus every pane that is a tile by the Console's
		// own rule: the grid is published after it renders, and a tile must
		// not take a context in the meantime.
		const tilePaneIds = new Set(fleetGridPaneIds());
		for (const paneId of agentTilePaneIds(state.workspaces, act)) {
			tilePaneIds.add(paneId);
		}
		fleetConsole = { spotlightPaneId: ui.spotlightTileId, tilePaneIds };
	}
	lastBudgetTabs = budgetWorkspaces(state.workspaces);
	const budget = pickWebglBudget({
		workspaces: lastBudgetTabs,
		openedWorkspaceIds: act.openedWorkspaceIds,
		activeWorkspaceId,
		activeTabByWorkspace,
		recentTabs,
		fleetConsole,
		peekPaneId:
			!fleetShowing && orchestratorViewShowing()
				? useOrchestratorStore.getState().peekPaneId
				: null,
	});
	webglOnScreen = budget.onScreen;
	return budget.panes;
}

/**
 * What a deliberate keystroke into a pane does besides reaching its PTY:
 * the input clock (it gates the output heuristic), the Attention flag, and
 * the status moves a key makes (an answer to a Waiting Agent, a Cancel key
 * starting a Cancel check, any key acknowledging an Error). The terminal's own input and an
 * Agent control prompt Rust typed (`noteControlInput`) both come here.
 */
function noteInput(
	managed: Pick<ManagedTerminal, "lastInputAt" | "bytesSinceIdle"> | null,
	paneId: string,
	ptyId: string,
	data: string,
): void {
	if (managed) {
		managed.lastInputAt = Date.now();
		managed.bytesSinceIdle = 0;
	}
	notePaneInput(paneId);
	const actStore = usePtyActivityStore.getState();
	let entry = actStore.activities[ptyId];
	// A **Mid-turn failure** painted this pane red while the Agent kept
	// working (ADR-0026). Acknowledge it up front and re-read, so the
	// branches below see what the pane was actually doing and the keystroke
	// means what it would have meant without the failure — answering a
	// permission prompt still answers it, a Cancel key still starts a check.
	// Without this the pane is in `error`, every branch below is skipped, and
	// the fallthrough drops it to Idle for the rest of the turn.
	if (entry?.state === "error" && peekPreErrorState(ptyId) !== null) {
		actStore.clearError(ptyId);
		entry = usePtyActivityStore.getState().activities[ptyId];
	}
	if (entry?.state === "waiting" && entry.detectionMode === "agent") {
		// A waiting agent is cleared ONLY by genuine keyboard input — the
		// user answering its prompt (ADR-0015). Focus/mouse report
		// sequences already returned above, so anything reaching here is
		// real input. Agent-mode panes only — terminal-mode panes keep the
		// normal behaviour.
		if (isCancelKey(data)) {
			// A **Cancel key** may dismiss the prompt and stop the Agent, or
			// the Agent may carry on: a Cancel check decides (ADR-0069).
			actStore.cancelKey(ptyId);
		} else if (data === "\r" || data === "\n" || /^[0-9]$/.test(data)) {
			// Enter or a 0-9 choice answers the prompt — the agent resumes
			// working, so show it as busy right away. Any other key (typing
			// a rejection reason, navigation, etc.) leaves the dot waiting.
			actStore.applyHookEvent(ptyId, "active");
		}
	} else if (entry?.state === "active" && entry.detectionMode === "agent") {
		// A **Cancel key** (bare ESC or Ctrl+C) may cancel the Turn or only
		// close a menu, so it changes nothing yet: it starts a Cancel check,
		// which Rust runs from the PTY's input where it is the authority
		// (ADR-0069). Multi-byte ESC-prefixed sequences (arrows, focus
		// reports) are never a Cancel key.
		if (isCancelKey(data)) actStore.cancelKey(ptyId);
	} else {
		actStore.clearError(ptyId);
		actStore.markIdle(ptyId);
	}
}

/** Bytes Rust typed into a pane for Agent control (`agent prompt`), kept
 *  as the keystrokes they stand for (`agent-control-effect` `input`). */
export function noteControlInput(paneId: string, data: string): void {
	const managed = getTerminal(paneId) ?? null;
	const ptyId =
		managed?.ptyId || usePtyActivityStore.getState().panePtyMap[paneId];
	if (!ptyId) return;
	noteInput(managed, paneId, ptyId, data);
}
export function getTerminal(paneId: string): ManagedTerminal | undefined {
	return instances.get(paneId);
}

// ── Per-pane font scale (Fleet Console Tile zoom, ADR-0040) ──
//
// A pane borrowed into the Fleet Console draws at the global font size times
// its tile's zoom; everything else draws at the global size. The global size is
// remembered here so a scale can be applied and removed without asking the
// settings store (which must never be imported from this module's side of the
// bridge — see terminalSettingsBridge).
const paneFontScale = new Map<string, number>();
let baseFontSize: number | null = null;

function effectiveFontSize(paneId: string, base: number): number {
	const scale = paneFontScale.get(paneId) ?? 1;
	// Whole and half pixels only: fractional sizes blur the glyph atlas.
	return Math.max(6, Math.round(base * scale * 2) / 2);
}

function applyFontSize(
	managed: ManagedTerminal,
	size: number,
	refit = true,
): void {
	publishPaneFontSize(managed.paneId, size);
	if (managed.term.options.fontSize === size) return;
	// No glyph-cache clear: a new size is a new atlas configuration, which
	// xterm acquires by itself. Clearing here would empty the atlas this pane
	// still *shares* with every other terminal at its old size (see
	// `clearGlyphCaches`), leaving them drawing backgrounds with no text.
	managed.term.options.fontSize = size;
	if (!refit) return;
	managed.fitAddon.fit();
	if (managed.ptyId) resizePtyToTerminal(managed);
}

/**
 * Draw one pane at `scale` × the global font size, or back at the global size
 * with `null`. The terminal refits and its PTY is resized, so the program
 * reflows to the new rows and columns.
 *
 * `refit: false` changes the font only, for when the terminal is about to be
 * moved into another container: the move's own first fit then sizes it once,
 * at the new font and the new container together. Refitting here as well
 * would resize the PTY twice — the first time to a size that is never shown
 * (a Fleet tile's box at full font, say), so the program reflows for nothing.
 */
export function setPaneFontScale(
	paneId: string,
	scale: number | null,
	opts: { refit?: boolean } = {},
): void {
	if (scale === null || scale === 1) paneFontScale.delete(paneId);
	else paneFontScale.set(paneId, scale);
	const managed = instances.get(paneId);
	if (!managed) return;
	const base = baseFontSize ?? managed.term.options.fontSize ?? 14;
	applyFontSize(managed, effectiveFontSize(paneId, base), opts.refit ?? true);
}

export async function createTerminal(
	paneId: string,
	initialPtyId: string,
	cwd: string,
	container: HTMLElement,
	options: {
		fontSize: number;
		fontFamily: string;
		theme: ITheme;
		scrollback: number;
	},
): Promise<ManagedTerminal> {
	// Ensure the configured font is loaded before xterm rasterizes glyphs into its
	// texture atlas. We must check the *primary* family in isolation: stored fontFamily
	// values look like "'Hack Nerd Font Mono', monospace", and FontFaceSet.check()
	// short-circuits to true the moment any family in the list is loadable — and
	// `monospace` is always loadable. Stripping the fallback restores the check.
	const primary = primaryFontFamily(options.fontFamily);
	if (primary) {
		const primarySpec = `${options.fontSize}px "${primary}"`;
		if (!document.fonts.check(primarySpec)) {
			try {
				await Promise.all([
					document.fonts.load(primarySpec),
					document.fonts.load(`bold ${primarySpec}`),
					document.fonts.load(`italic ${primarySpec}`),
				]);
			} catch {
				// Proceed with fallback if font loading fails
			}
		}
	}

	baseFontSize = options.fontSize;
	publishPaneFontSize(paneId, effectiveFontSize(paneId, options.fontSize));
	const term = new Terminal({
		fontSize: effectiveFontSize(paneId, options.fontSize),
		fontFamily: options.fontFamily,
		scrollback: options.scrollback,
		cursorBlink: false,
		allowProposedApi: true,
		// Let the pane's default-background cells render see-through so the
		// workspace ambient gradient shows behind the terminal (see transparentBg).
		allowTransparency: true,
		// Let Option+drag select text even while a TUI has mouse tracking on
		// (DECSET 1000/1002/1003). xterm disables its selection service for the
		// whole time an app is reporting the mouse, so without this a pane
		// running the GitHub Copilot CLI — which turns on 1003 at startup and
		// keeps it on — cannot be selected from at all. `shouldForceSelection`
		// is the supported escape hatch; on Windows/Linux it is Shift+drag and
		// needs no option, on macOS it is Option+drag and is off by default.
		// Same gesture iTerm2 and Ghostty use.
		macOptionClickForcesSelection: true,
		// Everything derived from the theme — the see-through background, the
		// light-theme text weight, the contrast floor and any Dim slot override —
		// in one spread, so this site and setAllTerminalsTheme cannot drift.
		// See ADR-0035.
		...terminalThemeFor(options.theme, solidBackground),
	});

	// Open a URL in the OS browser — unless the foreground app is reporting
	// mouse events. Full-screen TUIs like the GitHub Copilot CLI enable mouse
	// tracking and handle clicks on their own hyperlinks themselves (that's why
	// they look "already clickable"). xterm activates its link layer on the
	// SAME click without suppressing the mouse report, so the app and our link
	// layer would each open the URL — two browser tabs. When the app is tracking
	// the mouse we stand down and let it own the click; in the normal shell
	// buffer (no mouse tracking) our detection is the only thing that opens it.
	// Mouse tracking doesn't reliably imply the app handles hyperlinks itself
	// though (e.g. Claude Code enables it for its own scroll/selection UI but
	// doesn't open links), which would otherwise swallow the click with nothing
	// opening it — Cmd/Ctrl+click always force-opens as an escape hatch.
	const openExternalUrl = (event: MouseEvent, url: string) => {
		const forceOpen = isMac ? event.metaKey : event.ctrlKey;
		if (term.modes.mouseTrackingMode !== "none" && !forceOpen) return;
		openExternal(url);
	};

	// Route OSC 8 hyperlinks (emitted by CLIs like GitHub Copilot) through the
	// same opener as bare URLs. Without an explicit linkHandler, xterm's built-in
	// OSC link provider falls back to its default (a confirm() + bare
	// window.open()), which in WKWebView leaks the URL to the system browser.
	term.options.linkHandler = {
		activate: (event, uri) => openExternalUrl(event, uri),
	};

	const fitAddon = new FitAddon();
	const searchAddon = new SearchAddon();
	const serializeAddon = new SerializeAddon();
	term.loadAddon(fitAddon);
	term.loadAddon(searchAddon);
	term.loadAddon(serializeAddon);
	// Plain-click activates URLs, OSC 8 hyperlinks, and file links (ADR-0004).
	// xterm's link layer intercepts the click for selection / focus, but NOT for
	// mouse reporting — when a TUI app has mouse tracking on it receives the
	// click too, so URL opens are gated through openExternalUrl to avoid
	// double-opening. The cost of plain-click activation is that text selections
	// starting inside a linked path must begin outside the link's hot zone.
	term.loadAddon(
		new WebLinksAddon((event, url) => {
			openExternalUrl(event, url);
		}),
	);
	installFileLinkProvider(term, paneId);
	const unicode11 = new Unicode11Addon();
	term.loadAddon(unicode11);
	term.unicode.activeVersion = "11";
	term.open(container);

	if (container.offsetWidth > 0 && container.offsetHeight > 0) {
		fitAddon.fit();
	}

	const managed: ManagedTerminal = {
		paneId,
		term,
		fitAddon,
		searchAddon,
		serializeAddon,
		webglAddon: null,
		reveal: createRevealHolds(
			// Opacity, not visibility: a terminal hidden with `visibility` loses
			// keyboard focus, and keys typed until the reveal would go nowhere.
			(hidden) => {
				if (term.element) term.element.style.opacity = hidden ? "0" : "";
			},
			() => refocusOnReveal(paneId, term),
		),
		pendingLoad: null,
		webglFailed: false,
		webglLosses: [],
		webglGaveUp: false,
		ptyId: initialPtyId,
		cleanup: null,
		restoreData: null,
		restoreIsLive: false,
		restoring: false,
		suppressActivity: true,
		focused: false,
		lastInputAt: 0,
		bytesSinceIdle: 0,
		thresholdHitTimes: [],
		lastOutputChunkAt: 0,
		ready: false,
		settled: false,
		filterResets: false,
		filterResetsTimer: null,
		startupBuffer: [],
		startupFlushScheduled: false,
		startupShellReady: false,
		shellIntegrationSeen: false,
		awaitingTaskStart: false,
		refused: false,
		containerRefusal: null,
		awaitingTypedAgentStart: false,
		titleTrack: NO_TITLE_TRACK,
		titleTurnEndTimer: null,
		writes: createWriteBatcher((data) => term.write(data)),
		queuedAltScreen: false,
		wantedMouseModes: new Set(),
		sweepingMouseModes: 0,
		deferredInit: null,
		ptySized: false,
	};

	installMouseReportingHooks(managed);
	installClipboardHook(managed);
	// A native paste with no text (an image-only clipboard) would reach the
	// PTY as an empty bracketed paste. Drop it: **Smart image paste** sends an
	// Agent the image as its own keystroke instead.
	term.element?.addEventListener(
		"paste",
		(e) => {
			if (!e.clipboardData?.getData("text/plain")) {
				e.preventDefault();
				e.stopImmediatePropagation();
			}
		},
		true,
	);

	// Modified-nav-key handling for the shell line editor. xterm turns these into
	// CSI sequences (`\e[1;Nx`, `\e[3;N~`, …) that the default bash/zsh keymaps
	// don't bind, so they leaked into the line as visible "codes". Alt/Ctrl +
	// Left/Right become ESC-b / ESC-f (word movement, bound out of the box); the
	// rest (vertical arrows, Shift+Arrow, modified Home/End/Delete/Page) are
	// swallowed. See terminalWordJump.ts. Gated to the normal buffer so
	// full-screen TUIs (vim, lazygit, …) on the alternate screen still receive
	// the raw sequences and handle them themselves. Runs for
	// keydown/keyup/keypress — act on keydown only so we don't send twice;
	// returning false suppresses xterm's own handling.
	term.attachCustomKeyEventHandler((event) => {
		if (event.type !== "keydown") return true;
		const alternateScreen = term.buffer.active.type === "alternate";
		// **Shift+Enter new line** (shiftEnter.ts): send what Option/Alt+Enter
		// sends. Checked before the alternate-screen return below, because
		// full-screen Agents need it too. `term.input` goes through onData, so
		// the input bookkeeping matches a typed key.
		const newline = shiftEnterSequence(event, {
			alternateScreen,
			...paneInputContext(managed.ptyId),
		});
		if (newline !== null) {
			event.preventDefault();
			term.input(newline, true);
			return false;
		}
		// **Smart image paste** on macOS: Cmd+V is the native paste, which
		// carries text only. Let it run, and ask Rust whether the clipboard
		// holds only an image; if so the Agent gets its Ctrl+V. Before the
		// alternate-screen return, because full-screen Agents need it too.
		if (
			isMac &&
			event.metaKey &&
			!event.ctrlKey &&
			!event.altKey &&
			!event.shiftKey &&
			event.key.toLowerCase() === "v" &&
			managed.ptyId &&
			!managed.restoring
		) {
			void smartImagePaste(managed.ptyId, (data) => term.input(data, true));
			return true;
		}
		if (alternateScreen) return true;
		const seq = modifiedNavKeySequence(event);
		if (seq === null) return true;
		event.preventDefault();
		if (seq && !managed.restoring && managed.ptyId) {
			// This write bypasses term.onData, so mirror the input-gate
			// bookkeeping onData does for normal keystrokes — otherwise a
			// word-jump at the prompt wouldn't reset the agent-mode input gate and
			// an output burst arriving right after could briefly mis-classify as
			// activity instead of user-echo.
			managed.lastInputAt = Date.now();
			managed.bytesSinceIdle = 0;
			pty.write(managed.ptyId, seq).catch(() => {});
		}
		return false;
	});

	// Populate deferredInit BEFORE publishing `managed` via instances.set so
	// any caller that looks it up (projectInto via onTargetChange, a racing
	// StrictMode remount, etc.) observes a consistent "not yet spawned"
	// state. If we set deferredInit after the `await loadScrollback` below,
	// there's a window where isPtySpawned() returns true (because
	// deferredInit is still null) but no PTY actually exists yet — and
	// projectInto's first callback would take the "already spawned" branch,
	// never call ensurePtySpawned, and leave the terminal with no listeners,
	// no input handler, and a permanently black canvas.
	managed.deferredInit = () => initPty(paneId, managed, cwd);

	instances.set(paneId, managed);
	bumpPaneRevision(paneId);

	// First attempt — may no-op because the pane isn't in the active tab yet,
	// or because the container is still hidden/0×0. projectInto() will retry
	// via ensureWebglLoaded() once the terminal is in a visible, sized
	// container, and the store subscription will retry on tab switch.
	ensureWebglLoaded(paneId);

	// Load scrollback so it's parked on managed before the PTY is eventually
	// spawned. flushStartupBuffer will emit it as the first chunk of write.
	await loadScrollback(paneId, managed);

	return managed;
}

/** Whether this PTY is in agent mode and whether its shell is running a
 *  command, as the activity store has them. */
function paneInputContext(ptyId: string | null | undefined): {
	agentMode: boolean;
	commandRunning: boolean;
} {
	const entry = ptyId
		? usePtyActivityStore.getState().activities[ptyId]
		: undefined;
	return {
		agentMode: entry?.detectionMode === "agent",
		commandRunning: entry?.shellCommandRunning ?? false,
	};
}

/** Run the deferred PTY init (listener registration + spawn) if it hasn't
 *  run yet. Called from projectInto's first-callback path after fit() has
 *  computed the real grid dimensions. Idempotent. */
export function ensurePtySpawned(paneId: string): void {
	const managed = instances.get(paneId);
	if (!managed) return;
	const init = managed.deferredInit;
	if (!init) return;
	managed.deferredInit = null;
	init();
}

/**
 * Start a new pane's PTY even if nothing shows it: Agent control opens panes
 * in Tabs and Workspaces the user is not looking at (`lib/hiddenSpawn.ts`).
 * It starts at `size` (the caller's grid is a fair guess); showing it later
 * resizes it. Returns a cancel.
 */
export function startPtyUnlessShown(
	paneId: string,
	size:
		| { cols: number; rows: number }
		| null
		| (() => { cols: number; rows: number } | null),
): () => void {
	return startUnlessShown({
		exists: () => instances.has(paneId),
		started: () => isPtySpawned(paneId),
		start: () => {
			const managed = instances.get(paneId);
			if (!managed) return;
			// A function is asked at start time, when more of the Window is on
			// screen to measure against (`lib/hiddenAgentStart.ts`).
			const grid = typeof size === "function" ? size() : size;
			if (grid && grid.cols > 0 && grid.rows > 0) {
				managed.term.resize(grid.cols, grid.rows);
			}
			ensurePtySpawned(paneId);
		},
		subscribe: (listener) => subscribePaneRevision(paneId, listener),
	});
}

/**
 * The grid of `paneId`'s terminal while it is on screen in the Workspace
 * view (`outsideWorkspaceView` is false) and laid out. Null otherwise.
 */
export function shownGrid(
	paneId: string,
): { cols: number; rows: number } | null {
	const managed = instances.get(paneId);
	const el = managed?.term.element;
	if (!managed || !el?.isConnected) return null;
	if (outsideWorkspaceView(el)) return null;
	if (el.offsetWidth === 0 || el.offsetHeight === 0) return null;
	return { cols: managed.term.cols, rows: managed.term.rows };
}

/** True if the PTY has been spawned (or is in the process of being spawned)
 *  for this pane. projectInto uses this to decide whether to resize the PTY
 *  (spawned → resize to match fit) or just let ensurePtySpawned handle the
 *  initial sizing (not spawned → spawn at current fit dimensions). */
export function isPtySpawned(paneId: string): boolean {
	const managed = instances.get(paneId);
	if (!managed) return false;
	return managed.deferredInit === null;
}

/** Load scrollback from snapshot/log and park it on the managed terminal.
 *  Does NOT write into xterm — the write happens later, right before the
 *  buffered shell startup output is flushed (new PTY) or immediately after
 *  listener registration (reconnection). This ordering guarantees the shell
 *  cannot clobber restored scrollback with reset/clear sequences on startup. */
async function loadScrollback(
	paneId: string,
	managed: ManagedTerminal,
): Promise<void> {
	const currentPtyId = managed.ptyId;

	// Fire both reads concurrently and pick the preferred source afterwards.
	// When reconnecting to a running PTY, prefer the log over the snapshot.
	let restoreData: string | Uint8Array | null = null;
	if (currentPtyId) {
		const [log, snapshot] = await Promise.all([
			pty.readLog(paneId),
			pty.readSnapshot(paneId),
		]);
		restoreData = log ?? snapshot;
	} else {
		const [snapshot, log] = await Promise.all([
			pty.readSnapshot(paneId),
			pty.readLog(paneId),
		]);
		restoreData = snapshot ?? log;
	}
	managed.restoreData = restoreData;
	// A non-empty ptyId here means we are reattaching to a process that is still
	// running, so what we are about to replay is its live output, not history.
	managed.restoreIsLive = !!currentPtyId;
}

/** Write any parked scrollback into xterm now, under the `restoring` guard so
 *  xterm query-response replies aren't echoed back to the PTY. Idempotent.
 *  Re-focuses the terminal after the write settles if the pane is the
 *  currently-focused pane — without this the cursor stays invisible because
 *  xterm's internal focus state was established before the scrollback write
 *  moved the cursor. */
function writeRestoreData(managed: ManagedTerminal): void {
	const data = managed.restoreData;
	if (!data) return;
	managed.restoreData = null;
	managed.restoring = true;
	managed.term.write(data, () => {
		managed.restoring = false;
		if (managed.focused) {
			managed.term.focus();
		}
	});
}

/** Spawn parameters that identify which Workspace a pane belongs to: its name
 *  (for hook-event debugging) and the ids Rust needs to resolve the injected
 *  Environment Bundle, including the main worktree to inherit from.
 *
 *  Returns empty fields when the pane has no workspace yet — the pane still
 *  spawns, just without workspace variables. Never throws: a spawn must not be
 *  blocked by an environment lookup. */
function ownerSpawnContext(paneId: string): {
	workspaceName?: string;
	workspaceId?: string;
	inheritFromWorkspaceId?: string;
} {
	const store = useWorkspaceStore.getState();
	const owner = store.findWorkspaceForPane(paneId);
	if (!owner) return {};
	const facts = useWorkspaceGitStore.getState().worktreeFacts;
	const inheritFrom = inheritSourceWorkspaceId(
		store.workspaces,
		facts,
		owner.id,
	);
	return {
		workspaceName: owner.name,
		workspaceId: owner.id,
		inheritFromWorkspaceId: inheritFrom ?? undefined,
	};
}

async function initPty(paneId: string, managed: ManagedTerminal, cwd: string) {
	const { term, serializeAddon } = managed;
	let currentPtyId = managed.ptyId;
	const isNewPty = !currentPtyId;

	// One parser per PTY so partial OSC sequences (the `\x1b]7770;…\x07`
	// shell-integration framing) are buffered across chunk boundaries instead
	// of leaking visible bytes to xterm. The stateless `parseShellIntegration`
	// wrapper used to drop the event AND forward the partial bytes — fixed
	// here by keeping a Parser alive for the PTY's lifetime.
	const shellIntegration = new ShellIntegrationParser();

	const { setPtyStatus } = useWorkspaceStore.getState();

	// No grace period needed for reconnections — the shell has already started
	if (!isNewPty) {
		managed.startupBuffer = null;
		managed.startupShellReady = true;
	}

	// A New task rides the spawn itself rather than being typed (ADR-0042).
	const pendingTask = isNewPty ? takePendingTask(paneId) : undefined;
	if (pendingTask) {
		// No startup buffer: the ready signal it waits for (the first prompt's
		// command_end) never comes from a `-c` shell, and a task pane has no
		// restored scrollback for it to protect — a restart into a task does
		// not preserve it.
		managed.startupBuffer = null;
		managed.startupShellReady = true;
		managed.awaitingTaskStart = true;
	}

	// For new PTYs, generate the ID upfront and register event listeners BEFORE
	// spawning so no shell output is lost in the gap between spawn and listen.
	if (isNewPty) {
		managed.refused = false;
		managed.containerRefusal = null;
		currentPtyId = crypto.randomUUID();
		managed.ptyId = currentPtyId;
		// Spawned below at the terminal's grid, so it starts out sized.
		managed.ptySized = true;
		bumpPaneRevision(paneId);
	}

	// Stop background tracker if one exists — full listener takes over
	stopBackgroundTracking(currentPtyId);

	setPtyStatus(currentPtyId, { type: "running" });
	const actStore = usePtyActivityStore.getState();
	actStore.initPty(currentPtyId);
	actStore.registerPane(paneId, currentPtyId);
	actStore.setCwd(currentPtyId, cwd);

	// Disposed in `managed.cleanup`: `restartPanePty` runs initPty again on the
	// same xterm, and a handler left behind would keep sending every keystroke
	// to the killed PTY.
	const onDataSub = term.onData((data) => {
		if (managed.restoring || managed.refused) return;
		// Drop focus-in/out reports before they touch any of the activity
		// bookkeeping below — they're not user input. See isFocusReport's
		// docstring for the user-visible regression this fixes (p10k +
		// screenshot/alt-tab leaving `^[[O` in the line editor).
		if (isFocusReport(data)) return;
		// Mouse reports are movement, not interaction. An Agent TUI that enables
		// mouse tracking (DECSET 1002/1003) makes xterm emit an SGR report for
		// every mouse MOVE across the pane, and those arrive here looking exactly
		// like a keypress — so merely sweeping the pointer over a red pane
		// acknowledged its Error, and the same fired incidentally when the window
		// regained focus with the pointer already over the terminal. Status is
		// driven by deliberate input only: a keystroke here, or the real DOM
		// `mousedown` listener registered further down. The bytes still reach the
		// PTY, so mouse mode keeps working.
		if (isReportSequence(data)) {
			// The input-gate clock still moves, though. A mouse-tracking TUI
			// redraws in response to pointer motion (selection highlight, hover
			// states), and on a non-hook-driven agent pane that echo would
			// otherwise be ungated output that trips the byte heuristic into
			// Working. Only the *status* bookkeeping is deliberate-input-only.
			managed.lastInputAt = Date.now();
			managed.bytesSinceIdle = 0;
			pty.write(currentPtyId, data);
			return;
		}
		noteInput(managed, paneId, currentPtyId, data);
		pty.write(currentPtyId, data);
		// A typed Ctrl+V hands the Agent the clipboard's image: show it in the
		// **Paste tray**. The byte itself is untouched.
		if (data === CTRL_V) noteTypedCtrlV(currentPtyId);
	});

	// Set when Rust refused the spawn for a **Missing folder** (ADR-0053).
	// Nothing runs: the pane prints why and shows as exited, and Restart
	// tries again (the pending agent, if any, is kept for that retry).
	let refusedReason: string | null = null;
	// A **Container workspace** whose container is known not to be ready
	// (ABIO-16) is refused here, without asking Rust, which would refuse it
	// the same way. Nothing falls back to the Host.
	const owner = isNewPty
		? useWorkspaceStore.getState().findWorkspaceForPane(paneId)
		: undefined;
	const containerBlock = owner
		? containerSpawnBlock(useContainerStore.getState().byWorkspace[owner.id])
		: null;
	if (containerBlock && owner) {
		refusedReason = containerBlock;
		// Recorded now, not after the awaits below: the container may become
		// ready meanwhile, and its retry must find this pane.
		managed.containerRefusal = { workspaceId: owner.id, cwd };
	}

	// Register all event listeners and spawn PTY in parallel — each is an async
	// IPC round-trip, so running them concurrently cuts init time significantly.
	// What a hook Rust applied leaves for this Window (phase 6d).
	hearHookNotices();
	hookNoticeHandlers.set(currentPtyId, (notice) => {
		if (notice.sessionEnd) noteSessionEnd(currentPtyId);
		if (!notice.adopted) return;
		usePtyActivityStore
			.getState()
			.noteAgentFromHost(currentPtyId, notice.agent);
		useWorkspaceStore.getState().stampAgentOnPane(paneId, notice.agent);
		if (notice.sessionId) {
			useWorkspaceStore
				.getState()
				.stampAgentSessionOnPane(paneId, notice.agent, notice.sessionId);
		}
	});
	const [unlistenOutput, unlistenActivity, unlistenStatus, unlistenHook] =
		await Promise.all([
			pty.onOutput(currentPtyId, (data) => {
				// A remote pane's screen after this Window fell behind (phase 9
				// skip-ahead): it replaces everything the terminal had.
				const snapshot = resyncSnapshot(data);
				if (snapshot) {
					console.info(
						`[skip-ahead] ${paneId}: drawing the Host's screen (${snapshot.length} bytes)`,
					);
					if (managed.startupBuffer) managed.startupBuffer.length = 0;
					managed.restoreData = null;
					// The output still waiting to be written is older than the
					// snapshot, which replaces it; RIS (ESC c) clears the terminal
					// in step with what xterm has already been given.
					managed.writes.discard();
					const ris = new Uint8Array([0x1b, 0x63]);
					const replace = new Uint8Array(ris.length + snapshot.length);
					replace.set(ris);
					replace.set(snapshot, ris.length);
					managed.writes.push(replace);
					managed.queuedAltScreen = scanAlternateScreen(snapshot, false).after;
					return;
				}
				// Always parse and strip shell integration sequences in both modes,
				// so command_end is detected even while in agent mode.
				const { cleaned, commands } = shellIntegration.parse(data);
				if (commands.length > 0 && !managed.shellIntegrationSeen) {
					managed.shellIntegrationSeen = true;
					setShellIntegrationSeen(paneId, true);
				}

				// Cache store state once per chunk to avoid repeated getState() calls
				const actState = usePtyActivityStore.getState();
				const entry = actState.activities[currentPtyId];
				const isAgentMode = entry?.detectionMode === "agent";

				// The task script's command_end before its command_start: setup
				// failed and the Agent never ran. Forget the Agent the seed
				// stamped, or it would auto-launch on the next start, and hand
				// the pane over as a plain shell. Checked before the
				// command_start test below, which would otherwise clear the flag.
				if (taskSetupFailed(managed.awaitingTaskStart, commands)) {
					managed.awaitingTaskStart = false;
					disarmFilterResets(managed);
					useWorkspaceStore.getState().stampAgentOnPane(paneId, undefined);
				}
				// The task script's command_start: the Agent starts now, so stop
				// stripping clears and cursor-home moves — they are its first frame.
				if (
					managed.awaitingTaskStart &&
					commands.some((c) => c.type === "command_start")
				) {
					managed.awaitingTaskStart = false;
					disarmFilterResets(managed);
				}
				// A typed launch's command_start: from here on the output is the
				// Agent's, so its clears and cursor-home moves pass through.
				if (
					managed.awaitingTypedAgentStart &&
					commands.some((c) => c.type === "command_start")
				) {
					managed.awaitingTypedAgentStart = false;
				}

				if (managed.startupBuffer) {
					managed.startupBuffer.push(cleaned);
				} else {
					// `isAgentMode` is read before this chunk's command_start is
					// processed below, so a *manually typed* agent is only seen as
					// one from its next chunk: if a filter window is open, the chunk
					// carrying its command_start still loses its clears. Accepted:
					// it takes a non-alternate-screen agent (Claude Code) typed within
					// a filter window (at most 1.5 s after a projection or tab
					// switch), and only that one chunk. Likewise the launch-into-a-live-shell
					// paths (CommandPalette, TerminalSlot) set agent mode without
					// `awaitingTypedAgentStart`, so the shell's pre-agent output is
					// exempt there — the safe direction for #207, unlike
					// `flushStartupBuffer`.
					const output =
						managed.filterResets &&
						shouldStripResets({
							agentMode: isAgentMode,
							alternateScreen: isAlternateScreenOutput(
								altScreenBeforeChunk(managed),
								cleaned,
							),
							awaitingAgentStart:
								managed.awaitingTaskStart || managed.awaitingTypedAgentStart,
						})
							? stripResetSequences(cleaned)
							: cleaned;
					scheduleWrite(managed, output);
				}

				// Process shell integration commands (agent detection + shell
				// activity). Where Rust is the authority it reads them from the
				// PTY itself and applies their status (shell_integration.rs,
				// phase 6d-4); the Window keeps its own bookkeeping only.
				const statusFromRust = isRustStatusAuthority();
				for (const cmd of commands) {
					if (cmd.type === "cwd_change") {
						actState.setCwd(currentPtyId, cmd.path ?? "");
						if (cmd.path) {
							useWorkspaceStore.getState().stampCwdOnPane(paneId, cmd.path);
						}
						continue;
					}
					if (cmd.type === "command_start") {
						// Agent detection from command text. setAgentPty mutates
						// the store, so we have to track the transition with a
						// local flag — the captured `isAgentMode` from the top of
						// this chunk is now stale.
						let nowIsAgent = isAgentMode;
						if (cmd.commandText) {
							// The Agents of this pane's Host (ADR-0064).
							const agents = agentsForPane(paneId);
							const matched = matchTitleToAgent(cmd.commandText, agents);
							if (matched) {
								resetTitleStatus(managed);
								if (statusFromRust) {
									actState.noteAgentFromHost(currentPtyId, matched.id);
								} else {
									actState.setAgentPty(currentPtyId, matched.id);
								}
								// Persist the agent identity onto the layout so a
								// manually-typed agent re-runs after a restart, mirroring
								// the cwd stamp above.
								useWorkspaceStore
									.getState()
									.stampAgentOnPane(paneId, matched.id);
								nowIsAgent = true;
								// Manually-typed launch (not via the picker): register
								// this agent's hooks if missing. Best-effort and once
								// per session — the agent already read its config, so
								// this only takes effect on its NEXT run. See ADR-0003.
								if (
									useSettingsStore.getState().agentHooksEnabled &&
									!ensuredAgentsThisSession.has(matched.id)
								) {
									// Only cache on success — a transient failure here must
									// not permanently suppress retries for the session, since
									// a re-typed command is the user's only recourse.
									agentHooks
										.ensure(matched.id, true)
										.then(() => {
											ensuredAgentsThisSession.add(matched.id);
										})
										.catch((err) => {
											console.error("[agentHooks] ensure failed:", err);
										});
								}
							}
						}
						if (!nowIsAgent) {
							actState.setRunningCommand(currentPtyId, cmd.commandText ?? "");
						}
						// Critical: the !nowIsAgent guard keeps us from setting
						// shellCommandRunning=true for the agent's own command_start.
						// If that flag stays true, the idle scanner will never
						// transition active → ready (purple) for the agent.
						if (!statusFromRust && !managed.suppressActivity && !nowIsAgent) {
							actState.setShellCommandRunning(currentPtyId, true);
							actState.recordOutput(currentPtyId);
						}
					} else if (cmd.type === "command_end") {
						actState.setRunningCommand(currentPtyId, null);
						managed.startupShellReady = true;
						tryFlushStartup(managed);
						// Exit agent mode when the command finishes (reads fresh state,
						// since setAgentPty above may have mutated it).
						const wasAgentMode = applyAgentExit(
							currentPtyId,
							paneId,
							statusFromRust,
						);
						if (wasAgentMode) resetTitleStatus(managed);
						const freshState = usePtyActivityStore.getState();
						if (!statusFromRust && !managed.suppressActivity && !wasAgentMode) {
							freshState.setShellCommandRunning(currentPtyId, false);
							const outcome = classifyShellExit(cmd.exitCode);
							if (outcome === "error") {
								freshState.recordError(currentPtyId);
							} else {
								// Shell-mode success: skip the Ready hop entirely.
								// recordExitSuccess routes shells straight to Idle.
								freshState.recordExitSuccess(currentPtyId);
							}
						}
					}
				}

				// Agent mode: activity tracking. Where Rust is the authority it
				// runs this on the PTY's output itself (phase 6d-5); the counters
				// here then only feed the debug activity meter.
				if (isAgentMode) {
					const now = Date.now();
					// Not the echo of the user's own typing (the input gate).
					if (!statusFromRust && now - managed.lastInputAt > INPUT_GATE_MS) {
						noteCancelCheckOutput(currentPtyId, now);
					}
					if (entry?.hookDriven) {
						// Hook-driven PTYs trust hook events for state transitions.
						// Just keep lastOutput fresh so the idle-scanner backstop
						// only fires on a genuinely stuck agent (a dropped Stop).
						if (!statusFromRust) touchLastOutput(currentPtyId, now);
					} else if (
						!managed.suppressActivity &&
						now - managed.lastInputAt > INPUT_GATE_MS
					) {
						if (
							managed.lastOutputChunkAt &&
							now - managed.lastOutputChunkAt > INACTIVITY_RESET_MS
						) {
							managed.bytesSinceIdle = 0;
							// Note: do NOT clear thresholdHitTimes here. Agents
							// naturally pause for several seconds between bursts
							// while thinking; the sliding window in
							// recordThresholdHit handles pruning at its own
							// (longer) cadence. Wiping hits on every 3s gap would
							// prevent the count from ever reaching the threshold.
						}
						managed.lastOutputChunkAt = now;
						managed.bytesSinceIdle += cleaned.length;

						if (entry?.state === "active") {
							if (!statusFromRust) touchLastOutput(currentPtyId, now);
						} else if (managed.bytesSinceIdle >= ACTIVITY_BYTE_THRESHOLD) {
							managed.bytesSinceIdle = 0;
							const result = recordThresholdHit(managed.thresholdHitTimes, now);
							managed.thresholdHitTimes = result.hitTimes;
							if (result.fire && !statusFromRust) {
								usePtyActivityStore.getState().recordOutput(currentPtyId);
							}
						}
					}
				}
			}),

			pty.onActivity(currentPtyId, (activity) => {
				// The child-process poll (shells without integration). See
				// activityAction: an agent-mode commandFinished is the Agent
				// process exiting, handled even while suppressActivity is set.
				const actStore = usePtyActivityStore.getState();
				const entry = actStore.activities[currentPtyId];
				const action = activityAction(
					activity.type,
					entry?.detectionMode,
					managed.suppressActivity,
				);
				if (action === "agentExit") {
					applyAgentExit(currentPtyId, paneId);
					resetTitleStatus(managed);
					return;
				}
				if (action === "ignore" || !entry) return;
				if (activity.type === "commandStarted") {
					actStore.setShellCommandRunning(currentPtyId, true);
					actStore.recordOutput(currentPtyId);
				} else if (activity.type === "commandFinished") {
					actStore.setShellCommandRunning(currentPtyId, false);
					if (entry.state === "active") {
						// Shells skip the Ready hop — recordExitSuccess routes a
						// shell-mode PTY straight to Idle regardless of focus.
						actStore.recordExitSuccess(currentPtyId);
					}
				}
			}),

			pty.onStatus(currentPtyId, (status) => {
				// Rust sees the exit first and its status arrives as
				// `status-updates` (phase 6d); only tests and the demo record it.
				if (status.type === "exited" && !isRustStatusAuthority()) {
					// Telemetry finalizes this Turn as a pty_exit off the StatusChange
					// cause (recordExitSuccess/recordError below) — no inline call.
					// Set activity state BEFORE setPtyStatus to avoid subscriber race
					const actStore = usePtyActivityStore.getState();
					const outcome = classifyShellExit(status.code);
					if (outcome === "error") {
						actStore.recordError(currentPtyId);
					} else {
						// Clean exit: shell goes to Idle, agent (if this PTY was in
						// agent mode at exit time) goes to Ready. recordExitSuccess
						// branches per detectionMode.
						actStore.recordExitSuccess(currentPtyId);
					}
				}
				useWorkspaceStore.getState().setPtyStatus(currentPtyId, status);
			}),

			pty.onHook(currentPtyId, (hookEvent) => {
				// Rust applies hooks where the PTY runs (phase 6d) and sends
				// `agent-hook-applied`; only tests and the demo route them here.
				if (isRustStatusAuthority()) return;
				console.debug(
					"[abundio:hook] frontend received",
					hookEvent.agent,
					hookEvent.event,
					"pty=",
					currentPtyId,
				);
				// The payload carries `toolName` on tool-scoped events (mapHookEvent
				// special-cases tools like exit_plan_mode) and the Subagent identity
				// on subagent lifecycle events.
				let payload: unknown;
				try {
					payload = JSON.parse(hookEvent.payload);
				} catch {
					// payload is not JSON — leave undefined
				}
				// A hook event proves an agent runs in this PTY — adopt agent mode
				// even if title-based detection missed it, and persist the agent
				// identity so a hook-detected agent re-runs after a restart.
				// Idempotent: stampAgentOnPane no-ops when already stamped.
				const adoptAgent = () => {
					usePtyActivityStore
						.getState()
						.setAgentPty(currentPtyId, hookEvent.agent);
					useWorkspaceStore
						.getState()
						.stampAgentOnPane(paneId, hookEvent.agent);
					// After the stamp above: the session is kept only on a pane
					// running this Agent. Never on a Session end, which does not
					// adopt (ADR-0050). No write when the id is unchanged.
					const sessionId = agentSessionIdFrom(
						hookEvent.agent,
						hookEvent.event,
						payload,
					);
					if (sessionId) {
						useWorkspaceStore
							.getState()
							.stampAgentSessionOnPane(paneId, hookEvent.agent, sessionId);
					}
				};
				const applyTransition = (
					transition: HookTransition,
					turnStart: boolean,
				) => {
					if (isSessionEnd(transition)) {
						// A Session end (`/clear`, or a real exit — Copilot's payload
						// cannot tell them apart). Handled before adoption: it must
						// never put an exited Agent's PTY back into agent mode.
						applySessionEnd(currentPtyId);
						return;
					}
					adoptAgent();
					usePtyActivityStore
						.getState()
						.applyHookEvent(currentPtyId, transition, turnStart);
				};
				// Every routing rule, in order (agentHookMap.ts routeHookEvent,
				// mirrored in Rust's hook_route.rs).
				const route = routeHookEvent(
					hookEvent.agent,
					hookEvent.event,
					payload,
					{
						hasSubagent: (id) => hasActiveSubagent(currentPtyId, id),
						subagentsRunning:
							(usePtyActivityStore.getState().subagentCounts[currentPtyId]
								?.count ?? 0) > 0,
						titleStatusSeen: managed.titleTrack.seen,
						openCodeCancelled: openCodeCancelledPtys.has(currentPtyId),
					},
				);
				if (route.openCodeCancelled) openCodeCancelledPtys.add(currentPtyId);
				else openCodeCancelledPtys.delete(currentPtyId);
				if (route.dropped) {
					console.debug(
						"[abundio:hook] dropped",
						route.dropped,
						hookEvent.agent,
						hookEvent.event,
					);
				}
				for (const step of route.steps) {
					switch (step.kind) {
						case "sessionStart":
							adoptAgent();
							break;
						case "sessionEnd":
							// A Session end (`/clear`, or a real exit — Copilot's
							// payload cannot tell them apart): it must never put an
							// exited Agent's PTY back into agent mode.
							applySessionEnd(currentPtyId);
							break;
						case "transition":
							applyTransition(step.transition, step.turnStart);
							break;
						case "subagentSeen":
							// A late sign of life must not put an exited Agent's
							// PTY back into agent mode, so it adopts nothing.
							usePtyActivityStore
								.getState()
								.applySubagentEvent(currentPtyId, step);
							break;
						default:
							// A subagent hook proves an agent runs here as much as
							// any hook. Its set holds the Ready flip while delegated
							// work runs (ADR-0022).
							adoptAgent();
							usePtyActivityStore
								.getState()
								.applySubagentEvent(currentPtyId, step);
							break;
					}
				}
			}),

			// Spawn PTY concurrently with listener registration — listeners use
			// event names that include the ptyId, so they won't miss output even
			// if spawn completes first (Tauri buffers events until listen resolves).
			...(isNewPty && !containerBlock
				? [
						spawnNewPty(
							{
								cwd,
								cols: term.cols,
								rows: term.rows,
								// This computer's shell setting is for this computer;
								// a pane on a Host starts its Host's (ADR-0064).
								shell:
									hostOfWorkspace(
										useWorkspaceStore.getState().findWorkspaceForPane(paneId)
											?.id,
									) === null
										? (useSettingsStore.getState().shellPath ?? undefined)
										: undefined,
								logId: paneId,
								ptyId: currentPtyId,
								// Resolved from the pane's OWN workspace, not the active
								// one: TerminalPool mounts panes for every opened
								// workspace, so a background pane would otherwise be
								// labelled — and given the environment of — whichever
								// workspace happens to be in front.
								...ownerSpawnContext(paneId),
								windowLabel: currentWindowLabel(),
							},
							pendingTask,
							managed,
						).catch((err) => {
							const reason =
								folderMissingReason(err) ?? containerUnavailableReason(err);
							if (!reason) throw err;
							refusedReason = reason;
							return currentPtyId;
						}),
					]
				: []),
		]);

	if (refusedReason) {
		managed.refused = true;
		if (owner && containerUnavailableReason(refusedReason)) {
			managed.containerRefusal = { workspaceId: owner.id, cwd };
		}
		// Kept for the retry, as a pending Agent is: a refused spawn never
		// started the Task.
		if (pendingTask) setPendingTask(paneId, pendingTask);
		managed.startupBuffer = null;
		managed.startupShellReady = true;
		managed.awaitingTaskStart = false;
		term.write(`\x1b[33m${stripControlChars(refusedReason)}\x1b[0m\r\n`);
		setPtyStatus(currentPtyId, { type: "exited", code: null });
	}

	// Safety timeout: flush the startup buffer even if shell integration
	// hooks never fire (e.g. custom shell without integration support).
	// The flush also emits the parked scrollback, so this doubles as the
	// fallback for scrollback restoration on shells without integration.
	if (isNewPty) {
		// No flush for a refused spawn: there is no shell to type a pending
		// agent into.
		if (!refusedReason) {
			setTimeout(() => {
				flushStartupBuffer(managed);
			}, 3000);
		}
	} else {
		// Reconnection: the shell is already running so there's no startup
		// buffer to flush. Write parked scrollback immediately — there's no
		// race since no shell init will follow.
		writeRestoreData(managed);
		// The PTY keeps the size an earlier view gave it, which need not be this
		// fit. Send it now that the listeners are up, so the program's redraw
		// lands here and the reset filter can clean it.
		beginResizeFilter(paneId);
		resizePtyToTerminal(managed);
	}

	if (isNewPty) {
		// Write ptyId to the correct tab's layout. Scoped to the pane's OWN
		// workspace: a background pane spawning (or restarting) while another
		// workspace is active would otherwise write its ptyId into the active
		// workspace's layout.
		const store = useWorkspaceStore.getState();
		const workspace = store.findWorkspaceForPane(paneId);
		if (workspace) {
			for (const tab of workspace.tabs) {
				const layout = parseTabLayout(tab.layoutJson);
				if (!layout) continue;
				if (containsPane(layout, paneId)) {
					const updated = setPtyIdInLayout(layout, paneId, currentPtyId);
					// Saved, so Rust knows which PTY the pane runs (Agent
					// control reads it there, ADR-0063).
					void store.updateLayout(tab.id, updated);
					break;
				}
			}
		}
	}

	const onTitleSub = term.onTitleChange((title) => {
		const actStore = usePtyActivityStore.getState();
		actStore.setTitle(paneId, shownTitle(title));
		// **Title status** (ADR-0047): an agent-mode pane whose Agent announces
		// its state in the title. Rust reads it from its own screen where it is
		// the authority (phase 6d-3). Replayed scrollback is a dead session's title.
		if (isRustStatusAuthority()) return;
		if (managed.restoring || !actStore.agentPtyIds.has(currentPtyId)) return;
		const change = titleChange(
			managed.titleTrack,
			actStore.detectedAgentIds[currentPtyId],
			title,
		);
		managed.titleTrack = change.track;
		if (!change.dispatch) return;
		if (managed.titleTurnEndTimer) {
			clearTimeout(managed.titleTurnEndTimer);
			managed.titleTurnEndTimer = null;
		}
		actStore.applyTitleStatus(
			currentPtyId,
			change.dispatch.status,
			change.dispatch.startsTurn,
		);
		if (change.awaitTurnEnd) {
			const ptyId = currentPtyId;
			managed.titleTurnEndTimer = setTimeout(() => {
				managed.titleTurnEndTimer = null;
				managed.titleTrack = titleGraceEnded(managed.titleTrack);
				usePtyActivityStore.getState().titleTurnEnded(ptyId);
			}, TITLE_TURN_END_GRACE_MS);
		}
	});

	// NOTE: a click in the terminal is handled by TerminalSlot's onMouseDown, which
	// dispatches the single `click` status event. This used to be a second, native
	// mousedown listener on term.element firing clearError + markIdle — but it ran
	// BEFORE TerminalSlot's handler, which then called clearWaiting (a listener on
	// a descendant beats React's root-delegated handler), inverting the order the
	// reducer's `click` then specified,
	// and dropping a Mid-turn failure restored to Waiting straight to Idle. It also
	// had no button guard, so a right-click acknowledged an Error before opening the
	// context menu. See ADR-0026.

	registerSnapshot(paneId, () => serializeAddon.serialize());

	managed.cleanup = () => {
		unregisterSnapshot(paneId);
		unlistenOutput();
		unlistenActivity();
		unlistenStatus();
		unlistenHook();
		hookNoticeHandlers.delete(currentPtyId);
		onDataSub.dispose();
		onTitleSub.dispose();
		resetTitleStatus(managed);
		managed.writes.flush();
	};

	managed.ready = true;
	bumpPaneRevision(paneId);

	// Refused for a container that became ready while this ran: no event is
	// coming to start it again, so start it now.
	// Only for a refusal of our own: one Rust made while this Window thought
	// the container ready waits for the Host's next word, or it would loop.
	const refusal = managed.containerRefusal;
	if (
		containerBlock &&
		managed.refused &&
		refusal &&
		!containerSpawnBlock(
			useContainerStore.getState().byWorkspace[refusal.workspaceId],
		)
	) {
		setTimeout(() => void retryContainerRefusedPanes(refusal.workspaceId), 0);
	}
}

/** Try to flush the startup buffer. Only flushes once BOTH the terminal is
 *  settled (projected + scrollback written) AND the shell has finished
 *  initializing (command_end received). Adds a short delay to also capture
 *  the shell's resize-triggered redraw that follows projectInto's PTY resize. */
function tryFlushStartup(managed: ManagedTerminal): void {
	if (!managed.startupBuffer || managed.startupFlushScheduled) return;
	if (!managed.settled || !managed.startupShellReady) return; // not ready yet
	managed.startupFlushScheduled = true;
	setTimeout(() => flushStartupBuffer(managed), 200);
}

/** Flush the startup output buffer: first write any parked scrollback so it
 *  lands above the shell prompt, then concatenate the buffered chunks, strip
 *  terminal reset/clear/home sequences, and write the cleaned result. Writing
 *  scrollback here (rather than before PTY spawn) ensures shell startup cannot
 *  clobber restored content — xterm's write queue preserves order, so the
 *  scrollback is guaranteed to render above the shell's first prompt. */
function flushStartupBuffer(managed: ManagedTerminal): void {
	const chunks = managed.startupBuffer;
	if (!chunks) return;
	managed.startupBuffer = null;

	// Emit parked scrollback first so it appears above the shell prompt.
	writeRestoreData(managed);

	if (chunks.length === 0) return;

	// Concatenate all buffered chunks into a single Uint8Array
	let totalLen = 0;
	for (const chunk of chunks) totalLen += chunk.length;
	const combined = new Uint8Array(totalLen);
	let offset = 0;
	for (const chunk of chunks) {
		combined.set(chunk, offset);
		offset += chunk.length;
	}

	const cleaned = stripResetSequences(combined);
	if (cleaned.length > 0) {
		managed.term.write(cleaned);
	}

	// Re-arm the reset filter from *flush time*. For non-active tabs, the
	// terminal sits in the 0×0 pool container until the user clicks its tab,
	// so projectInto's beginResizeFilter window starts ticking ~200ms before
	// we get here. Without this, ConPTY's resize-triggered repaint (which on
	// Windows can arrive hundreds of ms later) slips past the filter.
	armFilterResets(managed, 1500);

	// If this pane was launched with an agent, type the agent command into
	// the live shell now that the prompt is visible. Mirrors the pattern used
	// by CommandPalette to launch agents into an existing terminal.
	const pendingAgent = takePendingAgent(managed.paneId);
	if (pendingAgent && managed.ptyId) {
		pty.write(managed.ptyId, typedLine(pendingAgent.command)).catch(() => {});
		usePtyActivityStore.getState().setAgentPty(managed.ptyId);
		managed.awaitingTypedAgentStart = true;
	}
}

/**
 * Spawn a pane's new PTY, carrying a **New task** launch when there is one.
 *
 * A task spawn can be refused (a shell other than zsh or bash — ADR-0042).
 * The pane must still open, so the refusal is printed into the terminal and a
 * plain shell is spawned under the same PTY id: the user loses the Task, never
 * the pane. On success the pane enters agent mode straight away, as a typed
 * launch does; the script's own `command_start` confirms it moments later.
 */
async function spawnNewPty(
	options: Parameters<typeof pty.spawn>[0],
	task: PendingTask | undefined,
	managed: ManagedTerminal,
): Promise<string> {
	if (!task) return pty.spawn(options);
	try {
		const id = await pty.spawn({
			...options,
			task: {
				argv: task.argv,
				setup: task.setup,
				fallback: task.fallback,
				fallbackWithinSecs: task.fallbackWithinSecs,
			},
		});
		usePtyActivityStore.getState().setAgentPty(id, task.agentId);
		return id;
	} catch (err) {
		const reason = String(err).replace(/^PTY error: /, "");
		managed.awaitingTaskStart = false;
		managed.term.write(
			`\x1b[33mNew task could not start: ${stripControlChars(reason)}\x1b[0m\r\n`,
		);
		return pty.spawn(options);
	}
}

/** Mark terminal as visually settled — loader can now hide */
export function markSettled(paneId: string): void {
	const managed = instances.get(paneId);
	if (!managed) return;
	managed.settled = true;
	tryFlushStartup(managed);
}

/** Enable filterResets for `durationMs`, cancelling any previous timer so
 *  consecutive calls properly extend (or restart) the window rather than
 *  letting the earliest timer race ahead and turn the filter off early. */
function armFilterResets(managed: ManagedTerminal, durationMs: number): void {
	managed.filterResets = true;
	if (managed.filterResetsTimer !== null) {
		clearTimeout(managed.filterResetsTimer);
	}
	managed.filterResetsTimer = setTimeout(() => {
		managed.filterResets = false;
		managed.filterResetsTimer = null;
		managed.awaitingTypedAgentStart = false;
	}, durationMs);
}

/** Stop filtering reset sequences now, cancelling any pending timer. */
function disarmFilterResets(managed: ManagedTerminal): void {
	managed.filterResets = false;
	// No filter window ⇒ no awaiting flag, as the armed timer's expiry ensures.
	managed.awaitingTypedAgentStart = false;
	if (managed.filterResetsTimer !== null) {
		clearTimeout(managed.filterResetsTimer);
		managed.filterResetsTimer = null;
	}
}

/** Temporarily filter terminal reset sequences from PTY output.
 *  Used around PTY resize during workspace switches and tab projections to
 *  prevent the shell's resize-triggered redraw from wiping existing terminal
 *  content. Safe to call repeatedly — each call resets the timer. Output from
 *  an Agent or an alternate-screen program is never filtered: its redraw
 *  needs the very clears and cursor-home moves this strips (#207). */
/** Resize the PTY to the terminal's grid, recording the outcome in
 *  `managed.ptySized`. Never rejects. */
export function resizePtyToTerminal(managed: ManagedTerminal): Promise<void> {
	const { ptyId, term } = managed;
	return trackPtyResize(managed, () => pty.resize(ptyId, term.cols, term.rows));
}

export function beginResizeFilter(paneId: string): void {
	const managed = instances.get(paneId);
	if (!managed) return;
	armFilterResets(managed, 1500);
}

/** Update scrollback buffer depth on all terminal instances */
export function setAllTerminalsScrollback(scrollback: number): void {
	for (const managed of instances.values()) {
		managed.term.options.scrollback = scrollback;
	}
	// Each PTY's Rust screen keeps the same depth, so an Agent reads the
	// lines the user can scroll to (ADR-0063).
	// Never let it throw into a settings rehydrate (see CLAUDE.md on
	// `terminalSettingsBridge`): a failure here only costs Agents history.
	Promise.resolve()
		.then(() => pty.setScrollback(scrollback))
		.catch(() => {});
}

/**
 * Copy every theme-derived option onto one terminal's options.
 *
 * Exported and taking a bare options bag purely so the drift this exists to
 * prevent is testable: `instances` is private and each entry wraps a real xterm.
 * The failure mode is a refactor that goes back to assigning `theme` and
 * `fontWeight` by hand — the exact shape that lost `minimumContrastRatio` the
 * first time — which a test on this function catches and one on
 * `terminalThemeFor` alone does not. See ADR-0035.
 */
export function applyDerivedThemeOptions(
	options: Partial<ITerminalOptions>,
	derived: ReturnType<typeof terminalThemeFor>,
): void {
	Object.assign(options, derived);
}

/**
 * Make xterm refit a terminal without changing its size: clear the renderer
 * and run its resize path at the current rows and columns, so it re-measures
 * its cells, resizes its canvas and redraws every row from the buffer. This is
 * exactly what `FitAddon.fit()` does when the size *has* changed — the repair
 * that dragging a pane divider used to perform as a side effect — minus the
 * size change itself. Invisible to the program in the pane: the PTY is not
 * resized and no SIGWINCH is sent (nothing resizes the PTY from xterm's own
 * resize; only the container ResizeObserver does).
 *
 * Touches this terminal only. The renderer's clear resets its own model, not
 * the glyph atlas it shares with other terminals (see `clearGlyphCaches`).
 * Run whenever a terminal gains focus, and on the pane handed back when the
 * Fleet Console closes.
 */
export function repaintTerminal(paneId: string): void {
	const managed = instances.get(paneId);
	if (!managed?.ready) return;
	const { term } = managed;
	// The same private seam FitAddon uses (`_core._renderService`): xterm's
	// public resize() returns early at an unchanged size.
	const renderService = (
		term as unknown as {
			_core?: {
				_renderService?: {
					clear(): void;
					handleResize(cols: number, rows: number): void;
				};
			};
		}
	)._core?._renderService;
	if (renderService) {
		renderService.clear();
		renderService.handleResize(term.cols, term.rows);
	} else {
		term.refresh(0, term.rows - 1);
	}
}

/**
 * Ask the Agent running in a pane to redraw its own screen, at the size it
 * already has: SIGWINCH to the PTY's foreground process group (macOS/Linux).
 * `repaintTerminal` fixes what xterm drew; this fixes what the program drew,
 * which only it can repaint. Agent-mode panes only — a shell has nothing to
 * redraw and would only reprint its prompt line.
 *
 * Windows has no SIGWINCH, so there the size is nudged down a row and back:
 * two real size changes, two redraws, but the same end state.
 */
export function redrawProgram(paneId: string): void {
	// Only after the terminal was moved, resized or unhidden — the moments a
	// program's screen can go stale. A plain click between two visible panes
	// asks nothing of the program; on Windows the fallback below is two real
	// resizes, which every click would otherwise cost.
	if (!programRedrawNeeded.has(paneId)) return;
	// One at a time per pane, so fast focus changes never interleave two
	// fallback nudges.
	if (programRedrawInFlight.has(paneId)) return;
	const managed = instances.get(paneId);
	const ptyId = managed?.ptyId;
	if (!managed?.ready || !ptyId) return;
	const activity = usePtyActivityStore.getState().activities[ptyId];
	if (activity?.detectionMode !== "agent") return;
	programRedrawNeeded.delete(paneId);
	programRedrawInFlight.add(paneId);
	void pty
		.redraw(ptyId)
		.then((signalled) => {
			if (signalled) return;
			const { cols, rows } = managed.term;
			if (rows < 2) return;
			return trackPtyResize(managed, () =>
				pty.resize(ptyId, cols, rows - 1),
			).then(
				() =>
					new Promise<void>((resolve) =>
						setTimeout(() => {
							// Back to whatever the terminal is now, in case it was
							// refitted meanwhile.
							void resizePtyToTerminal(managed).finally(resolve);
						}, 50),
					),
			);
		})
		.catch(() => {})
		.finally(() => programRedrawInFlight.delete(paneId));
}

/** Panes whose terminal was moved, resized or unhidden since their program
 *  last redrew — see `redrawProgram`. */
const programRedrawNeeded = new Set<string>();
const programRedrawInFlight = new Set<string>();

/** Note that a pane's terminal was moved into another container, resized, or
 *  shown again, so the next focus asks its program to redraw. */
export function markProgramRedrawNeeded(paneId: string): void {
	programRedrawNeeded.add(paneId);
}

/**
 * Drop WebGL's cached glyphs and redraw **every** WebGL terminal.
 *
 * xterm's WebGL renderer shares one glyph atlas among all terminals whose font,
 * size, colours and pixel ratio match (`acquireTextureAtlas`). Clearing it
 * through one terminal empties it for all of them, but only that one knows to
 * redraw — the rest keep a model saying their glyphs are already on the GPU
 * and draw cell backgrounds with no text. `clearTextureAtlas` on each terminal
 * both clears the atlas and resets that terminal's model, so every one
 * rebuilds on its next frame. There is no public way to ask which terminals
 * share an atlas, so all of them are cleared.
 */
export function clearGlyphCaches(): void {
	for (const managed of instances.values()) {
		managed.webglAddon?.clearTextureAtlas();
	}
}

/** The theme last pushed to every terminal, so a **Reduce transparency**
 *  change can re-derive it. */
let lastTerminalTheme: ITheme | null = null;
/** **Reduce transparency** (ADR-0087): terminals paint the theme's solid
 *  background. `allowTransparency` stays on either way, so a change never
 *  rebuilds a WebGL renderer. */
let solidBackground = false;

/** Turn the theme's solid terminal background on or off for every terminal,
 *  and for every terminal made from now on. */
export function setTerminalsSolidBackground(solid: boolean): void {
	if (solid === solidBackground) return;
	solidBackground = solid;
	if (lastTerminalTheme) setAllTerminalsTheme(lastTerminalTheme);
}

/** Update theme on all terminal instances */
export function setAllTerminalsTheme(theme: ITheme): void {
	lastTerminalTheme = theme;
	const derived = terminalThemeFor(theme, solidBackground);
	for (const managed of instances.values()) {
		// No atlas clear: the colours are part of the WebGL glyph atlas's key,
		// so xterm acquires a fresh one on the theme change by itself. Clearing
		// it here would only empty that new, shared atlas once per terminal.
		applyDerivedThemeOptions(managed.term.options, derived);
		managed.term.refresh(0, managed.term.rows - 1);
	}
}

/** Update font size on all terminal instances and refit */
export function setAllTerminalsFontSize(fontSize: number): void {
	baseFontSize = fontSize;
	for (const managed of instances.values()) {
		// A borrowed Fleet tile keeps its zoom: it scales the new size.
		applyFontSize(managed, effectiveFontSize(managed.paneId, fontSize));
	}
}

/** Update font family on all terminal instances and refit */
export async function setAllTerminalsFontFamily(
	fontFamily: string,
): Promise<void> {
	const fontSize = instances.values().next().value?.term.options.fontSize ?? 14;
	try {
		await Promise.all([
			document.fonts.load(`${fontSize}px ${fontFamily}`),
			document.fonts.load(`bold ${fontSize}px ${fontFamily}`),
			document.fonts.load(`italic ${fontSize}px ${fontFamily}`),
		]);
	} catch {
		// Proceed with fallback if font loading fails
	}

	for (const managed of instances.values()) {
		// No atlas clear: the font family is part of the WebGL glyph atlas's
		// key, so xterm acquires a fresh one for the new font by itself.
		managed.term.options.fontFamily = fontFamily;
		managed.term.refresh(0, managed.term.rows - 1);
		managed.fitAddon.fit();
		if (managed.ptyId) resizePtyToTerminal(managed);
	}
}

/**
 * Restart a MOUNTED pane's PTY in place: kill the old shell and spawn a fresh
 * one that picks up the current workspace environment. The pane, its portal
 * target and its xterm instance all survive.
 *
 * This is a THIRD terminal lifecycle path, distinct from switch-away
 * (`destroyTerminal`, which keeps the PTY alive and starts a background
 * tracker) and permanent close (`teardownTerminal`, which kills everything).
 * See ADR-0020 and ADR-0023.
 *
 * @param opts.preserveScrollback  Restart (true) parks the serialized scrollback
 *   and re-emits it above the new prompt. Reset (false) deliberately clears it.
 * @param opts.agentCommand  Relaunched after the new shell settles, via the same
 *   pendingAgentRegistry path a cold start uses.
 */
export async function restartPanePty(
	paneId: string,
	opts: {
		cwd: string;
		agentCommand?: string;
		/** Restart into a **New task** instead (Restart agent). Wins over
		 *  `agentCommand`. */
		task?: PendingTask;
		preserveScrollback: boolean;
	},
): Promise<void> {
	const managed = instances.get(paneId);
	if (!managed) return;

	// Snapshot BEFORE anything tears down the terminal. A refused spawn never
	// showed its parked scrollback (only the refusal line), so that is kept.
	const snapshot = !opts.preserveScrollback
		? null
		: managed.refused
			? managed.restoreData
			: managed.serializeAddon.serialize();

	const oldPtyId = managed.ptyId;

	managed.cleanup?.();
	managed.cleanup = null;

	if (oldPtyId) {
		// Defensive: a switch-away race can leave a background tracker whose exit
		// handler would re-create the activity entry we are about to remove.
		stopBackgroundTracking(oldPtyId);
		pty.kill(oldPtyId).catch(() => {});
		// Must precede initPty. ADR-0020's invariant is "a live tracker has a
		// matching panePtyMap entry"; initPty re-registers with the new ptyId.
		usePtyActivityStore.getState().removePty(oldPtyId);
		usePtyActivityStore.getState().removePane(paneId);
	}

	// Seed before initPty — flushStartupBuffer drains the pending agent, and
	// the spawn takes a pending task.
	if (opts.task) {
		setPendingTask(paneId, opts.task);
	} else if (opts.agentCommand) {
		setPendingAgent(paneId, { command: opts.agentCommand });
	}

	managed.term.reset();
	// term.reset() clears xterm's own mouse modes, so drop our record of what the
	// old program wanted alongside them — it describes a process that no longer
	// exists, and leaving it would strand a mouse badge on the fresh shell.
	// The pane's override in `paneMouseOverrides` deliberately survives: it is the
	// user's decision about this pane, and a restart to pick up an Environment
	// Bundle must not quietly revoke it. See ADR-0031.
	managed.wantedMouseModes.clear();
	// A sweep still queued when the reset lands would never run its completion
	// callback, stranding the guard above zero — after which every DECRST the new
	// program sends is mistaken for our own and the pane keeps a badge forever.
	managed.sweepingMouseModes = 0;
	managed.ptyId = "";
	bumpPaneRevision(paneId);
	managed.ready = false;
	managed.suppressActivity = true;
	managed.lastInputAt = 0;
	managed.bytesSinceIdle = 0;
	managed.lastOutputChunkAt = 0;
	managed.restoreData = snapshot;
	// A restart spawns a new PTY, so the parked scrollback describes the program
	// that just died however fresh it is.
	managed.restoreIsLive = false;
	managed.restoring = false;
	// These three are what the previous implementation missed. After the first
	// spawn `flushStartupBuffer` sets startupBuffer to null and leaves
	// startupFlushScheduled true, so without resetting them the output handler
	// stops buffering and the flush early-returns — meaning neither the parked
	// scrollback nor a pending agent command would ever be delivered.
	managed.startupBuffer = [];
	managed.startupFlushScheduled = false;
	managed.startupShellReady = false;
	managed.awaitingTaskStart = false;
	managed.awaitingTypedAgentStart = false;
	managed.shellIntegrationSeen = false;
	setShellIntegrationSeen(managed.paneId, false);
	// `settled` deliberately stays true: the pane is already projected and
	// painted, and clearing it would make the flush wait for the safety timeout.

	await initPty(paneId, managed, opts.cwd);
}

/**
 * Start again every pane of a Workspace whose spawn was refused because its
 * container was not ready (ABIO-16), now that it is. Each keeps its parked
 * scrollback and its pending Agent or Task. Sequential, as
 * `restartWorkspacePtys` is.
 */
export async function retryContainerRefusedPanes(
	workspaceId: string,
): Promise<number> {
	const waiting = [...instances.values()].filter(
		(m) => m.refused && m.containerRefusal?.workspaceId === workspaceId,
	);
	for (const m of waiting) {
		// Another retry may have started it meanwhile.
		if (!m.refused || m.containerRefusal?.workspaceId !== workspaceId) continue;
		if (instances.get(m.paneId) !== m) continue;
		const cwd = m.containerRefusal?.cwd ?? ".";
		try {
			await restartPanePty(m.paneId, { cwd, preserveScrollback: true });
		} catch (e) {
			console.warn("[container] cannot start pane again", m.paneId, e);
		}
	}
	return waiting.length;
}

/** Reset a terminal: kill the current PTY and spawn a fresh one, clearing the
 *  screen. Delegates to `restartPanePty` so the two paths cannot drift. */
export async function resetTerminal(paneId: string): Promise<void> {
	if (!instances.has(paneId)) return;

	// The pane's OWN workspace, not the active one — a reset triggered on a
	// background pane would otherwise respawn it in the wrong folder.
	const workspace = useWorkspaceStore.getState().findWorkspaceForPane(paneId);
	const cwd = workspace?.rootFolder ?? ".";

	await restartPanePty(paneId, { cwd, preserveScrollback: false });
}

/**
 * Dispose a pane's xterm instance (optionally snapshotting scrollback first).
 * Does NOT touch the PTY process or background tracking — callers decide that.
 * Returns the disposed instance's ptyId, or null if there was no instance.
 */
function disposeInstance(paneId: string, snapshot: boolean): string | null {
	const managed = instances.get(paneId);
	if (!managed) return null;
	if (snapshot) {
		// Serialize scrollback before cleanup/dispose destroys the terminal
		try {
			const data = managed.serializeAddon.serialize();
			if (data) {
				pty.writeSnapshot(paneId, data);
			}
		} catch {
			// Terminal may be in intermediate state
		}
	}
	const ptyId = managed.ptyId;
	managed.cleanup?.();
	// Through unloadWebgl, not term.dispose() alone, so the context leaves the
	// live count — otherwise every closed pane holds a slot of the cap forever.
	unloadWebgl(paneId, { hide: false });
	releasePendingLoad(managed);
	managed.term.dispose();
	instances.delete(paneId);
	bumpPaneRevision(paneId);
	return ptyId || null;
}

/**
 * Destroy a terminal on workspace *switch-away*: dispose the UI but keep the PTY
 * alive, handing activity tracking to a background listener so the status dot
 * keeps updating for the now-inactive workspace. NOT for permanent close — that
 * is `teardownTerminal`. See ADR-0020.
 */
export function destroyTerminal(paneId: string): void {
	const ptyId = disposeInstance(paneId, true);
	// Start background tracking so activity dots update for inactive workspaces
	if (ptyId) {
		startBackgroundTracking(ptyId);
	}
}

/** Live ptyId of every mounted pane. Exposed instead of the `instances` map
 *  itself so callers cannot mutate terminal state from outside this module. */
export function livePtyIdByPane(): Record<string, string> {
	const out: Record<string, string> = {};
	for (const [paneId, managed] of instances) {
		if (managed.ptyId) out[paneId] = managed.ptyId;
	}
	return out;
}

/**
 * Kill the PTY of a pane that has NO mounted xterm instance (a background tab
 * whose workspace was switched away from). Stops background tracking first so
 * the exit handler cannot resurrect the activity entry.
 *
 * The caller is responsible for blanking the pane's layout ptyId — that is what
 * makes the next mount take the ordinary cold-start path.
 */
export function killUnmountedPanePty(paneId: string, ptyId: string): void {
	stopBackgroundTracking(ptyId);
	pty.kill(ptyId).catch(() => {});
	const act = usePtyActivityStore.getState();
	act.removePty(ptyId);
	act.removePane(paneId);
	bumpPaneRevision(paneId);
}

/**
 * Permanently tear down a pane's terminal — used when closing a Pane, Tab, or
 * Workspace (never on switch-away). Stops any background tracker, disposes the UI
 * WITHOUT re-tracking, kills the PTY, deletes its log, and purges its activity
 * entries so the Overview bar counts drop. Idempotent (a second call resolves an
 * empty ptyId and only runs the no-op `removePane`) and safe for non-terminal
 * panes. Must run synchronously from the close handler so it pre-empts the
 * deferred `destroyTerminal` the unmounting component schedules — which then
 * finds no instance and no-ops instead of re-starting a tracker on a dead PTY.
 * See ADR-0020.
 */
export function teardownTerminal(paneId: string): void {
	const actStore = usePtyActivityStore.getState();
	// Authoritative live ptyId: the mounted instance, else panePtyMap (written at
	// spawn, ahead of the layout write-back, and surviving instance disposal).
	// Never the layout's node.ptyId. See ADR-0020.
	const ptyId =
		instances.get(paneId)?.ptyId || actStore.panePtyMap[paneId] || "";
	if (ptyId) {
		// Stop any tracker started by a prior switch-away first, so the kill's
		// exit event reaches no listener and can't re-create the entry via the
		// unguarded recordError. See ADR-0020.
		stopBackgroundTracking(ptyId);
	}
	// The pane is gone for good, so its mouse decision goes with it — unlike a
	// switch-away, where the PTY lives on and the override must too.
	paneMouseOverrides.delete(paneId);
	// Dispose without snapshotting (we're deleting the log) and without re-tracking.
	disposeInstance(paneId, false);
	if (ptyId) {
		pty.kill(ptyId).catch(() => {});
		actStore.removePty(ptyId);
	}
	// deleteLog is keyed by paneId, not the live PTY, so run it even for a cold
	// pane (ptyId resolves to "") — a directly-deleted workspace whose tabs were
	// never opened this session still has persisted scrollback logs on disk; purge
	// them now instead of leaving them for the next-launch cleanupStaleLogs sweep.
	pty.deleteLog(paneId).catch(() => {});
	actStore.removePane(paneId);
}

/**
 * Stop showing a pane whose PTY lives on elsewhere: a Joined profile's pane
 * when the Window leaves it (phase 10). Like `teardownTerminal`, but the PTY
 * keeps running on its Host and its log stays.
 */
export function detachTerminal(paneId: string): void {
	const actStore = usePtyActivityStore.getState();
	const ptyId =
		instances.get(paneId)?.ptyId || actStore.panePtyMap[paneId] || "";
	if (ptyId) stopBackgroundTracking(ptyId);
	paneMouseOverrides.delete(paneId);
	disposeInstance(paneId, false);
	if (ptyId) actStore.removePty(ptyId, { local: true });
	actStore.removePane(paneId);
}

// Hand the settings store its setters, now that every binding above exists.
//
// This line, and not a static import in `settingsStore`, is what keeps the
// store's rehydrate from running inside this module's temporal dead zone. See
// `terminalSettingsBridge.ts` for the failure it replaces. Last statement in
// the file deliberately: registration flushes whatever the store queued during
// hydration, so anything declared below it would be in the dead zone again.
registerTerminalSettings({
	setAllTerminalsFontFamily: (fontFamily) => {
		void setAllTerminalsFontFamily(fontFamily);
	},
	setAllTerminalsFontSize,
	setAllTerminalsScrollback,
	setAllTerminalsTheme,
	setActivityByteThreshold,
	setWebglEnabled,
	setMouseReportingBlocked,
	setTerminalsSolidBackground,
});

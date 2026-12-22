import {
	useCallback,
	useEffect,
	useMemo,
	useRef,
	useState,
	useSyncExternalStore,
} from "react";
import { useAgentHandle } from "../../hooks/useAgentHandle";
import { useFrozenWhile } from "../../hooks/useFrozenWhile";
import { useIsOrchestratorPane } from "../../hooks/useIsOrchestratorPane";
import { usePaneSubagents } from "../../hooks/usePaneStatus";
import {
	shortcutLabelFor,
	useKeybindingOverrides,
} from "../../hooks/useShortcutLabel";
import { FallbackAgentIcon, getAgentIconComponent } from "../../lib/agentIcons";
import { FORGET_SUBAGENTS_LABEL } from "../../lib/agentMenu";
import { useDragPaneStore } from "../../lib/dragPaneStore";
import { firePromptAction } from "../../lib/firePromptAction";
import { isOrchestratorPane } from "../../lib/orchestrator";
import { isMac } from "../../lib/platform";
import {
	FLEET_TILE_PRIORITY,
	registerTarget,
	unregisterTarget,
} from "../../lib/portalRegistry";
import {
	type PaneFireHandlers,
	registerPaneFire,
	unregisterPaneFire,
} from "../../lib/promptActionRegistry";
import {
	actionsForPane,
	deriveParams,
	initialValues,
	type PromptAction,
} from "../../lib/promptActions";
import {
	addHandedOffToTray,
	promptHandoff,
} from "../../lib/promptImageHandoff";
import {
	copyTerminalSelection,
	pasteIntoTerminal,
} from "../../lib/terminalClipboard";
import {
	clearTerminal,
	getPaneRevision,
	getTerminal,
	redrawProgram,
	repaintTerminal,
	resetTerminal,
	subscribePaneRevision,
} from "../../lib/terminalManager";
import { typedLaunch } from "../../lib/typedLaunch";
import { usePaneUnreachable } from "../../lib/workspaceReach";
import { useAgentsForPane } from "../../stores/hostAgentsStore";
import { usePromptActionStore } from "../../stores/promptActionStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { ConfirmDialog } from "../ConfirmDialog";
import { FileDropHighlight } from "../FileDropHighlight";
import { PaneDropIndicator } from "../PaneDropIndicator";
import { ActionBar, PROMPT_ACTION_ATTR } from "./ActionBar";
import { DebugActivityMeter } from "./DebugActivityMeter";
import { ImageHandoffCue } from "./ImageHandoffCue";
import { NameAgentDialog } from "./NameAgentDialog";
import { type ContextMenuItem, PaneContextMenu } from "./PaneContextMenu";
import { ParameterDialog } from "./ParameterDialog";
import { PasteTray } from "./PasteTray";
import { PromptActionPopover } from "./PromptActionPopover";
import { SearchBar } from "./SearchBar";
import { type FleetSlotInfo, TerminalTitleBar } from "./TerminalTitleBar";
import { WatchOfferBanner } from "./WatchOfferBanner";

/** What to tell the user when a send was refused. `waiting` should not reach
 *  the dialog — the bar disables its buttons — but a palette entry can still
 *  open one, so it is covered. */
function refusalMessage(reason: "no-terminal" | "waiting" | "empty"): string {
	switch (reason) {
		case "empty":
			return "Nothing to send — fill in at least one field.";
		case "waiting":
			return "The agent is waiting for a permission answer.";
		default:
			return "This pane has no running terminal.";
	}
}

/** The gesture that opens a context menu. On macOS **Ctrl+click** is the
 *  system-level secondary click, and a webview may deliver it as button 0 with
 *  `ctrlKey` rather than as button 2 — in a mouse-reporting pane that would be
 *  forwarded to the app as a left-click report and wipe the selection, the very
 *  bug the button-2 guard exists to stop. Cover both spellings. */
function isSecondaryClick(e: MouseEvent): boolean {
	return e.button === 2 || (isMac && e.button === 0 && e.ctrlKey);
}

function TerminalLoader({ paneId }: { paneId: string }) {
	const [visible, setVisible] = useState(true);

	useEffect(() => {
		const interval = setInterval(() => {
			const managed = getTerminal(paneId);
			if (managed?.ready && managed?.settled) {
				setVisible(false);
				clearInterval(interval);
			}
		}, 250);

		// Safety net: hide loader after 5s even if ready never fires
		const timeout = setTimeout(() => {
			setVisible(false);
			clearInterval(interval);
		}, 5000);

		return () => {
			clearInterval(interval);
			clearTimeout(timeout);
		};
	}, [paneId]);

	if (!visible) return null;

	return (
		<div
			className="absolute inset-0 z-10 flex items-center justify-center pointer-events-none"
			// Transparent — the pane (slot + xterm canvas) is already transparent, so
			// this reveals the SINGLE continuous workspace gradient behind all panes.
			// Painting the gradient on the loader itself re-centers it per-pane
			// (`at 50% 100%` is relative to each box), so it wouldn't line up across
			// splits; staying transparent keeps the illusion seamless. The dots float
			// on top; the un-painted terminal beneath is transparent too, so there's
			// nothing opaque left to mask.
			style={{ background: "transparent" }}
		>
			<div className="flex flex-col items-center gap-3">
				<div className="flex gap-[3px]">
					{[0, 1, 2, 3, 4].map((i) => (
						<div
							key={i}
							style={{
								width: 3,
								height: 14,
								borderRadius: 1,
								backgroundColor: "var(--accent)",
								opacity: 0.15,
								// Negative delays: every bar is mid-cycle from the first frame,
								// each 0.12 s behind the one to its left. A positive delay
								// leaves the bars waiting to start, and while the main thread
								// is busy (mounting tiles) they start together — the wave
								// collapses into all five bobbing in unison.
								animation: `terminal-bar-wave 1.2s ease-in-out ${-(0.6 - i * 0.12).toFixed(2)}s infinite`,
							}}
						/>
					))}
				</div>
				<span
					style={{
						fontFamily: "var(--font-mono)",
						fontSize: 10,
						color: "var(--fg-secondary)",
						opacity: 0.4,
						letterSpacing: "0.08em",
						textTransform: "uppercase",
					}}
				>
					initializing
				</span>
			</div>
		</div>
	);
}

interface Props {
	paneId: string;
	agentId?: string;
	/** Set when this slot is a Fleet tile: it registers above the pane's
	 *  Workspace-view slot, drops the split controls and shows where the pane
	 *  lives. */
	fleet?: FleetSlotInfo;
	isFocused: boolean;
	onFocus: () => void;
	onSplitHorizontal: () => void;
	onSplitVertical: () => void;
	onClose: () => void;
}

export function TerminalSlot({
	paneId,
	agentId,
	fleet,
	isFocused,
	onFocus,
	onSplitHorizontal,
	onSplitVertical,
	onClose,
}: Props) {
	const containerRef = useRef<HTMLDivElement>(null);
	const innerRef = useRef<HTMLDivElement>(null);
	const [contextMenu, setContextMenu] = useState<{
		x: number;
		y: number;
	} | null>(null);
	const atOrchestrator = useIsOrchestratorPane(paneId);
	const searchPaneId = useWorkspaceStore((s) => s.searchPaneId);
	const toggleSearch = useWorkspaceStore((s) => s.toggleSearch);
	const searchOpen = searchPaneId === paneId;
	const debugMeterEnabled = useSettingsStore((s) => s.debugActivityMeter);

	// Prompt action overlays. Both are pane-local: a dialog belongs to the pane
	// whose Agent is about to be spoken to, not to the window.
	const [paramAction, setParamAction] = useState<PromptAction | null>(null);
	const [addAnchor, setAddAnchor] = useState<{ x: number; y: number } | null>(
		null,
	);
	const [editing, setEditing] = useState<{
		action: PromptAction;
		anchor: { x: number; y: number };
	} | null>(null);
	const [actionMenu, setActionMenu] = useState<{
		action: PromptAction;
		x: number;
		y: number;
	} | null>(null);
	// Deleting is irreversible and there is no undo, so the menu asks first —
	// and this menu is a small target reached by right-click, where a misclick
	// is easy.
	const [pendingDelete, setPendingDelete] = useState<PromptAction | null>(null);
	const [naming, setNaming] = useState(false);
	const agentHandle = useAgentHandle(paneId);
	const subagents = usePaneSubagents(paneId);
	const offerForget = useFrozenWhile(subagents.count > 0, contextMenu !== null);

	// The Agent this pane actually resolved to, which is what scopes its Prompt
	// actions. Distinct from the `agentId` prop, which is the id the *layout*
	// remembers from a previous session and may name an Agent that is not
	// running now.
	const detectedAgentId = usePtyActivityStore((s) => {
		const ptyId = s.panePtyMap[paneId];
		return ptyId ? s.detectedAgentIds[ptyId] : undefined;
	});

	// Fire the Nth bar button for this pane, on behalf of the app-level digit
	// binding (Cmd+1..9 / Ctrl+Shift+1..9). The slot is **positional** — it
	// names a place in this pane's bar, not a particular Prompt action — so it
	// has to be resolved here, against the same ordered list the bar drew.
	const showActionBar = useSettingsStore((s) => s.showActionBar);
	const priority = fleet ? FLEET_TILE_PRIORITY : 0;

	useEffect(() => {
		const run = (action: PromptAction, stageOnly: boolean) => {
			// Any parameters at all means ask first; none means fire from the click.
			if (deriveParams(action.body, action.params).length > 0) {
				setParamAction(action);
				return;
			}
			firePromptAction(
				paneId,
				action.body,
				action.params,
				initialValues(action.body, action.params),
				{ stageOnly, actionId: action.id },
			);
		};
		const fns: PaneFireHandlers = {
			bySlot: (slot, stageOnly) => {
				// The bar's *keyboard slots* belong to the bar: with the setting off
				// there is no strip, no position numbers and no feedback, so a live
				// Cmd+1 would paste a prompt and press Enter with nothing on screen
				// to explain it. Gated here and not around the registration itself —
				// `byAction` is the Command palette, which both the setting's
				// description and settingsStore promise still reaches every action.
				if (!showActionBar) return;
				const ordered = actionsForPane(
					usePromptActionStore.getState().actions,
					detectedAgentId,
					{
						barOnly: true,
						atOrchestrator: isOrchestratorPane(
							useWorkspaceStore.getState().workspaces,
							paneId,
						),
					},
				);
				const action = ordered[slot - 1];
				if (!action) return; // digit past the end of the bar: do nothing
				run(action, stageOnly);
			},
			byAction: run,
		};
		registerPaneFire(paneId, fns, priority);
		return () => unregisterPaneFire(paneId, fns);
	}, [paneId, detectedAgentId, showActionBar, priority]);

	useEffect(() => {
		const el = innerRef.current;
		if (!el) return;
		registerTarget(paneId, el, priority);
		return () => unregisterTarget(paneId, el);
	}, [paneId, priority]);

	// Re-render only when THIS pane's ManagedTerminal is created / gets its ptyId
	// / becomes ready, so derived values (searchAddon, ptyIdForPane) update without
	// subscribing to global tab/workspace state.
	useSyncExternalStore(
		useCallback(
			(onChange) => subscribePaneRevision(paneId, onChange),
			[paneId],
		),
		useCallback(() => getPaneRevision(paneId), [paneId]),
		useCallback(() => getPaneRevision(paneId), [paneId]),
	);

	useEffect(() => {
		if (!isFocused) return;
		// Poll until the terminal exists and is ready, then focus. Polling
		// handles two cases uniformly: a freshly-created tab where the
		// ManagedTerminal hasn't been built yet, and a tab switch where the
		// container just transitioned from display:none to block.
		const tryFocus = () => {
			const managed = getTerminal(paneId);
			if (managed?.ready) {
				managed.term.focus();
				// Repaint on gaining focus: output that arrived while the terminal
				// was hidden or being moved can sit in the buffer undrawn — and ask
				// the Agent to redraw its own screen, which only it can fix.
				repaintTerminal(paneId);
				redrawProgram(paneId);
				return true;
			}
			return false;
		};
		if (tryFocus()) return;
		const interval = setInterval(() => {
			if (tryFocus()) clearInterval(interval);
		}, 16);
		const timeout = setTimeout(() => clearInterval(interval), 5000);
		return () => {
			clearInterval(interval);
			clearTimeout(timeout);
		};
	}, [isFocused, paneId]);

	const handleFocus = useCallback(() => {
		onFocus();
		const managed = getTerminal(paneId);
		if (managed) {
			managed.suppressActivity = false;
		}
	}, [onFocus, paneId]);

	// A deliberate left-click into the terminal screen is the user engaging with
	// the pane: it acknowledges a red Error and dismisses a purple Ready, as one
	// `click` status event whose internal ordering the reducer owns. It does NOT
	// dismiss a Waiting agent: a click is not an answer, and a Waiting pane
	// clicked to Idle stayed Idle for the rest of the Turn once answered
	// (ADR-0015 amendment). Every step no-ops unless the pane is in the matching
	// state, so this is safe to call on any click. Two deliberate restrictions:
	//   • We do NOT fold this into handleFocus: that also fires on programmatic
	//     focus (tab switch via the isFocused effect), and switching to a tab
	//     should keep showing its waiting dot, not silently clear it.
	//   • We gate on the click landing inside innerRef (the xterm screen). The
	//     mousedown is bound to the whole pane container so a click anywhere
	//     focuses the pane, but clicks on the title bar — including the start of
	//     a pane drag-reorder — must NOT clear the dot. Right/middle clicks
	//     (context menu, paste) are excluded via the button guard — a right-click
	//     must open the context menu without silently acknowledging an Error.
	//
	// Bound in the CAPTURE phase (onMouseDownCapture), for the same reason as the
	// contextmenu handler below: xterm's own mousedown listener sits on
	// `term.element`, a descendant, and when the running TUI has mouse reporting
	// on (DECSET 1000/1002/1003 — which agent TUIs do enable) it ends in
	// `cancel(ev)`. Today that is a no-op for propagation: `cancel` only calls
	// `stopPropagation` when the `cancelEvents` option is true, it defaults to
	// false, and we never set it — so a bubble-phase handler would in fact still
	// run. But this is now the ONLY click path, and it would die silently on
	// exactly the agent panes it exists for if anyone ever flipped that option or
	// xterm changed the default. Capture phase costs nothing and removes the
	// dependency entirely.
	const handleMouseDown = useCallback(
		(e: React.MouseEvent) => {
			handleFocus();
			// Secondary clicks are excluded: they open the context menu, and that
			// must not silently acknowledge an Error. On macOS that includes
			// Ctrl+click, which the webview may spell as button 0 + ctrlKey.
			if (e.button !== 0 || isSecondaryClick(e.nativeEvent)) return;
			if (!innerRef.current?.contains(e.target as Node)) return;
			const ptyId = getTerminal(paneId)?.ptyId;
			if (ptyId) usePtyActivityStore.getState().click(ptyId);
		},
		[handleFocus, paneId],
	);

	// Open our own context menu on right-click, and crucially stop the event
	// before xterm.js sees it. xterm registers a `contextmenu` listener on its
	// inner `.xterm` element whose handler moves the hidden input textarea under
	// the cursor and dumps the current selection into it (its support for the
	// browser-native copy/paste menu). On Windows WebView2 that makes a plain
	// right-click paste the clipboard straight into the PTY. We use PaneContextMenu
	// and route clipboard through Tauri, so xterm's handler is pure liability.
	// React's onContextMenu is bubble-phase on the outer container and would run
	// *after* xterm's listener on the descendant element — too late. Register in
	// the capture phase on the container so we run first and stopPropagation()
	// keeps the event from ever reaching xterm.
	useEffect(() => {
		const el = containerRef.current;
		if (!el) return;
		const handler = (e: MouseEvent) => {
			// Swallowed unconditionally, including in a mouse-reporting pane where
			// we are NOT going to open our own menu. This is not about our menu:
			// xterm's own contextmenu listener moves its hidden textarea under the
			// cursor, which on Windows WebView2 pastes the clipboard straight into
			// the PTY.
			e.preventDefault();
			e.stopPropagation();
			handleFocus();

			// A right-click on an Action bar button edits that action rather than
			// opening the pane menu. Routed here rather than from a handler on the
			// button itself, because this listener is capture-phase and swallows
			// the event before any bubble-phase handler could see it.
			const onActionButton = (e.target as HTMLElement | null)?.closest?.(
				`[${PROMPT_ACTION_ATTR}]`,
			);
			if (onActionButton) {
				const id = onActionButton.getAttribute(PROMPT_ACTION_ATTR);
				const hit = usePromptActionStore
					.getState()
					.actions.find((a) => a.id === id);
				if (hit) {
					setActionMenu({ action: hit, x: e.clientX, y: e.clientY });
					return;
				}
			}

			// The right button belongs to the program while it is reporting
			// (ADR-0031); it already received this click as a mouse report on
			// mousedown. The pane menu is reached from the title bar instead.
			//
			// Scoped to the terminal surface, though: this listener sits on the
			// pane container, and the title bar renders inside it. That chrome is
			// ours no matter what the program is doing — the program cannot see it
			// and never received this click — so right-clicking there still opens
			// the menu.
			const onTerminal = innerRef.current?.contains(e.target as Node);
			if (
				onTerminal &&
				getTerminal(paneId)?.term.modes.mouseTrackingMode !== "none"
			) {
				return;
			}
			setContextMenu({ x: e.clientX, y: e.clientY });
		};
		el.addEventListener("contextmenu", handler, true);
		return () => el.removeEventListener("contextmenu", handler, true);
	}, [handleFocus, paneId]);

	// Withhold bare pointer MOVEMENT from a mouse-reporting app while a selection
	// is up. DECSET 1003 ("any event") reports every move, not just clicks — and
	// each report goes out through `triggerDataEvent(report, true)`, where the
	// `true` marks it user input, which makes xterm's SelectionService clear the
	// selection. So merely moving the mouse would wipe a selection the user was
	// on their way to copy.
	//
	// That walk is now the long one. The right button belongs to the program
	// (ADR-0031), so Copy is reached from the pane menu button in the title bar
	// — and the title bar renders INSIDE this container, so the whole journey is
	// covered by this one capture-phase listener.
	//
	// The cost is that a TUI loses hover feedback until the selection is dropped
	// (any click does that). Gated on `buttons === 0` so an in-progress drag is
	// never touched — that is how the selection gets extended.
	//
	// Stands down unless the app is actually reporting the mouse. In a pane with
	// no mouse tracking xterm sends nothing on movement, so there is no selection
	// at risk and the guard would be pure cost: `stopPropagation()` on the
	// container keeps the event from the `.xterm-screen` descendant, where
	// xterm's Linkifier listens for the hover that underlines URLs and file
	// links.
	useEffect(() => {
		const el = containerRef.current;
		if (!el) return;
		const onMouseMove = (e: MouseEvent) => {
			if (e.buttons !== 0) return;
			const managed = getTerminal(paneId);
			if (!managed || managed.term.modes.mouseTrackingMode === "none") return;
			if (managed.term.hasSelection()) e.stopPropagation();
		};
		el.addEventListener("mousemove", onMouseMove, true);
		return () => {
			el.removeEventListener("mousemove", onMouseMove, true);
		};
	}, [paneId]);

	const handleCopy = useCallback(() => {
		copyTerminalSelection(paneId);
	}, [paneId]);

	const handlePaste = useCallback(() => {
		void pasteIntoTerminal(paneId);
	}, [paneId]);

	const handleClear = useCallback(() => {
		void clearTerminal(paneId);
	}, [paneId]);

	const handleReset = useCallback(() => {
		void resetTerminal(paneId);
	}, [paneId]);

	const isDragSource = useDragPaneStore(
		(s) => s.isDragging && s.sourcePaneId === paneId,
	);

	const searchAddon = getTerminal(paneId)?.searchAddon ?? null;

	// Agents submenu — launches the selected agent into the current shell by
	// typing its command, mirroring CommandPalette's existing agent flow.
	// Only enabled when this terminal is running a plain shell; once an agent
	// is active we hide the submenu entries to prevent double-launching.
	const agents = useAgentsForPane(paneId);
	const enabledAgents = useMemo(
		() => agents.filter((a) => a.enabled),
		[agents],
	);
	const ptyIdForPane = getTerminal(paneId)?.ptyId ?? null;
	const isAgentMode = usePtyActivityStore((s) =>
		ptyIdForPane
			? s.activities[ptyIdForPane]?.detectionMode === "agent"
			: false,
	);

	const handleLaunchAgent = useCallback(
		(agent: { id: string }) => {
			typedLaunch(paneId, agent.id);
		},
		[paneId],
	);

	const agentSubmenu: ContextMenuItem[] = useMemo(
		() =>
			enabledAgents.map((agent) => {
				const BrandIcon = getAgentIconComponent(agent.id);
				return {
					label: agent.name,
					icon: BrandIcon ? (
						<BrandIcon size={14} />
					) : (
						<FallbackAgentIcon size={14} />
					),
					onClick: () => handleLaunchAgent(agent),
				};
			}),
		[enabledAgents, handleLaunchAgent],
	);

	const keyOverrides = useKeybindingOverrides();
	// Close Pane is off while the pane's backend is not connected (ADR-0097),
	// and so are Clear and Reset, which happen there (ADR-0099).
	const unreachable = usePaneUnreachable(paneId);
	const withReason = (label: string) =>
		unreachable ? `${label} (${unreachable})` : label;
	const contextMenuItems: ContextMenuItem[] = [
		{
			label: "Copy",
			// macOS copies with the native Cmd+C, which is not a Shortcut.
			shortcut: isMac ? "⌘C" : shortcutLabelFor("copy", keyOverrides),
			onClick: handleCopy,
		},
		{
			label: "Paste",
			shortcut: isMac ? "⌘V" : shortcutLabelFor("paste", keyOverrides),
			onClick: handlePaste,
		},
		{ separator: true },
		{
			label: "Find",
			shortcut: shortcutLabelFor("search-in-terminal", keyOverrides),
			onClick: () => toggleSearch(paneId),
		},
		{
			label: withReason("Clear Terminal"),
			disabled: unreachable !== null,
			onClick: handleClear,
		},
		{
			label: withReason("Reset Terminal"),
			disabled: unreachable !== null,
			onClick: handleReset,
		},
		{ separator: true },
		{
			label: "Agents",
			disabled: isAgentMode || enabledAgents.length === 0,
			submenu: agentSubmenu,
		},
		// The only entry point before an Action bar exists: with no action in
		// scope the bar does not render at all, so its `+` is not there either.
		// The `⋯` menu is present in every pane, which is what makes this
		// reachable. Offered only in an agent pane — a Prompt action has nothing
		// to talk to in a shell.
		// Agent handles belong to Agents (ADR-0054): offered in an agent pane only.
		{
			label: agentHandle ? "Rename Agent…" : "Name Agent…",
			disabled: !isAgentMode,
			onClick: () => setNaming(true),
		},
		// Only while there are any: the way out of a count a lost "subagent
		// finished" message left stuck (ADR-0022).
		...(offerForget
			? [{ label: FORGET_SUBAGENTS_LABEL, onClick: subagents.forget }]
			: []),
		{
			label: "Add Prompt Action…",
			disabled: !isAgentMode,
			onClick: () => {
				const r = containerRef.current?.getBoundingClientRect();
				setAddAnchor({
					x: (r?.right ?? window.innerWidth) - 12,
					y: (r?.bottom ?? window.innerHeight) - 12,
				});
			},
		},
		{ separator: true },
		// A Fleet tile has no split: the console is a grid, not a layout, and a
		// split would reshape a Tab the user cannot see.
		...(fleet
			? []
			: ([
					{
						label: "Split Right",
						shortcut: shortcutLabelFor("split-vertical", keyOverrides),
						onClick: onSplitVertical,
					},
					{
						label: "Split Down",
						shortcut: shortcutLabelFor("split-horizontal", keyOverrides),
						onClick: onSplitHorizontal,
					},
					{ separator: true },
				] satisfies ContextMenuItem[])),
		// Not in a **Peek**: closing there would end an Agent by accident.
		...(fleet?.noClose
			? []
			: [
					{
						label: withReason("Close Pane"),
						shortcut: shortcutLabelFor("close-pane", keyOverrides),
						disabled: unreachable !== null,
						onClick: onClose,
					},
				]),
	];
	// No separator left dangling at the end.
	while (
		contextMenuItems.length > 0 &&
		"separator" in contextMenuItems[contextMenuItems.length - 1]
	) {
		contextMenuItems.pop();
	}

	return (
		// biome-ignore lint/a11y/noStaticElementInteractions: terminal pane container with context menu and focus handling
		<div
			ref={containerRef}
			className="w-full h-full relative flex flex-col"
			data-pane-id={paneId}
			style={{
				padding: "0 0 0 8px",
				overflow: "hidden",
				boxShadow: "none",
				// Transparent so the workspace's ambient gradient (painted behind
				// the pane tree) shows through the terminal — the xterm canvas is
				// transparent too (see allowTransparency in terminalManager).
				background: "transparent",
				opacity: isDragSource ? 0.35 : isFocused ? 1 : 0.75,
				transition: "opacity 150ms ease",
			}}
			onFocus={handleFocus}
			// Capture phase, deliberately — see handleMouseDown's comment.
			onMouseDownCapture={handleMouseDown}
		>
			<TerminalTitleBar
				paneId={paneId}
				agentId={agentId}
				fleet={fleet}
				onSplitDown={onSplitHorizontal}
				onSplitRight={onSplitVertical}
				onClose={onClose}
				onOpenMenu={(anchor) =>
					setContextMenu((open) => (open ? null : anchor))
				}
			/>
			<WatchOfferBanner paneId={paneId} />
			{debugMeterEnabled && <DebugActivityMeter paneId={paneId} />}
			<TerminalLoader paneId={paneId} />
			<div
				ref={innerRef}
				className="w-full flex-1 min-h-0"
				style={{ overflow: "hidden" }}
			/>
			<ImageHandoffCue paneId={paneId} />
			<PasteTray paneId={paneId} />
			<ActionBar
				paneId={paneId}
				onRequestParams={setParamAction}
				onAddAction={setAddAnchor}
			/>
			{actionMenu && (
				<PaneContextMenu
					x={actionMenu.x}
					y={actionMenu.y}
					items={[
						{
							label: "Edit Action…",
							onClick: () =>
								setEditing({
									action: actionMenu.action,
									anchor: { x: actionMenu.x, y: actionMenu.y },
								}),
						},
						{
							label: actionMenu.action.showInBar
								? "Hide from Action Bar"
								: "Show in Action Bar",
							onClick: () =>
								void usePromptActionStore
									.getState()
									.updateAction(actionMenu.action.id, {
										showInBar: !actionMenu.action.showInBar,
									}),
						},
						{ separator: true },
						{
							label: "Delete Action…",
							onClick: () => setPendingDelete(actionMenu.action),
						},
					]}
					onClose={() => setActionMenu(null)}
				/>
			)}
			{naming && (
				<NameAgentDialog
					paneId={paneId}
					current={agentHandle}
					onClose={() => setNaming(false)}
				/>
			)}
			{pendingDelete && (
				<ConfirmDialog
					title="Delete this prompt action?"
					message={`“${pendingDelete.name}” will be removed from every agent pane and from the command palette. This cannot be undone.`}
					confirmLabel="Delete action"
					confirmVariant="danger"
					onConfirm={() => {
						void usePromptActionStore.getState().deleteAction(pendingDelete.id);
						setPendingDelete(null);
					}}
					onCancel={() => setPendingDelete(null)}
				/>
			)}
			{editing && (
				<PromptActionPopover
					anchor={editing.anchor}
					defaultAgentId={detectedAgentId}
					atOrchestrator={atOrchestrator}
					editing={editing.action}
					onClose={() => setEditing(null)}
				/>
			)}
			{paramAction && (
				<ParameterDialog
					// Keyed, so swapping actions while the dialog is open (a digit
					// shortcut still fires behind it) rebuilds the form instead of
					// leaving the previous action's values and focus in place.
					key={paramAction.id}
					action={paramAction}
					onCancel={() => setParamAction(null)}
					handoff={promptHandoff(paneId)}
					onSubmit={(values, stageOnly, handedOff) => {
						const result = firePromptAction(
							paneId,
							paramAction.body,
							paramAction.params,
							values,
							{ stageOnly, actionId: paramAction.id },
						);
						if (result.ok) {
							addHandedOffToTray(paneId, handedOff);
							setParamAction(null);
							return null;
						}
						// Stay open and say why. Closing on a refusal looks exactly
						// like a successful send, and the `empty` case is reachable
						// with every field legitimately left blank.
						return refusalMessage(result.reason);
					}}
				/>
			)}
			{addAnchor && (
				<PromptActionPopover
					anchor={addAnchor}
					defaultAgentId={detectedAgentId}
					atOrchestrator={atOrchestrator}
					onClose={() => setAddAnchor(null)}
				/>
			)}
			{searchOpen && searchAddon && (
				<SearchBar
					searchAddon={searchAddon}
					onClose={() => toggleSearch(paneId)}
				/>
			)}
			{contextMenu && (
				<PaneContextMenu
					x={contextMenu.x}
					y={contextMenu.y}
					items={contextMenuItems}
					onClose={() => setContextMenu(null)}
				/>
			)}
			<PaneDropIndicator paneId={paneId} />
			<FileDropHighlight paneId={paneId} />
		</div>
	);
}

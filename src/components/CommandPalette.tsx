import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
	shortcutLabelFor,
	useKeybindingOverrides,
} from "../hooks/useShortcutLabel";
import { useSplitPane } from "../hooks/useSplitPane";
import { useWorkWorkspaces } from "../hooks/useWorkWorkspaces";
import { isAgentPane } from "../lib/firePromptAction";
import { toggleFleetSpotlight, useTargetPaneId } from "../lib/fleetFocus";
import { fuzzyMatch } from "../lib/fuzzyMatch";
import { isDiverged } from "../lib/incomingCommits";
import { settingsWindow, userGuide } from "../lib/ipc";
import { type KeyAction, triggerAction } from "../lib/keybindings";
import { fileWindowTargetForPane } from "../lib/openFileWindow";
import { isOrchestratorPane } from "../lib/orchestrator";
import { firePaneAction } from "../lib/promptActionRegistry";
import { actionsForPane, buttonLabel, canFire } from "../lib/promptActions";
import { checkIncoming, pullWorkspace } from "../lib/pull";
import { getTerminal } from "../lib/terminalManager";
import { themeList } from "../lib/themes";
import { typedLaunch } from "../lib/typedLaunch";
import { usePaneUnreachable } from "../lib/workspaceReach";
import { addWorktreeTargetId } from "../lib/worktreeGrouping";
import { useExplorerStore } from "../stores/explorerStore";
import { useAgentsForWorkspace } from "../stores/hostAgentsStore";
import { useIncomingStore } from "../stores/incomingStore";
import { useProfileStore } from "../stores/profileStore";
import { requestSwitchProfile } from "../stores/profileSwitchConfirmStore";
import { usePromptActionStore } from "../stores/promptActionStore";
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import { useSettingsStore } from "../stores/settingsStore";
import { useWindowUiStore, viewCovered } from "../stores/windowUiStore";
import { useWorkspaceGitStore } from "../stores/workspaceGitStore";
import { useWorkspaceStore } from "../stores/workspaceStore";

interface PaletteItem {
	id: string;
	label: string;
	category: string;
	action: () => void;
	/** The Shortcut that does the same thing, spelled beside the label. */
	shortcut?: KeyAction;
	/** Listed but not selectable. Used where an entry exists but cannot run
	 *  right now, so the reason is visible rather than a silent no-op. */
	disabled?: boolean;
}

interface Props {
	open: boolean;
	onClose: () => void;
	onRequestNewWorkspace: () => void;
}

export function CommandPalette({
	open: isOpen,
	onClose,
	onRequestNewWorkspace,
}: Props) {
	const [query, setQuery] = useState("");
	const [selectedIndex, setSelectedIndex] = useState(0);
	const inputRef = useRef<HTMLInputElement>(null);
	const keyOverrides = useKeybindingOverrides();
	const listRef = useRef<HTMLDivElement>(null);

	const workspaces = useWorkWorkspaces();
	const beginWorkspaceSwitch = useWorkspaceStore((s) => s.beginWorkspaceSwitch);
	// In the Fleet Console, pane commands target the Focused tile (ADR-0040).
	const focusedPaneId = useTargetPaneId();
	const inFleet = useWindowUiStore(
		(s) => s.fleetConsoleOpen && !viewCovered(s),
	);
	const spotlightTileId = useWindowUiStore((s) => s.spotlightTileId);
	// Close Pane is off while the pane's backend is not connected (ADR-0097).
	const closeUnreachable = usePaneUnreachable(focusedPaneId);
	const profilesList = useProfileStore((s) => s.profiles);
	const activeProfileId = useProfileStore((s) => s.activeProfileId);
	const { setTheme, debugActivityMeter, toggleDebugActivityMeter } =
		useSettingsStore();
	// Launches into the Active workspace: its Host's Agents (ADR-0064).
	const agents = useAgentsForWorkspace(
		useWorkspaceStore((s) => s.activeWorkspaceId),
	);
	const worktreeFacts = useWorkspaceGitStore((s) => s.worktreeFacts);
	const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
	const addWorktreeTarget = useMemo(
		() => addWorktreeTargetId(workspaces, worktreeFacts, activeWorkspaceId),
		[workspaces, worktreeFacts, activeWorkspaceId],
	);
	const focusSweep = useSettingsStore((s) => s.focusSweep);
	const setFocusSweep = useSettingsStore((s) => s.setFocusSweep);
	const gitChangesTreeView = useSettingsStore((s) => s.gitChangesTreeView);
	const setGitChangesTreeView = useSettingsStore(
		(s) => s.setGitChangesTreeView,
	);
	const promptActionList = usePromptActionStore((s) => s.actions);
	// Null: no Upstream (or not a repository); undefined: not known yet.
	const activeUpstream = useIncomingStore((s) =>
		// Never for the Orchestrator folder, which is not in `workspaces`.
		activeWorkspaceId && workspaces.some((w) => w.id === activeWorkspaceId)
			? s.upstreamById[activeWorkspaceId]
			: undefined,
	);
	const { splitPane, closePane } = useSplitPane();

	const items = useMemo<PaletteItem[]>(() => {
		const result: PaletteItem[] = [];

		// Workspaces
		for (const s of workspaces) {
			result.push({
				id: `workspace-${s.id}`,
				label: s.name,
				category: "Workspaces",
				action: () => {
					// Picking a Workspace is a request to see it.
					useWindowUiStore.getState().showWorkspaceView();
					beginWorkspaceSwitch(s.id);
				},
			});
		}

		// Profiles — flat entries, active one omitted.
		for (const p of profilesList) {
			if (p.id === activeProfileId) continue;
			result.push({
				id: `profile-${p.id}`,
				label: `Switch to Profile: ${p.name}`,
				category: "Profiles",
				action: () => {
					requestSwitchProfile(p.id).catch(() => {});
				},
			});
		}
		result.push({
			id: "action-manage-profiles",
			label: "Manage Profiles…",
			category: "Profiles",
			action: () => {
				// Open the singleton Settings window deep-linked to Profiles.
				settingsWindow.open("profiles").catch(() => {});
			},
		});

		// Actions
		result.push({
			id: "action-new-workspace",
			label: "New Workspace",
			category: "Actions",
			shortcut: "new-workspace",
			action: () => onRequestNewWorkspace(),
		});

		// Offered only when the shortcut would do something — the palette is
		// where the "which Workspace can add a worktree" rule is discoverable.
		// Workspace-view actions are muted in the Fleet Console, so they are not
		// offered there either.
		if (addWorktreeTarget && !inFleet) {
			result.push({
				id: "action-add-worktree",
				label: "Add Worktree…",
				category: "Actions",
				shortcut: "add-worktree",
				action: () => triggerAction("add-worktree"),
			});
		}

		// Incoming commits (ADR-0066): offered when the branch has an Upstream.
		if (activeWorkspaceId && activeUpstream && !inFleet) {
			const id = activeWorkspaceId;
			const u = activeUpstream;
			result.push({
				id: "action-check-incoming",
				label: "Check for Incoming Commits",
				category: "Git",
				action: () => void checkIncoming(id),
			});
			result.push({
				id: "action-pull",
				label:
					u.incoming > 0
						? `Pull ${u.incoming} Incoming Commit${u.incoming === 1 ? "" : "s"} from ${u.name}`
						: `Pull from ${u.name}`,
				category: "Git",
				// Pull fetches first, so it is offered even at ↓0; a Diverged
				// branch can never fast-forward, so there it is listed but off.
				disabled: isDiverged(u),
				action: () => void pullWorkspace(id),
			});
		}

		result.push({
			id: "action-new-task",
			label: "New Task…",
			category: "Actions",
			shortcut: "new-task",
			action: () => triggerAction("new-task"),
		});

		result.push({
			id: "action-toggle-repeating-tasks",
			label: "Repeating Tasks",
			category: "Actions",
			shortcut: "toggle-repeating-tasks",
			action: () => triggerAction("toggle-repeating-tasks"),
		});

		result.push({
			id: "action-open-navigator",
			label: "Open Navigator",
			category: "Actions",
			shortcut: "open-navigator",
			action: () => triggerAction("open-navigator"),
		});

		result.push({
			id: "action-toggle-orchestrator-view",
			label: "Toggle Orchestrator",
			category: "Actions",
			shortcut: "toggle-orchestrator-view",
			action: () => triggerAction("toggle-orchestrator-view"),
		});
		result.push({
			id: "action-toggle-fleet-console",
			label: "Toggle Fleet Console",
			category: "Actions",
			shortcut: "toggle-fleet-console",
			action: () => triggerAction("toggle-fleet-console"),
		});
		result.push(
			{
				id: "action-next-agent",
				label: "Next Agent",
				category: "Actions",
				shortcut: "next-agent",
				action: () => triggerAction("next-agent"),
			},
			{
				id: "action-prev-agent",
				label: "Previous Agent",
				category: "Actions",
				shortcut: "prev-agent",
				action: () => triggerAction("prev-agent"),
			},
		);
		if (!inFleet) {
			result.push(
				{
					id: "action-next-workspace",
					label: "Next Opened Workspace",
					category: "Actions",
					shortcut: "next-workspace",
					action: () => triggerAction("next-workspace"),
				},
				{
					id: "action-prev-workspace",
					label: "Previous Opened Workspace",
					category: "Actions",
					shortcut: "prev-workspace",
					action: () => triggerAction("prev-workspace"),
				},
			);
		}

		const windowTarget =
			focusedPaneId && !inFleet
				? fileWindowTargetForPane(
						focusedPaneId,
						useWorkspaceStore.getState().getActiveLayout(),
						useExplorerStore.getState().filePanes,
					)
				: null;
		if (windowTarget) {
			result.push({
				id: "action-open-markdown-window",
				label: "Open in Separate Window",
				category: "Actions",
				shortcut: "open-markdown-window",
				action: () => triggerAction("open-markdown-window"),
			});
		}

		if (focusedPaneId && !inFleet) {
			result.push(
				{
					id: "action-split-right",
					label: "Split Right",
					category: "Actions",
					shortcut: "split-vertical",
					action: () => splitPane(focusedPaneId, "vertical"),
				},
				{
					id: "action-split-down",
					label: "Split Down",
					category: "Actions",
					shortcut: "split-horizontal",
					action: () => splitPane(focusedPaneId, "horizontal"),
				},
				{
					id: "action-next-pane",
					label: "Focus Next Pane",
					category: "Actions",
					shortcut: "next-pane",
					action: () => triggerAction("next-pane"),
				},
				{
					id: "action-prev-pane",
					label: "Focus Previous Pane",
					category: "Actions",
					shortcut: "prev-pane",
					action: () => triggerAction("prev-pane"),
				},
				{
					id: "action-close-pane",
					label: closeUnreachable
						? `Close Pane (${closeUnreachable})`
						: "Close Pane",
					category: "Actions",
					shortcut: "close-pane",
					disabled: closeUnreachable !== null,
					action: () => closePane(focusedPaneId),
				},
			);
		}

		if (focusedPaneId && inFleet) {
			result.push(
				{
					id: "action-next-pane",
					label: "Focus Next Agent",
					category: "Actions",
					shortcut: "next-pane",
					action: () => triggerAction("next-pane"),
				},
				{
					id: "action-prev-pane",
					label: "Focus Previous Agent",
					category: "Actions",
					shortcut: "prev-pane",
					action: () => triggerAction("prev-pane"),
				},
				{
					id: "action-close-pane",
					label: closeUnreachable
						? `Close Pane (${closeUnreachable})`
						: "Close Pane",
					category: "Actions",
					shortcut: "close-pane",
					disabled: closeUnreachable !== null,
					action: () => closePane(focusedPaneId),
				},
				{
					id: "action-fleet-spotlight",
					label:
						spotlightTileId === focusedPaneId
							? "Back to the Grid"
							: "Spotlight This Agent",
					category: "Actions",
					shortcut: "fleet-spotlight",
					action: () => toggleFleetSpotlight(),
				},
			);
		}

		result.push({
			id: "action-open-settings",
			label: "Open Settings",
			category: "Actions",
			shortcut: "open-settings",
			action: () => triggerAction("open-settings"),
		});

		result.push({
			id: "action-open-docs",
			label: "Open Abundio Documentation",
			category: "Actions",
			action: () => {
				userGuide.open().catch((e) => {
					console.error("[docs] could not open the documentation", e);
				});
			},
		});

		result.push({
			id: "action-toggle-focus-sweep",
			label: focusSweep ? "Turn Off Focus Sweep" : "Turn On Focus Sweep",
			category: "Actions",
			action: () => setFocusSweep(!focusSweep),
		});

		result.push({
			id: "action-toggle-git-changes-tree-view",
			label: gitChangesTreeView
				? "Git Changes: View as List"
				: "Git Changes: View as Tree",
			category: "Actions",
			action: () => setGitChangesTreeView(!gitChangesTreeView),
		});

		result.push({
			id: "action-toggle-markdown-preview",
			label: "Toggle Markdown Preview",
			category: "Actions",
			shortcut: "toggle-markdown-preview",
			action: () => triggerAction("toggle-markdown-preview"),
		});

		// Agents — not into a pane already running one (typedLaunch refuses it,
		// as the pane menu's disabled "Agents" entry does).
		if (focusedPaneId && !isAgentPane(getTerminal(focusedPaneId)?.ptyId)) {
			for (const agent of agents.filter((a) => a.enabled)) {
				result.push({
					id: `agent-${agent.id}`,
					label: `Launch ${agent.name}`,
					category: "Agents",
					action: () => {
						typedLaunch(focusedPaneId, agent.id);
					},
				});
			}
		}

		// Prompt actions — only for the focused pane, and only when that pane is
		// an agent-mode PTY. Firing one into a shell would type a paragraph at a
		// prompt and press Enter, which is arbitrary shell execution of prompt
		// text, not a wrong-pane annoyance. Scope-filtered the same way the
		// Action bar is, but ignoring Show in bar — the palette is how you reach
		// the ones you keep out of the bar.
		if (focusedPaneId && isAgentPane(getTerminal(focusedPaneId)?.ptyId)) {
			const agentId = (() => {
				const ptyId = getTerminal(focusedPaneId)?.ptyId;
				return ptyId
					? usePtyActivityStore.getState().detectedAgentIds[ptyId]
					: undefined;
			})();
			// Disabled while the agent is Waiting, matching the bar. firePromptAction
			// refuses either way, but without this the entry closes the palette and
			// does nothing — the guard would be invisible on this path.
			const ptyId = getTerminal(focusedPaneId)?.ptyId;
			const waiting = ptyId
				? !canFire(usePtyActivityStore.getState().activities[ptyId]?.state)
				: false;
			for (const action of actionsForPane(promptActionList, agentId, {
				barOnly: false,
				atOrchestrator: isOrchestratorPane(
					useWorkspaceStore.getState().workspaces,
					focusedPaneId,
				),
			})) {
				result.push({
					id: `prompt-action-${action.id}`,
					label: waiting
						? `${buttonLabel(action)} — agent is waiting for permission`
						: buttonLabel(action),
					category: "Prompt Actions",
					disabled: waiting,
					action: () => firePaneAction(focusedPaneId, action),
				});
			}
		}

		// Debug
		//
		// The Waiting guard on a Prompt action is the one rule a unit test cannot
		// prove: a green test shows the button reads a flag, not that the flag is
		// set when an Agent is really asking permission. Verifying it for real
		// otherwise means coaxing an Agent into a permission prompt every time
		// someone touches this code, which is the step people skip. This drives
		// the same reducer transition the real hook does.
		if (focusedPaneId) {
			result.push({
				id: "action-debug-simulate-waiting",
				label: "Debug: Simulate Agent Waiting",
				category: "Debug",
				action: () => {
					const ptyId = getTerminal(focusedPaneId)?.ptyId;
					if (!ptyId) return;
					usePtyActivityStore.getState().applyHookEvent(ptyId, "waiting");
				},
			});
			result.push({
				id: "action-debug-clear-waiting",
				label: "Debug: Clear Agent Waiting",
				category: "Debug",
				action: () => {
					const ptyId = getTerminal(focusedPaneId)?.ptyId;
					if (!ptyId) return;
					usePtyActivityStore.getState().clearWaiting(ptyId);
				},
			});
		}
		result.push({
			id: "action-toggle-debug-meter",
			label: `Debug Activity Meter: ${debugActivityMeter ? "On" : "Off"}`,
			category: "Debug",
			action: () => toggleDebugActivityMeter(),
		});

		// Themes
		for (const t of themeList()) {
			result.push({
				id: `theme-${t.name}`,
				label: t.displayName,
				category: "Themes",
				action: () => setTheme(t.name),
			});
		}

		return result;
	}, [
		activeUpstream,
		activeWorkspaceId,
		workspaces,
		focusedPaneId,
		closeUnreachable,
		inFleet,
		spotlightTileId,
		beginWorkspaceSwitch,
		onRequestNewWorkspace,
		splitPane,
		closePane,
		setTheme,
		debugActivityMeter,
		toggleDebugActivityMeter,
		agents,
		profilesList,
		activeProfileId,
		promptActionList,
		focusSweep,
		setFocusSweep,
		gitChangesTreeView,
		setGitChangesTreeView,
		addWorktreeTarget,
	]);

	const filtered = useMemo(() => {
		if (!query) return items;
		return items
			.map((item) => ({ item, score: fuzzyMatch(query, item.label) }))
			.filter(({ score }) => score > 0)
			.sort((a, b) => b.score - a.score)
			.map(({ item }) => item);
	}, [items, query]);

	useEffect(() => {
		if (isOpen) {
			setQuery("");
			setSelectedIndex(0);
			setTimeout(() => inputRef.current?.focus(), 50);
		}
	}, [isOpen]);

	// biome-ignore lint/correctness/useExhaustiveDependencies: reset selection when query changes
	useEffect(() => {
		setSelectedIndex(0);
	}, [query]);

	// Scroll selected item into view
	useEffect(() => {
		if (!listRef.current) return;
		const selected = listRef.current.children[selectedIndex] as
			| HTMLElement
			| undefined;
		selected?.scrollIntoView({ block: "nearest" });
	}, [selectedIndex]);

	const handleKeyDown = useCallback(
		(e: React.KeyboardEvent) => {
			if (e.key === "ArrowDown") {
				e.preventDefault();
				setSelectedIndex((i) => Math.min(i + 1, filtered.length - 1));
			} else if (e.key === "ArrowUp") {
				e.preventDefault();
				setSelectedIndex((i) => Math.max(i - 1, 0));
			} else if (e.key === "Enter" && filtered[selectedIndex]) {
				e.preventDefault();
				// A disabled entry keeps the palette open rather than closing on a
				// no-op, so the reason in its label stays on screen.
				if (filtered[selectedIndex].disabled) return;
				filtered[selectedIndex].action();
				onClose();
			} else if (e.key === "Escape") {
				onClose();
			}
		},
		[filtered, selectedIndex, onClose],
	);

	if (!isOpen) return null;

	// Group by category for display
	let lastCategory = "";

	return (
		// biome-ignore lint/a11y/noStaticElementInteractions: modal backdrop dismiss
		<div
			role="presentation"
			className="fixed inset-0 z-[200] flex items-start justify-center"
			style={{ paddingTop: 80, backgroundColor: "rgba(0,0,0,0.5)" }}
			onClick={onClose}
			onKeyDown={(e) => e.key === "Escape" && onClose()}
		>
			<div
				role="dialog"
				className="rounded-xl shadow-2xl overflow-hidden flex flex-col"
				style={{
					width: 520,
					maxHeight: 420,
					backgroundColor: "var(--bg-secondary)",
					border: "1px solid var(--border)",
				}}
				onClick={(e) => e.stopPropagation()}
				onKeyDown={handleKeyDown}
			>
				<div
					className="p-3"
					style={{ borderBottom: "1px solid var(--border)" }}
				>
					<input
						ref={inputRef}
						type="text"
						placeholder="Search commands, workspaces, agents..."
						value={query}
						onChange={(e) => setQuery(e.target.value)}
						className="w-full bg-transparent outline-none"
						style={{
							color: "var(--fg-primary)",
							fontSize: 15,
							padding: "6px 4px",
						}}
					/>
				</div>
				<div ref={listRef} className="flex-1 overflow-y-auto py-2">
					{filtered.length === 0 && (
						<div
							className="px-4 py-6 text-center"
							style={{ color: "var(--fg-secondary)", fontSize: 14 }}
						>
							No results
						</div>
					)}
					{filtered.map((item, i) => {
						const showCategory = item.category !== lastCategory;
						lastCategory = item.category;
						return (
							<div key={item.id}>
								{showCategory && (
									<div
										className="px-4 pt-3 pb-1 font-semibold"
										style={{
											fontSize: 11,
											color: "var(--fg-secondary)",
											letterSpacing: "0.05em",
											textTransform: "uppercase",
										}}
									>
										{item.category}
									</div>
								)}
								<button
									type="button"
									disabled={item.disabled}
									onClick={() => {
										if (item.disabled) return;
										item.action();
										onClose();
									}}
									onMouseEnter={() => setSelectedIndex(i)}
									className="w-full text-left flex items-center rounded-lg mx-1.5 transition-colors"
									style={{
										padding: "8px 12px",
										fontSize: 14,
										width: "calc(100% - 12px)",
										opacity: item.disabled ? 0.45 : 1,
										cursor: item.disabled ? "not-allowed" : "pointer",
										color:
											i === selectedIndex
												? "var(--bg-primary)"
												: "var(--fg-primary)",
										backgroundColor:
											i === selectedIndex ? "var(--accent)" : "transparent",
									}}
								>
									<span className="flex-1 min-w-0 truncate">{item.label}</span>
									{item.shortcut && (
										<ShortcutHint
											label={shortcutLabelFor(item.shortcut, keyOverrides)}
											selected={i === selectedIndex}
										/>
									)}
								</button>
							</div>
						);
					})}
				</div>
			</div>
		</div>
	);
}

/** The Shortcut beside a palette row. Nothing when Unbound. */
function ShortcutHint({
	label,
	selected,
}: {
	label: string;
	selected: boolean;
}) {
	if (!label) return null;
	return (
		<span
			className="flex-shrink-0"
			style={{
				fontFamily: "var(--font-mono)",
				fontSize: 11,
				marginLeft: 12,
				opacity: selected ? 0.85 : 0.55,
			}}
		>
			{label}
		</span>
	);
}

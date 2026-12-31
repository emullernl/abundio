import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import {
	pruneRetiredBuiltins,
	seedWatchedFromInstalled,
} from "../lib/agentSeeding";
import {
	BUILTIN_AGENTS,
	keepAgentsFromBeforeV19,
	mergeAgentsWithBuiltins,
} from "../lib/agents";
import {
	type Chord,
	hasOverride,
	type KeybindingOverrides,
	sanitizeOverrides,
} from "../lib/chords";
import { agentHooks, agentSkill, pr, updates } from "../lib/ipc";
import { SYSTEM_UI_FONT } from "../lib/nerdFonts";
import type { PreviewColorMode } from "../lib/previewColorMode";
import { nextPreviewColorMode } from "../lib/previewColorMode";
import {
	applyReduceTransparencyAttribute,
	effectiveReduceTransparency,
	isReduceTransparencyChoice,
	type ReduceTransparencyChoice,
	readRememberedSystemValue,
	rememberSystemValue,
} from "../lib/reduceTransparency";
import { RECENT_FOLDERS_MAX, withRecentFolder } from "../lib/remoteFolders";
import {
	DEFAULT_TASK_SORT,
	readTaskSort,
	type TaskSort,
} from "../lib/repeatingTasks";
import {
	DEFAULT_ISSUE_TEMPLATE,
	DEFAULT_TASK_TEMPLATE,
} from "../lib/taskPrompt";
import { withTerminalSettings } from "../lib/terminalSettingsBridge";
import { applyTheme, getTheme } from "../lib/themes";
import type { CodingAgent } from "../lib/types";
import { isNotConnectedError } from "./hostLinkStore";

/**
 * IDs of agents whose hooks should be provisioned — those with their per-agent
 * detection toggle on. Hook provisioning is gated by BOTH the global Status
 * Hooks setting and the agent's own toggle. Rust filters this to the agents it
 * actually supports, so custom/unsupported agents here are harmless.
 */
function provisionableAgentIds(agents: CodingAgent[]): string[] {
	return agents.filter((a) => a.enabled).map((a) => a.id);
}

/** Re-sync **Skill provisioning** with the skill setting and the Watched
 *  Agents. Rust also removes the skill when it is off, so this always runs,
 *  unlike the hook re-sync, which is skipped while hooks are off. */
function syncSkill(agents: CodingAgent[], enabled: boolean): Promise<void> {
	return agentSkill
		.provision(enabled, provisionableAgentIds(agents))
		.catch((err) => {
			console.error("[agentSkill] provision failed:", err);
		});
}

interface SettingsState {
	terminalFontFamily: string;
	uiFontFamily: string;
	fontSize: number;
	uiFontSize: number;
	theme: string;
	sidebarWidth: number;
	rightSidebarWidth: number;
	rightSidebarPrRatio: number;
	/** Height share of the **Commits** section, carved out of the tab
	 *  content's side of `rightSidebarPrRatio`. See `lib/rightSidebarLayout.ts`. */
	rightSidebarCommitsShare: number;
	/** Height share of the Left sidebar's **Agents list**. See `lib/leftSidebarLayout.ts`. */
	leftSidebarAgentsShare: number;
	/** Height share of **Review requested** inside the **Pull Requests**
	 *  section; My open PRs gets the rest. See `lib/prSplit.ts`. */
	rightSidebarPrReviewShare: number;
	debugActivityMeter: boolean;
	activityByteThreshold: number;
	terminalScrollback: number;
	shellPath: string | null;
	/** This computer's **Docker context** for Container workspaces (a Host
	 *  setting, ADR-0064); `null`: the **Automatic context**. */
	dockerContext: string | null;
	agents: CodingAgent[];
	lastOpenedDevEnvId: string | null;
	editorWordWrap: boolean;
	/** **Open markdown rendered**: a markdown file with no view of its own
	 *  opens rendered (ADR-0061). */
	markdownOpenRendered: boolean;
	markdownPreviewColorMode: PreviewColorMode;
	agentHooksEnabled: boolean;
	/** **Skill provisioning** (ADR-0054): install the Abundio skill for every
	 *  Watched Agent that reads skills. On by default. */
	agentSkillEnabled: boolean;
	gpuAccelerationEnabled: boolean;
	/** Refuse to hand the mouse to programs running in a terminal pane, so
	 *  click-drag selection and right-click keep working everywhere. The default
	 *  for every pane; the pane's mouse badge overrides it one pane at a time.
	 *  See ADR-0031. */
	blockMouseReporting: boolean;
	/** When an image is dropped onto a running agent, paste it via the clipboard
	 *  (so the agent recognises it) instead of inserting its file path. See the
	 *  "Smart image drop" term in GLOSSARY.md. */
	smartImageDrop: boolean;
	/** Show the **Paste tray**: thumbnails of the images handed to an Agent for
	 *  the prompt it has not sent yet (docs/plans/paste-tray.md). */
	pasteTray: boolean;
	/** Draw the **Attention count** on the app icon (the **App icon badge**). */
	appIconBadgeEnabled: boolean;
	/** **Session resume** (ADR-0050): relaunched Agents reopen their last
	 *  conversation instead of starting fresh. */
	resumeAgentSessions: boolean;
	/** Built-in Agents answered *Never* in a **Watch offer**: this computer's
	 *  Host settings (`declinedAgents`), mirrored into its database. */
	declinedWatchOffers: string[];
	/** *Never* for one Agent's **Watch offer**. */
	declineWatchOffer: (agentId: string) => void;
	/** **Recent folders** (ADR-0081): per machine (`local` or a Host id),
	 *  the parent folders of the last Workspaces New Workspace made there,
	 *  newest first. This computer's view state. */
	recentFolders: Record<string, string[]>;
	/** Note a Workspace made in `folder` on `machine`. */
	noteRecentFolder: (machine: string, folder: string) => void;
	/** **Workspace restore** (ADR-0052): a Profile reopens the Workspaces it
	 *  had Opened, and its Active one, whenever it opens in a Window. */
	reopenWorkspacesOnOpen: boolean;
	/** Whether the Action bar renders at the bottom of agent panes. Off hides
	 *  the strip everywhere without deleting anyone's Prompt actions — the
	 *  Command palette still reaches them. A preference, which is why it lives
	 *  here and the actions themselves do not (ADR-0039). */
	showActionBar: boolean;
	/** Whether the **Agents list** is grouped by Workspace (the default) or
	 *  one flat list in **Handle order**. Also sets the **Agent cycle**'s
	 *  order in the Workspace view. */
	agentsListGrouped: boolean;
	/** How the overview of **Repeating tasks** is sorted. */
	repeatingTasksSort: TaskSort;
	/** Whether the Git changes tab shows its Sections in **Tree view** (rows
	 *  nested under **Folder rows**) rather than **List view**. */
	gitChangesTreeView: boolean;
	/** Whether a Pane plays the **Focus sweep** when it becomes the Focused
	 *  pane. A look-and-feel preference, set in Settings ▸ Theme. */
	focusSweep: boolean;
	/** **Reduce transparency** (ADR-0087): System (follow the computer), On
	 *  or Off. Set in Settings ▸ Theme. */
	reduceTransparency: ReduceTransparencyChoice;
	/** What the computer asks for, for the System choice: `null` until it
	 *  has answered. Not persisted with the settings and never synced: each
	 *  Window asks Rust itself. */
	systemReduceTransparency: boolean | null;
	/** Whether the app checks for updates on launch + periodically. */
	autoCheckUpdatesEnabled: boolean;
	/** The user's *Get beta versions* choice. Null until they make one, which
	 *  counts as on only while a Beta is running: read it through
	 *  `betaUpdatesOn`. See ADR-0092. */
	betaUpdates: boolean | null;
	/** Update version the user chose to skip; suppresses its prompt until a
	 *  newer release ships. Null when nothing is skipped. */
	skippedUpdateVersion: string | null;
	/** Epoch ms until which "Later" suppresses the update prompt (all versions).
	 *  Null when not snoozed; a past value is treated as expired. See ADR-0014. */
	updateSnoozedUntil: number | null;
	/** Whether the app-global GitHub PR poller runs automatically. See ADR-0019. */
	prPollEnabled: boolean;
	/** Focused-cadence PR poll interval in minutes (1–30). */
	prPollIntervalMinutes: number;
	/** How often to fetch Opened workspaces' Upstreams for **Incoming
	 *  commits**, in minutes; 0 is Off (no timer, no focus fetch). A Window in
	 *  the background checks every 2 h instead. See ADR-0066. */
	incomingCheckMinutes: number;
	/** The **Task template**: wraps a free-text Task (`{{input}}`). */
	taskTemplate: string;
	/** The **Issue template**: wraps an Issue task (`{{number}}` etc.). */
	issueTemplate: string;
	/** The remembered **Task destination** for the current Workspace. Changes
	 *  only on an explicit pick, never when Restart agent is unavailable. */
	taskDestination: TaskDestinationPreference;
	/** The user's **Overrides** of Shortcut defaults, keyed `app:<action>` or
	 *  `editor:<monaco action id>`; null means Unbound. Only changes are
	 *  stored, so a default fixed in a later release still reaches everyone
	 *  who never touched that Shortcut. App-wide, not per Profile. */
	keybindingOverrides: KeybindingOverrides;

	setShellPath: (path: string | null) => void;
	setDockerContext: (name: string | null) => void;
	setTerminalFontFamily: (font: string) => void;
	setUiFontFamily: (font: string) => void;
	setFontSize: (size: number) => void;
	setUiFontSize: (size: number) => void;
	setTheme: (theme: string) => void;
	setSidebarWidth: (width: number) => void;
	setRightSidebarWidth: (width: number) => void;
	setRightSidebarPrRatio: (ratio: number) => void;
	setRightSidebarCommitsShare: (share: number) => void;
	setLeftSidebarAgentsShare: (share: number) => void;
	setRightSidebarPrReviewShare: (share: number) => void;
	toggleDebugActivityMeter: () => void;
	setActivityByteThreshold: (n: number) => void;
	setTerminalScrollback: (n: number) => void;
	addAgent: (
		name: string,
		command: string,
		args?: string[],
		taskArgs?: string[],
	) => void;
	removeAgent: (id: string) => void;
	/** Resolves once hook provisioning for the new state has settled, so callers
	 *  (e.g. Settings) can refresh the per-agent footprint afterwards. */
	toggleAgent: (id: string) => Promise<void>;
	/** Set every built-in Agent's Watched toggle from the commands found on
	 *  `$PATH`, leaving custom Agents alone, then re-sync hook provisioning.
	 *  The rule lives in `lib/agentSeeding.ts` and is shared by the first-run
	 *  seed and the Settings button, so the two cannot drift. See ADR-0037.
	 *
	 *  `"empty-scan"` means the scan found nothing and nothing was changed —
	 *  treated as a failed scan, never as a machine with no Agents. */
	matchAgentsToInstalled: (
		installed: Set<string>,
	) => Promise<"changed" | "already-matching" | "empty-scan">;
	/** Settle Agents converted from a **retired built-in** against a real
	 *  `$PATH` scan of `scanned` (see `pruneRetiredBuiltins`). Resolves `true`
	 *  when the list changed; an empty scan changes nothing. */
	pruneRetiredAgents: (
		installed: Set<string>,
		scanned: Set<string>,
	) => Promise<boolean>;
	updateAgent: (
		id: string,
		updates: Partial<
			Pick<CodingAgent, "name" | "command" | "args" | "taskArgs">
		>,
	) => void;
	setLastOpenedDevEnvId: (id: string) => void;
	toggleEditorWordWrap: () => void;
	/** **Open markdown rendered** (ADR-0061). */
	toggleMarkdownOpenRendered: () => void;
	toggleMarkdownPreviewColorMode: () => void;
	/** Resolves once (un)provisioning has settled — see `toggleAgent`. */
	setAgentHooksEnabled: (enabled: boolean) => Promise<void>;
	setAgentSkillEnabled: (enabled: boolean) => Promise<void>;
	setGpuAcceleration: (enabled: boolean) => void;
	setBlockMouseReporting: (enabled: boolean) => void;
	setSmartImageDrop: (enabled: boolean) => void;
	setPasteTray: (enabled: boolean) => void;
	setAppIconBadgeEnabled: (enabled: boolean) => void;
	setResumeAgentSessions: (enabled: boolean) => void;
	setReopenWorkspacesOnOpen: (enabled: boolean) => void;
	setFocusSweep: (enabled: boolean) => void;
	setReduceTransparency: (choice: ReduceTransparencyChoice) => void;
	setSystemReduceTransparency: (reduce: boolean) => void;
	setShowActionBar: (enabled: boolean) => void;
	setAgentsListGrouped: (grouped: boolean) => void;
	setRepeatingTasksSort: (sort: TaskSort) => void;
	setGitChangesTreeView: (enabled: boolean) => void;
	setAutoCheckUpdatesEnabled: (enabled: boolean) => void;
	/** Resolves once Rust follows the choice, so a check can come right after. */
	setBetaUpdates: (enabled: boolean) => Promise<void>;
	setSkippedUpdateVersion: (version: string | null) => void;
	setUpdateSnoozedUntil: (until: number | null) => void;
	setPrPollEnabled: (enabled: boolean) => void;
	setPrPollIntervalMinutes: (minutes: number) => void;
	setIncomingCheckMinutes: (minutes: number) => void;
	setTaskTemplate: (template: string) => void;
	setIssueTemplate: (template: string) => void;
	setTaskDestination: (destination: TaskDestinationPreference) => void;
	/** Rebind (a Chord) or unbind (null) one Shortcut. */
	setKeybindingOverride: (id: string, chord: Chord | null) => void;
	/** Apply several Overrides at once, and delete the ids in `remove` (back
	 *  to their defaults) — all in one write. A Reassign moves a Chord and
	 *  unbinds its old owner this way, so no Window ever sees both on one Chord. */
	setKeybindingOverrides: (
		changes: KeybindingOverrides,
		remove?: readonly string[],
	) => void;
	/** Back to the default: deletes the entry, never writes the default. */
	resetKeybinding: (id: string) => void;
	resetAllKeybindings: () => void;
}

/** The **Task destination** New task opens on; the last one explicitly
 *  picked. Defaults to New worktree. */
export type TaskDestinationPreference = "restart" | "newTab" | "worktree";

/** A stored Recent folders map, with anything malformed dropped. */
function sanitizeRecentFolders(value: unknown): Record<string, string[]> {
	if (!value || typeof value !== "object" || Array.isArray(value)) return {};
	const out: Record<string, string[]> = {};
	for (const [machine, list] of Object.entries(value)) {
		if (!Array.isArray(list)) continue;
		out[machine] = list
			.filter((p): p is string => typeof p === "string" && p.length > 0)
			.slice(0, RECENT_FOLDERS_MAX);
	}
	return out;
}

/**
 * Every key `persist` writes to localStorage — the single source of truth for
 * `partialize`.
 *
 * Exported because the cross-window broadcast derives its payload from this
 * list minus a small denylist (`NOT_BROADCAST` in `lib/settingsBroadcast.ts`).
 * One list means a newly-added global setting propagates to other Windows *by
 * default* instead of silently not propagating — the failure mode that lost
 * `shellPath`, `autoCheckUpdatesEnabled`, `editorWordWrap`, `debugActivityMeter`
 * and `markdownPreviewAutoOpen` (now `markdownOpenRendered`). See ADR-0008.
 */
export const PERSISTED_KEYS = [
	"terminalFontFamily",
	"uiFontFamily",
	"fontSize",
	"uiFontSize",
	"theme",
	"sidebarWidth",
	"rightSidebarWidth",
	"rightSidebarPrRatio",
	"rightSidebarCommitsShare",
	"leftSidebarAgentsShare",
	"rightSidebarPrReviewShare",
	"debugActivityMeter",
	"activityByteThreshold",
	"terminalScrollback",
	"shellPath",
	"dockerContext",
	"agents",
	"lastOpenedDevEnvId",
	"editorWordWrap",
	"markdownOpenRendered",
	"markdownPreviewColorMode",
	"agentHooksEnabled",
	"agentSkillEnabled",
	"gpuAccelerationEnabled",
	"blockMouseReporting",
	"smartImageDrop",
	"pasteTray",
	"appIconBadgeEnabled",
	"resumeAgentSessions",
	"declinedWatchOffers",
	"reopenWorkspacesOnOpen",
	"showActionBar",
	"agentsListGrouped",
	"repeatingTasksSort",
	"gitChangesTreeView",
	"focusSweep",
	"reduceTransparency",
	"autoCheckUpdatesEnabled",
	"betaUpdates",
	"skippedUpdateVersion",
	"updateSnoozedUntil",
	"prPollEnabled",
	"prPollIntervalMinutes",
	"incomingCheckMinutes",
	"taskTemplate",
	"issueTemplate",
	"taskDestination",
	"keybindingOverrides",
	"recentFolders",
] as const satisfies readonly (keyof SettingsState)[];

export type PersistedSettingKey = (typeof PERSISTED_KEYS)[number];
export type PersistedSettings = Pick<SettingsState, PersistedSettingKey>;

/** The version saved settings carry; 0, zustand's own default, for none. */
function savedVersion(saved: { version?: unknown } | null): number {
	return typeof saved?.version === "number" ? saved.version : 0;
}

/** persist's default storage, except that settings saved without a version get
 *  the v19 Agent rule here: persist skips `migrate` for them, and the full load
 *  would then differ from the synchronous read below. Only that rule, since
 *  older steps would overwrite choices such as hooks switched off. */
function settingsStorage() {
	const storage = createJSONStorage<PersistedSettings>(() => localStorage);
	if (!storage) return undefined;
	return {
		...storage,
		getItem: (name: string) => {
			const saved = storage.getItem(name);
			// localStorage is synchronous, so this is never a promise.
			if (!saved || saved instanceof Promise) return saved;
			if (typeof saved.version === "number") return saved;
			if (!Array.isArray(saved.state?.agents)) return saved;
			const agents = keepAgentsFromBeforeV19(saved.state.agents, 0);
			return { ...saved, state: { ...saved.state, agents } };
		},
	};
}

// Read persisted settings from localStorage synchronously so the store's
// initial state matches the user's chosen values from the very first render.
// Zustand `persist` rehydrates asynchronously (microtask), and any consumer
// that calls `useSettingsStore.getState()` during that window would otherwise
// read the hardcoded defaults — most visibly causing terminals to briefly
// rasterize against the default font before settling on the configured one.
const PERSISTED_DEFAULTS: {
	terminalFontFamily: string;
	uiFontFamily: string;
	fontSize: number;
	uiFontSize: number;
	theme: string;
	sidebarWidth: number;
	rightSidebarWidth: number;
	rightSidebarPrRatio: number;
	/** Height share of the **Commits** section, carved out of the tab
	 *  content's side of `rightSidebarPrRatio`. See `lib/rightSidebarLayout.ts`. */
	rightSidebarCommitsShare: number;
	/** Height share of the Left sidebar's **Agents list**. See `lib/leftSidebarLayout.ts`. */
	leftSidebarAgentsShare: number;
	/** Height share of **Review requested** inside the **Pull Requests**
	 *  section; My open PRs gets the rest. See `lib/prSplit.ts`. */
	rightSidebarPrReviewShare: number;
	debugActivityMeter: boolean;
	activityByteThreshold: number;
	terminalScrollback: number;
	shellPath: string | null;
	/** This computer's **Docker context** for Container workspaces (a Host
	 *  setting, ADR-0064); `null`: the **Automatic context**. */
	dockerContext: string | null;
	agents: CodingAgent[];
	lastOpenedDevEnvId: string | null;
	editorWordWrap: boolean;
	/** **Open markdown rendered**: a markdown file with no view of its own
	 *  opens rendered (ADR-0061). */
	markdownOpenRendered: boolean;
	markdownPreviewColorMode: PreviewColorMode;
	agentHooksEnabled: boolean;
	/** **Skill provisioning** (ADR-0054): install the Abundio skill for every
	 *  Watched Agent that reads skills. On by default. */
	agentSkillEnabled: boolean;
	gpuAccelerationEnabled: boolean;
	blockMouseReporting: boolean;
	smartImageDrop: boolean;
	pasteTray: boolean;
	appIconBadgeEnabled: boolean;
	resumeAgentSessions: boolean;
	declinedWatchOffers: string[];
	recentFolders: Record<string, string[]>;
	reopenWorkspacesOnOpen: boolean;
	showActionBar: boolean;
	agentsListGrouped: boolean;
	repeatingTasksSort: TaskSort;
	gitChangesTreeView: boolean;
	focusSweep: boolean;
	reduceTransparency: ReduceTransparencyChoice;
	autoCheckUpdatesEnabled: boolean;
	betaUpdates: boolean | null;
	skippedUpdateVersion: string | null;
	updateSnoozedUntil: number | null;
	prPollEnabled: boolean;
	prPollIntervalMinutes: number;
	incomingCheckMinutes: number;
	taskTemplate: string;
	issueTemplate: string;
	taskDestination: TaskDestinationPreference;
	keybindingOverrides: KeybindingOverrides;
} = (() => {
	const defaults = {
		terminalFontFamily: "'JetBrainsMonoNL Nerd Font Mono', monospace",
		uiFontFamily: SYSTEM_UI_FONT.name,
		fontSize: 14,
		uiFontSize: 14,
		theme: "default",
		sidebarWidth: 280,
		rightSidebarWidth: 360,
		rightSidebarPrRatio: 0.5,
		rightSidebarCommitsShare: 0.2,
		leftSidebarAgentsShare: 0.3,
		rightSidebarPrReviewShare: 0.5,
		debugActivityMeter: false,
		activityByteThreshold: 1024,
		terminalScrollback: 50000,
		shellPath: null as string | null,
		dockerContext: null as string | null,
		agents: BUILTIN_AGENTS as CodingAgent[],
		lastOpenedDevEnvId: null as string | null,
		editorWordWrap: true,
		markdownOpenRendered: true,
		markdownPreviewColorMode: "auto" as PreviewColorMode,
		agentHooksEnabled: true,
		agentSkillEnabled: true,
		gpuAccelerationEnabled: true,
		blockMouseReporting: false,
		smartImageDrop: true,
		pasteTray: true,
		appIconBadgeEnabled: true,
		resumeAgentSessions: true,
		declinedWatchOffers: [],
		recentFolders: {} as Record<string, string[]>,
		reopenWorkspacesOnOpen: true,
		showActionBar: true,
		agentsListGrouped: true,
		repeatingTasksSort: DEFAULT_TASK_SORT,
		gitChangesTreeView: true,
		focusSweep: true,
		reduceTransparency: "system" as ReduceTransparencyChoice,
		autoCheckUpdatesEnabled: true,
		betaUpdates: null as boolean | null,
		skippedUpdateVersion: null as string | null,
		updateSnoozedUntil: null as number | null,
		prPollEnabled: true,
		prPollIntervalMinutes: 5,
		incomingCheckMinutes: 30,
		taskTemplate: DEFAULT_TASK_TEMPLATE,
		issueTemplate: DEFAULT_ISSUE_TEMPLATE,
		taskDestination: "worktree" as TaskDestinationPreference,
		keybindingOverrides: {} as KeybindingOverrides,
	};
	try {
		const raw = localStorage.getItem("abundio-settings");
		if (!raw) return defaults;
		const parsed = JSON.parse(raw);
		const s = parsed?.state;
		if (!s) return defaults;
		// Accept either the new keys or the pre-ADR-0010 keys so the synchronous
		// read here matches what the persist middleware's migrate function will
		// produce a microtask later. Without this, the very first render uses
		// the default width/ratio even though the user has older values stored.
		const rawRightSidebarWidth =
			typeof s.rightSidebarWidth === "number"
				? s.rightSidebarWidth
				: typeof s.gitPanelWidth === "number"
					? s.gitPanelWidth
					: defaults.rightSidebarWidth;
		const rawRightSidebarPrRatio =
			typeof s.rightSidebarPrRatio === "number"
				? s.rightSidebarPrRatio
				: typeof s.gitPanelSplitRatio === "number"
					? s.gitPanelSplitRatio
					: defaults.rightSidebarPrRatio;
		return {
			terminalFontFamily:
				typeof s.terminalFontFamily === "string"
					? s.terminalFontFamily
					: defaults.terminalFontFamily,
			uiFontFamily:
				typeof s.uiFontFamily === "string"
					? s.uiFontFamily
					: defaults.uiFontFamily,
			fontSize: typeof s.fontSize === "number" ? s.fontSize : defaults.fontSize,
			uiFontSize:
				typeof s.uiFontSize === "number" ? s.uiFontSize : defaults.uiFontSize,
			theme: typeof s.theme === "string" ? s.theme : defaults.theme,
			sidebarWidth:
				typeof s.sidebarWidth === "number"
					? s.sidebarWidth
					: defaults.sidebarWidth,
			rightSidebarWidth: rawRightSidebarWidth,
			rightSidebarPrRatio: rawRightSidebarPrRatio,
			rightSidebarCommitsShare:
				typeof s.rightSidebarCommitsShare === "number"
					? s.rightSidebarCommitsShare
					: defaults.rightSidebarCommitsShare,
			leftSidebarAgentsShare:
				typeof s.leftSidebarAgentsShare === "number"
					? s.leftSidebarAgentsShare
					: defaults.leftSidebarAgentsShare,
			rightSidebarPrReviewShare:
				// Strictly between 0 and 1: drags never save an end value, and
				// an end would give one list no height until it is measured.
				typeof s.rightSidebarPrReviewShare === "number" &&
				s.rightSidebarPrReviewShare > 0 &&
				s.rightSidebarPrReviewShare < 1
					? s.rightSidebarPrReviewShare
					: defaults.rightSidebarPrReviewShare,
			debugActivityMeter:
				typeof s.debugActivityMeter === "boolean"
					? s.debugActivityMeter
					: defaults.debugActivityMeter,
			activityByteThreshold:
				typeof s.activityByteThreshold === "number"
					? // Migrate the previous default (512) up to the new default (1024).
						// Custom values are preserved.
						s.activityByteThreshold === 512
						? 1024
						: s.activityByteThreshold
					: defaults.activityByteThreshold,
			terminalScrollback:
				typeof s.terminalScrollback === "number"
					? s.terminalScrollback
					: defaults.terminalScrollback,
			shellPath:
				typeof s.shellPath === "string" || s.shellPath === null
					? s.shellPath
					: defaults.shellPath,
			dockerContext:
				typeof s.dockerContext === "string" || s.dockerContext === null
					? s.dockerContext
					: defaults.dockerContext,
			agents: Array.isArray(s.agents)
				? mergeAgentsWithBuiltins(
						keepAgentsFromBeforeV19(s.agents, savedVersion(parsed)),
					)
				: defaults.agents,
			lastOpenedDevEnvId:
				typeof s.lastOpenedDevEnvId === "string"
					? s.lastOpenedDevEnvId
					: defaults.lastOpenedDevEnvId,
			editorWordWrap:
				typeof s.editorWordWrap === "boolean"
					? s.editorWordWrap
					: defaults.editorWordWrap,
			// v18 renamed markdownPreviewAutoOpen (ADR-0061); accept the old key
			// too, as the migrate function below does.
			markdownOpenRendered:
				typeof s.markdownOpenRendered === "boolean"
					? s.markdownOpenRendered
					: typeof s.markdownPreviewAutoOpen === "boolean"
						? s.markdownPreviewAutoOpen
						: defaults.markdownOpenRendered,
			markdownPreviewColorMode:
				s.markdownPreviewColorMode === "light" ||
				s.markdownPreviewColorMode === "auto"
					? s.markdownPreviewColorMode
					: defaults.markdownPreviewColorMode,
			agentHooksEnabled:
				typeof s.agentHooksEnabled === "boolean"
					? s.agentHooksEnabled
					: defaults.agentHooksEnabled,
			agentSkillEnabled:
				typeof s.agentSkillEnabled === "boolean"
					? s.agentSkillEnabled
					: defaults.agentSkillEnabled,
			gpuAccelerationEnabled:
				typeof s.gpuAccelerationEnabled === "boolean"
					? s.gpuAccelerationEnabled
					: defaults.gpuAccelerationEnabled,
			blockMouseReporting:
				typeof s.blockMouseReporting === "boolean"
					? s.blockMouseReporting
					: defaults.blockMouseReporting,
			smartImageDrop:
				typeof s.smartImageDrop === "boolean"
					? s.smartImageDrop
					: defaults.smartImageDrop,
			pasteTray:
				typeof s.pasteTray === "boolean" ? s.pasteTray : defaults.pasteTray,
			appIconBadgeEnabled:
				typeof s.appIconBadgeEnabled === "boolean"
					? s.appIconBadgeEnabled
					: defaults.appIconBadgeEnabled,
			resumeAgentSessions:
				typeof s.resumeAgentSessions === "boolean"
					? s.resumeAgentSessions
					: defaults.resumeAgentSessions,
			declinedWatchOffers: Array.isArray(s.declinedWatchOffers)
				? s.declinedWatchOffers.filter(
						(id: unknown): id is string => typeof id === "string",
					)
				: defaults.declinedWatchOffers,
			recentFolders: sanitizeRecentFolders(s.recentFolders),
			reopenWorkspacesOnOpen:
				typeof s.reopenWorkspacesOnOpen === "boolean"
					? s.reopenWorkspacesOnOpen
					: defaults.reopenWorkspacesOnOpen,
			showActionBar:
				typeof s.showActionBar === "boolean"
					? s.showActionBar
					: defaults.showActionBar,
			agentsListGrouped:
				typeof s.agentsListGrouped === "boolean"
					? s.agentsListGrouped
					: defaults.agentsListGrouped,
			repeatingTasksSort: readTaskSort(s.repeatingTasksSort),
			gitChangesTreeView:
				typeof s.gitChangesTreeView === "boolean"
					? s.gitChangesTreeView
					: defaults.gitChangesTreeView,
			focusSweep:
				typeof s.focusSweep === "boolean" ? s.focusSweep : defaults.focusSweep,
			reduceTransparency: isReduceTransparencyChoice(s.reduceTransparency)
				? s.reduceTransparency
				: defaults.reduceTransparency,
			autoCheckUpdatesEnabled:
				typeof s.autoCheckUpdatesEnabled === "boolean"
					? s.autoCheckUpdatesEnabled
					: defaults.autoCheckUpdatesEnabled,
			betaUpdates:
				typeof s.betaUpdates === "boolean"
					? s.betaUpdates
					: defaults.betaUpdates,
			skippedUpdateVersion:
				typeof s.skippedUpdateVersion === "string"
					? s.skippedUpdateVersion
					: defaults.skippedUpdateVersion,
			updateSnoozedUntil:
				typeof s.updateSnoozedUntil === "number"
					? s.updateSnoozedUntil
					: defaults.updateSnoozedUntil,
			prPollEnabled:
				typeof s.prPollEnabled === "boolean"
					? s.prPollEnabled
					: defaults.prPollEnabled,
			prPollIntervalMinutes:
				typeof s.prPollIntervalMinutes === "number"
					? s.prPollIntervalMinutes
					: defaults.prPollIntervalMinutes,
			incomingCheckMinutes:
				typeof s.incomingCheckMinutes === "number" &&
				s.incomingCheckMinutes >= 0
					? s.incomingCheckMinutes
					: defaults.incomingCheckMinutes,
			taskTemplate:
				typeof s.taskTemplate === "string"
					? s.taskTemplate
					: defaults.taskTemplate,
			issueTemplate:
				typeof s.issueTemplate === "string"
					? s.issueTemplate
					: defaults.issueTemplate,
			taskDestination:
				s.taskDestination === "restart" ||
				s.taskDestination === "newTab" ||
				s.taskDestination === "worktree"
					? s.taskDestination
					: defaults.taskDestination,
			keybindingOverrides: sanitizeOverrides(s.keybindingOverrides),
		};
	} catch {
		return defaults;
	}
})();

/**
 * Push rehydrated settings out to everything that lives outside the store:
 * xterm instances, the mouse-reporting master switch, and the Rust side.
 *
 * Called on first hydration AND on every cross-Window sync (ADR-0008), so each
 * push must be safe to repeat and must send the value in BOTH directions — a
 * one-directional push would leave the other Window stuck on the old answer.
 */
function applyRehydratedSettings(state: SettingsState | undefined): void {
	if (state?.activityByteThreshold != null) {
		withTerminalSettings((t) =>
			t.setActivityByteThreshold(state.activityByteThreshold),
		);
	}
	if (state?.terminalScrollback != null) {
		withTerminalSettings((t) =>
			t.setAllTerminalsScrollback(state.terminalScrollback),
		);
	}
	// Fix race: terminals created before rehydration have default font/theme.
	if (state?.terminalFontFamily) {
		withTerminalSettings((t) =>
			t.setAllTerminalsFontFamily(state.terminalFontFamily),
		);
	}
	if (state?.fontSize) {
		withTerminalSettings((t) => t.setAllTerminalsFontSize(state.fontSize));
	}
	if (state?.theme) {
		// applyTheme writes CSS variables to :root — without this,
		// rehydrate (e.g. cross-window theme sync after the user
		// picks a new theme in the Settings window) would update
		// the in-memory `theme` value but leave UI colours frozen.
		applyTheme(getTheme(state.theme));
		withTerminalSettings((t) =>
			t.setAllTerminalsTheme(getTheme(state.theme).terminal),
		);
	}
	if (state?.uiFontFamily) {
		document.documentElement.style.setProperty("--font-ui", state.uiFontFamily);
	}
	if (state?.terminalFontFamily) {
		document.documentElement.style.setProperty(
			"--font-mono",
			state.terminalFontFamily,
		);
	}
	if (state?.uiFontSize) {
		document.documentElement.style.setProperty(
			"--ui-font-size",
			`${state.uiFontSize}px`,
		);
	}
	// **Skill provisioning** at startup, on or off: Rust rewrites the skill so
	// an upgraded app installs its new text, or removes it when switched off.
	// Once per process, like hooks.
	if (state) {
		agentSkill
			.provisionStartup(
				state.agentSkillEnabled ?? PERSISTED_DEFAULTS.agentSkillEnabled,
				provisionableAgentIds(state.agents),
			)
			.catch((err) => {
				// A remote Window whose Host is offline runs it on reload.
				if (!isNotConnectedError(err))
					console.error("[agentSkill] startup provision failed:", err);
			});
	}
	// Re-sync agent hook provisioning with the persisted setting on
	// startup. Uses the once-per-process startup command so that, with
	// multiple Windows open, only the first rehydrate actually rewrites
	// the global agent configs. See ADR-0003 (Revisited).
	if (state?.agentHooksEnabled) {
		agentHooks
			.provisionStartup(true, provisionableAgentIds(state.agents))
			.catch((err) => {
				// A remote Window whose Host is offline runs it on reload.
				if (!isNotConnectedError(err))
					console.error("[agentHooks] startup provision failed:", err);
			});
	}
	// Always pushed, not only when false. This same handler runs on
	// cross-Window sync (ADR-0008), where GPU may need turning back ON —
	// a one-directional push would leave the other Window on the DOM
	// renderer after the user re-enabled acceleration here.
	// setWebglEnabled no-ops when the value is unchanged.
	withTerminalSettings((t) =>
		t.setWebglEnabled(state?.gpuAccelerationEnabled ?? true),
	);
	// Always pushed, not only when false. This same handler runs on
	// cross-Window sync (ADR-0008), where the flag may need turning back
	// ON — a one-directional push would leave the other Window blocking
	// after the user un-blocked here. setMouseReportingBlocked no-ops
	// when the value is unchanged, so the extra call costs nothing.
	withTerminalSettings((t) =>
		t.setMouseReportingBlocked(
			state?.blockMouseReporting ?? PERSISTED_DEFAULTS.blockMouseReporting,
		),
	);
	// The update channel, before the auto-check flag below lets a background
	// check run (ADR-0092).
	// Rust keeps the choice; this Window's copy may be stale, so take Rust's,
	// unless the user flipped the switch while we asked.
	const sentBeta = state?.betaUpdates ?? null;
	updates
		.setBeta(sentBeta)
		.then((followed) => {
			if (typeof followed !== "boolean" || followed === sentBeta) return;
			if (useSettingsStore.getState().betaUpdates !== sentBeta) return;
			useSettingsStore.setState({ betaUpdates: followed });
		})
		.catch(() => {});
	// Sync the Rust-side auto-check flag with the persisted setting on
	// startup. Rust defaults this OFF and waits for this explicit push
	// (see updater.rs), so always send the value — not only when
	// disabled — otherwise auto-check would never turn on.
	updates.setAutoCheck(state?.autoCheckUpdatesEnabled ?? true).catch(() => {});
	// Push the persisted PR-poller config to Rust on startup +
	// cross-window sync. The poller defaults to enabled/5min, but a
	// custom interval or "Off" must be applied. See ADR-0019.
	pr.setConfig(
		state?.prPollEnabled ?? true,
		state?.prPollIntervalMinutes ?? 5,
	).catch(() => {});
}

export const useSettingsStore = create<SettingsState>()(
	persist(
		(set, get) => ({
			terminalFontFamily: PERSISTED_DEFAULTS.terminalFontFamily,
			uiFontFamily: PERSISTED_DEFAULTS.uiFontFamily,
			fontSize: PERSISTED_DEFAULTS.fontSize,
			uiFontSize: PERSISTED_DEFAULTS.uiFontSize,
			theme: PERSISTED_DEFAULTS.theme,
			sidebarWidth: PERSISTED_DEFAULTS.sidebarWidth,
			rightSidebarWidth: PERSISTED_DEFAULTS.rightSidebarWidth,
			rightSidebarPrRatio: PERSISTED_DEFAULTS.rightSidebarPrRatio,
			rightSidebarCommitsShare: PERSISTED_DEFAULTS.rightSidebarCommitsShare,
			leftSidebarAgentsShare: PERSISTED_DEFAULTS.leftSidebarAgentsShare,
			rightSidebarPrReviewShare: PERSISTED_DEFAULTS.rightSidebarPrReviewShare,
			debugActivityMeter: PERSISTED_DEFAULTS.debugActivityMeter,
			activityByteThreshold: PERSISTED_DEFAULTS.activityByteThreshold,
			terminalScrollback: PERSISTED_DEFAULTS.terminalScrollback,
			shellPath: PERSISTED_DEFAULTS.shellPath,
			dockerContext: PERSISTED_DEFAULTS.dockerContext,
			agents: PERSISTED_DEFAULTS.agents,
			lastOpenedDevEnvId: PERSISTED_DEFAULTS.lastOpenedDevEnvId,
			editorWordWrap: PERSISTED_DEFAULTS.editorWordWrap,
			markdownOpenRendered: PERSISTED_DEFAULTS.markdownOpenRendered,
			markdownPreviewColorMode: PERSISTED_DEFAULTS.markdownPreviewColorMode,
			agentHooksEnabled: PERSISTED_DEFAULTS.agentHooksEnabled,
			agentSkillEnabled: PERSISTED_DEFAULTS.agentSkillEnabled,
			gpuAccelerationEnabled: PERSISTED_DEFAULTS.gpuAccelerationEnabled,
			blockMouseReporting: PERSISTED_DEFAULTS.blockMouseReporting,
			smartImageDrop: PERSISTED_DEFAULTS.smartImageDrop,
			pasteTray: PERSISTED_DEFAULTS.pasteTray,
			appIconBadgeEnabled: PERSISTED_DEFAULTS.appIconBadgeEnabled,
			resumeAgentSessions: PERSISTED_DEFAULTS.resumeAgentSessions,
			declinedWatchOffers: PERSISTED_DEFAULTS.declinedWatchOffers,
			recentFolders: PERSISTED_DEFAULTS.recentFolders,
			reopenWorkspacesOnOpen: PERSISTED_DEFAULTS.reopenWorkspacesOnOpen,
			showActionBar: PERSISTED_DEFAULTS.showActionBar,
			agentsListGrouped: PERSISTED_DEFAULTS.agentsListGrouped,
			repeatingTasksSort: PERSISTED_DEFAULTS.repeatingTasksSort,
			gitChangesTreeView: PERSISTED_DEFAULTS.gitChangesTreeView,
			focusSweep: PERSISTED_DEFAULTS.focusSweep,
			reduceTransparency: PERSISTED_DEFAULTS.reduceTransparency,
			systemReduceTransparency: readRememberedSystemValue(),
			autoCheckUpdatesEnabled: PERSISTED_DEFAULTS.autoCheckUpdatesEnabled,
			betaUpdates: PERSISTED_DEFAULTS.betaUpdates,
			skippedUpdateVersion: PERSISTED_DEFAULTS.skippedUpdateVersion,
			updateSnoozedUntil: PERSISTED_DEFAULTS.updateSnoozedUntil,
			prPollEnabled: PERSISTED_DEFAULTS.prPollEnabled,
			prPollIntervalMinutes: PERSISTED_DEFAULTS.prPollIntervalMinutes,
			incomingCheckMinutes: PERSISTED_DEFAULTS.incomingCheckMinutes,
			taskTemplate: PERSISTED_DEFAULTS.taskTemplate,
			issueTemplate: PERSISTED_DEFAULTS.issueTemplate,
			taskDestination: PERSISTED_DEFAULTS.taskDestination,
			keybindingOverrides: PERSISTED_DEFAULTS.keybindingOverrides,

			setShellPath: (shellPath) => set({ shellPath }),
			setDockerContext: (dockerContext) => set({ dockerContext }),
			setTerminalFontFamily: (terminalFontFamily) => {
				document.documentElement.style.setProperty(
					"--font-mono",
					terminalFontFamily,
				);
				withTerminalSettings((t) =>
					t.setAllTerminalsFontFamily(terminalFontFamily),
				);
				set({ terminalFontFamily });
			},
			setUiFontFamily: (uiFontFamily) => {
				document.documentElement.style.setProperty("--font-ui", uiFontFamily);
				set({ uiFontFamily });
			},
			setFontSize: (fontSize) => set({ fontSize }),
			setUiFontSize: (uiFontSize) => {
				document.documentElement.style.setProperty(
					"--ui-font-size",
					`${uiFontSize}px`,
				);
				set({ uiFontSize });
			},
			setTheme: (themeName) => {
				const fullTheme = getTheme(themeName);
				applyTheme(fullTheme);
				withTerminalSettings((t) => t.setAllTerminalsTheme(fullTheme.terminal));
				set({ theme: themeName });
			},
			setSidebarWidth: (sidebarWidth) => set({ sidebarWidth }),
			setRightSidebarWidth: (rightSidebarWidth) => set({ rightSidebarWidth }),
			setRightSidebarPrRatio: (rightSidebarPrRatio) =>
				set({ rightSidebarPrRatio }),
			setRightSidebarCommitsShare: (rightSidebarCommitsShare) =>
				set({ rightSidebarCommitsShare }),
			setLeftSidebarAgentsShare: (leftSidebarAgentsShare) =>
				set({ leftSidebarAgentsShare }),
			setRightSidebarPrReviewShare: (rightSidebarPrReviewShare) =>
				set({ rightSidebarPrReviewShare }),
			toggleDebugActivityMeter: () =>
				set((state) => ({ debugActivityMeter: !state.debugActivityMeter })),
			setActivityByteThreshold: (n) => {
				withTerminalSettings((t) => t.setActivityByteThreshold(n));
				set({ activityByteThreshold: n });
			},
			setTerminalScrollback: (n) => {
				withTerminalSettings((t) => t.setAllTerminalsScrollback(n));
				set({ terminalScrollback: n });
			},
			addAgent: (name, command, args, taskArgs) => {
				const id = `custom-${crypto.randomUUID()}`;
				set((s) => ({
					agents: [
						...s.agents,
						{
							id,
							name,
							command,
							args,
							taskArgs,
							builtin: false,
							enabled: true,
						},
					],
				}));
			},
			removeAgent: (id) => {
				set((s) => ({
					agents: s.agents.filter((a) => a.id !== id || a.builtin),
				}));
			},
			toggleAgent: (id) => {
				set((s) => ({
					agents: s.agents.map((a) =>
						a.id === id ? { ...a, enabled: !a.enabled } : a,
					),
				}));
				// Sync hook provisioning to the new per-agent state — install the
				// toggled agent's hooks when turning it on, remove them when turning
				// it off. Only when the global Status Hooks setting is on; when it's
				// off there are no hooks to add or remove. provision() re-syncs every
				// supported agent to match its toggle, so the disabled one is stripped.
				// Returns the provision promise so callers can refresh the footprint.
				const state = get();
				const skill = syncSkill(state.agents, state.agentSkillEnabled);
				if (!state.agentHooksEnabled) return skill;
				const hooks = agentHooks
					.provision(true, provisionableAgentIds(state.agents))
					.catch((err) => {
						console.error("[agentHooks] provision failed:", err);
					});
				return Promise.all([hooks, skill]).then(() => {});
			},
			matchAgentsToInstalled: async (installed) => {
				if (installed.size === 0) return "empty-scan";
				// The toggles now describe the machine again, so every Watch
				// offer answered *Never* may be asked again.
				if (get().declinedWatchOffers.length > 0)
					set({ declinedWatchOffers: [] });
				const before = get().agents;
				const after = seedWatchedFromInstalled(before, installed);
				// Identity, not deep equality: seedWatchedFromInstalled returns the
				// input when nothing moved, so this skips a redundant store write,
				// a re-provision and the cross-Window broadcast that rides on it.
				if (after === before) return "already-matching";
				set({ agents: after });
				// Same re-sync toggleAgent does. It matters at first run too:
				// `provisionStartup` has already run for all eight built-ins by the
				// time the scan lands, so an Agent seeded off that happens to have
				// a stale config dir must lose its entries here.
				if (get().agentHooksEnabled) {
					await agentHooks
						.provision(true, provisionableAgentIds(after))
						.catch((err) => {
							console.error("[agentHooks] provision failed:", err);
						});
				}
				await syncSkill(after, get().agentSkillEnabled);
				return "changed";
			},
			pruneRetiredAgents: async (installed, scanned) => {
				const before = get().agents;
				const after = pruneRetiredBuiltins(before, installed, scanned);
				// Identity check, as in matchAgentsToInstalled: no write, no
				// re-provision and no cross-Window broadcast when nothing moved.
				if (after === before) return false;
				set({ agents: after });
				if (get().agentHooksEnabled) {
					await agentHooks
						.provision(true, provisionableAgentIds(after))
						.catch((err) => {
							console.error("[agentHooks] provision failed:", err);
						});
				}
				await syncSkill(after, get().agentSkillEnabled);
				return true;
			},
			updateAgent: (id, updates) => {
				set((s) => ({
					agents: s.agents.map((a) => {
						if (a.id !== id) return a;
						// An edit by hand settles a converted retired built-in: the
						// user now owns it, so `pruneRetiredBuiltins` must leave it be.
						const { retiredBuiltin: _marker, ...rest } = a;
						return { ...rest, ...updates };
					}),
				}));
			},
			setLastOpenedDevEnvId: (id) => set({ lastOpenedDevEnvId: id }),
			toggleEditorWordWrap: () =>
				set((s) => ({ editorWordWrap: !s.editorWordWrap })),
			toggleMarkdownOpenRendered: () =>
				set((s) => ({
					markdownOpenRendered: !s.markdownOpenRendered,
				})),
			toggleMarkdownPreviewColorMode: () =>
				set((s) => ({
					markdownPreviewColorMode: nextPreviewColorMode(
						s.markdownPreviewColorMode,
					),
				})),
			setAgentSkillEnabled: (agentSkillEnabled) => {
				set({ agentSkillEnabled });
				return syncSkill(get().agents, agentSkillEnabled);
			},
			setAgentHooksEnabled: (agentHooksEnabled) => {
				// Provision/unprovision agent hook configs to match the setting.
				// The Rust side accumulates per-agent errors into a single message
				// (e.g. unparseable ~/.claude/settings.json, missing curl, read-only
				// hook file). Surface them to the devtools so a user reporting "the
				// status dot doesn't work for Claude" has a breadcrumb to follow.
				// Returns the provision promise so callers can refresh the footprint.
				set({ agentHooksEnabled });
				return agentHooks
					.provision(agentHooksEnabled, provisionableAgentIds(get().agents))
					.catch((err) => {
						console.error("[agentHooks] provision failed:", err);
					});
			},
			setGpuAcceleration: (gpuAccelerationEnabled) => {
				withTerminalSettings((t) => t.setWebglEnabled(gpuAccelerationEnabled));
				set({ gpuAccelerationEnabled });
			},
			setBlockMouseReporting: (blockMouseReporting) => {
				withTerminalSettings((t) =>
					t.setMouseReportingBlocked(blockMouseReporting),
				);
				set({ blockMouseReporting });
			},
			setSmartImageDrop: (smartImageDrop) => set({ smartImageDrop }),
			setPasteTray: (pasteTray) => set({ pasteTray }),
			setAppIconBadgeEnabled: (appIconBadgeEnabled) =>
				set({ appIconBadgeEnabled }),
			setResumeAgentSessions: (resumeAgentSessions) =>
				set({ resumeAgentSessions }),
			declineWatchOffer: (agentId) =>
				set((s) =>
					s.declinedWatchOffers.includes(agentId)
						? s
						: { declinedWatchOffers: [...s.declinedWatchOffers, agentId] },
				),
			noteRecentFolder: (machine, folder) =>
				set((s) => ({
					recentFolders: withRecentFolder(s.recentFolders, machine, folder),
				})),
			setReopenWorkspacesOnOpen: (reopenWorkspacesOnOpen) =>
				set({ reopenWorkspacesOnOpen }),
			setShowActionBar: (showActionBar) => set({ showActionBar }),
			setAgentsListGrouped: (agentsListGrouped) => set({ agentsListGrouped }),
			setRepeatingTasksSort: (repeatingTasksSort) =>
				set({ repeatingTasksSort }),
			setGitChangesTreeView: (gitChangesTreeView) =>
				set({ gitChangesTreeView }),
			setFocusSweep: (focusSweep) => set({ focusSweep }),
			setReduceTransparency: (reduceTransparency) =>
				set({ reduceTransparency }),
			setSystemReduceTransparency: (systemReduceTransparency) => {
				rememberSystemValue(systemReduceTransparency);
				set({ systemReduceTransparency });
			},
			setAutoCheckUpdatesEnabled: (autoCheckUpdatesEnabled) => {
				// Rust holds the app-wide auto-check flag (the background loop
				// reads it). Push the change immediately so any Window's toggle
				// takes effect without a restart. See ADR-0014.
				updates.setAutoCheck(autoCheckUpdatesEnabled).catch((err) => {
					console.error("[updates] setAutoCheck failed:", err);
				});
				set({ autoCheckUpdatesEnabled });
			},
			setBetaUpdates: (betaUpdates) => {
				set({ betaUpdates });
				return updates.setBeta(betaUpdates, true).then(
					() => {},
					(err) => {
						console.error("[updates] setBeta failed:", err);
					},
				);
			},
			setSkippedUpdateVersion: (skippedUpdateVersion) =>
				set({ skippedUpdateVersion }),
			setUpdateSnoozedUntil: (updateSnoozedUntil) =>
				set({ updateSnoozedUntil }),
			setPrPollEnabled: (prPollEnabled) => {
				// Rust owns the running poller; push so the change (incl. "Off")
				// takes effect immediately in every Window. See ADR-0019.
				pr.setConfig(prPollEnabled, get().prPollIntervalMinutes).catch(
					() => {},
				);
				set({ prPollEnabled });
			},
			setIncomingCheckMinutes: (minutes) =>
				set({ incomingCheckMinutes: Math.max(0, Math.round(minutes)) }),
			setPrPollIntervalMinutes: (minutes) => {
				const prPollIntervalMinutes = Math.min(
					30,
					Math.max(1, Math.round(minutes)),
				);
				pr.setConfig(get().prPollEnabled, prPollIntervalMinutes).catch(
					() => {},
				);
				set({ prPollIntervalMinutes });
			},
			setTaskTemplate: (taskTemplate) => set({ taskTemplate }),
			setIssueTemplate: (issueTemplate) => set({ issueTemplate }),
			setTaskDestination: (taskDestination) => set({ taskDestination }),
			setKeybindingOverride: (id, chord) =>
				set((s) => ({
					keybindingOverrides: { ...s.keybindingOverrides, [id]: chord },
				})),
			setKeybindingOverrides: (changes, remove = []) =>
				set((s) => {
					const next = { ...s.keybindingOverrides, ...changes };
					for (const id of remove) delete next[id];
					return { keybindingOverrides: next };
				}),
			resetKeybinding: (id) =>
				set((s) => {
					if (!hasOverride(s.keybindingOverrides, id)) return s;
					const { [id]: _drop, ...rest } = s.keybindingOverrides;
					return { keybindingOverrides: rest };
				}),
			resetAllKeybindings: () => set({ keybindingOverrides: {} }),
		}),
		{
			name: "abundio-settings",
			storage: settingsStorage(),
			version: 19,
			// biome-ignore lint/suspicious/noExplicitAny: persisted shape is opaque pre-migration
			migrate: (persistedState: any, version: number) => {
				if (!persistedState) return persistedState;
				let state = persistedState;
				if (version < 1 && state.activityByteThreshold === 512) {
					state = { ...state, activityByteThreshold: 1024 };
				}
				// v2: agent status hooks became on-by-default. Existing users who
				// only ever saw the beta-era off default are flipped on.
				if (version < 2) {
					state = { ...state, agentHooksEnabled: true };
				}
				// v3: the shellActivityStatus toggle is gone — shell-mode status
				// is always tracked. Drop the stale key so the in-memory shape
				// matches the TypeScript type. See ADR-0009.
				if (version < 3) {
					const { shellActivityStatus: _drop, ...rest } = state;
					state = rest;
				}
				// v4: right sidebar restructure (ADR-0010). The git panel became
				// one of three tabs in the right sidebar, so its width/ratio keys
				// rename. The left sidebar lost its bottom panel entirely, so
				// sidebarSplitRatio and sidebarBottomPanel are dropped.
				if (version < 4) {
					const {
						gitPanelWidth,
						gitPanelSplitRatio,
						sidebarSplitRatio: _dropSplit,
						sidebarBottomPanel: _dropBottom,
						...rest
					} = state;
					state = {
						...rest,
						rightSidebarWidth:
							typeof gitPanelWidth === "number" ? gitPanelWidth : 360,
						rightSidebarPrRatio:
							typeof gitPanelSplitRatio === "number" ? gitPanelSplitRatio : 0.5,
					};
				}
				// v5: in-app updater (ADR-0014). Belt-and-suspenders only — the
				// synchronous PERSISTED_DEFAULTS read and `merge` already supply
				// these keys when a v4 snapshot lacks them. The spread keeps any
				// persisted value (spread last) and just guarantees the keys exist
				// during the rehydrate microtask window. Safe to drop if the
				// PERSISTED_DEFAULTS path is ever proven sufficient on its own.
				if (version < 5) {
					state = {
						autoCheckUpdatesEnabled: true,
						skippedUpdateVersion: null,
						...state,
					};
				}
				// v6: Smart image drop (default on). Additive default-true key;
				// PERSISTED_DEFAULTS + merge already supply it, so this only
				// guarantees the key exists during the rehydrate window.
				if (version < 6) {
					state = { smartImageDrop: true, ...state };
				}
				// v10: the Action bar (default on). Additive default-true key;
				// PERSISTED_DEFAULTS + merge already supply it, so this only
				// guarantees the key exists during the rehydrate window.
				if (version < 10) {
					state = { showActionBar: true, ...state };
				}
				// v11: the Focus sweep (default on). Additive default-true key;
				// PERSISTED_DEFAULTS + merge already supply it, so this only
				// guarantees the key exists during the rehydrate window.
				if (version < 11) {
					state = { focusSweep: true, ...state };
				}
				// v12: New task templates and the remembered Task destination.
				// Additive keys; PERSISTED_DEFAULTS + merge already supply them,
				// so this only guarantees they exist during the rehydrate window.
				if (version < 12) {
					state = {
						taskTemplate: DEFAULT_TASK_TEMPLATE,
						issueTemplate: DEFAULT_ISSUE_TEMPLATE,
						taskDestination: "worktree",
						...state,
					};
				}
				// v13: New worktree became the default Task destination and is
				// now remembered too. Before v13 "newTab" was both the silent
				// default and a savable pick, and the two are indistinguishable,
				// so an explicit New tab choice is moved over too. "restart" was
				// always an explicit pick and is kept.
				if (version < 13 && state.taskDestination === "newTab") {
					state = { ...state, taskDestination: "worktree" };
				}
				// v14: configurable Shortcuts. Additive key holding only the user's
				// Overrides, so an empty object means "every default".
				if (version < 14) {
					state = { keybindingOverrides: {}, ...state };
				}
				// v15: the App icon badge (default on). Additive default-true key;
				// PERSISTED_DEFAULTS + merge already supply it, so this only
				// guarantees the key exists during the rehydrate window.
				if (version < 15) {
					state = { appIconBadgeEnabled: true, ...state };
				}
				// v16: Session resume (default on, ADR-0050). Additive
				// default-true key, as v15.
				if (version < 16) {
					state = { resumeAgentSessions: true, ...state };
				}
				// v17: Workspace restore (default on, ADR-0052). Additive
				// default-true key, as v15.
				if (version < 17) {
					state = { reopenWorkspacesOnOpen: true, ...state };
				}
				// v18: "auto-open a Preview pane" became "Open markdown rendered"
				// (ADR-0061). The answer carries over: someone who turned the
				// preview off now gets source, the view they were used to.
				if (version < 18) {
					const { markdownPreviewAutoOpen, ...rest } = state;
					state = {
						...rest,
						markdownOpenRendered:
							typeof markdownPreviewAutoOpen === "boolean"
								? markdownPreviewAutoOpen
								: true,
					};
				}
				// v19: a built-in missing from the saved list now loads switched
				// off (ADR-0037), so the two that earlier updates switched on
				// without saving it are written down as on.
				if (version < 19 && Array.isArray(state.agents)) {
					state = {
						...state,
						agents: keepAgentsFromBeforeV19(state.agents, version),
					};
				}
				// v7: app-global PR poller (ADR-0019). Additive default keys;
				// PERSISTED_DEFAULTS + merge already supply them — this only
				// guarantees they exist during the rehydrate window.
				if (version < 7) {
					state = {
						prPollEnabled: true,
						prPollIntervalMinutes: 5,
						...state,
					};
				}
				// v8: "Later" snooze for the update prompt (ADR-0014). Additive
				// default-null key; PERSISTED_DEFAULTS + merge already supply it —
				// this only guarantees it exists during the rehydrate window.
				if (version < 8) {
					state = { updateSnoozedUntil: null, ...state };
				}
				// v9: the Block mouse reporting setting (ADR-0031). Additive key;
				// PERSISTED_DEFAULTS + merge already supply it — this only
				// guarantees it exists during the rehydrate window. Follows today's
				// default: a snapshot this old never held an answer.
				if (version < 9) {
					state = {
						blockMouseReporting: PERSISTED_DEFAULTS.blockMouseReporting,
						...state,
					};
				}
				return state;
			},
			partialize: (state) =>
				Object.fromEntries(
					PERSISTED_KEYS.map((key) => [key, state[key]]),
				) as PersistedSettings,
			// Merge persisted state into current state. Applied during rehydration
			// so new builtins added in app updates are always present, switched
			// off, even when localStorage has an older snapshot without them.
			// biome-ignore lint/suspicious/noExplicitAny: persisted shape is opaque
			merge: (persistedState: any, currentState) => ({
				...currentState,
				...persistedState,
				agents: Array.isArray(persistedState?.agents)
					? mergeAgentsWithBuiltins(persistedState.agents)
					: currentState.agents,
				// Overrides arrive from localStorage and from other Windows over
				// the settings broadcast; drop anything malformed rather than let
				// it reach the keymap or the native menu.
				keybindingOverrides: sanitizeOverrides(
					persistedState?.keybindingOverrides ??
						currentState.keybindingOverrides,
				),
				repeatingTasksSort: readTaskSort(
					persistedState?.repeatingTasksSort ?? currentState.repeatingTasksSort,
				),
				reduceTransparency: isReduceTransparencyChoice(
					persistedState?.reduceTransparency,
				)
					? persistedState.reduceTransparency
					: currentState.reduceTransparency,
				// Each Window's own answer from Rust, never another Window's.
				systemReduceTransparency: currentState.systemReduceTransparency,
			}),
			onRehydrateStorage: () => (state, error) => {
				if (error) {
					// zustand swallows a throw from this callback into its own promise
					// chain, so without this line a failed rehydrate is completely
					// invisible — which is exactly how this handler silently stopped
					// applying anything at all. See terminalSettingsBridge.ts.
					console.error("[settings] rehydrate failed", error);
					return;
				}
				try {
					applyRehydratedSettings(state);
				} catch (err) {
					// Contain the throw here rather than letting it reach persist's
					// .catch — that re-enters this callback with the error (so the side
					// effects above it have already run) and leaves `hasHydrated` false
					// with onFinishHydration listeners unfired.
					console.error("[settings] applying rehydrated settings failed", err);
				}
			},
		},
	),
);

// Save the defaults on a first load, rather than at the first changed setting:
// without a saved Agent list, a built-in that a later update adds could not be
// told from the ones already here and would arrive switched on (ADR-0037).
// Settings and File windows with an empty storage of their own do this too:
// they save the defaults they show anyway, and another Window's list replaces
// them when it is broadcast (a File window asks for it as it opens).
try {
	if (localStorage.getItem("abundio-settings") === null) {
		useSettingsStore.setState({});
	}
} catch (err) {
	console.error("[settings] saving the defaults failed", err);
}

// Apply the persisted theme and fonts immediately on load. Zustand's persist
// middleware rehydrates asynchronously (microtask), which is too late for CSS
// variables — the UI would flash the default theme/font first.
applyTheme(getTheme(PERSISTED_DEFAULTS.theme));
document.documentElement.style.setProperty(
	"--font-ui",
	PERSISTED_DEFAULTS.uiFontFamily,
);
document.documentElement.style.setProperty(
	"--font-mono",
	PERSISTED_DEFAULTS.terminalFontFamily,
);
document.documentElement.style.setProperty(
	"--ui-font-size",
	`${PERSISTED_DEFAULTS.uiFontSize}px`,
);

// **Reduce transparency** (ADR-0087): the one place its effect is applied.
// A subscription rather than a push in each setter, because the effective
// value changes from three directions — the user's choice, the computer's
// answer, and another Window's choice arriving by rehydrate.
let appliedReduceTransparency: boolean | null = null;
function applyReduceTransparency(state: SettingsState): void {
	const reduce = effectiveReduceTransparency(
		state.reduceTransparency,
		state.systemReduceTransparency,
	);
	if (reduce === appliedReduceTransparency) return;
	appliedReduceTransparency = reduce;
	applyReduceTransparencyAttribute(reduce);
	withTerminalSettings((t) => t.setTerminalsSolidBackground(reduce));
}
applyReduceTransparency(useSettingsStore.getState());
useSettingsStore.subscribe(applyReduceTransparency);

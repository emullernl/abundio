import type { PdfPosition } from "./pdfView";

// ── Pane layout tree (recursive) ──

/** Which view a markdown file shows, one at a time: rendered (read-only)
 *  or source (editable). File panes and File windows alike (ADR-0061). */
export type MarkdownView = "rendered" | "source";

export type PaneNode =
	| {
			type: "terminal";
			id: string;
			ptyId: string;
			agentId?: string;
			/** The Agent's own id for its conversation, from its hooks: what a
			 *  **Session resume** reopens (ADR-0050). Only ever set alongside
			 *  `agentId`, and dropped with it. */
			agentSessionId?: string;
			cwd?: string;
			/** The **Agent handle** (`reviewer`) other Agents address this
			 *  pane's Agent by (ADR-0054). Belongs to the pane; cleared with
			 *  `agentId` when the Agent leaves it. */
			agentHandle?: string;
			/** Set on a **Spawned pane**: the id of the pane whose Agent asked
			 *  for it, its owner under Agent control (ADR-0054). Cleared when
			 *  that pane closes. */
			spawnedBy?: string;
	  }
	| {
			type: "file";
			id: string;
			filePath: string;
			isDiff?: boolean;
			diffSource?: "git" | "file";
			diffSection?: GitChangedFile["section"];
			isDeleted?: boolean;
			/** A markdown file's view (ADR-0061). Absent: follow the
			 *  **Open markdown rendered** setting. */
			markdownView?: MarkdownView;
			/** A PDF's page and zoom (docs/plans/pdf-viewer.md). Absent: the
			 *  first page at fit width. */
			pdfPosition?: PdfPosition;
	  }
	| {
			// A live markdown preview bound to a file pane (its "source pane").
			// Owns no file of its own — mirrors the source pane's unsaved buffer.
			type: "preview";
			id: string;
			sourcePaneId: string;
	  }
	| {
			// One index stage of a conflicted file, shown beside its file pane (the
			// "source pane") in the Merge view. Read-only and owns no file — it
			// mirrors a stage, the way a preview pane mirrors a buffer. See
			// ADR-0030, which deliberately echoes ADR-0001's shape.
			type: "mergeSide";
			id: string;
			sourcePaneId: string;
			side: "current" | "incoming" | "base";
	  }
	| {
			type: "split";
			id: string;
			direction: "horizontal" | "vertical";
			ratio: number; // 0.0–1.0
			first: PaneNode;
			second: PaneNode;
	  };

// ── Profile ──

export interface Profile {
	id: string;
	name: string;
	position: number;
	createdAt: number;
	updatedAt: number;
}

export interface ProfileUpdate {
	name?: string;
}

/** Well-known id for the migration-created "Default" profile. */
export const DEFAULT_PROFILE_ID = "00000000-0000-0000-0000-000000000001";

// ── Workspace ──

export interface Workspace {
	id: string;
	name: string;
	rootFolder: string;
	agentPresetsJson: string;
	fileTabsJson: string;
	baseBranch: string | null;
	lastBranch: string | null;
	position: number;
	profileId: string;
	createdAt: number;
	updatedAt: number;
	/** Worktree setup commands run in a newly created worktree's terminal after
	 *  an in-app Add worktree. Only meaningful on a main-worktree Workspace. */
	worktreeSetupCommands: string;
	/** `"orchestrator"` for a Profile's Orchestrator workspace (ADR-0057),
	 *  `"work"` otherwise. Absent is `"work"` (test and demo fixtures). Read it
	 *  through `lib/workspaceKind.ts`. */
	kind?: WorkspaceKind;
}

export type WorkspaceKind = "work" | "orchestrator";

export interface WorkspaceUpdate {
	name?: string;
	rootFolder?: string;
	agentPresetsJson?: string;
	fileTabsJson?: string;
	baseBranch?: string | null;
	lastBranch?: string;
	worktreeSetupCommands?: string;
}

export interface WorkspaceWithTabs {
	id: string;
	name: string;
	rootFolder: string;
	agentPresetsJson: string;
	fileTabsJson: string;
	baseBranch: string | null;
	lastBranch: string | null;
	position: number;
	profileId: string;
	createdAt: number;
	updatedAt: number;
	worktreeSetupCommands: string;
	/** See `Workspace.kind`. */
	kind?: WorkspaceKind;
	tabs: Tab[];
	/** Set only in the Window, on a **Joined profile**'s Workspace: the Host
	 *  it is on (phase 10). Its calls go there (`hostRouting.ts`). */
	joined?: { hostId: string };
}

// ── Worktrees ──

/** One worktree of a repository (mirrors the Rust `WorktreeEntry`). */
/** A **Removing worktree** (ADR-0068), as the Host lists it. */
export interface WorktreeRemoval {
	workspaceId: string;
	profileId: string;
	/** Its Worktree set's Primary worktree folder. */
	primaryCwd: string;
	worktreePath: string;
}

export interface WorktreeEntry {
	/** Canonicalized worktree root folder. */
	path: string;
	/** Checked-out branch shorthand, or null if detached/unborn/missing. */
	branch: string | null;
	/** True for the repository's main worktree (the Primary worktree). */
	isPrimary: boolean;
	/** Whether the folder still exists on disk. A git-tracked worktree with
	 *  `exists: false` is stale (keep + render stale), not a confirmed removal. */
	exists: boolean;
}

// ── Tab ──

export interface Tab {
	id: string;
	workspaceId: string;
	name: string;
	layoutJson: string;
	position: number;
	createdAt: number;
	updatedAt: number;
}

export interface TabUpdate {
	name?: string;
	layoutJson?: string;
	position?: number;
}

// ── File Explorer ──

export interface DirEntry {
	name: string;
	path: string;
	isDir: boolean;
	isSymlink: boolean;
	size: number;
	extension: string | null;
}

export interface FileContent {
	fileType: "text" | "image" | "pdf" | "binary";
	content: string | null;
	mime: string | null;
	size: number;
}

export interface FileEntry {
	name: string;
	path: string;
	relativePath: string;
}

// ── PTY ──

export type PtyStatusType =
	| { type: "running" }
	| { type: "exited"; code: number | null };

export type PtyActivityState =
	| "idle"
	| "active"
	| "ready"
	| "error"
	| "waiting";

export type PtyActivityType =
	| { type: "commandStarted" }
	| { type: "commandFinished" };

/**
 * System-wide resource usage (whole machine, not Abundio-specific — see
 * ADR-0011). Pushed on the `app-metrics` event. `cpuPercent` is total CPU load
 * 0–100; the memory fields are used/total bytes (≈ Activity Monitor's "Memory
 * Used" on macOS).
 */
export interface AppMetrics {
	cpuPercent: number;
	memoryUsedBytes: number;
	memoryTotalBytes: number;
}

export type PtyDetectionMode = "agent" | "shell";

export interface CodingAgent {
	id: string;
	name: string;
	command: string;
	args?: string[];
	/** How to start this Agent with a first prompt and stay interactive: the
	 *  arguments after `command`/`args`, with exactly one element equal to
	 *  `TASK_PROMPT_PLACEHOLDER`. Present means **Task-capable**. Built-ins
	 *  always take theirs from code (see `mergeAgentsWithBuiltins`). */
	taskArgs?: string[];
	/** How to relaunch this Agent into one session by id (**Session resume**,
	 *  ADR-0050): the arguments after `command`/`args`, containing
	 *  `SESSION_ID_PLACEHOLDER` exactly once, possibly inside an element
	 *  (Copilot's `--resume={session}`). Built-ins only: a custom Agent has no
	 *  hooks, so it never learns an id. */
	resumeArgs?: string[];
	builtin: boolean;
	enabled: boolean;
	/** Set on a custom Agent converted from a **retired built-in** until a
	 *  real `$PATH` scan settles it (un-Watched when its command is not
	 *  Installed) or the user edits it. See `pruneRetiredBuiltins`. */
	retiredBuiltin?: boolean;
}

// ── Git ──

export interface GitChangedFile {
	path: string;
	status: string;
	additions: number;
	deletions: number;
	/** Which pair of git endpoints this row was produced by — except
	 *  "conflicted", which is a *state* rather than an endpoint pair and is the
	 *  deliberate exception in this union (see GLOSSARY.md). */
	section: "conflicted" | "against_base" | "staged" | "unstaged" | "untracked";
}

export interface GitFileDiff {
	original: string;
	modified: string;
	filePath: string;
}

export interface BranchInfo {
	defaultBranch: string;
	currentBranch: string;
}

/** One row of the **Commits** section (see GLOSSARY.md). */
export interface HistoryCommit {
	oid: string;
	subject: string;
	/** Full message, subject included — shown in the row's tooltip. */
	message: string;
	authorName: string;
	authorEmail: string;
	/** Author time, seconds since the Unix epoch. */
	time: number;
	isMerge: boolean;
	/** Below the divider: **Shared history** the base also has. False for an
	 *  **Ahead commit**, and for every row when the base is unknown. */
	shared: boolean;
	/** On the GitHub remote named by `CommitHistory.githubSlug`. Gates
	 *  "Open on GitHub". */
	onRemote: boolean;
}

/** The Workspace's recent history: every Ahead commit, then the Shared
 *  history, newest first, capped at 200 rows. */
export interface CommitHistory {
	/** The base the divider is named after; null when it cannot be resolved
	 *  (the list is then plain HEAD history). */
	base: string | null;
	/** The true Ahead count, even past the row cap. */
	ahead: number;
	commits: HistoryCommit[];
	/** `owner/repo` "Open on GitHub" links to — the same remote `onRemote` was
	 *  judged against. Null when the repository has no GitHub remote. */
	githubSlug: string | null;
}

/** The current branch's **Upstream** and its **Incoming** / **Outgoing
 *  commits** (see GLOSSARY.md, ADR-0066). Only as fresh as the last fetch. */
export interface UpstreamState {
	/** e.g. `origin/feature-x`. */
	name: string;
	remote: string;
	incoming: number;
	outgoing: number;
	/** Newest first, at most 50; `incoming` is the true count. */
	incomingCommits: HistoryCommit[];
	/** When the repository last fetched, from anywhere; seconds since the
	 *  Unix epoch. Null if never. */
	lastFetched: number | null;
}

export type FetchOutcome =
	| { kind: "fetched" }
	| { kind: "noUpstream" }
	/** A background check of a repository never fetched in: not run. */
	| { kind: "skipped" }
	| { kind: "failed"; message: string };

export type PullRefusedReason =
	| "noUpstream"
	| "detached"
	| "operation"
	| "diverged"
	| "overlap";

export type PullOutcome =
	| { kind: "pulled"; count: number; upstream: string }
	| { kind: "upToDate"; upstream: string }
	| {
			kind: "refused";
			reason: PullRefusedReason;
			/** Repo-relative paths, for `overlap`. */
			files: string[];
			upstream: string | null;
			outgoing: number;
			incoming: number;
	  }
	| { kind: "fetchFailed"; message: string }
	| { kind: "failed"; message: string };

/** A file one commit touched, against its first parent. */
export interface CommitFile {
	path: string;
	status: string;
	additions: number;
	deletions: number;
	/** Shown but not clickable: a text diff of it would be unreadable. */
	isBinary: boolean;
	/** A submodule pointer, not a file: nothing on either side to diff. */
	isSubmodule: boolean;
}

// ── GitHub CLI ──

export interface GhStatus {
	available: boolean;
	authenticated: boolean;
}

/** Where a PR came from: absent for this computer's GitHub account, or the
 *  **Host** whose account was asked (a **Host-account PR**, ADR-0095). */
export interface PrSource {
	hostId: string;
	hostName: string;
	account: string;
}

/** A Host the Windows' repositories belong to: its connection and `gh`
 *  state, and which asked repositories its account can see. */
export interface HostPrState {
	hostId: string;
	hostName: string;
	connected: boolean;
	ghAvailable: boolean;
	ghAuthenticated: boolean;
	account: string | null;
	mac: boolean;
	/** A failed or timed-out check; shown in place of "cannot see"/"offline". */
	error: string | null;
	visibleRepositories: string[];
	/** Asked repositories whose visibility was unknown; never "cannot see". */
	unknownRepositories?: string[];
	/** Why this Host's unread markers could not be fetched, if they could not. */
	unreadError?: string | null;
	/** False before this Host's first answer (never show "gh missing" then). */
	answered?: boolean;
	lastUpdated?: number | null;
}

/** Payload of the broadcast `pr-state` event from the app-global PR poller.
 *  Carries both merged lists; All-vs-Repo filtering is client-side. */
export interface PrStatePayload {
	available: boolean;
	authenticated: boolean;
	reviewRequested: PullRequest[];
	mine: PullRequest[];
	error: string | null;
	/** Why the unread markers couldn't be fetched. The lists are still good. */
	unreadError: string | null;
	/** Repositories this computer's account cannot see (lower-case). */
	notVisible?: string[];
	hosts?: HostPrState[];
	/** Whether this emission ends the poll; the spinner stops only on `true`. */
	complete?: boolean;
}

/** One notification descriptor from the single-target `pr-changes` event. */
export interface PrChange {
	kind: string;
	body: string;
}

export interface PullRequest {
	number: number;
	title: string;
	url: string;
	author: string;
	createdAt: string;
	updatedAt: string;
	headRef: string;
	baseRef: string;
	additions: number;
	deletions: number;
	reviewDecision: string;
	statusCheckRollup: string;
	isDraft: boolean;
	labels: string[];
	repository: string;
	/** Id of the PR's GitHub notification thread when that thread is unread,
	 *  else null. GitHub owns the flag — see **Unread PR** in GLOSSARY.md. */
	unreadThreadId: string | null;
	/** Present only for a **Host-account PR** (ADR-0095). */
	source?: PrSource | null;
}

/** The `pr-unread-cleared` event: a thread id, and the account it belongs to. */
export interface PrUnreadCleared {
	threadId: string;
	hostId: string | null;
}

/** One repository a Window shows, as the poller hears it (ADR-0095). */
export interface WindowRepository {
	repository: string;
	/** The Host's id, or null for this computer. */
	hostId: string | null;
	/** Whether it is its Workspace's main remote (the first slug). */
	main: boolean;
}

export interface AvailableShell {
	name: string;
	path: string;
	available: boolean;
	isDefault: boolean;
}

export interface SearchMatch {
	lineNumber: number;
	lineContent: string;
	matchStart: number;
	matchEnd: number;
}

export interface SearchFileResult {
	filePath: string;
	matches: SearchMatch[];
}

export interface SearchResult {
	files: SearchFileResult[];
	totalMatches: number;
	truncated: boolean;
}

// ── Dev Environments ──

export interface DetectedDevEnvironment {
	id: string;
	displayName: string;
	iconName: string;
	/** It can open a folder on a Host over SSH (phase 10f). */
	remote?: boolean;
}

export interface LaunchFile {
	path: string;
	line?: number;
	column?: number;
}

// ── Prompt actions ──

/**
 * A **Prompt action** as it crosses the IPC boundary.
 *
 * `scopeKind` + `scopeAgentIds` are kept flat here because that is the shape of
 * the row; the frontend folds them into the `ActionScope` union in
 * `lib/promptActions.ts`. `paramsJson` stays a string on this side of the wire
 * for the same reason — Rust never parses it beyond checking it is an object.
 */
export interface PromptActionRow {
	id: string;
	name: string;
	body: string;
	scopeKind: "all" | "set" | "orchestrator";
	scopeAgentIds: string[];
	paramsJson: string;
	showInBar: boolean;
	position: number;
	createdAt: number;
	updatedAt: number;
}

export interface PromptActionCreate {
	name: string;
	body: string;
	scopeKind?: "all" | "set" | "orchestrator";
	scopeAgentIds?: string[];
	paramsJson?: string;
	showInBar?: boolean;
}

/** A partial update — omitted fields are left alone, so the in-pane popover can
 *  rename an action without round-tripping a row it never loaded. */
export interface PromptActionUpdate {
	name?: string;
	body?: string;
	scopeKind?: "all" | "set" | "orchestrator";
	scopeAgentIds?: string[];
	paramsJson?: string;
	showInBar?: boolean;
}

/** Where a **Container workspace**'s container is (ABIO-16,
 *  docs/plans/container-workspaces.md). `off`: never prepared since it was
 *  turned on (or turned off); `stopped`: made but not running. */
export type ContainerPhase =
	| "off"
	| "stopped"
	| "preparing"
	| "ready"
	| "failed"
	| "dockerUnavailable"
	| "dockerMissing";

/** Whether a Host can run containers right now (`docker_check`), for the
 *  note beside the Run in container switch. */
/** A Dockerfile a Workspace's container was built from (ABIO-16). */
export interface UsedDockerfile {
	/** What it builds: "Abundio's Default image", "Agent layer", …. */
	title: string;
	/** Where it came from, when it is the project's own file. */
	origin: string | null;
	/** The image it built, or the image pulled as it is. */
	image: string;
	/** Its text; empty for an image pulled as it is. */
	text: string;
}

export interface DockerCheck {
	installed: boolean;
	running: boolean;
	message: string | null;
}

/** A **Port forward**: a port a program in the container listens on, reached
 *  at `localhost:<localPort>` on the user's own computer. */
export interface PortForward {
	containerPort: number;
	localPort: number;
}

/** A Workspace's container, as its Host reports it (`container_get`,
 *  `container-changed`). */
/** What the last copy of MCP servers into a container did (ADR-0075). */
export interface McpReport {
	copied: { agent: string; name: string }[];
	skipped: { agent: string; name: string; reason: string }[];
	errors: string[];
}

export interface ContainerInfo {
	workspaceId: string;
	/** A **Container workspace**: its panes run in the container. */
	enabled: boolean;
	phase: ContainerPhase;
	/** The container's name. */
	container: string | null;
	/** The project's own dev container setup, or the **Default image**. */
	source: "project" | "default" | null;
	/** The image the container runs. */
	image: string | null;
	/** A newer Default image exists; **Reset container** would use it. */
	newerImage: boolean;
	/** Why it failed or Docker is unavailable. */
	message: string | null;
	/** The user's own skills are copied in each time the container starts
	 *  (Workspace settings ▸ Container; on by default). */
	copySkills: boolean;
	/** This computer's MCP servers are copied in each time it starts
	 *  (**Shared MCP servers**). Absent from an older Host. */
	copyMcp?: boolean;
	/** What the last copy of MCP servers did. */
	mcp?: McpReport | null;
	forwards: PortForward[];
	/** **Update Agents** is running in the container. Absent from an older
	 *  Host. */
	agentsUpdating?: boolean;
	/** Why the last Update Agents failed. */
	agentsMessage?: string | null;
	/** The **Container firewall** in force (ADR-0077). Absent from an older
	 *  Host. */
	firewall?: Firewall;
	/** Whether that firewall is the Workspace's own, not the Host's default. */
	firewallOwn?: boolean;
	/** The Host's Agents switched on, whose own sites an Allow list always
	 *  lets in. Absent from an older Host. */
	firewallAgents?: string[];
	/** What happens to a port not seen before (**Port policy**). */
	portPolicy?: PortPolicy;
	/** Every port a program in the container listens on, with its switch. */
	ports?: PortState[];
	/** The **Container owner** of the container this Workspace runs in
	 *  (itself when it owns it). Absent from an older Host. */
	ownerId?: string;
	/** Every Workspace in that container, the owner first; one entry for a
	 *  container of its own (**Shared container**, ADR-0084). */
	members?: string[];
	/** What the container's Docker names come from: the same for every
	 *  member, and kept when ownership passes on (the sidebar's colour). */
	groupKey?: string;
	/** The container runs without this Workspace's folder: a **Restart
	 *  container** must make it again before this Workspace's panes start. */
	needsRestart?: boolean;
	/** This member's own dev container setup is not used while it shares. */
	ownSetupUnused?: boolean;
	/** The **Container's context**: the Docker context the container was
	 *  made on and stays on (ADR-0085); null: none recorded yet. */
	dockerContext?: string | null;
	/** The context a new container is made on, when known. */
	contextInUse?: string | null;
	/** The container is its Profile's **Profile container** (ADR-0086). */
	profileContainer?: boolean;
}

/** A Profile's **Run all Workspaces in one container** switch and its
 *  **Profile container** (ADR-0086). */
export interface ProfileContainerState {
	profileId: string;
	profileName: string;
	enabled: boolean;
	/** Its members' names, oldest first; empty while it waits for one. */
	members: string[];
	/** The container's phase; null while it has no member. */
	phase: ContainerPhase | null;
	dockerContext: string | null;
}

/** A Workspace a switch-on moves into the Profile container, or leaves out. */
export interface ProfilePlanWorkspace {
	workspaceId: string;
	name: string;
	/** Its old container (switched off) and home folder are deleted. */
	oldContainer: boolean;
	/** Why it is left out; null: it moves. */
	reason: string | null;
	/** Its live terminals, which restart in the container. */
	terminals: number;
	/** The Agents running in them. */
	agents: string[];
}

/** What turning a Profile's switch on does (its confirmation). */
export interface ProfilePlan {
	moves: ProfilePlanWorkspace[];
	leftOut: ProfilePlanWorkspace[];
}

/** Turning the switch off: keep it as an ordinary Shared container, or take
 *  every Workspace out of containers and delete it. */
export type ProfileContainerOff = "keep" | "removeAll";

/** How the **Container firewall** treats the internet. */
export type FirewallMode = "open" | "block" | "allow";

/** A Host port (`address: "host"`) or a local network address and port
 *  opened to the container (**Host exception**). */
export interface HostException {
	address: string;
	port: number;
}

/** A **Container firewall** as the user set it. `allow` and `block` are both
 *  kept, whichever mode is on. */
export interface Firewall {
	mode: FirewallMode;
	allow: string[];
	block: string[];
	/** Preset groups ticked for Allow list mode. */
	presets: string[];
	exceptions: HostException[];
}

/** What a Container workspace does with a port it has not seen before. */
export type PortPolicy = "forward" | "ask" | "never";

/** One port a program in a container listens on. `forwarded: null`: the
 *  user is still to be asked. */
export interface PortState {
	port: number;
	forwarded: boolean | null;
}

/** A site a container asked for and the firewall refused (**Blocked
 *  site**). `last` is in Unix seconds. */
export interface BlockedSite {
	name: string;
	count: number;
	last: number;
}

/** One Agent's version inside a container. */
export interface AgentVersion {
	/** The built-in Agent's id, which is also its command. */
	agent: string;
	/** The first line its `--version` printed; null when not installed. */
	version: string | null;
}

/** Which containers are on which Docker context (Settings ▸ Containers). */
export interface ContextUsage {
	/** The context a new container is made on, when known. */
	inUse: string | null;
	/** Each container by its Workspace's name. */
	containers: { workspace: string; context: string }[];
}

/** A **Docker context** a Host could use. Only `local` ones qualify. */
export interface DockerContext {
	name: string;
	endpoint: string;
	local: boolean;
	current: boolean;
	/** The **Automatic context**: the local one used while none is chosen,
	 *  kept once picked. */
	automatic?: boolean;
}

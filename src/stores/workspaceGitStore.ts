import { create } from "zustand";
import {
	branchStatOf,
	type Uncommitted,
	uncommittedEqual,
	uncommittedOf,
} from "../lib/dirtyWorkspace";
import {
	git,
	type WorkspaceGitSummary,
	workspaces as workspacesApi,
} from "../lib/ipc";
import type { GitChangedFile } from "../lib/types";
import type { WorktreeGroupFacts } from "../lib/worktreeGrouping";

/** Repo-relative paths of the unmerged rows in a changed-file list. */
export function conflictedPathsOf(
	files: { path: string; section: string }[],
): string[] {
	return files.filter((f) => f.section === "conflicted").map((f) => f.path);
}

export type WorkspaceGitInfo = {
	isGitRepo: boolean;
	currentBranch: string | null;
	changedFileCount: number;
	additions: number;
	deletions: number;
	/** Repo-relative paths currently unmerged in the index, or **null** when git
	 *  has not answered for this workspace yet.
	 *
	 *  The null state is load-bearing, not defensive: an empty array means "this
	 *  workspace has no conflicts", and anything that tears down conflict UI on
	 *  that basis would otherwise fire on every launch — before the first fetch
	 *  lands — and persist the torn-down layout. Only act on a non-null value.
	 *
	 *  Lives here rather than in `gitChangesStore` because that store is a
	 *  singleton mirroring only the Active workspace, while background workspaces
	 *  stay *mounted* (ADR-0002) — a conflict pane in a hidden workspace must
	 *  read its own workspace's truth, not whatever happens to be active. */
	conflictedPaths: string[] | null;
};

/** Whether two infos say the same thing. `conflictedPaths` is compared by
 *  content — callers build a fresh array on every scheduler push. */
export function workspaceGitInfoEqual(
	a: WorkspaceGitInfo,
	b: WorkspaceGitInfo,
): boolean {
	if (
		a.isGitRepo !== b.isGitRepo ||
		a.currentBranch !== b.currentBranch ||
		a.changedFileCount !== b.changedFileCount ||
		a.additions !== b.additions ||
		a.deletions !== b.deletions
	) {
		return false;
	}
	const pa = a.conflictedPaths;
	const pb = b.conflictedPaths;
	if (pa === pb) return true;
	if (pa === null || pb === null || pa.length !== pb.length) return false;
	return pa.every((p, i) => p === pb[i]);
}

interface WorkspaceGitState {
	byWorkspaceId: Record<string, WorkspaceGitInfo>;
	/** Worktree grouping facts per workspace, kept separate from the branch-chip
	 *  info above so its many writers (fetch / setInfo / scheduler) can't clobber
	 *  it. Populated only from the batch `git_workspaces_summary`. See ADR-0017. */
	worktreeFacts: Record<string, WorktreeGroupFacts>;
	/** Every GitHub `owner/repo` each workspace's remotes point at. Populated
	 *  from the batch `git_workspaces_summary`, which `useWorktreeSync` already
	 *  runs across the whole Active profile whenever the workspace list changes.
	 *  Raw per-workspace data — the *set* the PR filter uses is derived from the
	 *  current workspace list (see `profileRepoSlugs`), never from these keys, so
	 *  entries left behind by a profile switch can't leak in. An entry present
	 *  but empty means "asked, none found"; a *missing* entry means "not asked
	 *  yet", which is the whole resolution signal (`repoSlugsResolvedFor`). See
	 *  ADR-0028. */
	repoSlugsById: Record<string, string[]>;
	/** Workspaces whose summary never answered and that have no known names
	 *  yet (a Host that is not connected). Kept apart from an earlier answer of
	 *  "none" (`[]`): they must not count as "no GitHub repositories", nor hold
	 *  the profile view on "Loading repositories...". Retried when their Host
	 *  connects. */
	repoSlugsUnknown: Set<string>;
	/** Whether each workspace is a **Dirty workspace**. Its own map, like
	 *  `worktreeFacts`, because several writers replace `WorkspaceGitInfo`
	 *  wholesale via `setInfo` and would clobber a field there.
	 *
	 *  Two writers with different freshness: live values (non-null `breakdown`)
	 *  from scheduler bundles, and yes/no values from the batched summary. The
	 *  batch never overwrites a live entry — a summary computed just before an
	 *  edit can land after the bundle that reported the edit. A missing entry
	 *  means "not known yet" and draws no marker. */
	uncommittedById: Record<string, Uncommitted>;
	inFlight: Set<string>;
	fetch: (
		workspaceId: string,
		cwd: string,
		baseBranch?: string | null,
	) => Promise<void>;
	fetchAll: (
		workspaces: {
			id: string;
			rootFolder: string;
			baseBranch?: string | null;
		}[],
	) => Promise<void>;
	refreshWorkspace: (
		workspaceId: string,
		cwd: string,
		baseBranch?: string | null,
	) => Promise<void>;
	setInfo: (workspaceId: string, info: WorkspaceGitInfo) => void;
	remove: (workspaceId: string) => void;
	/** Refresh worktree grouping facts for the given workspaces via one batched
	 *  summary IPC. Called whenever the workspace list changes. */
	syncWorktreeFacts: (
		workspaces: {
			id: string;
			rootFolder: string;
			baseBranch?: string | null;
		}[],
	) => Promise<void>;
	setWorktreeFacts: (workspaceId: string, facts: WorktreeGroupFacts) => void;
	/** Record a live dirtiness answer derived from this workspace's changed files. */
	setLiveUncommitted: (workspaceId: string, files: GitChangedFile[]) => void;
	/** The workspace's scheduler stopped: keep the last answer, but let the next
	 *  batched summary refresh it. */
	endLiveUncommitted: (workspaceId: string) => void;
	/** Forget dirtiness entirely — the folder stopped being a repository. */
	clearUncommitted: (workspaceId: string) => void;
}

/** Merge the slugs a batch answered with. A Workspace the batch answered for
 *  gets its answer (`[]` means none); one that got no answer (its Host was
 *  offline, or the whole call failed) keeps the names already known, and if it
 *  has none it is marked unknown rather than recorded as "no repositories".
 *  Never an entry for an unanswered Workspace: that would later read as a
 *  confident none. */
export function mergeRepoSlugs(
	previous: {
		repoSlugsById: Record<string, string[]>;
		repoSlugsUnknown: Set<string>;
	},
	requests: { workspaceId: string }[],
	summaries: WorkspaceGitSummary[],
): { repoSlugsById: Record<string, string[]>; repoSlugsUnknown: Set<string> } {
	const byId = new Map(summaries.map((s) => [s.workspaceId, s]));
	const repoSlugsById = { ...previous.repoSlugsById };
	const repoSlugsUnknown = new Set(previous.repoSlugsUnknown);
	for (const r of requests) {
		const answer = byId.get(r.workspaceId);
		if (answer) {
			repoSlugsById[r.workspaceId] = answer.repoSlugs;
			repoSlugsUnknown.delete(r.workspaceId);
		} else if (repoSlugsById[r.workspaceId] === undefined) {
			repoSlugsUnknown.add(r.workspaceId);
		}
	}
	return { repoSlugsById, repoSlugsUnknown };
}

/** Record that a whole batch got no answer: known names stay, and Workspaces
 *  with none yet become unknown (not a confident none). */
function recordUnanswered(
	previous: {
		repoSlugsById: Record<string, string[]>;
		repoSlugsUnknown: Set<string>;
	},
	requests: { workspaceId: string }[],
): { repoSlugsById: Record<string, string[]>; repoSlugsUnknown: Set<string> } {
	const repoSlugsUnknown = new Set(previous.repoSlugsUnknown);
	for (const r of requests) {
		if (previous.repoSlugsById[r.workspaceId] === undefined)
			repoSlugsUnknown.add(r.workspaceId);
	}
	return { repoSlugsById: previous.repoSlugsById, repoSlugsUnknown };
}

export const useWorkspaceGitStore = create<WorkspaceGitState>((set, get) => ({
	byWorkspaceId: {},
	worktreeFacts: {},
	repoSlugsById: {},
	repoSlugsUnknown: new Set<string>(),
	uncommittedById: {},
	inFlight: new Set(),

	fetch: async (workspaceId, cwd, baseBranch) => {
		set((s) => ({ inFlight: new Set([...s.inFlight, workspaceId]) }));
		try {
			const [branchInfo, files] = await Promise.all([
				git.branchInfo(cwd),
				git.changedFiles(cwd, baseBranch ?? null).catch(() => []),
			]);
			set((s) => ({
				byWorkspaceId: {
					...s.byWorkspaceId,
					[workspaceId]: {
						isGitRepo: true,
						currentBranch: branchInfo.currentBranch,
						...branchStatOf(files),
						conflictedPaths: conflictedPathsOf(files),
					},
				},
				inFlight: new Set([...s.inFlight].filter((id) => id !== workspaceId)),
			}));
			workspacesApi
				.update(workspaceId, { lastBranch: branchInfo.currentBranch })
				.catch(() => {});
		} catch (e) {
			const msg = e instanceof Error ? e.message : String(e);
			if (/not a git repository/i.test(msg)) {
				set((s) => ({
					byWorkspaceId: {
						...s.byWorkspaceId,
						[workspaceId]: {
							isGitRepo: false,
							currentBranch: null,
							changedFileCount: 0,
							additions: 0,
							deletions: 0,
							conflictedPaths: [],
						},
					},
					inFlight: new Set([...s.inFlight].filter((id) => id !== workspaceId)),
				}));
			} else {
				// Non-git error (e.g. git not installed) — leave existing entry, clear inFlight
				set((s) => ({
					inFlight: new Set([...s.inFlight].filter((id) => id !== workspaceId)),
				}));
			}
		}
	},

	fetchAll: async (workspaces) => {
		if (workspaces.length === 0) return;
		const requests = workspaces.map((ws) => ({
			workspaceId: ws.id,
			cwd: ws.rootFolder,
			baseBranch: ws.baseBranch ?? null,
		}));
		let summaries: WorkspaceGitSummary[];
		try {
			summaries = await git.workspacesSummary(requests);
		} catch {
			set((state) => recordUnanswered(state, requests));
			return;
		}
		// Single state update for all workspaces at once — one React render cycle
		const updates: Record<string, WorkspaceGitInfo> = {};
		const existing = get().byWorkspaceId;
		for (const s of summaries) {
			updates[s.workspaceId] = {
				isGitRepo: s.isGitRepo,
				currentBranch: s.currentBranch ?? null,
				changedFileCount: s.changedFileCount,
				additions: s.additions,
				deletions: s.deletions,
				// The batch summary carries no per-file data, so carry the
				// existing conflict set forward rather than clobbering it —
				// only `applyBundle`/`fetch` know the real answer.
				conflictedPaths: existing[s.workspaceId]?.conflictedPaths ?? null,
			};
		}
		set((state) => ({
			byWorkspaceId: { ...state.byWorkspaceId, ...updates },
			...mergeRepoSlugs(state, requests, summaries),
		}));
		// Persist the refreshed branch names so the next startup is instant.
		// Sequential to avoid saturating the tokio worker threads with
		// concurrent sync SQLite calls (workspace_update runs without spawn_blocking).
		for (const s of summaries) {
			if (s.isGitRepo && s.currentBranch) {
				await workspacesApi
					.update(s.workspaceId, { lastBranch: s.currentBranch })
					.catch(() => {});
			}
		}
	},

	refreshWorkspace: async (workspaceId, cwd, baseBranch) => {
		try {
			const files = await git.changedFiles(cwd, baseBranch ?? null);
			const stat = branchStatOf(files);
			set((s) => {
				const existing = s.byWorkspaceId[workspaceId];
				if (!existing) return s;
				return {
					byWorkspaceId: {
						...s.byWorkspaceId,
						[workspaceId]: {
							...existing,
							...stat,
						},
					},
				};
			});
		} catch {
			// Background refresh failures are non-critical
		}
	},

	setInfo: (workspaceId, info) =>
		set((s) => {
			// Keep the references when nothing changed. The scheduler pushes on
			// every file change, and a fresh map here re-rendered every
			// subscriber — sidebar rows, status bar, Fleet Console and each
			// FilePane of the workspace, mounted or not.
			const prev = s.byWorkspaceId[workspaceId];
			if (prev && workspaceGitInfoEqual(prev, info)) return s;
			return {
				byWorkspaceId: { ...s.byWorkspaceId, [workspaceId]: info },
			};
		}),

	remove: (workspaceId) => {
		set((s) => {
			const { [workspaceId]: _removed, ...rest } = s.byWorkspaceId;
			const { [workspaceId]: _f, ...restFacts } = s.worktreeFacts;
			const { [workspaceId]: _s, ...restSlugs } = s.repoSlugsById;
			const { [workspaceId]: _u, ...restUncommitted } = s.uncommittedById;
			const repoSlugsUnknown = new Set(s.repoSlugsUnknown);
			repoSlugsUnknown.delete(workspaceId);
			return {
				byWorkspaceId: rest,
				worktreeFacts: restFacts,
				repoSlugsById: restSlugs,
				repoSlugsUnknown,
				uncommittedById: restUncommitted,
			};
		});
	},

	syncWorktreeFacts: async (workspaces) => {
		if (workspaces.length === 0) return;
		const requests = workspaces.map((ws) => ({
			workspaceId: ws.id,
			cwd: ws.rootFolder,
			baseBranch: ws.baseBranch ?? null,
		}));
		let summaries: WorkspaceGitSummary[];
		try {
			summaries = await git.workspacesSummary(requests);
		} catch {
			// Keep known names; only Workspaces with none yet become unknown (not
			// a confident "no repositories"). The profile view treats those as
			// resolved when their Host is off, and they are fetched again when
			// their Host connects. Grouping facts are left untouched.
			set((state) => recordUnanswered(state, requests));
			return;
		}
		const facts: Record<string, WorktreeGroupFacts> = {};
		for (const s of summaries) {
			facts[s.workspaceId] = {
				worktreeGroupKey: s.worktreeGroupKey,
				isMainWorktree: s.isMainWorktree,
				worktreeRoot: s.worktreeRoot,
			};
		}
		set((state) => ({
			worktreeFacts: { ...state.worktreeFacts, ...facts },
			...mergeRepoSlugs(state, requests, summaries),
			uncommittedById: uncommittedFromSummaries(
				state.uncommittedById,
				summaries,
			),
		}));
	},

	setWorktreeFacts: (workspaceId, facts) =>
		set((s) => ({
			worktreeFacts: { ...s.worktreeFacts, [workspaceId]: facts },
		})),

	setLiveUncommitted: (workspaceId, files) =>
		set((s) => {
			const next = uncommittedOf(files);
			const prev = s.uncommittedById[workspaceId];
			// Keep the reference when nothing changed, so memoised rows reading
			// this entry don't re-render on every scheduler push.
			if (prev && uncommittedEqual(prev, next)) return s;
			return {
				uncommittedById: { ...s.uncommittedById, [workspaceId]: next },
			};
		}),

	endLiveUncommitted: (workspaceId) =>
		set((s) => {
			const prev = s.uncommittedById[workspaceId];
			if (!prev || prev.breakdown === null) return s;
			return {
				uncommittedById: {
					...s.uncommittedById,
					[workspaceId]: { dirty: prev.dirty, breakdown: null },
				},
			};
		}),

	clearUncommitted: (workspaceId) =>
		set((s) => {
			if (!(workspaceId in s.uncommittedById)) return s;
			const { [workspaceId]: _u, ...rest } = s.uncommittedById;
			return { uncommittedById: rest };
		}),
}));

/** Merge a batched summary's yes/no dirtiness into the map. Live entries (a
 *  non-null breakdown) are left alone — they come from the scheduler and are
 *  fresher than any batch. Unchanged entries keep their reference. */
export function uncommittedFromSummaries(
	current: Record<string, Uncommitted>,
	summaries: WorkspaceGitSummary[],
): Record<string, Uncommitted> {
	let next = current;
	for (const s of summaries) {
		// Read from `next`, so the loop stays self-consistent even if a batch
		// ever answered twice for one workspace.
		const prev = next[s.workspaceId];
		if (prev?.breakdown) continue;
		const dirty = s.isGitRepo && s.isDirty;
		if (prev && prev.dirty === dirty) continue;
		if (next === current) next = { ...current };
		next[s.workspaceId] = { dirty, breakdown: null };
	}
	return next;
}

/** The set of GitHub repositories the given Workspaces resolve to — the input
 *  to the Profile-scoped PR filter (ADR-0028).
 *
 *  Driven by the *workspace list*, not by the keys of `repoSlugsById`: switching
 *  Profile reloads the list but leaves the old map entries in place, and those
 *  must not widen the filter. Several Workspaces of one **Worktree set** collapse
 *  to the same slug, and one Workspace can contribute several (fork + upstream). */
/** Whether the repository set is a real answer for *this* Workspace list.
 *
 *  List-aware on purpose. A single global "resolved" flag goes stale twice
 *  over: a Profile switch brings in Workspaces the previous profile's summary
 *  never covered (so the panel would flash "no repositories"), and a Profile
 *  with no Workspaces never triggers a summary at all (so the panel would hang
 *  on "loading" forever — here it resolves vacuously to the empty set). */
export function repoSlugsResolvedFor(
	workspaces: { id: string }[],
	repoSlugsById: Record<string, string[]>,
	workspacesInitialized: boolean,
	repoSlugsUnknown: ReadonlySet<string> = new Set(),
): boolean {
	if (!workspacesInitialized) return false;
	return workspaces.every(
		(ws) => repoSlugsById[ws.id] !== undefined || repoSlugsUnknown.has(ws.id),
	);
}

export function profileRepoSlugs(
	workspaces: { id: string }[],
	repoSlugsById: Record<string, string[]>,
): Set<string> {
	const set = new Set<string>();
	for (const ws of workspaces) {
		for (const slug of repoSlugsById[ws.id] ?? []) set.add(slug);
	}
	return set;
}

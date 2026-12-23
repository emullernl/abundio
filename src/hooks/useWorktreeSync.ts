import { useEffect } from "react";
import { worktrees } from "../lib/ipc";
import {
	dropRemovedWorktrees,
	dropRemovedWorktreesOn,
} from "../lib/removedWorktrees";
import { addWindowFocusListener } from "../lib/windowFocus";
import { distinctGroupKeys } from "../lib/worktreeGrouping";
import { useHostLinkStore } from "../stores/hostLinkStore";
import { useJoinedStore } from "../stores/joinedStore";
import { useProfileStore } from "../stores/profileStore";
import { useWorkspaceGitStore } from "../stores/workspaceGitStore";
import { useWorkspaceStore } from "../stores/workspaceStore";

/** Least time between two focus-triggered Dirty-marker refreshes. Long enough
 *  that flicking between windows costs nothing, short enough that coming back to
 *  Abundio after real work elsewhere shows the truth. */
const FOCUS_REFRESH_MIN_INTERVAL_MS = 10_000;

function basename(path: string): string {
	return path.split(/[\\/]/).filter(Boolean).pop() || path;
}

/** Ask again for the Workspaces on a Host `matchHost` picks whose summary
 *  never answered. */
function retryUnknownSummaries(matchHost: (hostId: string) => boolean): void {
	const remoteHostId = useProfileStore.getState().remote?.hostId ?? null;
	const unknown = useWorkspaceGitStore.getState().repoSlugsUnknown;
	const list = useWorkspaceStore
		.getState()
		.workspaces.filter((w) => {
			const hostId = w.joined?.hostId ?? remoteHostId;
			return unknown.has(w.id) && hostId !== null && matchHost(hostId);
		})
		.map((w) => ({
			id: w.id,
			rootFolder: w.rootFolder,
			baseBranch: w.baseBranch ?? null,
		}));
	if (list.length > 0) {
		void useWorkspaceGitStore.getState().syncWorktreeFacts(list);
	}
}

/**
 * Add this Window's missing Workspaces for one repository after a CLI `git
 * worktree add` (incl. standalone bootstrap): every worktree that exists on
 * disk. Only for the Window's own backend: a Joined profile's repository is
 * on another machine, and its worktrees must not become Workspaces here.
 * Removals are the Host's to decide (`lib/removedWorktrees.ts`). See
 * ADR-0017. Exported for tests.
 */
export async function reconcileRepo(commonDir: string): Promise<void> {
	const store = useWorkspaceStore.getState();
	const facts = useWorkspaceGitStore.getState().worktreeFacts;
	const members = store.workspaces.filter(
		(w) => !w.joined && facts[w.id]?.worktreeGroupKey === commonDir,
	);
	// Empty here means this repo belongs to another Window's Profile — ignore.
	if (members.length === 0) return;

	// Probe the main worktree first, then linked ones, until one resolves — the
	// member we happen to list first could itself be the one whose folder just
	// vanished, which would make `list` throw and silently stall the sync.
	const probeOrder = [
		...members.filter((m) => facts[m.id]?.isMainWorktree),
		...members.filter((m) => !facts[m.id]?.isMainWorktree),
	];
	let onDisk: Awaited<ReturnType<typeof worktrees.list>> | null = null;
	for (const m of probeOrder) {
		try {
			onDisk = await worktrees.list(m.rootFolder);
			break;
		} catch {
			// Try the next member.
		}
	}
	if (!onDisk) return;

	// addDiscoveredWorktree dedups by folder, so existing ones and our own
	// in-app adds are no-ops. A new one takes its container setting from the
	// repository's main worktree (ABIO-16), or else another member; its base
	// branch from the main worktree only.
	const primary = probeOrder[0];
	const main = facts[primary.id]?.isMainWorktree ? primary.id : null;
	for (const entry of onDisk) {
		if (!entry.exists) continue;
		try {
			await store.addDiscoveredWorktree(
				basename(entry.path),
				entry.path,
				primary.id,
				main,
			);
		} catch (e) {
			console.warn("[worktree] cannot add", entry.path, e);
		}
	}
}

/** Ask every backend this Window shows Workspaces of to drop the ones whose
 *  worktree was removed. */
function dropRemovedEverywhere(): void {
	void dropRemovedWorktrees();
	const { entries, links } = useJoinedStore.getState();
	for (const e of entries) {
		if (links[e.hostId]?.state !== "online") continue;
		void dropRemovedWorktreesOn(e.hostId, e.remoteProfileId);
	}
}

/**
 * Keeps Worktree set grouping in sync with the workspace list and the
 * filesystem. (1) Refreshes per-workspace grouping facts via one batched
 * summary and registers this Window's watched repo common dirs whenever the
 * workspace id/folder set changes; (2) on the Rust watcher's
 * `worktrees-changed` event, adds new worktrees and asks the Host to drop
 * removed ones; (3) asks that again when the Window gets focus. See ADR-0017.
 */
export function useWorktreeSync(): void {
	const workspaces = useWorkspaceStore((s) => s.workspaces);
	const signature = workspaces.map((w) => `${w.id}:${w.rootFolder}`).join("|");

	// `signature` is the intended trigger; the body reads fresh state via
	// getState() rather than the reactive value, so it's the only dep.
	// biome-ignore lint/correctness/useExhaustiveDependencies: signature is the re-run key
	useEffect(() => {
		let cancelled = false;
		const list = useWorkspaceStore.getState().workspaces.map((w) => ({
			id: w.id,
			rootFolder: w.rootFolder,
			baseBranch: w.baseBranch ?? null,
		}));
		if (list.length === 0) {
			worktrees.watchSet([]).catch(() => {});
			return;
		}
		useWorkspaceGitStore
			.getState()
			.syncWorktreeFacts(list)
			.then(() => {
				if (cancelled) return;
				const facts = useWorkspaceGitStore.getState().worktreeFacts;
				const keys = distinctGroupKeys(
					useWorkspaceStore.getState().workspaces,
					facts,
				);
				worktrees.watchSet(keys).catch(() => {});
			})
			.catch(() => {});
		return () => {
			cancelled = true;
		};
	}, [signature]);

	// Refresh unopened workspaces' Dirty markers when the Window regains focus.
	// Opened workspaces are live through their scheduler; an unopened one mostly
	// changes from outside Abundio, which the user returns from by focusing us.
	//
	// Restricted to workspaces with no live answer, because each summary is a
	// working-tree status walk: asking about the opened ones would scan the
	// repositories the user is actively working in — usually the largest — and
	// then throw the answer away (`uncommittedFromSummaries` keeps the live one).
	// Rate-limited for the same reason: `inFlight` stops overlap but not
	// repetition, and alt-tabbing back and forth would otherwise cost a scan per
	// repository per transition, in every open Window.
	useEffect(() => {
		let inFlight = false;
		let lastRefreshAt = 0;
		return addWindowFocusListener((focused) => {
			if (!focused || inFlight) return;
			if (Date.now() - lastRefreshAt < FOCUS_REFRESH_MIN_INTERVAL_MS) return;
			const live = useWorkspaceGitStore.getState().uncommittedById;
			const list = useWorkspaceStore
				.getState()
				.workspaces.filter((w) => !live[w.id]?.breakdown)
				.map((w) => ({
					id: w.id,
					rootFolder: w.rootFolder,
					baseBranch: w.baseBranch ?? null,
				}));
			if (list.length === 0) return;
			lastRefreshAt = Date.now();
			inFlight = true;
			useWorkspaceGitStore
				.getState()
				.syncWorktreeFacts(list)
				.catch(() => {})
				.finally(() => {
					inFlight = false;
				});
		});
	}, []);

	// Worktrees removed while no event reached us. Apart from the refresh
	// above, which is skipped when every workspace is live.
	useEffect(() => {
		let lastCheckAt = 0;
		return addWindowFocusListener((focused) => {
			if (!focused) return;
			if (Date.now() - lastCheckAt < FOCUS_REFRESH_MIN_INTERVAL_MS) return;
			lastCheckAt = Date.now();
			dropRemovedEverywhere();
		});
	}, []);

	// A Host whose summary failed while it was offline: ask again when it
	// connects (ADR-0095). Joined Hosts report their link here; a Remote Window
	// reloads on reconnect when it can, and its link covers the case where
	// unsaved edits hold the reload back. Workspaces with known names keep them
	// meanwhile. (A local Workspace whose summary thread panicked stays unknown
	// and is tried again by the focus refresh above.)
	useEffect(() => {
		let previous = useJoinedStore.getState().links;
		return useJoinedStore.subscribe((s) => {
			const cameOnline = Object.entries(s.links)
				.filter(
					([hostId, link]) =>
						link.state === "online" && previous[hostId]?.state !== "online",
				)
				.map(([hostId]) => hostId);
			previous = s.links;
			if (cameOnline.length > 0) {
				retryUnknownSummaries((hostId) => cameOnline.includes(hostId));
			}
		});
	}, []);
	useEffect(() => {
		let previous = useHostLinkStore.getState().link.state;
		const online = (state: string) => state === "online" || state === "back";
		return useHostLinkStore.subscribe((s) => {
			const now = s.link.state;
			const backOnline = online(now) && !online(previous);
			previous = now;
			if (backOnline) {
				const remoteHostId = useProfileStore.getState().remote?.hostId;
				if (remoteHostId) {
					retryUnknownSummaries((hostId) => hostId === remoteHostId);
				}
			}
		});
	}, []);

	// Live sync on CLI worktree add/remove. Registered once.
	useEffect(() => {
		const unlistenP = worktrees.onChanged((commonDir, fromHost, known) => {
			const own = useProfileStore.getState().remote?.hostId ?? null;
			if (fromHost === own) {
				void dropRemovedWorktrees();
				if (known) reconcileRepo(commonDir).catch(() => {});
				return;
			}
			const joined = useJoinedStore
				.getState()
				.entries.find((e) => e.hostId === fromHost);
			if (joined) {
				void dropRemovedWorktreesOn(joined.hostId, joined.remoteProfileId);
			}
		});
		return () => {
			unlistenP.then((fn) => fn()).catch(() => {});
		};
	}, []);
}

/**
 * Pure rules for PRs that involve a **Host** (ADR-0095): which repositories a
 * Window shows, which of them no account can see, and the messages and notes
 * the **Pull Requests** section shows. Everything here is a function of facts
 * the Window has; nothing is fetched.
 */

import type { PrScope } from "../stores/prStore";
import type { HostPrState, PullRequest, WindowRepository } from "./types";

/** A Workspace as far as its Host goes: a joined one names its Host. */
export interface PrWorkspaceLike {
	id: string;
	joined?: { hostId: string };
}

/** The Host a Workspace lives on: its joined Host, or a Remote Window's own
 *  Host; `null` for one of this Window's own local Workspaces. */
export function workspaceHostId(
	ws: PrWorkspaceLike,
	remoteHostId: string | null,
): string | null {
	return ws.joined?.hostId ?? remoteHostId;
}

/**
 * What the poller is told a Window shows: every GitHub `owner/repo` of each
 * Workspace's remotes, with the Host it belongs to and whether it is the
 * Workspace's main remote (its first repository, the one Repo view uses).
 * Duplicates of one repository on one Host collapse; `main` stays true if any
 * Workspace contributes it as its main remote.
 */
export function windowRepositories(
	workspaces: readonly PrWorkspaceLike[],
	repoSlugsById: Record<string, string[] | undefined>,
	remoteHostId: string | null,
): WindowRepository[] {
	const byKey = new Map<string, WindowRepository>();
	for (const ws of workspaces) {
		const slugs = repoSlugsById[ws.id] ?? [];
		if (slugs.length === 0) continue;
		const hostId = workspaceHostId(ws, remoteHostId);
		slugs.forEach((slug, i) => {
			const key = `${hostId ?? ""}\n${slug.toLowerCase()}`;
			const existing = byKey.get(key);
			if (existing) {
				if (i === 0) existing.main = true;
			} else {
				byKey.set(key, { repository: slug, hostId, main: i === 0 });
			}
		});
	}
	return [...byKey.values()];
}

/** One main repository of the Window, and the Hosts its Workspaces are on
 *  (`null`: this computer). */
export interface MainRepository {
	repository: string;
	hostIds: (string | null)[];
}

/** The Window's main repositories, distinct by name (lower-cased comparison). */
export function mainRepositories(
	repos: readonly WindowRepository[],
): MainRepository[] {
	const byRepo = new Map<string, MainRepository>();
	for (const r of repos) {
		if (!r.main) continue;
		const key = r.repository.toLowerCase();
		let m = byRepo.get(key);
		if (!m) {
			m = { repository: r.repository, hostIds: [] };
			byRepo.set(key, m);
		}
		if (!m.hostIds.includes(r.hostId)) m.hostIds.push(r.hostId);
	}
	return [...byRepo.values()];
}

const localWorks = (
	gh: { available: boolean; authenticated: boolean } | null,
) => !!gh?.available && !!gh.authenticated;

/** What a Host's account says about one repository. */
export type HostCheck =
	| { kind: "see" }
	| { kind: "cannot-see" }
	| { kind: "gh-missing" }
	| { kind: "gh-unauth" }
	| { kind: "offline" }
	| { kind: "error"; message: string }
	| { kind: "unknown" };

export function hostCheck(
	host: HostPrState | undefined,
	repoLower: string,
): HostCheck {
	if (!host) return { kind: "unknown" };
	if (host.error) return { kind: "error", message: host.error };
	if (!host.connected) return { kind: "offline" };
	// Not answered yet: its `gh` state is not known, never "gh missing".
	if (host.answered === false) return { kind: "unknown" };
	if (!host.ghAvailable) return { kind: "gh-missing" };
	if (!host.ghAuthenticated) return { kind: "gh-unauth" };
	if (host.visibleRepositories.includes(repoLower)) return { kind: "see" };
	if ((host.unknownRepositories ?? []).includes(repoLower))
		return { kind: "unknown" };
	return { kind: "cannot-see" };
}

/** Exact offline text (card: "build-box is not connected. Its pull requests
 *  may be out of date."). */
export function hostOfflineLine(hostName: string): string {
	return `${hostName} is not connected. Its pull requests may be out of date.`;
}

/** A Host that timed out or failed, shown in the same place. */
export function hostErrorLine(hostName: string, message: string): string {
	return `Couldn't check ${hostName}: ${message}`;
}

/** What the Repo view shows on a Host with `gh` missing or not signed in,
 *  with the Mac note when it is a Mac Host. */
export function hostInstallMessage(
	hostName: string,
	repo: string,
	mac: boolean,
): string {
	const base = `Your GitHub account cannot see ${repo}. To use another account, install gh on ${hostName} and run gh auth login there.`;
	return mac
		? `${base} On a Mac, gh may look signed out when used over SSH.`
		: base;
}

export interface PrNoticeFacts {
	scope: PrScope;
	windowRepos: readonly WindowRepository[];
	/** The Active Workspace's main repository, lower-cased; null if none. */
	activeRepoSlug: string | null;
	/** The Host the Active Workspace is on; null for this computer. */
	activeHostId: string | null;
	hosts: readonly HostPrState[];
	/** Lower-cased repositories this computer's account definitely cannot see. */
	notVisible: ReadonlySet<string>;
	/** This computer's `gh` state; null before the first answer. */
	localGh: { available: boolean; authenticated: boolean } | null;
	/** The PRs the view is showing (used for the offline note). */
	prs: readonly PullRequest[];
}

export interface PrNoticeLine {
	text: string;
	/** Tooltip, when there is one (the names of not-visible repositories). */
	title?: string;
}

export interface PrViewNotices {
	/** Replaces the list (Repo view). */
	block: string | null;
	/** Shown under the list, also under an empty one. */
	lines: PrNoticeLine[];
}

function displayRepo(f: PrNoticeFacts, repoLower: string): string {
	return (
		f.windowRepos.find((r) => r.repository.toLowerCase() === repoLower)
			?.repository ?? repoLower
	);
}

/** The messages and notes the Pull Requests section shows for its facts. */
export function prNotices(f: PrNoticeFacts): PrViewNotices {
	const none: PrViewNotices = { block: null, lines: [] };
	const hostById = new Map(f.hosts.map((h) => [h.hostId, h]));
	const localWorksHere = localWorks(f.localGh);
	const localHidden = (repoLower: string) =>
		!localWorksHere || f.notVisible.has(repoLower);

	if (f.scope === "repo") {
		const repo = f.activeRepoSlug;
		if (!repo) return none;
		// Not known to be hidden: this computer's account sees it (or the answer
		// is unknown, which never triggers the Host's account or a message).
		if (!localHidden(repo)) return none;
		const display = displayRepo(f, repo);
		if (f.activeHostId === null) {
			// gh missing / not signed in here: the existing gh message answers.
			if (!localWorksHere) return none;
			return {
				block: `Your GitHub account cannot see ${display}.`,
				lines: [],
			};
		}
		const host = hostById.get(f.activeHostId);
		const hostName = host?.hostName ?? f.activeHostId;
		const check = hostCheck(host, repo);
		switch (check.kind) {
			case "offline": {
				const line = hostOfflineLine(hostName);
				return f.prs.length > 0
					? { block: null, lines: [{ text: line }] }
					: { block: line, lines: [] };
			}
			case "error": {
				const line = hostErrorLine(hostName, check.message);
				return f.prs.length > 0
					? { block: null, lines: [{ text: line }] }
					: { block: line, lines: [] };
			}
			case "gh-missing":
			case "gh-unauth":
				return {
					block: hostInstallMessage(hostName, display, host?.mac ?? false),
					lines: [],
				};
			case "cannot-see":
				return {
					block: `Neither your GitHub account nor the one on ${hostName} can see ${display}.`,
					lines: [],
				};
			case "see":
			case "unknown":
				return none;
		}
	}

	const notes: { hostId: string; hostName: string; line: PrNoticeLine }[] = [];
	const noteHost = (hostId: string) => {
		if (notes.some((n) => n.hostId === hostId)) return;
		const host = hostById.get(hostId);
		if (!host) return;
		if (host.error) {
			notes.push({
				hostId,
				hostName: host.hostName,
				line: { text: hostErrorLine(host.hostName, host.error) },
			});
		} else if (!host.connected) {
			notes.push({
				hostId,
				hostName: host.hostName,
				line: { text: hostOfflineLine(host.hostName) },
			});
		}
	};

	if (f.scope === "all") {
		// Host-account PRs of this Window's repositories only; the Window drops
		// the others, so a Host with none shown gets no note.
		for (const pr of f.prs) {
			if (pr.source) noteHost(pr.source.hostId);
		}
		return {
			block: null,
			lines: notes
				.sort((a, b) => a.hostName.localeCompare(b.hostName))
				.map((n) => n.line),
		};
	}

	// Profile scope: one line for every main repository no account can see, and
	// an offline/error line for a Host whose PRs stay or whose message would
	// otherwise show.
	const hidden: string[] = [];
	for (const main of mainRepositories(f.windowRepos)) {
		const repo = main.repository.toLowerCase();
		if (!localHidden(repo)) continue;
		const ownerHosts = main.hostIds.filter((id): id is string => id !== null);
		const onThisComputer = main.hostIds.includes(null);
		if (onThisComputer) {
			// This computer is an owner too: with `gh` missing or not signed in
			// here its answer is unknown, never a definite "cannot see"; the gh
			// status message speaks for that case. A working account that cannot
			// see it is definite.
			if (!localWorksHere) continue;
			if (!f.notVisible.has(repo)) continue;
		} else if (localWorksHere && !f.notVisible.has(repo)) {
			continue; // visible or unknown here: no message
		}
		if (ownerHosts.length === 0) {
			// A repository only on this computer: definite "no access" above.
			hidden.push(main.repository);
			continue;
		}
		let anySees = false;
		let allCannotSee = true;
		for (const id of ownerHosts) {
			const host = hostById.get(id);
			const check = hostCheck(host, repo);
			if (check.kind === "see") {
				anySees = true;
				break;
			}
			if (
				check.kind === "offline" ||
				check.kind === "error" ||
				check.kind === "unknown"
			) {
				allCannotSee = false;
				if (check.kind !== "unknown") noteHost(id);
			}
			// cannot-see, gh-missing and gh-unauth all mean no account on the
			// Host can see it.
		}
		if (anySees) continue;
		// gh missing/not signed in here counts as cannot see for a Host-only
		// repository; allCannotSee still requires every Host to be definite.
		if (allCannotSee) hidden.push(main.repository);
	}
	// Host-account PRs still shown keep their Host's note too.
	for (const pr of f.prs) {
		if (pr.source) noteHost(pr.source.hostId);
	}

	const lines: PrNoticeLine[] = [];
	if (hidden.length > 0) {
		lines.push({
			text: `${hidden.length} ${hidden.length === 1 ? "repository" : "repositories"} not visible`,
			title: hidden.join(", "),
		});
	}
	for (const n of notes.sort((a, b) => a.hostName.localeCompare(b.hostName))) {
		lines.push(n.line);
	}
	return { block: null, lines };
}

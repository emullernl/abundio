import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { pr, settingsWindow } from "../../lib/ipc";
import {
	prNotices,
	windowRepositories,
	workspaceHostId,
} from "../../lib/prHostScope";
import {
	prListsHeight,
	prReviewShare,
	reviewShareFromDrag,
} from "../../lib/prSplit";
import type { GhStatus } from "../../lib/types";
import { useProfileStore } from "../../stores/profileStore";
import {
	MY_PRS_VIEWS,
	type MyPrsView,
	PR_VIEW_LABELS,
	type PrScope,
	type PrSectionState,
	type PrView,
	REVIEW_VIEWS,
	type ReviewView,
	scopeOf,
	unreadCount,
	usePrStore,
	visiblePrs,
} from "../../stores/prStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { useWorkspaceGitStore } from "../../stores/workspaceGitStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { ChevronDown, GitPullRequest, RefreshCw } from "../Icons";
import { SectionDivider } from "../SectionDivider";
import { PullRequestItem } from "./PullRequestItem";

/** Minimum time the refresh icon stays spinning after a click, so a fast
 *  background poll can't reduce it to a twitch. Matches the Git panel's floor. */
const REFRESH_SPIN_FLOOR_MS = 600;
/** Hard cap on the spin if the poller never pushes a payload (e.g. dead thread). */
const REFRESH_SPIN_TIMEOUT_MS = 15000;

export function PullRequestsSection() {
	const ghStatus = usePrStore((s) => s.ghStatus);
	const reviewRequested = usePrStore((s) => s.reviewRequested);
	const mine = usePrStore((s) => s.mine);
	const loading = usePrStore((s) => s.loading);
	const error = usePrStore((s) => s.error);
	const unreadError = usePrStore((s) => s.unreadError);
	const activeRepoSlug = usePrStore((s) => s.activeRepoSlug);
	const profileRepoSlugs = usePrStore((s) => s.profileRepoSlugs);
	const repoSlugsResolved = usePrStore((s) => s.repoSlugsResolved);
	const notVisible = usePrStore((s) => s.notVisible);
	const hosts = usePrStore((s) => s.hosts);
	const storeRefreshing = usePrStore((s) => s.refreshing);
	const reviewView = usePrStore((s) => s.reviewView);
	const myPrsView = usePrStore((s) => s.myPrsView);
	const setReviewView = usePrStore((s) => s.setReviewView);
	const setMyPrsView = usePrStore((s) => s.setMyPrsView);
	const prPollEnabled = useSettingsStore((s) => s.prPollEnabled);

	// No Opened workspaces: there is no Active workspace to point the Repo scope
	// at, so a stored `-repo` view degrades to the next-narrowest scope —
	// Profile, not account-wide (ADR-0028; this rewrites the older rule that
	// forced `-all`). Profile scope itself needs nothing Opened: it reads the
	// Left sidebar's Workspace list. The stored preference is left untouched and
	// restored when a workspace reopens.
	const noWorkspace = usePtyActivityStore(
		(s) => s.openedWorkspaceIds.size === 0,
	);
	const hasRepo = !!activeRepoSlug;
	const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
	const workspaces = useWorkspaceStore((s) => s.workspaces);
	const repoSlugsById = useWorkspaceGitStore((s) => s.repoSlugsById);
	const repoSlugsUnknown = useWorkspaceGitStore((s) => s.repoSlugsUnknown);
	// A Remote Window's own Workspaces are on its Host (ADR-0095).
	const remoteHostId = useProfileStore((s) => s.remote?.hostId ?? null);
	const windowRepos = useMemo(
		() => windowRepositories(workspaces, repoSlugsById, remoteHostId),
		[workspaces, repoSlugsById, remoteHostId],
	);
	const activeWorkspace = workspaces.find((w) => w.id === activeWorkspaceId);
	const activeHostId = activeWorkspace
		? workspaceHostId(activeWorkspace, remoteHostId)
		: null;
	// A Workspace whose summary never answered (its Host is off) must not count
	// as "no GitHub repositories".
	const hasUnknownRepos = workspaces.some((w) => repoSlugsUnknown.has(w.id));
	const effReviewView: ReviewView =
		noWorkspace && reviewView === "review-repo" ? "review-profile" : reviewView;
	const effMyPrsView: MyPrsView =
		noWorkspace && myPrsView === "mine-repo" ? "mine-profile" : myPrsView;
	const reviewScope = scopeOf(effReviewView);
	const myPrsScope = scopeOf(effMyPrsView);

	// Client-side scope filtering over the one account-wide dataset, using the
	// shared `visiblePrs` rule with this panel's effective scope.
	const reviewPrs = useMemo(
		() =>
			visiblePrs(
				reviewRequested,
				reviewScope,
				activeRepoSlug,
				profileRepoSlugs,
			),
		[reviewScope, activeRepoSlug, profileRepoSlugs, reviewRequested],
	);
	const myPrsList = useMemo(
		() => visiblePrs(mine, myPrsScope, activeRepoSlug, profileRepoSlugs),
		[myPrsScope, activeRepoSlug, profileRepoSlugs, mine],
	);

	const reviewSection: PrSectionState = { prs: reviewPrs, loading, error };
	const myPrsSection: PrSectionState = { prs: myPrsList, loading, error };

	// Minimum-visible-spin floor + a per-click nonce that re-arms the timers.
	// `floorActive` keeps the icon spinning for at least REFRESH_SPIN_FLOOR_MS
	// after a click, so a passive background `pr-state` poll that clears the
	// store flag early can't reduce the icon to a sub-second twitch (mirrors
	// the Git panel's floor). The nonce changes on every click, so a second
	// click mid-spin still re-runs the effects below — `refreshing` toggling
	// true→true would otherwise be a no-op and leave the timers on the first
	// click's deadline.
	const [floorActive, setFloorActive] = useState(false);
	const [refreshNonce, setRefreshNonce] = useState(0);

	// Manual Refresh triggers an immediate app-global poll (works even when
	// automatic polling is off). The result is broadcast to every Window.
	// `beginRefresh` spins the icon until the poller pushes the next payload
	// (`applyPrState` clears it) — `pr.refresh()` itself resolves before the
	// poll finishes, so it can't gate the spinner.
	const handleRefresh = useCallback(() => {
		usePrStore.getState().beginRefresh();
		setFloorActive(true);
		setRefreshNonce((n) => n + 1);
		pr.refresh().catch(() => {});
		// Also re-resolve each Workspace's GitHub remotes. The batch summary is
		// otherwise keyed on the workspace list changing, so a remote added from a
		// terminal (`git remote add origin …`) would stay invisible to the Profile
		// scope until relaunch. This is the manual escape hatch.
		useWorkspaceGitStore
			.getState()
			.syncWorktreeFacts(
				useWorkspaceStore.getState().workspaces.map((w) => ({
					id: w.id,
					rootFolder: w.rootFolder,
					baseBranch: w.baseBranch ?? null,
				})),
			)
			.catch(() => {});
	}, []);

	// Floor timer — drop `floorActive` once the minimum spin time has elapsed.
	// Keyed on the nonce so each click resets the floor to the latest click.
	useEffect(() => {
		if (refreshNonce === 0) return;
		const t = setTimeout(() => setFloorActive(false), REFRESH_SPIN_FLOOR_MS);
		return () => clearTimeout(t);
	}, [refreshNonce]);

	// Safety net: if the poller never pushes a payload (e.g. dead thread), stop
	// spinning after a generous timeout so the icon doesn't hang forever. Keyed
	// on the nonce so a repeated click resets the deadline to the latest click.
	useEffect(() => {
		if (refreshNonce === 0) return;
		const t = setTimeout(
			() => usePrStore.setState({ refreshing: false }),
			REFRESH_SPIN_TIMEOUT_MS,
		);
		return () => clearTimeout(t);
	}, [refreshNonce]);

	// Spin while the store flag is set (poll in flight) or the floor is still
	// active (anti-twitch minimum).
	const refreshing = storeRefreshing || floorActive;

	// Switching repo↔all is purely client-side now — no refetch.
	const handleReviewViewChange = useCallback(
		(view: ReviewView) => setReviewView(view),
		[setReviewView],
	);
	const handleMyPrsViewChange = useCallback(
		(view: MyPrsView) => setMyPrsView(view),
		[setMyPrsView],
	);

	// `REVIEW_VIEWS` / `MY_PRS_VIEWS` are already ordered default-first, then
	// narrow → wide (Repo ⊆ Profile ⊆ All), so the menu carries the order a
	// scope degrades along. Repo is only offered when there is something to
	// point it at; dropping it leaves Profile → All in place rather than
	// reshuffling the menu.
	const reviewViews: ReviewView[] = REVIEW_VIEWS.filter(
		(v) => !noWorkspace || v !== "review-repo",
	);
	const myPrsViews: MyPrsView[] = MY_PRS_VIEWS.filter(
		(v) => !noWorkspace || v !== "mine-repo",
	);

	// Height split between the two lists. The saved share is a proportion;
	// the pixel minimums are applied against the measured height on every
	// draw (`lib/prSplit.ts`). Live drag value is local, saved on mouseup.
	const savedShare = useSettingsStore((s) => s.rightSidebarPrReviewShare);
	const setSavedShare = useSettingsStore((s) => s.setRightSidebarPrReviewShare);
	const [localShare, setLocalShare] = useState<number | null>(null);
	const listsHeight = useElementHeight();
	const share = prReviewShare(
		localShare ?? savedShare,
		prListsHeight(listsHeight.height),
	);
	const heightRef = useRef(0);
	heightRef.current = listsHeight.height;

	// Why unread markers are missing, this computer's account's or a Host's:
	// without this, a missing marker would read as "all read".
	const unreadNotes = [
		...(unreadError && ghStatus?.authenticated ? [unreadError] : []),
		...hosts.filter((h) => h.unreadError).map((h) => h.unreadError as string),
	];

	const handleSplitResize = useCallback((y: number) => {
		const next = reviewShareFromDrag(y, heightRef.current);
		if (next !== null) setLocalShare(next);
	}, []);
	const handleSplitResizeEnd = useCallback(() => {
		if (localShare !== null) {
			setSavedShare(localShare);
			setLocalShare(null);
		}
	}, [localShare, setSavedShare]);

	return (
		<div className="flex flex-col h-full min-h-0">
			{/* The two lists and the divider between them. The divider reports
			 *  a fraction of this container's height, so it must stay its
			 *  parent, and the footer below must stay outside it. */}
			<div ref={listsHeight.ref} className="flex flex-col flex-1 min-h-0">
				<PrSubPanel
					grow={share}
					views={reviewViews}
					activeView={effReviewView}
					setActiveView={handleReviewViewChange}
					scope={reviewScope}
					section={reviewSection}
					ghStatus={ghStatus}
					hasRepo={hasRepo}
					hasProfileRepos={profileRepoSlugs.size > 0}
					hasUnknownRepos={hasUnknownRepos}
					windowRepos={windowRepos}
					activeRepoSlug={activeRepoSlug}
					activeHostId={activeHostId}
					notVisible={notVisible}
					hosts={hosts}
					repoSlugsResolved={repoSlugsResolved}
					pollEnabled={prPollEnabled}
					onRefresh={handleRefresh}
					refreshing={refreshing}
					showRefresh
					showPrStatus
				/>
				<SectionDivider
					onResize={handleSplitResize}
					onResizeEnd={handleSplitResizeEnd}
				/>
				<PrSubPanel
					grow={1 - share}
					views={myPrsViews}
					activeView={effMyPrsView}
					setActiveView={handleMyPrsViewChange}
					scope={myPrsScope}
					section={myPrsSection}
					ghStatus={ghStatus}
					hasRepo={hasRepo}
					hasProfileRepos={profileRepoSlugs.size > 0}
					hasUnknownRepos={hasUnknownRepos}
					windowRepos={windowRepos}
					activeRepoSlug={activeRepoSlug}
					activeHostId={activeHostId}
					notVisible={notVisible}
					hosts={hosts}
					repoSlugsResolved={repoSlugsResolved}
					pollEnabled={prPollEnabled}
					onRefresh={handleRefresh}
					showRefresh={false}
					showPrStatus
				/>
			</div>
			{unreadNotes.length > 0 && (
				<div
					className="flex-shrink-0"
					title={unreadNotes.join(" · ")}
					style={{
						padding: "4px 12px",
						fontSize: 10,
						color: "var(--fg-secondary)",
						opacity: 0.7,
						borderTop: "1px solid var(--border)",
					}}
				>
					Unread markers unavailable
				</div>
			)}
		</div>
	);
}

/** Tracks an element's height with a ResizeObserver; 0 until measured, and
 *  where ResizeObserver is missing (jsdom). */
function useElementHeight() {
	const [height, setHeight] = useState(0);
	const observer = useRef<ResizeObserver | null>(null);
	const ref = useCallback((el: HTMLDivElement | null) => {
		observer.current?.disconnect();
		observer.current = null;
		if (!el || typeof ResizeObserver === "undefined") return;
		setHeight(el.getBoundingClientRect().height);
		const ro = new ResizeObserver((entries) => {
			const h = entries[0]?.contentRect.height;
			if (typeof h === "number") setHeight(h);
		});
		ro.observe(el);
		observer.current = ro;
	}, []);
	return { ref, height };
}

function openGithubSettings() {
	settingsWindow.open("github").catch(() => {});
}

interface PrSubPanelProps<V extends PrView> {
	/** Flex-grow weight: this list's share of the two lists' height. */
	grow: number;
	views: V[];
	activeView: V;
	setActiveView: (view: V) => void;
	/** The effective scope behind `activeView` — drives the empty-state ladder. */
	scope: PrScope;
	section: PrSectionState;
	ghStatus: GhStatus | null;
	/** Whether the active workspace resolved to a GitHub repo (owner/repo). */
	hasRepo: boolean;
	/** Whether the Active profile resolved to at least one GitHub repository. */
	hasProfileRepos: boolean;
	/** Whether some Workspace's repositories never resolved (its Host is off):
	 *  the profile view must not claim it has none. */
	hasUnknownRepos: boolean;
	windowRepos: ReturnType<typeof windowRepositories>;
	activeRepoSlug: string | null;
	activeHostId: string | null;
	notVisible: Set<string>;
	hosts: ReturnType<typeof usePrStore.getState>["hosts"];
	/** Whether the batch workspace summary has landed yet. Before it has, an
	 *  empty profile set means "not known", not "none". */
	repoSlugsResolved: boolean;
	/** Whether automatic PR polling is enabled (Settings → GitHub). */
	pollEnabled: boolean;
	onRefresh: () => void;
	/** Manual refresh in flight — spins the refresh icon. */
	refreshing?: boolean;
	showRefresh: boolean;
	showPrStatus?: boolean;
}

function PrSubPanel<V extends PrView>({
	grow,
	views,
	activeView,
	setActiveView,
	scope,
	section,
	ghStatus,
	hasRepo,
	hasProfileRepos,
	hasUnknownRepos,
	windowRepos,
	activeRepoSlug,
	activeHostId,
	notVisible,
	hosts,
	repoSlugsResolved,
	pollEnabled,
	onRefresh,
	refreshing,
	showRefresh,
	showPrStatus,
}: PrSubPanelProps<V>) {
	const notices = prNotices({
		scope,
		windowRepos,
		activeRepoSlug,
		activeHostId,
		hosts,
		notVisible,
		localGh: ghStatus,
		prs: section.prs,
	});
	const viewLabel = (v: V) => PR_VIEW_LABELS[v];
	const [dropdownOpen, setDropdownOpen] = useState(false);
	const unread = unreadCount(section.prs);
	const dropdownRef = useRef<HTMLDivElement>(null);

	// Close dropdown on click outside
	useEffect(() => {
		if (!dropdownOpen) return;
		function handleClickOutside(e: MouseEvent) {
			if (
				dropdownRef.current &&
				!dropdownRef.current.contains(e.target as Node)
			) {
				setDropdownOpen(false);
			}
		}
		document.addEventListener("mousedown", handleClickOutside);
		return () => document.removeEventListener("mousedown", handleClickOutside);
	}, [dropdownOpen]);

	return (
		<div className="flex flex-col min-h-0" style={{ flex: `${grow} 1 0%` }}>
			{/* Header */}
			<div
				className="flex items-center gap-2 py-2 flex-shrink-0"
				style={{
					borderBottom: "1px solid var(--border)",
					paddingLeft: 12,
					paddingRight: 12,
				}}
			>
				<GitPullRequest
					size={14}
					style={{ color: "var(--accent)", flexShrink: 0 }}
				/>

				{/* Scope selector. Always interactive — with no Opened workspace the
				    Repo entry is simply absent from `views` (nothing to point at),
				    but Profile and All stay meaningful. */}
				<div className="relative" ref={dropdownRef}>
					<button
						type="button"
						onClick={() => setDropdownOpen((o) => !o)}
						className="flex items-center gap-1 rounded px-2 py-0.5 transition-colors"
						style={{
							backgroundColor: "var(--bg-tertiary)",
							color: "var(--accent)",
							fontSize: 11,
							height: 24,
							fontFamily: "var(--font-mono)",
							border: "1px solid transparent",
							cursor: "pointer",
						}}
						onMouseEnter={(e) => {
							e.currentTarget.style.borderColor = "var(--border)";
						}}
						onMouseLeave={(e) => {
							e.currentTarget.style.borderColor = "transparent";
						}}
					>
						<span
							className="truncate"
							style={{ maxWidth: 160 }}
							title={viewLabel(activeView)}
						>
							{viewLabel(activeView)}
						</span>
						<ChevronDown size={10} />
					</button>

					{dropdownOpen && (
						<div
							className="absolute top-full left-0 mt-1 rounded-lg overflow-hidden shadow-lg"
							style={{
								backgroundColor: "var(--bg-secondary)",
								border: "1px solid var(--border)",
								width: 220,
								zIndex: 50,
							}}
						>
							{views.map((view) => (
								<button
									key={view}
									type="button"
									onClick={() => {
										setActiveView(view);
										setDropdownOpen(false);
									}}
									className="w-full text-left px-3 py-1.5 transition-colors"
									style={{
										fontSize: 12,
										color:
											view === activeView
												? "var(--accent)"
												: "var(--fg-primary)",
										backgroundColor:
											view === activeView
												? "var(--bg-tertiary)"
												: "transparent",
										borderLeft:
											view === activeView
												? "2px solid var(--accent)"
												: "2px solid transparent",
									}}
									onMouseEnter={(e) => {
										if (view !== activeView)
											e.currentTarget.style.backgroundColor =
												"var(--bg-tertiary)";
									}}
									onMouseLeave={(e) => {
										if (view !== activeView)
											e.currentTarget.style.backgroundColor = "transparent";
									}}
								>
									{viewLabel(view)}
								</button>
							))}
						</div>
					)}
				</div>

				<div className="flex-1" />

				{/* Count */}
				{section.prs.length > 0 && (
					<span
						className="flex-shrink-0"
						style={{
							fontSize: 11,
							color: "var(--fg-secondary)",
							fontFamily: "var(--font-mono)",
						}}
					>
						{section.prs.length}
						{unread > 0 && (
							<span style={{ color: "var(--accent)" }}>
								{" · "}
								{unread} unread
							</span>
						)}
					</span>
				)}

				{showRefresh && (
					<button
						type="button"
						onClick={onRefresh}
						className="flex items-center justify-center rounded w-6 h-6 transition-colors flex-shrink-0"
						style={{ color: "var(--fg-secondary)" }}
						onMouseEnter={(e) => {
							e.currentTarget.style.backgroundColor = "var(--bg-tertiary)";
							e.currentTarget.style.color = "var(--fg-primary)";
						}}
						onMouseLeave={(e) => {
							e.currentTarget.style.backgroundColor = "transparent";
							e.currentTarget.style.color = "var(--fg-secondary)";
						}}
						title="Refresh"
					>
						<RefreshCw
							size={12}
							className={refreshing ? "animate-spin" : undefined}
						/>
					</button>
				)}
			</div>

			{/* Content */}
			<div className="flex-1 min-h-0 overflow-y-auto">
				{!pollEnabled && section.prs.length === 0 ? (
					// Checked ahead of the status/loading gates: with polling Off and
					// no data, the poller never broadcasts, so `ghStatus`/`loading`
					// would otherwise show "Checking GitHub CLI…" forever on a cold
					// start. Manual Refresh still populates it.
					<StatusMessage>
						<span
							style={{
								fontWeight: 500,
								color: "var(--fg-primary)",
								marginBottom: 4,
								display: "block",
							}}
						>
							Pull request polling is off
						</span>
						<button
							type="button"
							onClick={openGithubSettings}
							style={{
								color: "var(--accent)",
								background: "none",
								border: "none",
								padding: 0,
								cursor: "pointer",
								font: "inherit",
							}}
						>
							Enable in Settings
						</button>
					</StatusMessage>
				) : !ghStatus ? (
					<StatusMessage>Checking GitHub CLI...</StatusMessage>
				) : notices.block ? (
					// Repo view: this computer and the Host's account cannot see it,
					// or the Host is off or its `gh` is missing. Never shown for an
					// unknown answer.
					<StatusMessage>{notices.block}</StatusMessage>
				) : scope === "repo" && !hasRepo ? (
					<StatusMessage>No GitHub remote found</StatusMessage>
				) : scope === "profile" && !repoSlugsResolved ? (
					// The repository set is still being resolved — saying the profile
					// has none would be a lie for the first few hundred milliseconds.
					<StatusMessage>
						<span className="animate-pulse">Loading repositories...</span>
					</StatusMessage>
				) : scope === "profile" && !hasProfileRepos && !hasUnknownRepos ? (
					<StatusMessage>No GitHub repositories in this profile</StatusMessage>
				) : !ghStatus.available && section.prs.length === 0 ? (
					// The gh messages replace only a list with nothing to show: a
					// Host's account can still provide PRs when this computer's gh is
					// missing or not signed in.
					<StatusMessage>
						<span
							style={{
								fontWeight: 500,
								color: "var(--fg-primary)",
								marginBottom: 4,
								display: "block",
							}}
						>
							gh CLI not found
						</span>
						Install from{" "}
						<span
							style={{ color: "var(--accent)", fontFamily: "var(--font-mono)" }}
						>
							cli.github.com
						</span>
					</StatusMessage>
				) : !ghStatus.authenticated && section.prs.length === 0 ? (
					<StatusMessage>
						<span
							style={{
								fontWeight: 500,
								color: "var(--fg-primary)",
								marginBottom: 4,
								display: "block",
							}}
						>
							gh not authenticated
						</span>
						Run{" "}
						<span
							style={{ color: "var(--accent)", fontFamily: "var(--font-mono)" }}
						>
							gh auth login
						</span>
					</StatusMessage>
				) : section.loading && section.prs.length === 0 ? (
					<StatusMessage>
						<span className="animate-pulse">Loading pull requests...</span>
					</StatusMessage>
				) : section.error && section.prs.length === 0 ? (
					<StatusMessage>{section.error}</StatusMessage>
				) : section.prs.length === 0 ? (
					<StatusMessage>No pull requests</StatusMessage>
				) : (
					<div className="flex flex-col">
						{section.prs.map((pr) => (
							<PullRequestItem
								key={`${pr.repository || "local"}-${pr.number}`}
								pr={pr}
								showStatus={showPrStatus}
							/>
						))}
					</div>
				)}
				{ghStatus && notices.lines.length > 0 && (
					<div
						className="flex flex-col gap-0.5"
						style={{
							padding: "4px 12px",
							borderTop: section.prs.length
								? "1px solid var(--border)"
								: undefined,
						}}
					>
						{notices.lines.map((line) => (
							<span
								key={line.text}
								title={line.title}
								style={{
									fontSize: 10,
									color: "var(--fg-secondary)",
									opacity: 0.8,
								}}
							>
								{line.text}
							</span>
						))}
					</div>
				)}
			</div>
		</div>
	);
}

function StatusMessage({ children }: { children: React.ReactNode }) {
	return (
		<div
			className="flex items-center justify-center h-20 px-4 text-center"
			style={{ color: "var(--fg-secondary)", fontSize: 12 }}
		>
			<div>{children}</div>
		</div>
	);
}

import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-shell", () => ({ open: vi.fn() }));
// `handleRefresh` also re-runs the batch workspace summary (the recovery path
// for a `git remote add` made in a terminal), and workspaceGitStore reaches for
// `workspacesApi` — both must be stubbed or the Refresh test fails on the mock
// rather than on the behaviour.
vi.mock("../../../lib/ipc", () => ({
	pr: {
		refresh: vi.fn().mockResolvedValue(undefined),
		markRead: vi.fn().mockResolvedValue(undefined),
	},
	git: { workspacesSummary: vi.fn().mockResolvedValue([]) },
	workspaces: { update: vi.fn().mockResolvedValue(undefined) },
}));

import { open } from "@tauri-apps/plugin-shell";
import { git, pr as prIpc } from "../../../lib/ipc";
import type { PullRequest } from "../../../lib/types";
import { usePrStore } from "../../../stores/prStore";
import { usePtyActivityStore } from "../../../stores/ptyActivityStore";
import { useSettingsStore } from "../../../stores/settingsStore";
import { useWorkspaceGitStore } from "../../../stores/workspaceGitStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import { PullRequestsSection } from "../PullRequestsSection";

const makePr = (number: number, repository: string): PullRequest => ({
	number,
	title: `PR ${number}`,
	url: `https://github.com/${repository}/pull/${number}`,
	author: "alice",
	createdAt: "2026-08-01T10:00:00Z",
	updatedAt: "2026-08-01T10:00:00Z",
	headRef: "feature",
	baseRef: "main",
	additions: 1,
	deletions: 0,
	reviewDecision: "",
	statusCheckRollup: "",
	isDraft: false,
	labels: [],
	repository,
	unreadThreadId: null,
});

/** The account-wide dataset the poller pushes: two profiles' worth of repos. */
const REVIEW = [makePr(1, "acme/web"), makePr(2, "other/thing")];
const MINE = [makePr(3, "acme/web"), makePr(4, "other/thing")];

function seed(overrides: Partial<ReturnType<typeof usePrStore.getState>> = {}) {
	usePrStore.setState({
		ghStatus: { available: true, authenticated: true },
		reviewRequested: REVIEW,
		mine: MINE,
		loading: false,
		error: null,
		notVisible: new Set<string>(),
		hosts: [],
		refreshing: false,
		activeRepoSlug: "acme/web",
		profileRepoSlugs: new Set(["acme/web"]),
		repoSlugsResolved: true,
		reviewView: "review-profile",
		myPrsView: "mine-profile",
		...overrides,
	});
}

describe("PullRequestsSection", () => {
	let container: HTMLDivElement;
	let root: ReturnType<typeof createRoot>;

	beforeEach(() => {
		vi.clearAllMocks();
		useSettingsStore.setState({ prPollEnabled: true });
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set(["ws-1"]) });
		useWorkspaceGitStore.setState({ repoSlugsById: { "ws-1": ["acme/web"] } });
		useWorkspaceStore.setState({
			workspaces: [
				// `tabs` is required even though nothing here reads it:
				// terminalManager's workspace-store subscription maps over it.
				// That subscription is armed by a module-load setTimeout, and
				// whether it goes live depends on whether the timer fires
				// before or after the workspaceStore ↔ terminalManager import
				// cycle finishes loading, so a missing `tabs` fails only some
				// runs.
				{ id: "ws-1", rootFolder: "/web", baseBranch: null, tabs: [] },
				// biome-ignore lint/suspicious/noExplicitAny: partial workspace fixture
			] as any,
		});
		seed();
		container = document.createElement("div");
		document.body.appendChild(container);
		root = createRoot(container);
	});

	afterEach(() => {
		act(() => root.unmount());
		container.remove();
		useSettingsStore.setState({ rightSidebarPrReviewShare: 0.5 });
	});

	const render = () => {
		act(() => root.render(<PullRequestsSection />));
	};
	const text = () => container.textContent ?? "";

	it("defaults to the Profile scope and shows only the profile's repos", () => {
		render();
		expect(text()).toContain("Review Requested (Profile)");
		expect(text()).toContain("My Open PRs (Profile)");
		// acme/web is in the profile; other/thing is not.
		expect(text()).toContain("PR 1");
		expect(text()).toContain("PR 3");
		expect(text()).not.toContain("PR 2");
		expect(text()).not.toContain("PR 4");
	});

	it("splits the two lists by a draggable divider weighted by the setting", () => {
		useSettingsStore.setState({ rightSidebarPrReviewShare: 0.7 });
		seed({ unreadError: "no notifications scope" });
		render();
		const divider = container.querySelector<HTMLElement>(
			'[style*="row-resize"]',
		);
		expect(divider).not.toBeNull();
		const review = divider?.previousElementSibling as HTMLElement;
		const mine = divider?.nextElementSibling as HTMLElement;
		expect(review.textContent).toContain("Review Requested");
		expect(mine.textContent).toContain("My Open PRs");
		expect(review.style.flex).toMatch(/^0\.7 1 0%/);
		expect(mine.style.flex).toMatch(/^0\.3\d* 1 0%/);
		// The footer sits outside the divider's parent, so the drag fraction
		// maps onto the two lists alone.
		expect(text()).toContain("Unread markers unavailable");
		expect(divider?.parentElement?.textContent).not.toContain(
			"Unread markers unavailable",
		);
	});

	it("shows everything in the All scope", () => {
		seed({ reviewView: "review-all", myPrsView: "mine-all" });
		render();
		expect(text()).toContain("PR 2");
		expect(text()).toContain("PR 4");
	});

	it("says so — rather than widening — when the profile has no repositories", () => {
		seed({ profileRepoSlugs: new Set(), repoSlugsResolved: true });
		render();
		expect(text()).toContain("No GitHub repositories in this profile");
		expect(text()).not.toContain("PR 1");
		expect(text()).not.toContain("PR 2");
	});

	it("waits rather than claiming the profile is empty while resolving", () => {
		seed({ profileRepoSlugs: new Set(), repoSlugsResolved: false });
		render();
		expect(text()).toContain("Loading repositories");
		expect(text()).not.toContain("No GitHub repositories in this profile");
	});

	it("Refresh re-polls PRs and re-scans the workspaces' remotes", async () => {
		render();
		const refresh = Array.from(container.querySelectorAll("button")).find(
			(b) => b.getAttribute("title") === "Refresh",
		);
		await act(async () => {
			refresh?.click();
		});
		expect(prIpc.refresh).toHaveBeenCalled();
		// The recovery path for a `git remote add` made in a terminal: without
		// this, a new remote stays invisible to the Profile scope until relaunch.
		expect(git.workspacesSummary).toHaveBeenCalledWith([
			{ workspaceId: "ws-1", cwd: "/web", baseBranch: null },
		]);
	});

	describe("Unread PRs", () => {
		const unreadReview = [
			{ ...makePr(1, "acme/web"), unreadThreadId: "901" },
			makePr(5, "acme/web"),
		];

		it("counts unread PRs in the header and marks the row", () => {
			seed({ reviewRequested: unreadReview });
			render();
			expect(text()).toContain("2 · 1 unread");
			expect(container.querySelectorAll('[aria-label="Unread"]').length).toBe(
				1,
			);
		});

		it("shows no unread count when everything is read", () => {
			render();
			expect(text()).not.toContain("unread");
		});

		it("opening an unread PR clears its marker and marks it read", () => {
			seed({ reviewRequested: unreadReview });
			render();
			const openBtn = container.querySelector(
				'button[title="Open in browser"]',
			) as HTMLButtonElement;
			act(() => openBtn.click());
			expect(open).toHaveBeenCalledWith("https://github.com/acme/web/pull/1");
			expect(prIpc.markRead).toHaveBeenCalledWith("901", null);
			expect(container.querySelector('[aria-label="Unread"]')).toBeNull();
			expect(text()).not.toContain("unread");
		});

		it("opening a read PR does not call markRead", () => {
			render();
			const openBtn = container.querySelector(
				'button[title="Open in browser"]',
			) as HTMLButtonElement;
			act(() => openBtn.click());
			expect(prIpc.markRead).not.toHaveBeenCalled();
		});

		it("shows a quiet note when the markers could not be fetched", () => {
			seed({ unreadError: "HTTP 403" });
			render();
			expect(text()).toContain("Unread markers unavailable");
			// The lists themselves are unaffected.
			expect(text()).toContain("PR 1");
		});

		it("shows no note when the markers loaded", () => {
			seed({ unreadError: null });
			render();
			expect(text()).not.toContain("Unread markers unavailable");
		});
	});

	it("offers all three scopes when a workspace is opened", () => {
		render();
		const button = Array.from(container.querySelectorAll("button")).find((b) =>
			b.textContent?.includes("Review Requested"),
		);
		act(() => button?.click());
		const labels = Array.from(container.querySelectorAll("button")).map(
			(b) => b.textContent ?? "",
		);
		expect(labels).toContain("Review Requested (Profile)");
		expect(labels).toContain("Review Requested (All)");
		expect(labels).toContain("Review Requested (Repo)");
	});

	describe("with no Opened workspaces", () => {
		beforeEach(() => {
			usePtyActivityStore.setState({ openedWorkspaceIds: new Set() });
		});

		it("degrades a stored Repo preference to Profile, not All", () => {
			seed({ reviewView: "review-repo", myPrsView: "mine-repo" });
			render();
			expect(text()).toContain("Review Requested (Profile)");
			// Still filtered — degrading must not dump the account-wide list.
			expect(text()).not.toContain("PR 2");
			// The stored preference itself is untouched.
			expect(usePrStore.getState().reviewView).toBe("review-repo");
		});

		it("drops Repo from the dropdown but keeps it interactive", () => {
			render();
			const button = Array.from(container.querySelectorAll("button")).find(
				(b) => b.textContent?.includes("Review Requested"),
			);
			expect(button?.hasAttribute("disabled")).toBe(false);
			act(() => button?.click());
			const labels = Array.from(container.querySelectorAll("button")).map(
				(b) => b.textContent ?? "",
			);
			expect(labels).toContain("Review Requested (Profile)");
			expect(labels).toContain("Review Requested (All)");
			expect(labels).not.toContain("Review Requested (Repo)");
		});
	});

	describe("PRs on a Host (ADR-0095)", () => {
		const SOURCE = {
			hostId: "box",
			hostName: "build-box",
			account: "buildbot",
		};
		const hostPr = (
			number: number,
			repository: string,
			extra: Partial<PullRequest> = {},
		) => ({
			...makePr(number, repository),
			source: SOURCE,
			...extra,
		});
		const hostState = (extra: Record<string, unknown> = {}) => ({
			hostId: "box",
			hostName: "build-box",
			connected: true,
			ghAvailable: true,
			ghAuthenticated: true,
			account: "buildbot",
			mac: false,
			error: null,
			visibleRepositories: ["acme/lib"],
			...extra,
		});
		const withHostWorkspace = (hostId: string | null = "box") => {
			useWorkspaceStore.setState({
				workspaces: [
					{ id: "ws-1", rootFolder: "/web", baseBranch: null, tabs: [] },
					{
						id: "ws-h",
						rootFolder: "/srv/lib",
						baseBranch: null,
						tabs: [],
						...(hostId ? { joined: { hostId } } : {}),
					},
					// biome-ignore lint/suspicious/noExplicitAny: partial workspace fixture
				] as any,
			});
			useWorkspaceGitStore.setState({
				repoSlugsById: { "ws-1": ["acme/web"], "ws-h": ["acme/lib"] },
				repoSlugsUnknown: new Set<string>(),
			});
		};

		it("labels a Host-account PR with the Host, account on hover", () => {
			withHostWorkspace();
			seed({
				reviewRequested: [hostPr(7, "acme/lib")],
				mine: [],
				profileRepoSlugs: new Set(["acme/web", "acme/lib"]),
				notVisible: new Set(["acme/lib"]),
				hosts: [hostState() as never],
			});
			render();
			expect(text()).toContain("PR 7");
			const label = container.querySelector(
				'[data-testid="pr-host-label"]',
			) as HTMLElement;
			expect(label?.textContent).toBe("build-box");
			expect(label?.getAttribute("title")).toBe(
				"Found with buildbot on build-box",
			);
		});

		it("opens a Host-account unread PR through that Host's account", () => {
			withHostWorkspace();
			seed({
				reviewRequested: [hostPr(7, "acme/lib", { unreadThreadId: "77" })],
				mine: [],
				profileRepoSlugs: new Set(["acme/web", "acme/lib"]),
				notVisible: new Set(["acme/lib"]),
				hosts: [hostState() as never],
			});
			render();
			const openBtn = container.querySelector(
				'button[title="Open in browser"]',
			) as HTMLButtonElement;
			act(() => openBtn.click());
			expect(prIpc.markRead).toHaveBeenCalledWith("77", "box");
		});

		it("shows the Profile not-visible line, with names on hover", () => {
			withHostWorkspace();
			seed({
				reviewRequested: [],
				mine: [],
				profileRepoSlugs: new Set(["acme/web", "acme/lib"]),
				notVisible: new Set(["acme/web", "acme/lib"]),
				hosts: [hostState({ visibleRepositories: [] }) as never],
			});
			render();
			expect(text()).toContain("2 repositories not visible");
			const line = Array.from(container.querySelectorAll("span")).find((s) =>
				s.textContent?.includes("not visible"),
			);
			expect(line?.getAttribute("title")).toBe("acme/web, acme/lib");
			// Also under an empty list.
			expect(text()).toContain("No pull requests");
		});

		it("says this computer's account cannot see a local repository in Repo view", () => {
			seed({
				reviewView: "review-repo",
				myPrsView: "mine-repo",
				reviewRequested: [],
				mine: [],
				notVisible: new Set(["acme/web"]),
			});
			render();
			expect(text()).toContain("Your GitHub account cannot see acme/web.");
		});

		it("says neither account can see it in Repo view on a Host", () => {
			withHostWorkspace();
			useWorkspaceStore.setState({ activeWorkspaceId: "ws-h" });
			usePrStore.getState().setActiveRepoSlug("acme/lib");
			seed({
				reviewView: "review-repo",
				myPrsView: "mine-repo",
				reviewRequested: [],
				mine: [],
				activeRepoSlug: "acme/lib",
				profileRepoSlugs: new Set(["acme/web", "acme/lib"]),
				notVisible: new Set(["acme/lib"]),
				hosts: [hostState({ visibleRepositories: [] }) as never],
			});
			render();
			expect(text()).toContain(
				"Neither your GitHub account nor the one on build-box can see acme/lib.",
			);
		});

		it("keeps an offline Host's last PRs with the offline note", () => {
			withHostWorkspace();
			seed({
				reviewRequested: [hostPr(7, "acme/lib")],
				mine: [],
				profileRepoSlugs: new Set(["acme/web", "acme/lib"]),
				notVisible: new Set(["acme/lib"]),
				hosts: [hostState({ connected: false }) as never],
			});
			render();
			expect(text()).toContain("PR 7");
			expect(text()).toContain(
				"build-box is not connected. Its pull requests may be out of date.",
			);
		});

		it("lists a Host's PRs when this computer's gh is not signed in", () => {
			withHostWorkspace();
			seed({
				ghStatus: { available: true, authenticated: false },
				reviewRequested: [hostPr(7, "acme/lib")],
				mine: [hostPr(8, "acme/lib")],
				profileRepoSlugs: new Set(["acme/web", "acme/lib"]),
				notVisible: new Set(["acme/lib"]),
				hosts: [hostState() as never],
			});
			render();
			expect(text()).toContain("PR 7");
			expect(text()).toContain("PR 8");
			expect(text()).not.toContain("gh not authenticated");
		});

		it("shows the Host's unread-markers note", () => {
			withHostWorkspace();
			seed({
				reviewRequested: [hostPr(7, "acme/lib")],
				mine: [hostPr(8, "acme/lib")],
				profileRepoSlugs: new Set(["acme/web", "acme/lib"]),
				notVisible: new Set(["acme/lib"]),
				hosts: [
					hostState({
						unreadError: "Your GitHub token can't read notifications.",
					}) as never,
				],
			});
			render();
			expect(text()).toContain("Unread markers unavailable");
			const note = Array.from(container.querySelectorAll("div")).find((d) =>
				d.getAttribute("title")?.includes("can't read notifications"),
			);
			expect(note).toBeDefined();
		});

		it("keeps the gh message when nothing is shown at all", () => {
			seed({
				ghStatus: { available: true, authenticated: false },
				reviewRequested: [],
				mine: [],
			});
			render();
			expect(text()).toContain("gh not authenticated");
		});
	});
});

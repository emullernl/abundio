import { describe, expect, it } from "vitest";
import {
	hostCheck,
	mainRepositories,
	type PrNoticeFacts,
	prNotices,
	windowRepositories,
	workspaceHostId,
} from "../prHostScope";
import type { HostPrState, PullRequest, WindowRepository } from "../types";

const localGh = { available: true, authenticated: true };

function host(overrides: Partial<HostPrState> = {}): HostPrState {
	return {
		hostId: "box",
		hostName: "build-box",
		connected: true,
		ghAvailable: true,
		ghAuthenticated: true,
		account: "buildbot",
		mac: false,
		error: null,
		visibleRepositories: [],
		...overrides,
	};
}

function pr(overrides: Partial<PullRequest> = {}): PullRequest {
	return {
		number: 1,
		title: "PR 1",
		url: "https://github.com/acme/app/pull/1",
		author: "alice",
		createdAt: "",
		updatedAt: "",
		headRef: "feat",
		baseRef: "main",
		additions: 0,
		deletions: 0,
		reviewDecision: "",
		statusCheckRollup: "",
		isDraft: false,
		labels: [],
		repository: "acme/app",
		unreadThreadId: null,
		...overrides,
	};
}

function facts(overrides: Partial<PrNoticeFacts> = {}): PrNoticeFacts {
	return {
		scope: "repo",
		windowRepos: [{ repository: "acme/app", hostId: null, main: true }],
		activeRepoSlug: "acme/app",
		activeHostId: null,
		hosts: [],
		notVisible: new Set(["acme/app"]),
		localGh,
		prs: [],
		...overrides,
	};
}

const repo = (
	repository: string,
	hostId: string | null,
	main = true,
): WindowRepository => ({ repository, hostId, main });

describe("windowRepositories", () => {
	it("gives every Workspace's repositories its Host and main flag", () => {
		const list = windowRepositories(
			[{ id: "local" }, { id: "joined", joined: { hostId: "box" } }],
			{
				local: ["me/app", "upstream/app"],
				joined: ["acme/lib", "fork/lib"],
			},
			null,
		);
		expect(list).toEqual([
			{ repository: "me/app", hostId: null, main: true },
			{ repository: "upstream/app", hostId: null, main: false },
			{ repository: "acme/lib", hostId: "box", main: true },
			{ repository: "fork/lib", hostId: "box", main: false },
		]);
	});

	it("puts a Remote Window's own Workspaces on its Host", () => {
		const list = windowRepositories(
			[{ id: "a" }],
			{ a: ["acme/app"] },
			"remote-host",
		);
		expect(list).toEqual([
			{ repository: "acme/app", hostId: "remote-host", main: true },
		]);
	});

	it("collapses duplicates and keeps main true if any Workspace's first", () => {
		const list = windowRepositories(
			[{ id: "a" }, { id: "b" }],
			{ a: ["me/app"], b: ["upstream/app", "me/app"] },
			null,
		);
		expect(list).toEqual([
			{ repository: "me/app", hostId: null, main: true },
			{ repository: "upstream/app", hostId: null, main: true },
		]);
	});

	it("keeps one repository on two different Hosts apart", () => {
		const list = windowRepositories(
			[{ id: "a" }, { id: "b", joined: { hostId: "box" } }],
			{ a: ["acme/app"], b: ["acme/app"] },
			null,
		);
		expect(list).toHaveLength(2);
		expect(list.map((r) => r.hostId)).toEqual([null, "box"]);
	});

	it("skips Workspaces whose repositories never resolved", () => {
		expect(
			windowRepositories(
				[{ id: "a" }, { id: "offline", joined: { hostId: "box" } }],
				{ a: ["me/app"] },
				null,
			),
		).toEqual([{ repository: "me/app", hostId: null, main: true }]);
	});
});

describe("mainRepositories", () => {
	it("keeps distinct main repositories and every Host they live on", () => {
		expect(
			mainRepositories([
				repo("acme/app", null),
				repo("acme/app", "box"),
				repo("acme/app", "other"),
				repo("acme/upstream", null, false),
				repo("acme/lib", "box"),
			]),
		).toEqual([
			{ repository: "acme/app", hostIds: [null, "box", "other"] },
			{ repository: "acme/lib", hostIds: ["box"] },
		]);
	});
});

describe("workspaceHostId", () => {
	it("uses a joined Host, else a Remote Window's Host, else none", () => {
		expect(workspaceHostId({ id: "a" }, null)).toBeNull();
		expect(workspaceHostId({ id: "a" }, "remote")).toBe("remote");
		expect(
			workspaceHostId({ id: "a", joined: { hostId: "box" } }, "remote"),
		).toBe("box");
	});
});

describe("hostCheck", () => {
	it("reports error before offline before gh state", () => {
		expect(
			hostCheck(host({ connected: false, error: "timed out" }), "acme/app"),
		).toEqual({ kind: "error", message: "timed out" });
		expect(hostCheck(host({ connected: false }), "acme/app")).toEqual({
			kind: "offline",
		});
		expect(hostCheck(host({ ghAvailable: false }), "acme/app")).toEqual({
			kind: "gh-missing",
		});
		expect(hostCheck(host({ ghAuthenticated: false }), "acme/app")).toEqual({
			kind: "gh-unauth",
		});
		expect(hostCheck(host(), "acme/app")).toEqual({ kind: "cannot-see" });
		expect(
			hostCheck(host({ visibleRepositories: ["acme/app"] }), "acme/app"),
		).toEqual({ kind: "see" });
		expect(hostCheck(undefined, "acme/app")).toEqual({ kind: "unknown" });
		// Unknown visibility is never "cannot see".
		expect(
			hostCheck(host({ unknownRepositories: ["acme/app"] }), "acme/app"),
		).toEqual({ kind: "unknown" });
		// Before a Host's first answer its `gh` state is not known either.
		expect(
			hostCheck(
				host({ answered: false, ghAvailable: false, ghAuthenticated: false }),
				"acme/app",
			),
		).toEqual({ kind: "unknown" });
	});
});

describe("prNotices — Repo view", () => {
	const onHost = (overrides: Partial<PrNoticeFacts> = {}) =>
		facts({
			windowRepos: [repo("acme/app", "box")],
			activeHostId: "box",
			hosts: [host()],
			...overrides,
		});

	it("says this computer's account cannot see a local repository", () => {
		expect(prNotices(facts()).block).toBe(
			"Your GitHub account cannot see acme/app.",
		);
	});

	it("shows nothing when the account sees it or the answer is unknown", () => {
		expect(prNotices(facts({ notVisible: new Set() })).block).toBeNull();
	});

	it("says neither account can see it when both cannot", () => {
		expect(
			prNotices(onHost({ hosts: [host({ visibleRepositories: [] })] })).block,
		).toBe(
			"Neither your GitHub account nor the one on build-box can see acme/app.",
		);
	});

	it("shows the Host's PRs when its account can see the repository", () => {
		expect(
			prNotices(
				onHost({
					hosts: [host({ visibleRepositories: ["acme/app"] })],
					prs: [
						pr({
							source: {
								hostId: "box",
								hostName: "build-box",
								account: "buildbot",
							},
						}),
					],
				}),
			),
		).toEqual({ block: null, lines: [] });
	});

	it("names installing gh on the Host when it is missing or signed out", () => {
		const missing = prNotices(
			onHost({ hosts: [host({ ghAvailable: false })] }),
		);
		expect(missing.block).toBe(
			"Your GitHub account cannot see acme/app. To use another account, install gh on build-box and run gh auth login there.",
		);
		const unauth = prNotices(
			onHost({ hosts: [host({ ghAuthenticated: false, mac: true })] }),
		);
		expect(unauth.block).toContain("install gh on build-box");
		expect(unauth.block).toContain(
			"On a Mac, gh may look signed out when used over SSH.",
		);
	});

	it("says the Host is offline instead of cannot-see", () => {
		const offline = prNotices(onHost({ hosts: [host({ connected: false })] }));
		expect(offline.block).toBe(
			"build-box is not connected. Its pull requests may be out of date.",
		);
		// With last known PRs shown, the note sits under the list.
		const withPrs = prNotices(
			onHost({
				hosts: [host({ connected: false })],
				prs: [
					pr({
						source: {
							hostId: "box",
							hostName: "build-box",
							account: "buildbot",
						},
					}),
				],
			}),
		);
		expect(withPrs.block).toBeNull();
		expect(withPrs.lines.map((l) => l.text)).toEqual([
			"build-box is not connected. Its pull requests may be out of date.",
		]);
	});

	it("shows a failed Host's error in the same place", () => {
		const failed = prNotices(onHost({ hosts: [host({ error: "timed out" })] }));
		expect(failed.block).toBe("Couldn't check build-box: timed out");
	});

	it("shows no cannot-see message when the Host's visibility is unknown", () => {
		expect(
			prNotices(
				onHost({
					hosts: [host({ unknownRepositories: ["acme/app"] })],
				}),
			).block,
		).toBeNull();
	});

	it("shows no gh-install message before the Host has answered", () => {
		expect(
			prNotices(
				onHost({
					hosts: [
						host({
							answered: false,
							ghAvailable: false,
							ghAuthenticated: false,
						}),
					],
				}),
			).block,
		).toBeNull();
	});

	it("leaves a local repository's gh-missing message to the gh status", () => {
		expect(
			prNotices(
				facts({
					localGh: { available: false, authenticated: false },
				}),
			).block,
		).toBeNull();
	});

	it("asks the Host's account when this computer's gh is missing", () => {
		const f = onHost({
			localGh: { available: false, authenticated: false },
			notVisible: new Set(),
			hosts: [host({ visibleRepositories: ["acme/app"] })],
		});
		expect(prNotices(f).block).toBeNull();
	});
});

describe("prNotices — Profile view", () => {
	const profileFacts = (overrides: Partial<PrNoticeFacts> = {}) =>
		facts({
			scope: "profile",
			activeRepoSlug: null,
			activeHostId: null,
			windowRepos: [repo("acme/app", null), repo("acme/lib", null)],
			notVisible: new Set(["acme/app", "acme/lib"]),
			...overrides,
		});

	it("counts distinct main repositories no account can see", () => {
		const n = prNotices(profileFacts());
		expect(n.lines).toEqual([
			{ text: "2 repositories not visible", title: "acme/app, acme/lib" },
		]);
	});

	it("uses the singular for one repository", () => {
		const n = prNotices(profileFacts({ notVisible: new Set(["acme/app"]) }));
		expect(n.lines[0].text).toBe("1 repository not visible");
	});

	it("does not count a non-main remote", () => {
		const n = prNotices(
			profileFacts({
				windowRepos: [
					repo("acme/app", null),
					repo("acme/upstream", null, false),
				],
				notVisible: new Set(["acme/app", "acme/upstream"]),
			}),
		);
		expect(n.lines[0].title).toBe("acme/app");
	});

	it("counts a Host repository when the Host's account sees it as visible", () => {
		const n = prNotices(
			profileFacts({
				windowRepos: [repo("acme/app", "box")],
				notVisible: new Set(["acme/app"]),
				hosts: [host({ visibleRepositories: ["acme/app"] })],
			}),
		);
		expect(n.lines).toEqual([]);
	});

	it("counts a Host repository when the Host also cannot see it", () => {
		const n = prNotices(
			profileFacts({
				windowRepos: [repo("acme/app", "box")],
				notVisible: new Set(["acme/app"]),
				hosts: [host({ visibleRepositories: [] })],
			}),
		);
		expect(n.lines[0].text).toBe("1 repository not visible");
	});

	it("does not count a Host that is offline or failed, and shows its line", () => {
		for (const h of [
			host({ connected: false }),
			host({ error: "timed out" }),
		]) {
			const n = prNotices(
				profileFacts({
					windowRepos: [repo("acme/app", "box")],
					notVisible: new Set(["acme/app"]),
					hosts: [h],
				}),
			);
			expect(n.lines.some((l) => l.text.includes("not visible"))).toBe(false);
			expect(n.lines).toHaveLength(1);
			expect(n.lines[0].text).toContain("build-box");
		}
	});

	it("shows the offline note for Host-account PRs that stay", () => {
		const n = prNotices(
			profileFacts({
				windowRepos: [repo("acme/app", "box")],
				notVisible: new Set(),
				hosts: [host({ connected: false })],
				prs: [
					pr({
						source: {
							hostId: "box",
							hostName: "build-box",
							account: "buildbot",
						},
					}),
				],
			}),
		);
		expect(n.lines.map((l) => l.text)).toEqual([
			"build-box is not connected. Its pull requests may be out of date.",
		]);
	});

	it("does not count a Host repository whose visibility is unknown", () => {
		const n = prNotices(
			profileFacts({
				windowRepos: [repo("acme/app", "box")],
				notVisible: new Set(["acme/app"]),
				hosts: [host({ unknownRepositories: ["acme/app"] })],
			}),
		);
		expect(n.lines).toEqual([]);
	});

	it("does not count a repository also on this computer while gh is not signed in", () => {
		// Signing in here might see it: no definite answer, so no not-visible
		// claim; the gh status message speaks for that case.
		const n = prNotices(
			profileFacts({
				localGh: { available: true, authenticated: false },
				windowRepos: [repo("acme/app", null), repo("acme/app", "box")],
				notVisible: new Set(),
				hosts: [host({ visibleRepositories: [] })],
			}),
		);
		expect(n.lines).toEqual([]);
	});

	it("uses the Host's account when this computer's gh is missing", () => {
		const seen = prNotices(
			profileFacts({
				localGh: { available: false, authenticated: false },
				windowRepos: [repo("acme/app", "box")],
				notVisible: new Set(),
				hosts: [host({ visibleRepositories: ["acme/app"] })],
			}),
		);
		expect(seen.lines).toEqual([]);
		const hidden = prNotices(
			profileFacts({
				localGh: { available: false, authenticated: false },
				windowRepos: [repo("acme/app", "box")],
				hosts: [host({ visibleRepositories: [] })],
			}),
		);
		expect(hidden.lines[0].text).toBe("1 repository not visible");
	});
});

describe("prNotices — All view", () => {
	it("has no not-visible line, only the note for Host-account PRs shown", () => {
		const n = prNotices(
			facts({
				scope: "all",
				activeRepoSlug: null,
				notVisible: new Set(["acme/app"]),
				hosts: [host({ connected: false })],
				prs: [
					pr({
						source: {
							hostId: "box",
							hostName: "build-box",
							account: "buildbot",
						},
					}),
				],
			}),
		);
		expect(n.block).toBeNull();
		expect(n.lines.map((l) => l.text)).toEqual([
			"build-box is not connected. Its pull requests may be out of date.",
		]);
		expect(
			prNotices(
				facts({
					scope: "all",
					activeRepoSlug: null,
					notVisible: new Set(["acme/app"]),
					hosts: [host({ connected: false })],
					prs: [],
				}),
			).lines,
		).toEqual([]);
	});
});

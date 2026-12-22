// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({
		label: "window-self",
		setTitle: vi.fn(() => Promise.resolve()),
	}),
}));

vi.mock("../../lib/ipc", () => ({
	profiles: {
		list: vi.fn(() =>
			Promise.resolve([
				{
					id: "p-default",
					name: "Default",
					position: 0,
					createdAt: 0,
					updatedAt: 0,
				},
				{
					id: "p-work",
					name: "Work",
					position: 1,
					createdAt: 0,
					updatedAt: 0,
				},
			]),
		),
		create: vi.fn((name: string) =>
			Promise.resolve({
				id: "p-new",
				name,
				position: 2,
				createdAt: 0,
				updatedAt: 0,
			}),
		),
		update: vi.fn(() => Promise.resolve()),
		delete: vi.fn(() => Promise.resolve()),
		reorder: vi.fn(() => Promise.resolve()),
		setActiveProfileId: vi.fn(() => Promise.resolve()),
		getActiveProfileForWindow: vi.fn(() => Promise.resolve(null)),
		getOwnershipMap: vi.fn(() => Promise.resolve({})),
	},
	windowSession: {
		focus: vi.fn(() => Promise.resolve()),
	},
	hostsApi: {
		remoteProfileForWindow: vi.fn(() => Promise.resolve(null)),
		serverProfiles: vi.fn(() =>
			Promise.resolve([
				{
					id: "p-default",
					name: "Server",
					position: 0,
					createdAt: 0,
					updatedAt: 0,
				},
			]),
		),
		setClientProfile: vi.fn(() => Promise.resolve()),
	},
	listenToThisWindow: vi.fn(() => Promise.resolve(() => {})),
}));

import {
	hostsApi,
	profiles as profilesApi,
	windowSession,
} from "../../lib/ipc";
import { useProfileStore } from "../profileStore";
import { usePtyActivityStore } from "../ptyActivityStore";
import { useWorkspaceStore } from "../workspaceStore";

beforeEach(() => {
	vi.clearAllMocks();
	useProfileStore.setState({
		profiles: [],
		activeProfileId: null,
		profilesLoaded: false,
		ownershipMap: {},
	});
	// Reset the mock for getActiveProfileForWindow before each test so its
	// per-test override (mockResolvedValueOnce) doesn't leak between tests.
	vi.mocked(profilesApi.getActiveProfileForWindow).mockResolvedValue(null);
	vi.mocked(profilesApi.getOwnershipMap).mockResolvedValue({});
});

describe("loadProfiles", () => {
	it("falls back to first profile when Rust has no entry for this window", async () => {
		await useProfileStore.getState().loadProfiles();
		const state = useProfileStore.getState();
		expect(state.profiles).toHaveLength(2);
		expect(state.profilesLoaded).toBe(true);
		expect(state.activeProfileId).toBe("p-default");
		expect(profilesApi.setActiveProfileId).toHaveBeenCalledWith("p-default");
	});

	it("uses the Rust-assigned profile id when present", async () => {
		vi.mocked(profilesApi.getActiveProfileForWindow).mockResolvedValueOnce(
			"p-work",
		);
		await useProfileStore.getState().loadProfiles();
		expect(useProfileStore.getState().activeProfileId).toBe("p-work");
	});

	it("falls back to first profile when Rust's id is stale (profile deleted)", async () => {
		vi.mocked(profilesApi.getActiveProfileForWindow).mockResolvedValueOnce(
			"p-deleted",
		);
		await useProfileStore.getState().loadProfiles();
		expect(useProfileStore.getState().activeProfileId).toBe("p-default");
	});

	it("skips other-window-owned profiles but keeps our own stale entry as a candidate", async () => {
		// No Rust id for us; the ownership map shows p-default held by another
		// window and p-work held by US (a stale id we're about to overwrite).
		vi.mocked(profilesApi.getOwnershipMap).mockResolvedValueOnce({
			"p-default": "window-other",
			"p-work": "window-self",
		});
		await useProfileStore.getState().loadProfiles();
		// p-default is taken by another window; p-work is ours, so it's the
		// valid fallback. The old always-true filter wrongly classified p-work
		// as taken and fell through to the other-owned p-default.
		expect(useProfileStore.getState().activeProfileId).toBe("p-work");
	});

	it("populates ownershipMap from Rust", async () => {
		vi.mocked(profilesApi.getOwnershipMap).mockResolvedValueOnce({
			"p-work": "window-2",
		});
		await useProfileStore.getState().loadProfiles();
		expect(useProfileStore.getState().ownershipMap).toEqual({
			"p-work": "window-2",
		});
	});
});

describe("setActiveProfileIdLocal", () => {
	it("updates local state and pushes to Rust", async () => {
		useProfileStore.setState({ activeProfileId: "p-default" });
		await useProfileStore.getState().setActiveProfileIdLocal("p-work");
		expect(useProfileStore.getState().activeProfileId).toBe("p-work");
		expect(profilesApi.setActiveProfileId).toHaveBeenCalledWith("p-work");
	});

	it("no-ops when target id equals current id", async () => {
		useProfileStore.setState({ activeProfileId: "p-default" });
		await useProfileStore.getState().setActiveProfileIdLocal("p-default");
		expect(profilesApi.setActiveProfileId).not.toHaveBeenCalled();
	});
});

describe("refreshOwnershipMap", () => {
	it("fetches and stores the ownership map", async () => {
		vi.mocked(profilesApi.getOwnershipMap).mockResolvedValueOnce({
			"p-default": "main",
			"p-work": "window-xyz",
		});
		await useProfileStore.getState().refreshOwnershipMap();
		expect(useProfileStore.getState().ownershipMap).toEqual({
			"p-default": "main",
			"p-work": "window-xyz",
		});
	});
});

describe("createProfile", () => {
	it("appends the created profile to the store list", async () => {
		useProfileStore.setState({
			profiles: [
				{
					id: "p-default",
					name: "Default",
					position: 0,
					createdAt: 0,
					updatedAt: 0,
				},
			],
		});
		await useProfileStore.getState().createProfile("Personal");
		const list = useProfileStore.getState().profiles;
		expect(list).toHaveLength(2);
		expect(list[1].name).toBe("Personal");
	});
});

describe("refreshProfiles", () => {
	it("pulls the latest list from Rust and stores it", async () => {
		useProfileStore.setState({
			profiles: [
				{
					id: "p-default",
					name: "Default",
					position: 0,
					createdAt: 0,
					updatedAt: 0,
				},
			],
			activeProfileId: "p-default",
		});
		vi.mocked(profilesApi.list).mockResolvedValueOnce([
			{
				id: "p-default",
				name: "Renamed",
				position: 0,
				createdAt: 0,
				updatedAt: 1,
			},
			{ id: "p-work", name: "Work", position: 1, createdAt: 0, updatedAt: 0 },
		]);
		await useProfileStore.getState().refreshProfiles();
		const list = useProfileStore.getState().profiles;
		expect(list).toHaveLength(2);
		expect(list[0].name).toBe("Renamed");
	});

	it("is a no-op when the IPC list call rejects", async () => {
		const initial = [
			{
				id: "p-default",
				name: "Default",
				position: 0,
				createdAt: 0,
				updatedAt: 0,
			},
		];
		useProfileStore.setState({
			profiles: initial,
			activeProfileId: "p-default",
		});
		vi.mocked(profilesApi.list).mockRejectedValueOnce(new Error("boom"));
		await useProfileStore.getState().refreshProfiles();
		expect(useProfileStore.getState().profiles).toEqual(initial);
	});
});

describe("deleteProfile", () => {
	it("removes the profile from the store list", async () => {
		useProfileStore.setState({
			profiles: [
				{
					id: "p-default",
					name: "Default",
					position: 0,
					createdAt: 0,
					updatedAt: 0,
				},
				{
					id: "p-work",
					name: "Work",
					position: 1,
					createdAt: 0,
					updatedAt: 0,
				},
			],
		});
		await useProfileStore.getState().deleteProfile("p-work");
		const list = useProfileStore.getState().profiles;
		expect(list).toHaveLength(1);
		expect(list[0].id).toBe("p-default");
	});
});

describe("switchProfile", () => {
	const closeWorkspace = vi.fn(() => Promise.resolve("ended" as const));
	const loadWorkspaces = vi.fn(() => Promise.resolve());

	beforeEach(() => {
		closeWorkspace.mockClear();
		loadWorkspaces.mockClear();
		useWorkspaceStore.setState({ closeWorkspace, loadWorkspaces });
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set(["ws-1"]) });
		useProfileStore.setState({ activeProfileId: "p-default" });
	});

	it("claims the profile in Rust, closes opened workspaces and swaps", async () => {
		// Claim must come first: closing workspaces before a refused claim
		// would lose them for nothing.
		const order: string[] = [];
		vi.mocked(profilesApi.setActiveProfileId).mockImplementationOnce(
			async () => {
				order.push("claim");
			},
		);
		closeWorkspace.mockImplementationOnce(async () => {
			order.push("close");
			return "ended" as const;
		});
		await useProfileStore.getState().switchProfile("p-work");
		expect(order).toEqual(["claim", "close"]);
		expect(profilesApi.setActiveProfileId).toHaveBeenCalledWith("p-work");
		// Closed but kept on the old Profile's restore list (ADR-0052).
		expect(closeWorkspace).toHaveBeenCalledWith("ws-1", { forget: false });
		expect(loadWorkspaces).toHaveBeenCalled();
		expect(useProfileStore.getState().activeProfileId).toBe("p-work");
	});

	it("forgets what was kept running elsewhere in the old Profile (ADR-0097)", async () => {
		const { noteKept, takeKept } = await import("../../lib/keptWorkspaces");
		closeWorkspace.mockImplementationOnce(async () => {
			noteKept("ws-1");
			return "ended" as const;
		});
		await useProfileStore.getState().switchProfile("p-work");
		expect(takeKept("ws-1")).toBe(false);
	});

	// Another Window got there first (e.g. while this one's confirm dialog was
	// up): Rust refuses, and this Window must keep its workspaces and profile.
	it("changes nothing when Rust refuses the claim", async () => {
		vi.mocked(profilesApi.setActiveProfileId).mockRejectedValueOnce(
			new Error("already open in window main"),
		);
		vi.mocked(profilesApi.getOwnershipMap).mockResolvedValueOnce({
			"p-work": "main",
		});
		await useProfileStore.getState().switchProfile("p-work");
		expect(closeWorkspace).not.toHaveBeenCalled();
		expect(loadWorkspaces).not.toHaveBeenCalled();
		expect(useProfileStore.getState().activeProfileId).toBe("p-default");
		expect(useProfileStore.getState().ownershipMap).toEqual({
			"p-work": "main",
		});
		expect(windowSession.focus).toHaveBeenCalledWith("main");
	});

	// A failure that is not an ownership conflict must not end as a silent
	// no-op after the confirm dialog has already closed.
	it("rethrows a claim failure that is not an ownership conflict", async () => {
		const failure = new Error("ipc down");
		vi.mocked(profilesApi.setActiveProfileId).mockRejectedValueOnce(failure);
		const logged = vi.spyOn(console, "error").mockImplementation(() => {});
		await expect(
			useProfileStore.getState().switchProfile("p-work"),
		).rejects.toBe(failure);
		expect(logged).toHaveBeenCalled();
		expect(windowSession.focus).not.toHaveBeenCalled();
		expect(closeWorkspace).not.toHaveBeenCalled();
		expect(useProfileStore.getState().activeProfileId).toBe("p-default");
		logged.mockRestore();
	});
});

describe("a Window on a remote Host", () => {
	beforeEach(() => {
		useProfileStore.setState({
			profiles: [],
			activeProfileId: null,
			profilesLoaded: false,
			ownershipMap: {},
			remote: null,
			remoteError: null,
		});
		vi.mocked(profilesApi.setActiveProfileId).mockClear();
	});

	it("shows its Host's Profile and never claims a local one", async () => {
		const remote = {
			hostId: "h",
			hostName: "build-box",
			profileId: "p-default",
			profileName: "Server",
		};
		vi.mocked(hostsApi.remoteProfileForWindow).mockResolvedValueOnce(remote);
		await useProfileStore.getState().loadProfiles();
		const s = useProfileStore.getState();
		expect(s.remote).toEqual(remote);
		expect(s.activeProfileId).toBe("p-default");
		expect(s.profiles.map((p) => p.name)).toEqual(["Server"]);
		expect(hostsApi.setClientProfile).toHaveBeenCalledWith("p-default");
		// The local default has the same id: it must not be claimed.
		expect(profilesApi.setActiveProfileId).not.toHaveBeenCalled();
	});

	it("waits for its Host when it is not connected yet", async () => {
		vi.mocked(hostsApi.remoteProfileForWindow).mockResolvedValueOnce({
			hostId: "h",
			hostName: "build-box",
			profileId: "p-default",
			profileName: "Server",
		});
		vi.mocked(hostsApi.serverProfiles).mockRejectedValueOnce(
			"not connected to h",
		);
		await useProfileStore.getState().loadProfiles();
		const s = useProfileStore.getState();
		expect(s.remoteError).toContain("not connected");
		expect(s.activeProfileId).toBe("p-default");
		expect(profilesApi.setActiveProfileId).not.toHaveBeenCalled();
	});
});

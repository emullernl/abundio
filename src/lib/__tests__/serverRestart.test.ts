// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
	news: null as unknown,
	claims: 0,
	notifies: 0,
	mayNotify: true,
	focused: true,
	onFocus: null as ((f: boolean) => void) | null,
	onChanged: null as ((from?: string) => void) | null,
	popped: [] as string[],
}));
vi.mock("../ipc", async (original) => ({
	...(await original<object>()),
	serverRestart: {
		get: async () => h.news,
		claim: async () => {
			h.claims++;
			const taken = h.news;
			h.news = null;
			return taken;
		},
		notify: async () => {
			h.notifies++;
			return h.mayNotify;
		},
		onChanged: async (cb: (from?: string) => void) => {
			h.onChanged = cb;
			return () => {};
		},
	},
}));
vi.mock("../popUp", () => ({ popUp: (text: string) => h.popped.push(text) }));
vi.mock("../windowFocus", async (original) => ({
	...(await original<object>()),
	isAppWindowFocused: () => h.focused,
	addWindowFocusListener: (l: (f: boolean) => void) => {
		h.onFocus = l;
		return () => {};
	},
}));

import { useJoinedStore } from "../../stores/joinedStore";
import { useProfileStore } from "../../stores/profileStore";
import { useServerRestartStore } from "../../stores/serverRestartStore";
import type { ServerRestart } from "../ipc";
import {
	FOCUSED_FIRST_MS,
	notStartedText,
	restartNotification,
	restartTitle,
	splitNeedsYou,
	startRestartNews,
	tellOfRestart,
} from "../serverRestart";

const AT = new Date(2026, 5, 3, 3, 12).getTime();
const need = (paneId: string, profileId: string) => ({
	paneId,
	workspaceId: "w",
	workspaceName: "App",
	profileId,
	profileName: `Profile ${profileId}`,
	name: "Claude 1",
	why: "Was waiting.",
});
const restart = (over: Partial<ServerRestart> = {}): ServerRestart => ({
	id: "r1",
	at: AT,
	phase: "done",
	cameBack: 5,
	continued: 2,
	needsYou: [need("p1", "a")],
	notStarted: [],
	retrying: [],
	crashLimit: false,
	notified: false,
	...over,
});
const api = (over: object = {}) => ({
	workspaceId: "w",
	workspaceName: "api",
	profileId: "a",
	profileName: "A",
	agents: 2,
	why: "its folder is missing (/api)",
	...over,
});

describe("what the user reads", () => {
	it("says what came back, went on and needs them", () => {
		const text = restartTitle("build-box", restart(), AT + 1000);
		expect(text).toMatch(
			/^build-box restarted at .*12.*\. 5 agents came back, 2 continued their work, 1 needs you\.$/,
		);
		expect(
			restartTitle(
				"b",
				restart({ cameBack: 1, continued: 0, needsYou: [] }),
				AT,
			),
		).toMatch(/\. 1 agent came back\.$/);
	});

	it("names the day when it was not today, and a crash loop", () => {
		const text = restartTitle(
			"b",
			restart({ cameBack: 0, continued: 0, crashLimit: true }),
			AT + 3 * 86_400_000,
		);
		expect(text).toMatch(
			/ on .*3.*\. It stopped unexpectedly.* 1 needs you\.$/,
		);
	});

	it("lists only the panes of the Profiles this Window shows", () => {
		const r = restart({
			needsYou: [need("p1", "a"), need("p2", "b"), need("p3", "b")],
		});
		const { here, elsewhere } = splitNeedsYou(r, new Set(["a"]));
		expect(here.map((n) => n.paneId)).toEqual(["p1"]);
		expect(elsewhere).toEqual([
			{ profileId: "b", profileName: "Profile b", count: 2 },
		]);
	});

	it("joins the notification with the open flags", () => {
		const r = restart({ notStarted: [api()] });
		expect(restartNotification("b", r, "Claude 2: look", AT)).toMatch(
			/1 needs you\. 2 agents did not start\. Claude 2: look$/,
		);
		expect(notStartedText(api(), false)).toBe(
			"api: 2 agents did not start, its folder is missing (/api).",
		);
	});
});

describe("telling of it", () => {
	const flags = { text: "Claude 2: look", show: vi.fn() };
	const notices = () =>
		useServerRestartStore.getState().notices.map((n) => n.restart.id);
	const settle = () => vi.advanceTimersByTimeAsync(FOCUSED_FIRST_MS + 10);

	beforeEach(() => {
		vi.useFakeTimers();
		Object.assign(h, {
			news: restart(),
			claims: 0,
			notifies: 0,
			mayNotify: true,
			focused: true,
			popped: [],
		});
		flags.show.mockClear();
		sessionStorage.clear();
		useServerRestartStore.setState({ notices: [] });
		useJoinedStore.setState({ entries: [], links: {} });
		useProfileStore.setState({
			remote: {
				hostId: "h1",
				hostName: "build-box",
				profileId: "a",
			} as never,
		});
		startRestartNews();
	});

	it("shows the notice in a focused Window, and the flags on their own", async () => {
		tellOfRestart(null, flags);
		await settle();
		expect(notices()).toEqual(["r1"]);
		expect([h.popped.length, flags.show.mock.calls.length]).toEqual([0, 1]);
		// It outlives a reload, and goes when closed.
		expect(sessionStorage.getItem("abundio-restart-notices")).toContain("r1");
		useServerRestartStore.getState().close("r1");
		expect(sessionStorage.getItem("abundio-restart-notices")).toBe("[]");
	});

	it("pops one notification when nobody looks, and claims it later", async () => {
		h.focused = false;
		tellOfRestart(null, flags);
		await settle();
		expect(h.popped).toHaveLength(1);
		expect(h.popped[0]).toContain("Claude 2: look");
		expect(flags.show).not.toHaveBeenCalled();
		expect([notices(), h.claims]).toEqual([[], 0]);
		h.focused = true;
		h.onFocus?.(true);
		await settle();
		expect(notices()).toEqual(["r1"]);
	});

	it("shows only the flags when another Client notified first", async () => {
		h.focused = false;
		h.mayNotify = false;
		tellOfRestart(null, flags);
		await settle();
		expect(h.popped).toEqual([]);
		expect(flags.show).toHaveBeenCalledTimes(1);
	});

	it("waits while Agents are being started, flags and all", async () => {
		h.focused = false;
		h.news = restart({ phase: "starting" });
		tellOfRestart(null, flags);
		await settle();
		expect([h.popped.length, flags.show.mock.calls.length]).toEqual([0, 0]);
		h.news = restart();
		h.onChanged?.("h1");
		await settle();
		expect(h.popped).toHaveLength(1);
		expect(h.popped[0]).toContain("Claude 2: look");
	});

	it("hears a Joined profile's Host by its own name, and no other", async () => {
		useJoinedStore.setState({
			entries: [
				{
					hostId: "h2",
					hostName: "other-box",
					remoteProfileId: "b",
					remoteProfileName: "B",
					lastSeenMs: null,
				},
			],
			links: { h2: { state: "online" } },
		});
		h.onChanged?.("h3");
		h.onChanged?.("h2");
		await settle();
		const shown = useServerRestartStore.getState().notices;
		expect(shown.map((n) => [n.hostId, n.hostName])).toEqual([
			["h2", "other-box"],
		]);
	});

	it("asks nothing of this computer's own terminals", async () => {
		useProfileStore.setState({ remote: null });
		tellOfRestart(null, flags);
		await settle();
		expect([notices(), h.claims]).toEqual([[], 0]);
		expect(flags.show).toHaveBeenCalledTimes(1);
	});
});

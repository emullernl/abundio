// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const closes: [string, string, unknown][] = [];
const restarts: [string, string, string][] = [];
const provisions: unknown[] = [];
let failClose = false;
let failRestart = false;
/** What was sent to a Host by name: `[host, command, args]`. */
const hostCalls: [string, string, Record<string, unknown>][] = [];
let hostSettings: Record<string, HostSettings> = {};
/** Hosts whose settings this Window read again. */
const reloaded: string[] = [];
let onOffer: (e: unknown) => void = () => {};
let onClosed: (e: unknown) => void = () => {};

vi.mock("../ipc", async (importOriginal) => {
	const real = await importOriginal<typeof import("../ipc")>();
	return {
		...real,
		watchOfferApi: {
			onOffer: async (cb: typeof onOffer) => {
				onOffer = cb;
				return () => {};
			},
			onClosed: async (cb: typeof onClosed) => {
				onClosed = cb;
				return () => {};
			},
			close: async (paneId: string, agentId: string, opts: unknown) => {
				if (failClose) throw new Error("connection lost");
				closes.push([paneId, agentId, opts]);
			},
		},
		listen: async () => () => {},
		joinedApi: {
			...real.joinedApi,
			callOn: async (
				host: string,
				command: string,
				args: Record<string, unknown>,
			) => {
				if (command === "host_settings_get") return hostSettings[host];
				hostCalls.push([host, command, args]);
				if (command === "host_settings_set")
					hostSettings[host] = args.settings as HostSettings;
				return null;
			},
		},
		agentHooks: {
			...real.agentHooks,
			provision: async (enabled: boolean, ids: string[]) => {
				provisions.push([enabled, ids]);
			},
		},
		agentSkill: {
			...real.agentSkill,
			provision: async () => {},
		},
	};
});
vi.mock("../paneRestart", () => ({
	restartPaneWithAgent: async (
		paneId: string,
		agentId: string,
		cmd: string,
	) => {
		if (failRestart) throw new Error("no PTY");
		restarts.push([paneId, agentId, cmd]);
	},
}));

// First, on its own: entered through another store, the import cycle hands
// `settingsStore` the real `ipc` instead of the mock above.
import "../../stores/settingsStore";

import { useHostAgentsStore } from "../../stores/hostAgentsStore";
import { useProfileStore } from "../../stores/profileStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useSettingsStore } from "../../stores/settingsStore";
import {
	startWatchOffers,
	useWatchOfferStore,
} from "../../stores/watchOfferStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { BUILTIN_AGENTS } from "../agents";
import { setJoinedWorkspace } from "../hostRouting";
import type { HostSettings } from "../hostSettings";
import type { WorkspaceWithTabs } from "../types";
import { answerWatchOffer } from "../watchOfferActions";

beforeEach(() => {
	closes.length = 0;
	restarts.length = 0;
	provisions.length = 0;
	useSettingsStore.setState({
		agents: BUILTIN_AGENTS.map((a) => ({ ...a, enabled: a.id === "claude" })),
		agentHooksEnabled: true,
		declinedWatchOffers: [],
	});
	useWatchOfferStore.setState({
		offers: { a: { agentId: "codex", kind: "watch" } },
	});
});

const watched = (id: string) =>
	useSettingsStore.getState().agents.find((a) => a.id === id)?.enabled;

describe("answerWatchOffer on this computer", () => {
	it("Enable Watches the Agent, writes hooks and turns the others into restarts", async () => {
		await answerWatchOffer("a", "enable");
		expect(watched("codex")).toBe(true);
		expect(provisions).toEqual([[true, ["claude", "codex"]]]);
		expect(closes).toEqual([["a", "codex", { watched: true }]]);
		expect(restarts).toEqual([]);
		expect(useWatchOfferStore.getState().offers).toEqual({});
	});

	it("Enable and restart starts the Agent afresh after its hooks", async () => {
		await answerWatchOffer("a", "enable-restart");
		expect(watched("codex")).toBe(true);
		expect(restarts).toEqual([["a", "codex", "codex"]]);
	});

	it("Not now snoozes and changes no setting", async () => {
		await answerWatchOffer("a", "later");
		expect(watched("codex")).toBe(false);
		expect(closes).toEqual([["a", "codex", { snooze: true }]]);
		expect(useSettingsStore.getState().declinedWatchOffers).toEqual([]);
	});

	it("Never is remembered and leaves the Agent un-Watched", async () => {
		await answerWatchOffer("a", "never");
		expect(watched("codex")).toBe(false);
		expect(useSettingsStore.getState().declinedWatchOffers).toEqual(["codex"]);
		expect(closes).toEqual([["a", "codex", {}]]);
	});

	it("a restart offer restarts only that pane", async () => {
		useWatchOfferStore.setState({
			offers: {
				a: { agentId: "claude", kind: "restart" },
				b: { agentId: "claude", kind: "restart" },
			},
		});
		await answerWatchOffer("a", "restart");
		expect(restarts).toEqual([["a", "claude", "claude"]]);
		// Other Windows showing the pane drop its banner too.
		expect(closes).toEqual([["a", "claude", { paneOnly: true }]]);
		expect(Object.keys(useWatchOfferStore.getState().offers)).toEqual(["b"]);
	});

	it("puts the banner back when the answer fails", async () => {
		failClose = true;
		await answerWatchOffer("a", "later");
		failClose = false;
		expect(useWatchOfferStore.getState().offers.a).toEqual({
			agentId: "codex",
			kind: "watch",
		});
	});

	it("offers the restart again when only the restart failed", async () => {
		failRestart = true;
		await answerWatchOffer("a", "enable-restart");
		failRestart = false;
		expect(watched("codex")).toBe(true);
		expect(useWatchOfferStore.getState().offers.a).toEqual({
			agentId: "codex",
			kind: "restart",
		});
	});

	it("a restart that fails closes the banner in no other Window", async () => {
		useWatchOfferStore.setState({
			offers: { a: { agentId: "claude", kind: "restart" } },
		});
		failRestart = true;
		await answerWatchOffer("a", "restart");
		failRestart = false;
		expect(closes).toEqual([]);
		expect(useWatchOfferStore.getState().offers.a?.kind).toBe("restart");
	});

	it("the cross on a restart offer closes it and restarts nothing", async () => {
		useWatchOfferStore.setState({
			offers: { a: { agentId: "claude", kind: "restart" } },
		});
		await answerWatchOffer("a", "dismiss");
		expect(useWatchOfferStore.getState().offers).toEqual({});
		expect(closes).toEqual([["a", "claude", { paneOnly: true }]]);
		expect(restarts).toEqual([]);
	});

	it("does nothing for a pane with no offer", async () => {
		await answerWatchOffer("zz", "enable");
		expect(watched("codex")).toBe(false);
		expect(closes).toEqual([]);
	});
});

describe("on a Host", () => {
	const workspace = (id: string, paneId: string, hostId?: string) =>
		({
			id,
			name: id,
			rootFolder: `/${id}`,
			tabs: [
				{
					id: `tab-${id}`,
					name: "t",
					layoutJson: JSON.stringify({
						type: "terminal",
						id: paneId,
						ptyId: `pty-${paneId}`,
					}),
				},
			],
			...(hostId ? { joined: { hostId } } : {}),
		}) as unknown as WorkspaceWithTabs;
	const settings = (): HostSettings => ({
		agentSwitches: { claude: true, codex: false },
		customAgents: [],
		agentHooksEnabled: true,
		agentSkillEnabled: true,
		shellPath: null,
		scrollback: null,
		declinedAgents: ["gemini"],
	});

	beforeEach(() => {
		hostCalls.length = 0;
		hostSettings = { box: settings(), other: settings() };
		useHostAgentsStore.setState({
			byHost: {},
			settings: {},
			load: async (hostId) => {
				reloaded.push(hostId);
				return true;
			},
		});
		reloaded.length = 0;
		useWorkspaceStore.setState({
			workspaces: [
				workspace("mine", "m"),
				workspace("joined", "a", "box"),
				workspace("joined2", "a2", "box"),
				workspace("elsewhere", "o", "other"),
			],
		});
		setJoinedWorkspace("joined", "box");
		setJoinedWorkspace("joined2", "box");
		setJoinedWorkspace("elsewhere", "other");
		usePtyActivityStore.setState({
			panePtyMap: { m: "pty-m", a: "pty-a", a2: "pty-a2", o: "pty-o" },
		});
		useWatchOfferStore.setState({
			offers: Object.fromEntries(
				["m", "a", "a2", "o"].map((p) => [
					p,
					{ agentId: "codex", kind: "watch" as const },
				]),
			),
		});
		startWatchOffers();
	});
	afterEach(() => {
		for (const id of ["joined", "joined2", "elsewhere"])
			setJoinedWorkspace(id, null);
		useWorkspaceStore.setState({ workspaces: [] });
		useProfileStore.setState({ remote: null });
	});

	/** This computer and the other Host are as they were. */
	const onlyBoxChanged = () => {
		expect(new Set(hostCalls.map(([h]) => h))).toEqual(new Set(["box"]));
		expect(hostSettings.other).toEqual(settings());
		expect(watched("codex")).toBe(false);
		expect(provisions).toEqual([]);
		expect(useSettingsStore.getState().declinedWatchOffers).toEqual([]);
	};

	it("Enable switches the Agent on there, with its hooks and skill", async () => {
		await answerWatchOffer("a", "enable");
		expect(hostSettings.box.agentSwitches).toEqual({
			claude: true,
			codex: true,
		});
		const on = { enabled: true, enabledAgents: ["claude", "codex"] };
		expect(hostCalls.slice(1)).toEqual([
			["box", "agent_hooks_provision", on],
			["box", "agent_skill_provision", on],
		]);
		expect(closes).toEqual([["a", "codex", { watched: true }]]);
		expect(reloaded).toEqual(["box"]);
		onlyBoxChanged();
	});

	it("Enable and restart has a command before the Host's list is read", async () => {
		await answerWatchOffer("a", "enable-restart");
		expect(restarts).toEqual([["a", "codex", "codex"]]);
		onlyBoxChanged();
	});

	it("Never is remembered there, beside the ones before it", async () => {
		await answerWatchOffer("a", "never");
		expect(hostSettings.box.declinedAgents).toEqual(["gemini", "codex"]);
		expect(hostSettings.box.agentSwitches.codex).toBe(false);
		onlyBoxChanged();
	});

	it("Not now changes no setting anywhere", async () => {
		await answerWatchOffer("a", "later");
		expect(closes).toEqual([["a", "codex", { snooze: true }]]);
		expect(hostCalls).toEqual([]);
	});

	it("answers for a remote Window's own Host", async () => {
		useProfileStore.setState({
			remote: { hostId: "box" } as never,
		});
		await answerWatchOffer("m", "enable");
		expect(hostSettings.box.agentSwitches.codex).toBe(true);
		onlyBoxChanged();
	});

	it("an answer heard from a Host closes only its panes' banners", () => {
		onClosed({
			agentId: "codex",
			watched: false,
			paneId: "a",
			fromHost: "box",
		});
		expect(Object.keys(useWatchOfferStore.getState().offers)).toEqual([
			"m",
			"o",
		]);
	});

	it("a restart offer's answer leaves the other panes' offers open", () => {
		const before = useWatchOfferStore.getState().offers;
		const restart = { agentId: "codex", kind: "restart" as const };
		useWatchOfferStore.setState({ offers: { ...before, a: restart } });
		onClosed({
			agentId: "codex",
			watched: false,
			paneId: "a",
			paneOnly: true,
			fromHost: "box",
		});
		const { a: _answered, ...rest } = before;
		expect(useWatchOfferStore.getState().offers).toEqual(rest);
		// A watch offer raised in that pane meanwhile was not answered.
		useWatchOfferStore.setState({ offers: before });
		onClosed({
			agentId: "codex",
			watched: false,
			paneId: "a",
			paneOnly: true,
			fromHost: "box",
		});
		expect(useWatchOfferStore.getState().offers).toEqual(before);
	});

	it("an answer on this computer leaves the Hosts' banners", () => {
		onClosed({ agentId: "codex", watched: false, paneId: "m" });
		expect(Object.keys(useWatchOfferStore.getState().offers)).toEqual([
			"a",
			"a2",
			"o",
		]);
	});

	it("shows an offer from a Host, and ignores one Abundio never makes", () => {
		useWatchOfferStore.setState({ offers: {} });
		onOffer({
			ptyId: "pty-a",
			agentId: "evil",
			kind: "watch",
			fromHost: "box",
		});
		onOffer({
			ptyId: "pty-a",
			agentId: "codex",
			kind: "odd",
			fromHost: "box",
		});
		expect(useWatchOfferStore.getState().offers).toEqual({});
		onOffer({
			ptyId: "pty-a",
			agentId: "codex",
			kind: "watch",
			fromHost: "box",
		});
		expect(useWatchOfferStore.getState().offers).toEqual({
			a: { agentId: "codex", kind: "watch" },
		});
	});
});

describe("matchAgentsToInstalled", () => {
	it("forgets every Never", async () => {
		useSettingsStore.setState({ declinedWatchOffers: ["codex"] });
		await useSettingsStore
			.getState()
			.matchAgentsToInstalled(new Set(["claude"]));
		expect(useSettingsStore.getState().declinedWatchOffers).toEqual([]);
	});
});

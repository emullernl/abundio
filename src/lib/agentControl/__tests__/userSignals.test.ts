// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
	cleared: [] as unknown[],
	listed: [] as unknown[],
	sent: [] as unknown[],
	visible: true,
	blurredMs: null as number | null,
	windowFocused: true,
	focusListeners: [] as ((f: boolean) => void)[],
}));
vi.mock("@tauri-apps/plugin-notification", () => ({
	sendNotification: (n: unknown) => h.sent.push(n),
	onAction: async () => () => {},
}));
vi.mock("../../ipc", async (original) => ({
	...(await original<object>()),
	agentSignals: {
		clear: async (...a: unknown[]) => {
			h.cleared.push(a);
		},
		list: async () => h.listed,
		onChanged: async () => () => {},
	},
}));
vi.mock("../../notificationRouter", () => ({
	isPaneVisible: () => h.visible,
}));
vi.mock("../../windowFocus", () => ({
	NOTIFICATION_BLUR_THRESHOLD_MS: 3000,
	getWindowBlurredMs: () => h.blurredMs,
	isAppWindowFocused: () => h.windowFocused,
	addWindowFocusListener: (l: (f: boolean) => void) => {
		h.focusListeners.push(l);
		return () => {};
	},
}));
const sent = h.sent;

import { useAgentSignalsStore } from "../../../stores/agentSignalsStore";
import { useOrchestratorStore } from "../../../stores/orchestratorStore";
import {
	__emitStatusChangeForTests,
	type StatusChange,
	usePtyActivityStore,
} from "../../../stores/ptyActivityStore";
import { useWindowUiStore } from "../../../stores/windowUiStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import { notePaneInput } from "../../paneInput";
import {
	flagSummary,
	NOTIFY_POPUP_GAP_MS,
	notifyPopupAllowed,
	onSignals,
	startSignalClearing,
	syncSignals,
} from "../userSignals";

/** A pane's Agent raises a flag, as its Host tells it. */
const raise = (paneId: string, message: string, id = `${paneId}:${message}`) =>
	onSignals({
		paneId,
		workspaceId: "ws",
		flag: { id, message, at: 1, by: "Agent One" },
		progress: null,
	});
const flags = () => useAgentSignalsStore.getState().flags;

beforeEach(() => {
	sent.length = 0;
	h.cleared.length = 0;
	h.listed = [];
	sessionStorage.clear();
	h.visible = true;
	h.blurredMs = null;
	h.windowFocused = true;
	useAgentSignalsStore.setState({ flags: {}, progress: {} });
});

describe("notifyPopupAllowed", () => {
	const base = { lastPopupAt: undefined, now: 100_000 };
	it("pops only when the user is away or the pane is out of sight", () => {
		expect(
			notifyPopupAllowed({ ...base, blurredMs: null, paneVisible: true }),
		).toBe(false);
		expect(
			notifyPopupAllowed({ ...base, blurredMs: 5000, paneVisible: true }),
		).toBe(true);
		expect(
			notifyPopupAllowed({ ...base, blurredMs: 1000, paneVisible: false }),
		).toBe(true);
	});
	it("at most once a minute per pane", () => {
		const away = { blurredMs: 5000, paneVisible: false, now: 100_000 };
		expect(notifyPopupAllowed({ ...away, lastPopupAt: 100_000 - 1000 })).toBe(
			false,
		);
		expect(
			notifyPopupAllowed({
				...away,
				lastPopupAt: 100_000 - NOTIFY_POPUP_GAP_MS,
			}),
		).toBe(true);
	});
});

describe("what the server says after its restart (ADR-0101)", () => {
	const restart = (paneId: string) =>
		onSignals({
			paneId,
			workspaceId: "ws",
			flag: {
				id: `r-${paneId}`,
				message: "Was working",
				at: 1,
				by: "Claude 1",
				restart: true,
			},
			progress: null,
		});

	it("pops no notification, not when read later either", async () => {
		h.visible = false;
		restart("pane-r1");
		expect(flags()["pane-r1"].restart).toBe(true);
		h.listed = [
			{
				paneId: "pane-r2",
				workspaceId: "ws",
				flag: { ...flags()["pane-r1"], id: "r2" },
				progress: null,
			},
		];
		await syncSignals(null, "p");
		expect(sent).toEqual([]);
	});

	it("stays while its Agent leaves, and goes when the pane closes", () => {
		restart("pane-r1");
		const store = useAgentSignalsStore.getState();
		store.clearPane("pane-r1");
		expect(flags()["pane-r1"]).toBeDefined();
		store.clearPane("pane-r1", true);
		expect(flags()["pane-r1"]).toBeUndefined();
		expect(h.cleared).toHaveLength(1);
	});

	it("stays when a Turn starts, and goes when the user types", () => {
		const stop = startSignalClearing();
		usePtyActivityStore.setState({ panePtyMap: { "pane-r1": "pty-r1" } });
		restart("pane-r1");
		__emitStatusChangeForTests({
			ptyId: "pty-r1",
			prev: { detectionMode: "agent", state: "idle" },
			next: { detectionMode: "agent", state: "active" },
		} as unknown as StatusChange);
		expect(flags()["pane-r1"]).toBeDefined();
		notePaneInput("pane-r1");
		expect(flags()["pane-r1"]).toBeUndefined();
		stop();
	});
});

describe("a flag raised", () => {
	it("shows, and pops once while the user is away", () => {
		h.visible = false;
		raise("pane-n1", "Tests are green");
		expect(flags()["pane-n1"].message).toBe("Tests are green");
		expect(sent).toHaveLength(1);
		expect(JSON.stringify(sent[0])).toContain("Agent One: Tests are green");
		// A second call inside the minute only updates the message.
		raise("pane-n1", "Still green");
		expect(flags()["pane-n1"].message).toBe("Still green");
		expect(sent).toHaveLength(1);
	});
	it("does not pop when the user is looking, nor for a Progress line", () => {
		raise("pane-n2", "hi");
		h.visible = false;
		onSignals({
			paneId: "pane-n2",
			workspaceId: "ws",
			flag: flags()["pane-n2"],
			progress: "2 of 3",
		});
		expect(useAgentSignalsStore.getState().progress["pane-n2"]).toBe("2 of 3");
		expect(sent).toHaveLength(0);
	});
	it("goes when another app cleared it", () => {
		raise("pane-n3", "hi");
		onSignals({
			paneId: "pane-n3",
			workspaceId: "ws",
			flag: null,
			progress: null,
		});
		expect(flags()["pane-n3"]).toBeUndefined();
		expect(h.cleared).toEqual([]);
	});
});

describe("coming back to a Host", () => {
	const signals = (paneId: string, by: string) => ({
		paneId,
		workspaceId: "ws",
		flag: { id: `f-${paneId}`, message: "done", at: 1, by },
		progress: null,
	});

	it("tells of every flag not shown before in one notification, once", async () => {
		raise("s1", "seen already", "f-s1");
		h.listed = [
			signals("s1", "Agent One"),
			signals("s2", "Agent Two"),
			signals("s3", "Agent Three"),
		];
		await syncSignals(null, "p");
		expect(Object.keys(flags()).sort()).toEqual(["s1", "s2", "s3"]);
		expect(sent).toHaveLength(1);
		expect(JSON.stringify(sent[0])).toContain(
			"2 Agents want your attention: Agent Two, Agent Three",
		);
		await syncSignals(null, "p");
		expect(sent).toHaveLength(1);
	});

	it("shows one flag with its Agent's own message", async () => {
		h.listed = [signals("s4", "Agent Four")];
		await syncSignals(null, "p");
		expect(JSON.stringify(sent[0])).toContain("Agent Four: done");
	});

	it("drops what the Host no longer has", async () => {
		raise("gone", "old");
		await syncSignals(null, "p");
		expect(flags()).toEqual({});
	});
});

describe("flagSummary", () => {
	it("counts what it does not name", () => {
		const f = (by: string) => ({ by, message: "m" });
		expect(flagSummary([])).toBeNull();
		expect(flagSummary(["A", "B", "C", "D", "E"].map(f))).toBe(
			"5 Agents want your attention: A, B, C and 2 more",
		);
	});
});

describe("when a flag clears", () => {
	let stop: () => void;
	beforeEach(() => {
		stop = startSignalClearing();
	});
	afterEach(() => stop());

	it("on typing into the pane", () => {
		raise("a", "look");
		notePaneInput("b");
		expect(flags().a).toBeDefined();
		notePaneInput("a");
		expect(flags().a).toBeUndefined();
		// Its Host is told, so it goes in every app; by id, so a newer one stays.
		expect(h.cleared).toEqual([[expect.any(String), "a", "a:look"]]);
	});

	it("on a new turn, but not on learning that one already runs", () => {
		usePtyActivityStore.setState({ panePtyMap: { a: "pty-a" } });
		raise("a", "look");
		const view = (state: string) =>
			({ state, detectionMode: "agent" }) as StatusChange["next"];
		const turn = {
			ptyId: "pty-a",
			prev: view("idle"),
			next: view("active"),
			cause: { kind: "hook" },
		} as unknown as StatusChange;
		__emitStatusChangeForTests({ ...turn, attached: true });
		expect(flags().a).toBeDefined();
		__emitStatusChangeForTests(turn);
		expect(flags().a).toBeUndefined();
	});

	it("when focus moves to the pane, only with the Window focused", () => {
		raise("a", "look");
		h.windowFocused = false;
		useWorkspaceStore.setState({ focusedPaneId: "a" });
		expect(flags().a).toBeDefined();
		// Coming back to the Window with that pane focused clears it.
		h.windowFocused = true;
		for (const l of h.focusListeners) l(true);
		expect(flags().a).toBeUndefined();
		useWorkspaceStore.setState({ focusedPaneId: null });
	});

	it("when the Peek takes the keyboard in the Orchestrator view", () => {
		useWorkspaceStore.setState({ focusedPaneId: "orch" });
		useWindowUiStore.setState({ orchestratorViewOpen: true });
		useOrchestratorStore.setState({ peekPaneId: "a", peekFocused: false });
		raise("a", "look");
		useOrchestratorStore.setState({ peekFocused: true });
		expect(flags().a).toBeUndefined();
		useWindowUiStore.setState({ orchestratorViewOpen: false });
		useOrchestratorStore.setState({ peekPaneId: null, peekFocused: false });
		useWorkspaceStore.setState({ focusedPaneId: null });
	});
});

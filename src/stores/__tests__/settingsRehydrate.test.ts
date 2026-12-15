// @vitest-environment jsdom
/**
 * `terminalManager` imports this store, and the app's module graph enters
 * `terminalManager` first — so `persist` hydrates this store *during*
 * `terminalManager`'s import phase, before a line of its body has run and while
 * every one of its top-level bindings is still in the temporal dead zone.
 *
 * Calling its setters from `onRehydrateStorage` therefore threw, zustand
 * swallowed the throw, and the whole handler was skipped: "Block mouse
 * reporting: off" kept blocking, because the master switch never left its
 * default of ON. These tests reproduce that exact import order and pin the
 * bridge that fixes it.
 */
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../lib/ipc", () => ({
	pty: {},
	agentSkill: {
		provision: vi.fn(() => Promise.resolve()),
		provisionStartup: vi.fn(() => Promise.resolve()),
		status: vi.fn(() => Promise.resolve([])),
	},
	agentHooks: { provisionStartup: vi.fn().mockResolvedValue(undefined) },
	updates: {
		setAutoCheck: vi.fn().mockResolvedValue(undefined),
		setBeta: vi.fn().mockResolvedValue(undefined),
	},
	pr: { setConfig: vi.fn().mockResolvedValue(undefined) },
	listen: vi.fn().mockResolvedValue(() => {}),
	invoke: vi.fn(),
}));

beforeEach(() => {
	vi.resetModules();
});

it("applies every rehydrated setting when terminalManager is imported first", async () => {
	localStorage.setItem(
		"abundio-settings",
		JSON.stringify({
			state: { blockMouseReporting: false, prPollEnabled: false },
			version: 9,
		}),
	);
	// The app's real evaluation order: terminalManager enters the cycle first.
	await import("../../lib/terminalManager");
	await import("../settingsStore");

	const { updates, pr } = await import("../../lib/ipc");
	// These sit at the END of the handler, so they only fire if nothing above
	// them threw.
	expect(updates.setAutoCheck).toHaveBeenCalled();
	// Null, not false: Rust decides from the running version (ADR-0092).
	expect(updates.setBeta).toHaveBeenCalledWith(null);
	expect(pr.setConfig).toHaveBeenCalledWith(false, 5);
});

it("hands a stored mouse-reporting answer of false to terminalManager", async () => {
	localStorage.setItem(
		"abundio-settings",
		JSON.stringify({ state: { blockMouseReporting: false }, version: 9 }),
	);
	const bridge = await import("../../lib/terminalSettingsBridge");
	const calls: boolean[] = [];
	// Stand in for terminalManager, registering BEFORE the store hydrates so we
	// see the push as a live pane would.
	bridge.registerTerminalSettings({
		setAllTerminalsFontFamily: () => {},
		setAllTerminalsFontSize: () => {},
		setAllTerminalsScrollback: () => {},
		setAllTerminalsTheme: () => {},
		setActivityByteThreshold: () => {},
		setWebglEnabled: () => {},
		setMouseReportingBlocked: (blocked) => calls.push(blocked),
		setTerminalsSolidBackground: () => {},
	});
	await import("../settingsStore");

	expect(calls).toEqual([false]);
});

it("leaves mouse reporting unblocked on a fresh install", async () => {
	localStorage.removeItem("abundio-settings");
	const bridge = await import("../../lib/terminalSettingsBridge");
	const calls: boolean[] = [];
	bridge.registerTerminalSettings({
		setAllTerminalsFontFamily: () => {},
		setAllTerminalsFontSize: () => {},
		setAllTerminalsScrollback: () => {},
		setAllTerminalsTheme: () => {},
		setActivityByteThreshold: () => {},
		setWebglEnabled: () => {},
		setMouseReportingBlocked: (blocked) => calls.push(blocked),
		setTerminalsSolidBackground: () => {},
	});
	const { useSettingsStore } = await import("../settingsStore");

	expect(useSettingsStore.getState().blockMouseReporting).toBe(false);
	expect(calls).toEqual([false]);
});

it.each([
	{
		name: "keeps a stored answer of true from before the default flipped",
		snapshot: { state: { blockMouseReporting: true }, version: 9 },
		expected: true,
	},
	{
		name: "gives a snapshot older than the setting today's default",
		snapshot: { state: {}, version: 8 },
		expected: false,
	},
])("$name", async ({ snapshot, expected }) => {
	localStorage.setItem("abundio-settings", JSON.stringify(snapshot));
	const bridge = await import("../../lib/terminalSettingsBridge");
	const calls: boolean[] = [];
	bridge.registerTerminalSettings({
		setAllTerminalsFontFamily: () => {},
		setAllTerminalsFontSize: () => {},
		setAllTerminalsScrollback: () => {},
		setAllTerminalsTheme: () => {},
		setActivityByteThreshold: () => {},
		setWebglEnabled: () => {},
		setMouseReportingBlocked: (blocked) => calls.push(blocked),
		setTerminalsSolidBackground: () => {},
	});
	const { useSettingsStore } = await import("../settingsStore");

	expect(useSettingsStore.getState().blockMouseReporting).toBe(expected);
	expect(calls).toEqual([expected]);
});

it("pushes GPU acceleration in both directions, not only when disabled", async () => {
	// `gpuAccelerationEnabled` crosses Window boundaries (it is not in
	// NOT_BROADCAST), and the receiving side's only reaction is a rehydrate. A
	// push that fired only on `false` would leave the other Window on the DOM
	// renderer for the rest of the session after the user re-enabled it here.
	localStorage.setItem(
		"abundio-settings",
		JSON.stringify({ state: { gpuAccelerationEnabled: true }, version: 9 }),
	);
	const bridge = await import("../../lib/terminalSettingsBridge");
	const calls: boolean[] = [];
	bridge.registerTerminalSettings({
		setAllTerminalsFontFamily: () => {},
		setAllTerminalsFontSize: () => {},
		setAllTerminalsScrollback: () => {},
		setAllTerminalsTheme: () => {},
		setActivityByteThreshold: () => {},
		setWebglEnabled: (enabled) => calls.push(enabled),
		setMouseReportingBlocked: () => {},
		setTerminalsSolidBackground: () => {},
	});
	await import("../settingsStore");

	expect(calls).toEqual([true]);
});

it("queues pushes made before terminalManager registers, in order", async () => {
	const bridge = await import("../../lib/terminalSettingsBridge");
	bridge.resetTerminalSettingsForTest();
	const seen: string[] = [];
	bridge.withTerminalSettings((t) => t.setAllTerminalsFontSize(12));
	bridge.withTerminalSettings((t) => t.setMouseReportingBlocked(false));
	expect(seen).toEqual([]);

	bridge.registerTerminalSettings({
		setAllTerminalsFontFamily: () => {},
		setAllTerminalsFontSize: (n) => seen.push(`size:${n}`),
		setAllTerminalsScrollback: () => {},
		setAllTerminalsTheme: () => {},
		setActivityByteThreshold: () => {},
		setWebglEnabled: () => {},
		setMouseReportingBlocked: (b) => seen.push(`mouse:${b}`),
		setTerminalsSolidBackground: () => {},
	});
	expect(seen).toEqual(["size:12", "mouse:false"]);

	// Registered now, so a later push runs straight through.
	bridge.withTerminalSettings((t) => t.setMouseReportingBlocked(true));
	expect(seen).toEqual(["size:12", "mouse:false", "mouse:true"]);
});

it("keeps a stored PR list split and defaults a missing one", async () => {
	localStorage.setItem(
		"abundio-settings",
		JSON.stringify({ state: { rightSidebarPrReviewShare: 0.7 }, version: 18 }),
	);
	let { useSettingsStore } = await import("../settingsStore");
	expect(useSettingsStore.getState().rightSidebarPrReviewShare).toBe(0.7);

	vi.resetModules();
	localStorage.setItem(
		"abundio-settings",
		JSON.stringify({ state: { theme: "default" }, version: 18 }),
	);
	({ useSettingsStore } = await import("../settingsStore"));
	expect(useSettingsStore.getState().rightSidebarPrReviewShare).toBe(0.5);
});

it("takes Rust's beta choice over a stale stored copy", async () => {
	const { updates } = await import("../../lib/ipc");
	const { useSettingsStore } = await import("../settingsStore");
	localStorage.setItem(
		"abundio-settings",
		JSON.stringify({ state: { betaUpdates: true }, version: 18 }),
	);
	vi.mocked(updates.setBeta).mockResolvedValueOnce(false);
	await useSettingsStore.persist.rehydrate();
	await vi.waitFor(() =>
		expect(useSettingsStore.getState().betaUpdates).toBe(false),
	);
});

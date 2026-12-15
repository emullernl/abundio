// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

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

const ATTR = "data-reduce-transparency";

async function loadStore(stored?: Record<string, unknown>) {
	localStorage.clear();
	if (stored)
		localStorage.setItem(
			"abundio-settings",
			JSON.stringify({ state: stored, version: 18 }),
		);
	const bridge = await import("../../lib/terminalSettingsBridge");
	const solid: boolean[] = [];
	bridge.registerTerminalSettings({
		setAllTerminalsFontFamily: () => {},
		setAllTerminalsFontSize: () => {},
		setAllTerminalsScrollback: () => {},
		setAllTerminalsTheme: () => {},
		setActivityByteThreshold: () => {},
		setWebglEnabled: () => {},
		setMouseReportingBlocked: () => {},
		setTerminalsSolidBackground: (s) => solid.push(s),
	});
	const { useSettingsStore } = await import("../settingsStore");
	return { useSettingsStore, solid };
}

beforeEach(() => {
	vi.resetModules();
	document.documentElement.removeAttribute(ATTR);
});

describe("Reduce transparency setting", () => {
	it("defaults to System, with transparency shown", async () => {
		const { useSettingsStore } = await loadStore();
		expect(useSettingsStore.getState().reduceTransparency).toBe("system");
		expect(document.documentElement.hasAttribute(ATTR)).toBe(false);
	});

	it("reads a stored choice back", async () => {
		const { useSettingsStore } = await loadStore({ reduceTransparency: "on" });
		expect(useSettingsStore.getState().reduceTransparency).toBe("on");
		expect(document.documentElement.hasAttribute(ATTR)).toBe(true);
	});

	it("falls back to System for an invalid stored value", async () => {
		const { useSettingsStore } = await loadStore({
			reduceTransparency: "sometimes",
		});
		await useSettingsStore.persist.rehydrate();
		expect(useSettingsStore.getState().reduceTransparency).toBe("system");
	});

	it("On marks the document and makes terminals solid; Off undoes it", async () => {
		const { useSettingsStore, solid } = await loadStore();
		useSettingsStore.getState().setReduceTransparency("on");
		expect(document.documentElement.hasAttribute(ATTR)).toBe(true);
		expect(solid[solid.length - 1]).toBe(true);
		useSettingsStore.getState().setReduceTransparency("off");
		expect(document.documentElement.hasAttribute(ATTR)).toBe(false);
		expect(solid[solid.length - 1]).toBe(false);
	});

	it("System follows the computer's answer as it changes", async () => {
		const { useSettingsStore } = await loadStore();
		useSettingsStore.getState().setSystemReduceTransparency(true);
		expect(document.documentElement.hasAttribute(ATTR)).toBe(true);
		useSettingsStore.getState().setSystemReduceTransparency(false);
		expect(document.documentElement.hasAttribute(ATTR)).toBe(false);
	});

	it("Off ignores a computer that asks for less transparency", async () => {
		const { useSettingsStore } = await loadStore({ reduceTransparency: "off" });
		useSettingsStore.getState().setSystemReduceTransparency(true);
		expect(document.documentElement.hasAttribute(ATTR)).toBe(false);
	});

	it("starts from the computer's last answer, remembered on this device", async () => {
		localStorage.clear();
		localStorage.setItem("abundio-system-reduce-transparency", "true");
		const bridge = await import("../../lib/terminalSettingsBridge");
		bridge.resetTerminalSettingsForTest();
		const { useSettingsStore } = await import("../settingsStore");
		expect(useSettingsStore.getState().systemReduceTransparency).toBe(true);
		expect(document.documentElement.hasAttribute(ATTR)).toBe(true);
	});

	it("does not persist or broadcast the computer's answer", async () => {
		const { PERSISTED_KEYS } = await import("../settingsStore");
		expect(PERSISTED_KEYS).toContain("reduceTransparency");
		expect(PERSISTED_KEYS).not.toContain("systemReduceTransparency");
	});

	it("keeps the attribute across a theme switch", async () => {
		const { useSettingsStore } = await loadStore({ reduceTransparency: "on" });
		useSettingsStore.getState().setTheme("dracula");
		expect(document.documentElement.hasAttribute(ATTR)).toBe(true);
	});
});

// @vitest-environment jsdom
/** Built-in Agents missing from the saved settings (ADR-0037, update
 *  2026-12-24): the first draw and the full load must agree. */
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../lib/ipc", () => ({
	agentSkill: { provisionStartup: vi.fn(() => Promise.resolve()) },
	agentHooks: { provisionStartup: vi.fn(() => Promise.resolve()) },
	updates: {
		setAutoCheck: vi.fn(() => Promise.resolve()),
		setBeta: vi.fn(() => Promise.resolve()),
	},
	pr: { setConfig: vi.fn(() => Promise.resolve()) },
}));
vi.mock("../../lib/themes", () => ({
	applyTheme: vi.fn(),
	getTheme: vi.fn(() => ({ terminal: {} })),
}));

import { BUILTIN_AGENTS } from "../../lib/agents";
import type { CodingAgent } from "../../lib/types";

const saved = (...missing: string[]) =>
	BUILTIN_AGENTS.filter((a) => !missing.includes(a.id));

/** Load the store from `agents` saved at `version`; which Agents are on at
 *  the first draw and after the full load, and which were provisioned. */
async function load(agents?: CodingAgent[], version?: number) {
	if (agents) {
		localStorage.setItem(
			"abundio-settings",
			JSON.stringify({ state: { agents }, version }),
		);
	}
	vi.resetModules();
	const ipc = await import("../../lib/ipc");
	const { useSettingsStore } = await import("../settingsStore");
	const on = (list: CodingAgent[]) =>
		list.filter((a) => a.enabled).map((a) => a.id);
	return {
		first: on(useSettingsStore.getInitialState().agents),
		full: on(useSettingsStore.getState().agents),
		listed: useSettingsStore.getState().agents.map((a) => a.id),
		hooks: vi.mocked(ipc.agentHooks.provisionStartup).mock.calls[0][1],
		skill: vi.mocked(ipc.agentSkill.provisionStartup).mock.calls[0][1],
	};
}

const all = BUILTIN_AGENTS.map((a) => a.id);
const except = (...ids: string[]) => all.filter((id) => !ids.includes(id));

describe("settingsStore: built-ins missing from the saved settings", () => {
	beforeEach(() => {
		localStorage.clear();
		vi.clearAllMocks();
	});

	it("loads one switched off, and provisions nothing for it", async () => {
		const r = await load(saved("lumo"), 19);
		expect(r.first).toEqual(except("lumo"));
		expect(r.full).toEqual(except("lumo"));
		expect(r.listed).toEqual(all);
		expect(r.hooks).toEqual(except("lumo"));
		expect(r.skill).toEqual(except("lumo"));
	});

	it.each([
		18,
		undefined,
	])("keeps Antigravity and Lumo Code on for settings of version %s", async (version) => {
		const r = await load(saved("agy", "lumo", "codex"), version);
		expect(r.first).toEqual(except("codex"));
		expect(r.full).toEqual(except("codex"));
	});

	it("runs no older migration on settings without a version", async () => {
		localStorage.setItem(
			"abundio-settings",
			JSON.stringify({ state: { agents: saved(), agentHooksEnabled: false } }),
		);
		vi.resetModules();
		const { useSettingsStore } = await import("../settingsStore");
		expect(useSettingsStore.getState().agentHooksEnabled).toBe(false);
	});

	it("leaves a saved off one off", async () => {
		const agents = saved().map((a) =>
			a.id === "lumo" ? { ...a, enabled: false } : a,
		);
		const r = await load(agents, 18);
		expect(r.first).toEqual(except("lumo"));
		expect(r.full).toEqual(except("lumo"));
	});

	it("gives the defaults for an empty list and for no settings", async () => {
		const empty = await load([], 19);
		localStorage.clear();
		for (const r of [empty, await load()]) {
			expect(r.first).toEqual(all);
			expect(r.full).toEqual(all);
		}
	});

	it("saves the list on a first load, so a later built-in is seen as new", async () => {
		await load();
		const stored = JSON.parse(localStorage.getItem("abundio-settings") ?? "{}");
		expect(stored.version).toBe(19);
		expect(stored.state.agents.map((a: CodingAgent) => a.id)).toEqual(all);
	});
});

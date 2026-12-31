// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../lib/themes", () => ({
	applyTheme: vi.fn(),
	getTheme: vi.fn((name: string) => ({
		name,
		displayName: name,
		ui: {},
		terminal: { background: "#000" },
	})),
}));

import { BROADCAST_KEYS } from "../../lib/settingsBroadcast";

const KEY = "abundio-settings";
const store = (sort: unknown) => {
	localStorage.setItem(
		KEY,
		JSON.stringify({ state: { repeatingTasksSort: sort }, version: 19 }),
	);
};
const fresh = async () => {
	vi.resetModules();
	return (await import("../settingsStore")).useSettingsStore;
};

describe("the Repeating tasks sort", () => {
	beforeEach(() => localStorage.clear());

	it("is by name at first, and saved when chosen", async () => {
		const settings = await fresh();
		expect(settings.getState().repeatingTasksSort).toEqual({
			by: "name",
			reversed: false,
		});
		settings.getState().setRepeatingTasksSort({ by: "status", reversed: true });
		const saved = JSON.parse(localStorage.getItem(KEY) ?? "{}");
		expect(saved.state.repeatingTasksSort).toEqual({
			by: "status",
			reversed: true,
		});
		expect((await fresh()).getState().repeatingTasksSort).toEqual({
			by: "status",
			reversed: true,
		});
	});

	it("reaches other Windows, which take it over", async () => {
		expect(BROADCAST_KEYS).toContain("repeatingTasksSort");
		const settings = await fresh();
		store({ by: "lastRun", reversed: true });
		await settings.persist.rehydrate();
		expect(settings.getState().repeatingTasksSort.by).toBe("lastRun");
	});

	it("falls back when the saved value is wrong", async () => {
		store({ by: "size", reversed: true });
		const settings = await fresh();
		await settings.persist.rehydrate();
		expect(settings.getState().repeatingTasksSort).toEqual({
			by: "name",
			reversed: false,
		});
	});
});

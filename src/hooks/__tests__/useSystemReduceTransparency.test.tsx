import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
	read: vi.fn<() => Promise<boolean>>(),
	listeners: new Map<string, (e: { payload: unknown }) => void>(),
	unlisten: vi.fn(),
	setSystem: vi.fn(),
	system: null as boolean | null,
	isWindows: false,
}));

vi.mock("../../lib/ipc", () => ({
	SYSTEM_REDUCE_TRANSPARENCY_CHANGED: "system-reduce-transparency-changed",
	systemAppearance: { reduceTransparency: () => h.read() },
	listen: (event: string, cb: (e: { payload: unknown }) => void) => {
		h.listeners.set(event, cb);
		return Promise.resolve(h.unlisten);
	},
}));
vi.mock("../../lib/platform", () => ({
	get isWindows() {
		return h.isWindows;
	},
}));
vi.mock("../../stores/settingsStore", () => ({
	useSettingsStore: {
		getState: () => ({
			systemReduceTransparency: h.system,
			setSystemReduceTransparency: (v: boolean) => {
				h.system = v;
				h.setSystem(v);
			},
		}),
	},
}));

import { useSystemReduceTransparency } from "../useSystemReduceTransparency";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

function Probe() {
	useSystemReduceTransparency();
	return null;
}

let container: HTMLDivElement;
let root: Root;

async function mount() {
	container = document.createElement("div");
	root = createRoot(container);
	await act(async () => root.render(<Probe />));
}

beforeEach(() => {
	h.read.mockReset().mockResolvedValue(true);
	h.listeners.clear();
	h.unlisten.mockReset();
	h.setSystem.mockReset();
	h.system = null;
	h.isWindows = false;
});

afterEach(() => {
	act(() => root.unmount());
});

describe("useSystemReduceTransparency", () => {
	it("asks the computer on mount", async () => {
		await mount();
		expect(h.read).toHaveBeenCalledTimes(1);
		expect(h.setSystem).toHaveBeenCalledWith(true);
	});

	it("asks again on focus on Windows", async () => {
		h.isWindows = true;
		await mount();
		h.read.mockResolvedValue(false);
		await act(async () => window.dispatchEvent(new Event("focus")));
		expect(h.read).toHaveBeenCalledTimes(2);
		expect(h.setSystem).toHaveBeenLastCalledWith(false);
	});

	it("does not ask again on focus elsewhere", async () => {
		await mount();
		await act(async () => window.dispatchEvent(new Event("focus")));
		expect(h.read).toHaveBeenCalledTimes(1);
	});

	it("takes the change event and ignores a non-boolean payload", async () => {
		await mount();
		const cb = h.listeners.get("system-reduce-transparency-changed");
		act(() => cb?.({ payload: false }));
		expect(h.setSystem).toHaveBeenLastCalledWith(false);
		h.setSystem.mockClear();
		act(() => cb?.({ payload: "yes" }));
		expect(h.setSystem).not.toHaveBeenCalled();
	});

	it("cleans up on unmount and drops a late answer", async () => {
		h.isWindows = true;
		let resolve: (v: boolean) => void = () => {};
		h.read.mockImplementation(
			() =>
				new Promise<boolean>((r) => {
					resolve = r;
				}),
		);
		await mount();
		act(() => root.unmount());
		await act(async () => resolve(true));
		expect(h.setSystem).not.toHaveBeenCalled();
		expect(h.unlisten).toHaveBeenCalled();
		window.dispatchEvent(new Event("focus"));
		expect(h.read).toHaveBeenCalledTimes(1);
		// afterEach unmounts again; give it a fresh root.
		root = createRoot(document.createElement("div"));
	});
});

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../lib/ipc", async (importOriginal) => {
	const actual = await importOriginal<typeof import("../../lib/ipc")>();
	return {
		...actual,
		updates: { ...actual.updates, appVersion: () => new Promise(() => {}) },
	};
});

import { LOCAL_MACHINE } from "../../lib/machineLoad";
import { useHostLinkStore } from "../../stores/hostLinkStore";
import { useJoinedStore } from "../../stores/joinedStore";
import { useMachineLoadStore } from "../../stores/machineLoadStore";
import { useProfileStore } from "../../stores/profileStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { StatusBar } from "../StatusBar";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const GB = 1024 ** 3;
const load = (cpu: number, used = 4 * GB, total = 8 * GB) => ({
	cpuPercent: cpu,
	memoryUsedBytes: used,
	memoryTotalBytes: total,
});
const now = () => Date.now();

let container: HTMLDivElement | null = null;
let root: Root | null = null;

function render(): HTMLDivElement {
	const el = document.createElement("div");
	document.body.appendChild(el);
	container = el;
	root = createRoot(el);
	act(() => {
		root?.render(<StatusBar />);
	});
	return el;
}

function readout(el: HTMLElement): HTMLElement {
	const found = el.querySelector<HTMLElement>('[role="group"][aria-label]');
	if (!found) throw new Error("no machine load readout");
	return found;
}

function popover(): HTMLElement | null {
	return document.body.querySelector<HTMLElement>('[role="tooltip"]');
}

function hoverEnter(el: HTMLElement) {
	act(() => {
		el.dispatchEvent(
			new MouseEvent("mouseover", { bubbles: true, relatedTarget: null }),
		);
	});
}

function hoverLeave(el: HTMLElement, to: EventTarget | null = document.body) {
	act(() => {
		el.dispatchEvent(
			new MouseEvent("mouseout", { bubbles: true, relatedTarget: to }),
		);
	});
}

function advance(ms: number) {
	act(() => {
		vi.advanceTimersByTime(ms);
	});
}

beforeEach(() => {
	vi.useFakeTimers();
	vi.setSystemTime(new Date("2026-12-20T12:00:00Z"));
	Object.defineProperty(window, "innerWidth", {
		configurable: true,
		writable: true,
		value: 1024,
	});
	Object.defineProperty(window, "innerHeight", {
		configurable: true,
		writable: true,
		value: 768,
	});
	useWindowUiStore.setState({
		fleetConsoleOpen: false,
		statisticsOverlayOpen: false,
		focusedTileId: null,
	} as never);
	useWorkspaceStore.setState({
		activeWorkspaceId: null,
		workspaces: [],
	} as never);
	useHostLinkStore.setState({ link: { state: "online" } });
	useJoinedStore.setState({ entries: [], links: {} });
	useMachineLoadStore.setState({ samples: {} });
	useProfileStore.setState({
		activeProfileId: null,
		profiles: [],
		profilesLoaded: true,
		remote: null,
	} as never);
});

afterEach(() => {
	act(() => root?.unmount());
	root = null;
	container?.remove();
	container = null;
	vi.useRealTimers();
});

describe("Machine load readout", () => {
	it("shows this computer's numbers in a local Window and its popover on hover", () => {
		useMachineLoadStore.setState({
			samples: {
				[LOCAL_MACHINE]: { metrics: load(23), at: now() },
			},
		});
		const el = render();
		const r = readout(el);
		expect(r.textContent).toContain("23%");
		expect(r.textContent).toContain("50%");
		expect(r.querySelector("svg.lucide-cloud")).toBeNull();
		expect(r.getAttribute("aria-label")).toContain("This computer");
		expect(r.getAttribute("aria-label")).toContain("23%");

		expect(popover()).toBeNull();
		hoverEnter(r);
		expect(popover()).toBeNull();
		advance(150);
		const pop = popover();
		expect(pop).not.toBeNull();
		expect(pop?.textContent).toContain("This computer");
		expect(pop?.textContent).toContain("CPU 23%");
		expect(pop?.textContent).toContain("Memory 50% (4.0 GB / 8.0 GB)");
		expect(r.getAttribute("aria-describedby")).toBe(pop?.id);

		// Leaving closes after a moment; moving into the popover keeps it open.
		if (!pop) throw new Error("no popover after hover");
		hoverLeave(r);
		advance(50);
		expect(popover()).not.toBeNull();
		hoverEnter(pop);
		advance(200);
		expect(popover()).not.toBeNull();
		hoverLeave(pop);
		advance(120);
		expect(popover()).toBeNull();
	});

	it("lists this computer first, then joined Hosts, with — and the reason when offline", () => {
		useMachineLoadStore.setState({
			samples: {
				[LOCAL_MACHINE]: { metrics: load(10), at: now() },
				box: { metrics: load(60, 12 * GB, 16 * GB), at: now() },
				gpu: { metrics: load(90), at: now() },
			},
		});
		useJoinedStore.setState({
			entries: [
				{ hostId: "box", hostName: "Build box" },
				{ hostId: "gpu", hostName: "GPU box" },
			],
			links: {
				box: { state: "online" },
				gpu: { state: "offline", reason: "gone", signIn: false },
			},
		} as never);
		const el = render();
		hoverEnter(readout(el));
		advance(150);
		const pop = popover();
		expect(pop).not.toBeNull();
		const rows = Array.from(pop?.children ?? []);
		expect(rows.map((row) => row.textContent)).toEqual([
			expect.stringContaining("This computer"),
			expect.stringContaining("Build box"),
			expect.stringContaining("GPU box"),
		]);
		expect(rows[1].textContent).toContain("CPU 60%");
		expect(rows[1].textContent).toContain("Memory 75% (12.0 GB / 16.0 GB)");
		expect(rows[2].textContent).toContain("Not connected");
		expect(rows[2].textContent).toContain("CPU —");
		expect(rows[2].textContent).toContain("Memory —");
	});

	it("shows a Remote profile's Host first, with a cloud icon, then this computer", () => {
		useMachineLoadStore.setState({
			samples: {
				[LOCAL_MACHINE]: { metrics: load(11), at: now() },
				box: { metrics: load(72, 12 * GB, 16 * GB), at: now() },
			},
		});
		useProfileStore.setState({
			remote: { hostId: "box", hostName: "Build box" },
			profilesLoaded: true,
		} as never);
		const el = render();
		const r = readout(el);
		expect(r.querySelector("svg.lucide-cloud")).not.toBeNull();
		expect(r.textContent).toContain("72%");
		expect(r.textContent).toContain("75%");
		expect(r.getAttribute("aria-label")).toContain("Build box");

		hoverEnter(r);
		advance(150);
		const rows = Array.from(popover()?.children ?? []);
		expect(rows.map((row) => row.textContent)).toEqual([
			expect.stringContaining("Build box"),
			expect.stringContaining("This computer"),
		]);
		expect(rows[0].textContent).toContain("CPU 72%");
		expect(rows[1].textContent).toContain("CPU 11%");
	});

	it("refreshes the numbers while the popover is open", () => {
		useMachineLoadStore.setState({
			samples: { [LOCAL_MACHINE]: { metrics: load(18), at: now() } },
		});
		const el = render();
		const r = readout(el);
		hoverEnter(r);
		advance(150);
		expect(popover()?.textContent).toContain("CPU 18%");
		act(() => {
			useMachineLoadStore.getState().receive(load(47), now() + 1_500);
		});
		expect(popover()).not.toBeNull();
		expect(popover()?.textContent).toContain("CPU 47%");
		expect(r.textContent).toContain("47%");
	});

	it("shows — in the bar before the Profiles are loaded", () => {
		useMachineLoadStore.setState({
			samples: { [LOCAL_MACHINE]: { metrics: load(18), at: now() } },
		});
		useProfileStore.setState({ profilesLoaded: false } as never);
		const el = render();
		const r = readout(el);
		expect(r.textContent).toBe("——");
	});

	it("shows — and why when the Host is offline; numbers return with a new sample", () => {
		useMachineLoadStore.setState({
			samples: {
				[LOCAL_MACHINE]: { metrics: load(11), at: now() },
				box: { metrics: load(72), at: now() },
			},
		});
		useProfileStore.setState({
			remote: { hostId: "box", hostName: "Build box" },
			profilesLoaded: true,
		} as never);
		useHostLinkStore.setState({
			link: { state: "offline", signIn: true, reason: "denied", retryAt: null },
		});
		const el = render();
		const r = readout(el);
		expect(r.querySelector("svg.lucide-cloud")).not.toBeNull();
		expect(r.textContent).not.toContain("72%");
		expect(r.textContent?.match(/—/g)?.length).toBe(2);

		hoverEnter(r);
		advance(150);
		expect(popover()?.textContent).toContain("Sign in needed");
		expect(popover()?.children[0]?.textContent).toContain("CPU —");
		expect(popover()?.children[0]?.textContent).toContain("Memory —");

		// Connecting and not connected too.
		act(() => {
			useHostLinkStore.setState({
				link: {
					state: "offline",
					signIn: false,
					reason: "timed out",
					retryAt: now() + 5_000,
				},
			});
		});
		expect(popover()?.textContent).toContain("Connecting…");
		act(() => {
			useHostLinkStore.setState({
				link: {
					state: "offline",
					signIn: false,
					reason: "gone",
					retryAt: null,
				},
			});
		});
		expect(popover()?.textContent).toContain("Not connected");

		// Reconnected: the Host's next sample brings the numbers back.
		act(() => {
			useHostLinkStore.setState({ link: { state: "online" } });
			useMachineLoadStore.getState().receive({ ...load(44), fromHost: "box" });
		});
		expect(r.textContent).toContain("44%");
	});

	it("shows — for a Host silent for 5 seconds, and numbers again with a new sample", () => {
		useMachineLoadStore.setState({
			samples: {
				[LOCAL_MACHINE]: { metrics: load(11), at: now() },
				box: { metrics: load(72), at: now() },
			},
		});
		useProfileStore.setState({
			remote: { hostId: "box", hostName: "Build box" },
			profilesLoaded: true,
		} as never);
		const el = render();
		const r = readout(el);
		expect(r.textContent).toContain("72%");
		advance(4_900);
		expect(r.textContent).toContain("72%");
		advance(600);
		expect(r.textContent).not.toContain("72%");
		expect(r.textContent?.match(/—/g)?.length).toBe(2);
		act(() => {
			useMachineLoadStore.getState().receive({ ...load(31), fromHost: "box" });
		});
		expect(r.textContent).toContain("31%");
	});

	it("opens on keyboard focus, and Escape closes only a focus-opened popover", () => {
		const el = render();
		const r = readout(el);
		act(() => {
			r.focus();
		});
		expect(popover()).not.toBeNull();
		const escapeKey = new KeyboardEvent("keydown", {
			key: "Escape",
			bubbles: true,
			cancelable: true,
		});
		act(() => {
			r.dispatchEvent(escapeKey);
		});
		expect(escapeKey.defaultPrevented).toBe(true);
		expect(popover()).toBeNull();
		expect(document.activeElement).toBe(r);

		// Opened by hover: Escape reaches the terminal and leaves the popover.
		hoverEnter(r);
		advance(150);
		expect(popover()).not.toBeNull();
		let reached = false;
		let prevented: boolean | null = null;
		const onKey = (e: KeyboardEvent) => {
			if (e.key === "Escape") {
				reached = true;
				prevented = e.defaultPrevented;
			}
		};
		document.addEventListener("keydown", onKey);
		const hoverEscape = new KeyboardEvent("keydown", {
			key: "Escape",
			bubbles: true,
			cancelable: true,
		});
		act(() => {
			document.body.dispatchEvent(hoverEscape);
		});
		document.removeEventListener("keydown", onKey);
		expect(reached).toBe(true);
		expect(prevented).toBe(false);
		expect(popover()).not.toBeNull();

		// Blur closes it.
		act(() => {
			r.blur();
		});
		expect(popover()).toBeNull();
	});

	it("does nothing on click and leaves focus in the terminal", () => {
		const terminal = document.createElement("button");
		document.body.appendChild(terminal);
		terminal.focus();
		const el = render();
		const r = readout(el);
		const down = new MouseEvent("mousedown", {
			bubbles: true,
			cancelable: true,
		});
		act(() => {
			r.dispatchEvent(down);
		});
		expect(down.defaultPrevented).toBe(true);
		expect(document.activeElement).toBe(terminal);
		expect(popover()).toBeNull();
		terminal.remove();
	});

	it("keeps the popover inside a narrow window", () => {
		Object.defineProperty(window, "innerWidth", {
			configurable: true,
			writable: true,
			value: 700,
		});
		Object.defineProperty(window, "innerHeight", {
			configurable: true,
			writable: true,
			value: 600,
		});
		const el = render();
		const r = readout(el);
		r.getBoundingClientRect = () =>
			({
				left: 560,
				right: 676,
				top: 566,
				bottom: 590,
				width: 116,
				height: 24,
				x: 560,
				y: 566,
				toJSON: () => ({}),
			}) as DOMRect;
		hoverEnter(r);
		advance(150);
		const pop = popover();
		expect(pop).not.toBeNull();
		const left = Number.parseFloat(pop?.style.left ?? "");
		const width = Number.parseFloat(pop?.style.width ?? "");
		const bottom = Number.parseFloat(pop?.style.bottom ?? "");
		expect(left).toBeGreaterThanOrEqual(8);
		expect(left + width).toBeLessThanOrEqual(700 - 8);
		expect(width).toBeLessThanOrEqual(700 - 16);
		// Above the readout (whose top is 566 in a 600px window).
		expect(bottom).toBeGreaterThanOrEqual(8);
		expect(bottom).toBeLessThanOrEqual(600 - 566 + 6 + 1);
	});
});

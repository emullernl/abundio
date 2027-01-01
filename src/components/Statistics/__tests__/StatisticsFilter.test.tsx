import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import {
	afterAll,
	afterEach,
	beforeEach,
	describe,
	expect,
	it,
	vi,
} from "vitest";

const saved = vi.hoisted(() => ({ fire: () => {}, listening: false }));

// The demo's Turns lie in the weeks before today, so early in January the
// "Year" view has almost none. A fixed day, set before the demo data is made.
vi.hoisted(() => {
	vi.useFakeTimers({ toFake: ["Date"], now: new Date(2026, 5, 17, 12) });
});

vi.mock("../../../lib/ipc", async (importOriginal) => {
	const demo = await import("../../../lib/demo/telemetry");
	type Filter = Parameters<typeof demo.telemetryTotals>[3];
	return {
		...(await importOriginal<typeof import("../../../lib/ipc")>()),
		telemetry: {
			onTokensSaved: async (callback: () => void) => {
				saved.fire = callback;
				saved.listening = true;
				return () => {
					saved.listening = false;
				};
			},
			buckets: async (
				p: string,
				from: number,
				to: number,
				bucket: string,
				by: string,
				_host: string | null,
				f: Filter,
			) => demo.telemetryBuckets(p, from, to, bucket, by, f),
			totals: async (
				p: string,
				from: number,
				to: number,
				_host: string | null,
				f: Filter,
			) => demo.telemetryTotals(p, from, to, f),
			models: async (
				p: string,
				from: number,
				to: number,
				_host: string | null,
				f: Filter,
			) => demo.telemetryModels(p, from, to, f),
			listTurns: async (
				p: string,
				from: number,
				to: number,
				_host: string | null,
				f: Filter,
			) => demo.telemetryListTurns(p, from, to, f),
			dimensions: async (p: string, from: number, to: number) =>
				demo.telemetryDimensions(p, from, to),
		},
	};
});

import { ACTIVE_PROFILE_ID } from "../../../lib/demo/fixtures";
import { useProfileStore } from "../../../stores/profileStore";
import { useTelemetryStore } from "../../../stores/telemetryStore";
import { useWindowUiStore } from "../../../stores/windowUiStore";
import { StatisticsOverlay } from "../StatisticsOverlay";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const filter = () => useTelemetryStore.getState();
const overlayOpen = () => useWindowUiStore.getState().statisticsOverlayOpen;
let root: Root;
let container: HTMLDivElement;

/** The first element matching `selector` whose text starts with `text`. */
function find(selector: string, text: string): HTMLElement {
	const el = [...document.querySelectorAll<HTMLElement>(selector)].find((e) =>
		e.textContent?.trim().startsWith(text),
	);
	if (!el) throw new Error(`no ${selector} "${text}"`);
	return el;
}
const OPTION = '[role="option"]';
/** A breakdown row; a menu's button may show the same name. */
const ROW = "button[aria-pressed]";
const listbox = () => document.querySelector('[role="listbox"]');

/** Runs `fn`, then lets the queries it caused finish. */
async function settle(fn: () => void) {
	await act(async () => {
		fn();
		await new Promise((r) => setTimeout(r, 0));
	});
}
const click = (el: HTMLElement) => settle(() => el.click());
const pressEscape = (el: Element) =>
	settle(() => {
		el.dispatchEvent(
			new KeyboardEvent("keydown", {
				key: "Escape",
				bubbles: true,
				cancelable: true,
			}),
		);
	});

beforeEach(async () => {
	useProfileStore.setState({ activeProfileId: ACTIVE_PROFILE_ID });
	useWindowUiStore.setState({ statisticsOverlayOpen: true });
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
	await settle(() => root.render(<StatisticsOverlay topOffset={0} />));
	await click(find("button", "Year"));
	expect(filter().data?.turns.length).toBeGreaterThan(0);
});

afterEach(async () => {
	await settle(() => root.unmount());
	container.remove();
	filter().clear();
});

afterAll(() => {
	vi.useRealTimers();
});

describe("Statistics filter in the overlay", () => {
	it("stays open for several picks, and Escape closes only the menu", async () => {
		await click(find("button", "All agents"));
		await click(find(OPTION, "Claude Code"));
		// The page behind scrolls by itself when its content gets shorter.
		const row = find(ROW, "Claude Code");
		await settle(() => {
			row.parentElement?.dispatchEvent(new Event("scroll"));
		});
		await click(find(OPTION, "Gemini CLI"));
		expect(filter().agentIds).toEqual(["claude", "gemini"]);

		await pressEscape(listbox() as Element);
		expect(listbox()).toBeNull();
		expect(overlayOpen()).toBe(true);
		expect(filter().agentIds).toEqual(["claude", "gemini"]);

		await pressEscape(document.body);
		expect(overlayOpen()).toBe(false);
		expect(filter().agentIds).toEqual([]);
	});

	it("ticks and unticks from a breakdown row", async () => {
		await click(find(ROW, "Claude Code"));
		expect(filter().agentIds).toEqual(["claude"]);
		const row = find(ROW, "Claude Code");
		expect(row.getAttribute("aria-pressed")).toBe("true");
		await click(row);
		expect(filter().agentIds).toEqual([]);
	});

	it("says nothing matches and offers Clear filters", async () => {
		await settle(() => filter().setAgentIds(["codex"]));
		expect(container.textContent).toContain(
			"No agent activity for this filter",
		);
		await click(find("button", "Clear filters"));
		expect(filter().agentIds).toEqual([]);
		expect(container.textContent).toContain("By agent");
	});

	it("pages through every Turn, and a filter goes back to the first page", async () => {
		const total = filter().data?.turns.length ?? 0;
		const step = (name: string) =>
			click(
				document.querySelector(`button[aria-label="${name}"]`) as HTMLElement,
			);
		expect(total).toBeGreaterThan(50);
		expect(container.textContent).toContain(`1–25 of ${total}`);
		await step("Next page");
		expect(container.textContent).toContain(`26–50 of ${total}`);
		await step("Last page");
		expect(container.textContent).toContain(`–${total} of ${total}`);
		await click(find(ROW, "Claude Code"));
		expect(container.textContent).toContain("1–25 of");
	});

	it("sorts by a column header", async () => {
		const sorted = () =>
			document.querySelector('button[aria-label$="sorted descending"]')
				?.textContent;
		expect(sorted()).toBe("Started");
		await click(
			document.querySelector('[aria-label="Sort by Wall"]') as HTMLElement,
		);
		expect(sorted()).toBe("Wall");
	});

	it("reads once more when Turns' tokens were saved, until it closes", async () => {
		const before = filter().data;
		await settle(() => {
			saved.fire();
			saved.fire();
		});
		expect(filter().data).toBe(before);
		await act(async () => {
			await vi.waitFor(() => expect(filter().data).not.toBe(before));
		});
		await settle(() =>
			useWindowUiStore.getState().setStatisticsOverlayOpen(false),
		);
		expect(saved.listening).toBe(false);
	});

	it("lists models for the filtered Turns, as no filter of its own", async () => {
		const section = () =>
			[...container.querySelectorAll("section")].find((s) =>
				s.textContent?.startsWith("By model"),
			);
		expect(section()?.textContent).toContain("claude-opus-5-5");
		expect(section()?.textContent).toContain("gpt-6-luna");
		expect(section()?.querySelector("button")).toBeNull();
		await click(find(ROW, "Copilot"));
		expect(section()?.textContent).not.toContain("claude-opus-5-5");
		await settle(() => filter().setAgentIds(["gemini"]));
		expect(section()?.textContent).toContain("No measured tokens");
		// Never a 0 for what was not measured.
		expect(container.textContent).toContain("turns not measured");
		expect(find(ROW, "Gemini CLI").textContent).toContain("not measured");
	});

	it("shows a Workspace's full name in its breakdown tooltip", () => {
		const name = filter().data?.dimensions.workspaces[0].name as string;
		const row = find(ROW, name);
		expect(row.title).toBe("Add to the filter");
		expect(row.querySelector(`[title="${name}"]`)?.textContent).toBe(name);
		expect(row.querySelector("div")).toBeNull();
	});
});

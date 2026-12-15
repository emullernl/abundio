import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../../lib/ipc", async (importOriginal) => {
	const demo = await import("../../../lib/demo/telemetry");
	type Filter = Parameters<typeof demo.telemetryTotals>[3];
	return {
		...(await importOriginal<typeof import("../../../lib/ipc")>()),
		telemetry: {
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

/** The element of `role` whose text starts with `text`. */
function find(role: "button" | "option", text: string): HTMLElement {
	const selector = role === "button" ? "button" : '[role="option"]';
	const el = [...document.querySelectorAll<HTMLElement>(selector)].find((e) =>
		e.textContent?.trim().startsWith(text),
	);
	if (!el) throw new Error(`no ${role} "${text}"`);
	return el;
}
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
	await click(find("button", "All"));
	expect(filter().data?.turns.length).toBeGreaterThan(0);
});

afterEach(async () => {
	await settle(() => root.unmount());
	container.remove();
	filter().clear();
});

describe("Statistics filter in the overlay", () => {
	it("stays open for several picks, and Escape closes only the menu", async () => {
		await click(find("button", "Agents"));
		await click(find("option", "Claude Code"));
		// The page behind scrolls by itself when its content gets shorter.
		const row = find("button", "Claude Code");
		await settle(() => {
			row.parentElement?.dispatchEvent(new Event("scroll"));
		});
		await click(find("option", "Gemini CLI"));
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
		await click(find("button", "Claude Code"));
		expect(filter().agentIds).toEqual(["claude"]);
		const row = find("button", "Claude Code");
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
});

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	RUN_IN_FILTER_FROM,
	type RunInChoice,
	RunInPicker,
	runInMatches,
} from "../RunInPicker";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const choice = (i: number): RunInChoice => ({
	value: i === 0 ? "" : `ws-${i}`,
	title: i === 0 ? "Its own container" : `w${i}'s container`,
	container: `abundio-w${i}`,
});

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});
afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

const render = async (n: number, value = "") => {
	const choices = Array.from({ length: n }, (_, i) => choice(i));
	await act(async () => {
		root.render(
			<RunInPicker choices={choices} value={value} onChange={vi.fn()} />,
		);
	});
};
const rows = () => container.querySelectorAll('[role="radio"]');
const filter = () =>
	container.querySelector<HTMLInputElement>('[aria-label="Filter containers"]');

describe("RunInPicker (ADR-0084)", () => {
	it("caps the list's height so a long list scrolls inside itself", async () => {
		await render(3);
		const list = container.querySelector<HTMLElement>("[data-run-in-list]");
		expect(list?.style.maxHeight).not.toBe("");
		expect(list?.style.overflowY).toBe("auto");
	});

	it("has no filter for a short list", async () => {
		await render(RUN_IN_FILTER_FROM - 1);
		expect(filter()).toBeNull();
	});

	it("filters a long list by name, keeping the current choice", async () => {
		await render(RUN_IN_FILTER_FROM + 2, "ws-1");
		const input = filter();
		expect(input).not.toBeNull();
		await act(async () => {
			const set = Object.getOwnPropertyDescriptor(
				HTMLInputElement.prototype,
				"value",
			)?.set;
			set?.call(input, "abundio-w5");
			input?.dispatchEvent(new Event("input", { bubbles: true }));
		});
		expect([...rows()].map((r) => r.getAttribute("data-run-in-value"))).toEqual(
			["ws-1", "ws-5"],
		);
	});

	it("matches a title or a container name", () => {
		const c = choice(3);
		expect(runInMatches(c, "W3'S")).toBe(true);
		expect(runInMatches(c, "abundio-w3")).toBe(true);
		expect(runInMatches(c, "nope")).toBe(false);
		expect(runInMatches(c, "  ")).toBe(true);
	});

	it("names the context a container is on", async () => {
		await act(async () => {
			root.render(
				<RunInPicker
					choices={[
						{
							value: "",
							title: "Its own container",
							container: "abundio-w",
							context: "colima",
						},
					]}
					value=""
					onChange={vi.fn()}
				/>,
			);
		});
		expect(rows()[0].textContent).toContain("abundio-w on colima");
	});
});

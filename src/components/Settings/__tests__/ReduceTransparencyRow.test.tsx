import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ReduceTransparencyRow } from "../ThemeSection";

vi.mock("../../../lib/platform", () => ({ isMac: true, isWindows: false }));

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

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

function radios() {
	return Array.from(
		container.querySelectorAll<HTMLButtonElement>('[role="radio"]'),
	);
}

describe("ReduceTransparencyRow", () => {
	it("shows System, On and Off with the current choice checked", () => {
		act(() =>
			root.render(
				<ReduceTransparencyRow
					choice="system"
					onChange={() => {}}
					systemReduces={false}
				/>,
			),
		);
		expect(radios().map((r) => r.textContent)).toEqual(["System", "On", "Off"]);
		expect(radios().map((r) => r.getAttribute("aria-checked"))).toEqual([
			"true",
			"false",
			"false",
		]);
	});

	it("writes the chosen value", () => {
		const onChange = vi.fn();
		act(() =>
			root.render(
				<ReduceTransparencyRow
					choice="system"
					onChange={onChange}
					systemReduces={null}
				/>,
			),
		);
		act(() => radios()[1].click());
		expect(onChange).toHaveBeenCalledWith("on");
		act(() => radios()[2].click());
		expect(onChange).toHaveBeenCalledWith("off");
	});

	it("says what the computer asks only on System", () => {
		act(() =>
			root.render(
				<ReduceTransparencyRow
					choice="system"
					onChange={() => {}}
					systemReduces={true}
				/>,
			),
		);
		const note = () =>
			container.querySelector(
				'[data-testid="reduce-transparency-system-note"]',
			);
		expect(note()?.textContent).toContain("Reduce transparency is on");
		act(() =>
			root.render(
				<ReduceTransparencyRow
					choice="on"
					onChange={() => {}}
					systemReduces={true}
				/>,
			),
		);
		expect(note()).toBeNull();
	});
});

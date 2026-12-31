import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useControlBadgeStore } from "../../stores/controlBadgeStore";
import { ControlBadge } from "../ControlBadge";
import { HostBadge } from "../HostChip";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
const badge = () => container.firstElementChild as HTMLElement | null;

beforeEach(() => {
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
	useControlBadgeStore.setState({
		badges: { p: { by: "Claude 2", count: 1 } },
	});
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

describe("ControlBadge", () => {
	it("names the caller, with a tooltip and a fixed width in a title bar", () => {
		act(() => root.render(<ControlBadge paneId="p" />));
		expect(badge()?.textContent).toBe("← Claude 2");
		expect(badge()?.title).toBe(
			"Claude 2 is controlling this pane through Agent control",
		);
		expect(badge()?.style.flexShrink).toBe("0");
		expect(badge()?.style.marginLeft).toBe("6px");
		expect(badge()?.style.maxWidth).toBe("140px");
	});

	it("says the same in an Agent row, without a tooltip of its own", () => {
		act(() => root.render(<ControlBadge paneId="p" inRow />));
		expect(badge()?.textContent).toBe("← Claude 2");
		expect(badge()?.hasAttribute("title")).toBe(false);
	});

	it("sits at the row's right edge and gives way before the Host chip", () => {
		act(() =>
			root.render(
				<>
					<ControlBadge paneId="p" inRow />
					<HostBadge host="box" title="On box" canShrink />
				</>,
			),
		);
		const chip = container.lastElementChild as HTMLElement;
		expect(badge()?.style.marginLeft).toBe("auto");
		expect(badge()?.style.minWidth).toBe("38px");
		expect(Number(badge()?.style.flexShrink)).toBeGreaterThan(
			Number(chip.style.flexShrink) * 1000,
		);
	});

	it("draws nothing for a pane nobody drives", () => {
		act(() => root.render(<ControlBadge paneId="other" />));
		expect(badge()).toBeNull();
	});
});

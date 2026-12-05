import { describe, expect, it, vi } from "vitest";
import {
	createRevealHolds,
	holdUntilRendered,
	REVEAL_TIMEOUT_MS,
} from "../revealHold";

function setup() {
	const applied: boolean[] = [];
	const onReveal = vi.fn();
	const holds = createRevealHolds((hidden) => applied.push(hidden), onReveal);
	return { holds, applied, onReveal };
}

describe("createRevealHolds", () => {
	it("hides on the first hold and reveals on the last release", () => {
		const { holds, applied, onReveal } = setup();
		const a = holds.hold();
		const b = holds.hold();
		expect(applied).toEqual([true]);
		a();
		expect(holds.held()).toBe(true);
		expect(onReveal).not.toHaveBeenCalled();
		b();
		expect(applied).toEqual([true, false]);
		expect(onReveal).toHaveBeenCalledOnce();
	});

	it("ignores a second release of the same hold", () => {
		const { holds } = setup();
		const a = holds.hold();
		const b = holds.hold();
		a();
		a();
		expect(holds.held()).toBe(true);
		b();
		expect(holds.held()).toBe(false);
	});

	it("runs whenRevealed now, or at the reveal", () => {
		const { holds } = setup();
		const now = vi.fn();
		holds.whenRevealed(now);
		expect(now).toHaveBeenCalledOnce();
		const release = holds.hold();
		const later = vi.fn();
		holds.whenRevealed(later);
		expect(later).not.toHaveBeenCalled();
		release();
		expect(later).toHaveBeenCalledOnce();
	});
});

describe("holdUntilRendered", () => {
	function source() {
		let listener: (() => void) | null = null;
		const dispose = vi.fn(() => {
			listener = null;
		});
		return {
			onRender(fn: () => void) {
				listener = fn;
				return { dispose };
			},
			render: () => listener?.(),
			dispose,
		};
	}

	it("reveals at the first render after the change", () => {
		vi.useFakeTimers();
		const { holds } = setup();
		const src = source();
		holdUntilRendered(holds, src);
		expect(holds.held()).toBe(true);
		src.render();
		expect(holds.held()).toBe(false);
		expect(src.dispose).toHaveBeenCalledOnce();
		vi.runAllTimers();
		expect(holds.held()).toBe(false);
		vi.useRealTimers();
	});

	it("reveals on the timeout when the renderer never draws", () => {
		vi.useFakeTimers();
		const { holds } = setup();
		const src = source();
		holdUntilRendered(holds, src);
		vi.advanceTimersByTime(REVEAL_TIMEOUT_MS - 1);
		expect(holds.held()).toBe(true);
		vi.advanceTimersByTime(1);
		expect(holds.held()).toBe(false);
		expect(src.dispose).toHaveBeenCalledOnce();
		vi.useRealTimers();
	});

	it("keeps a projection's hold when the render comes first", () => {
		vi.useFakeTimers();
		const { holds } = setup();
		const src = source();
		const projection = holds.hold();
		holdUntilRendered(holds, src);
		src.render();
		expect(holds.held()).toBe(true);
		projection();
		expect(holds.held()).toBe(false);
		vi.useRealTimers();
	});
});

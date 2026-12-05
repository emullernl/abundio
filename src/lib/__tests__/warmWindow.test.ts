import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createWarmWindowGate, WARM_DROP_DELAY_MS } from "../warmWindow";

describe("createWarmWindowGate", () => {
	beforeEach(() => vi.useFakeTimers());
	afterEach(() => vi.useRealTimers());

	it("keeps Warm Tabs through a short blur", () => {
		const onChange = vi.fn();
		const gate = createWarmWindowGate(true, onChange);
		gate.focusChanged(false);
		vi.advanceTimersByTime(WARM_DROP_DELAY_MS - 1);
		gate.focusChanged(true);
		vi.advanceTimersByTime(WARM_DROP_DELAY_MS * 2);
		expect(gate.warm()).toBe(true);
		expect(onChange).not.toHaveBeenCalled();
	});

	it("drops them after the Window stays unfocused, and restores them on focus", () => {
		const onChange = vi.fn();
		const gate = createWarmWindowGate(true, onChange);
		gate.focusChanged(false);
		vi.advanceTimersByTime(WARM_DROP_DELAY_MS);
		expect(gate.warm()).toBe(false);
		expect(onChange).toHaveBeenCalledTimes(1);
		gate.focusChanged(true);
		expect(gate.warm()).toBe(true);
		expect(onChange).toHaveBeenCalledTimes(2);
	});

	it("starts cold in a Window that starts unfocused", () => {
		const gate = createWarmWindowGate(false, () => {});
		expect(gate.warm()).toBe(false);
		gate.focusChanged(false);
		vi.runAllTimers();
		expect(gate.warm()).toBe(false);
	});
});

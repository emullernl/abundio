import { afterEach, describe, expect, it, vi } from "vitest";
import {
	KILLED_PTY_MEMORY_MS,
	noteKilledPty,
	rememberedKillCount,
	takeReplacedPty,
} from "../replacedPty";

describe("the PTY a pane's next spawn replaces (ADR-0096)", () => {
	afterEach(() => vi.useRealTimers());

	it("is taken once, with whether it was a restart", () => {
		noteKilledPty("p1", "a", { restart: true });
		noteKilledPty("p2", "b");
		expect(takeReplacedPty("p1")).toEqual({ ptyId: "a", restart: true });
		expect(takeReplacedPty("p1")).toBeUndefined();
		expect(takeReplacedPty("p2")).toEqual({ ptyId: "b", restart: false });
	});

	it("forgets panes after a while, so closed panes do not pile up", () => {
		vi.useFakeTimers();
		for (let i = 0; i < 50; i++) noteKilledPty(`closed-${i}`, `pty-${i}`);
		expect(rememberedKillCount()).toBe(50);
		vi.advanceTimersByTime(KILLED_PTY_MEMORY_MS);
		noteKilledPty("fresh", "pty-fresh");
		expect(rememberedKillCount()).toBe(1);
		expect(takeReplacedPty("closed-3")).toBeUndefined();
		expect(takeReplacedPty("fresh")?.ptyId).toBe("pty-fresh");
	});
});

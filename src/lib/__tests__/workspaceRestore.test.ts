import { describe, expect, it, vi } from "vitest";

const calls: string[] = [];
const pending: Array<() => void> = [];
vi.mock("../ipc", () => ({
	workspaces: {
		// Each write stays in flight until the test releases it, so a write
		// that did not wait for the one before it would be seen starting early.
		setRestoreOpened: vi.fn(
			(id: string, opened: boolean) =>
				new Promise<void>((resolve) => {
					calls.push(`${id}=${opened}`);
					pending.push(resolve);
				}),
		),
		setRestoreActive: vi.fn(() => Promise.resolve()),
		close: vi.fn(
			(id: string, forget: boolean) =>
				new Promise<"ended">((resolve) => {
					calls.push(`${id} close forget=${forget}`);
					pending.push(() => resolve("ended"));
				}),
		),
	},
}));

import { closeOnHost, pickActive, rememberOpened } from "../workspaceRestore";

const flush = () => new Promise((r) => setTimeout(r, 0));

describe("writes to one row (review of #253)", () => {
	it("land in the order they were made, each after the last one finished", async () => {
		calls.length = 0;
		const closed = closeOnHost("w", true);
		rememberOpened("w");
		await flush();
		expect(calls).toEqual(["w close forget=true"]);
		pending.shift()?.();
		await expect(closed).resolves.toBe("ended");
		await flush();
		expect(calls).toEqual(["w close forget=true", "w=true"]);
		pending.shift()?.();
	});

	it("a close waits for an open of the same Workspace still being sent (ADR-0097)", async () => {
		calls.length = 0;
		rememberOpened("v");
		const closed = closeOnHost("v", false);
		await flush();
		expect(calls).toEqual(["v=true"]);
		pending.shift()?.();
		await flush();
		expect(calls).toEqual(["v=true", "v close forget=false"]);
		pending.shift()?.();
		await expect(closed).resolves.toBe("ended");
	});

	it("hands a failed close back to its caller", async () => {
		const { workspaces } = await import("../ipc");
		vi.mocked(workspaces.close).mockRejectedValueOnce(new Error("lost"));
		await expect(closeOnHost("u", true)).rejects.toThrow("lost");
	});
});

describe("pickActive", () => {
	it("keeps the remembered Active workspace when it came back", () => {
		expect(pickActive({ opened: ["a", "b"], active: "b" })).toBe("b");
	});

	it("falls back to the first restored one when it did not", () => {
		expect(pickActive({ opened: ["a", "b"], active: "x" })).toBe("a");
		expect(pickActive({ opened: ["a", "b"], active: null })).toBe("a");
	});

	it("is none when nothing was restored", () => {
		expect(pickActive({ opened: [], active: "a" })).toBeNull();
	});
});

import { describe, expect, it } from "vitest";
import type { WorktreeRemoval } from "../types";
import {
	applyHostRemovals,
	awaitHost,
	EMPTY_REMOVALS,
	endPending,
	guardRemovingRow,
	isConnectionLost,
	isRemoving,
	pruneGone,
	removalErrorText,
	startPending,
} from "../worktreeRemoval";

const r = (id: string): WorktreeRemoval => ({
	workspaceId: id,
	profileId: "p",
	primaryCwd: "/repo",
	worktreePath: `/repo.worktrees/${id}`,
});

describe("worktreeRemoval", () => {
	it("a removal started here shows at once, before the Host says so", () => {
		const v = startPending(EMPTY_REMOVALS, "a");
		expect(isRemoving(v, "a")).toBe(true);
		// The Host's first message does not count it as new: this Window
		// already left it.
		const { view, started } = applyHostRemovals(v, [r("a")]);
		expect(started).toEqual([]);
		expect(isRemoving(view, "a")).toBe(true);
	});

	it("a removal started in another Window is new here", () => {
		const { view, started } = applyHostRemovals(EMPTY_REMOVALS, [r("b")]);
		expect(started).toEqual([r("b")]);
		expect(isRemoving(view, "b")).toBe(true);
		// The same set again starts nothing.
		expect(applyHostRemovals(view, [r("b")]).started).toEqual([]);
	});

	it("success keeps the row greyed until its Workspace leaves the list", () => {
		let v = applyHostRemovals(startPending(EMPTY_REMOVALS, "a"), [r("a")]).view;
		// The Host's set no longer has it before the list is read again.
		v = applyHostRemovals(v, []).view;
		v = endPending(v, "a", true);
		expect(isRemoving(v, "a")).toBe(true);
		v = pruneGone(v, new Set(["a", "other"]));
		expect(isRemoving(v, "a")).toBe(true);
		v = pruneGone(v, new Set(["other"]));
		expect(isRemoving(v, "a")).toBe(false);
	});

	it("failure makes it an ordinary row again, and it can start again", () => {
		let v = applyHostRemovals(startPending(EMPTY_REMOVALS, "a"), [r("a")]).view;
		v = endPending(v, "a", false);
		expect(isRemoving(v, "a")).toBe(false);
		v = startPending(v, "a");
		expect(isRemoving(v, "a")).toBe(true);
	});

	it("pruneGone keeps the same view when nothing changes", () => {
		const v = startPending(EMPTY_REMOVALS, "a");
		expect(pruneGone(v, new Set())).toBe(v);
	});

	it("a removing row's handlers do nothing", () => {
		let clicked = 0;
		const handlers = {
			isActive: false,
			onClick: () => clicked++,
			onDelete: () => clicked++,
			onContextMenu: (_e: { preventDefault: () => void }) => clicked++,
			onMouseDown: (_e: unknown) => clicked++,
		};
		expect(guardRemovingRow(false, handlers)).toBe(handlers);
		const g = guardRemovingRow(true, handlers);
		let prevented = false;
		g.onClick();
		g.onDelete();
		g.onMouseDown({});
		g.onContextMenu({ preventDefault: () => (prevented = true) });
		expect(clicked).toBe(0);
		expect(prevented).toBe(true);
		expect(g.isActive).toBe(false);
	});

	it("reads an IPC error as the user should see it", () => {
		expect(removalErrorText("could not delete /x: busy")).toBe(
			"could not delete /x: busy",
		);
		expect(removalErrorText(new Error("locked"))).toBe("locked");
		expect(removalErrorText("  ")).toBe("The worktree could not be removed.");
	});
});

describe("a removal another Window started", () => {
	it("stays greyed after it ended well, until its Workspace leaves", () => {
		let v = applyHostRemovals(EMPTY_REMOVALS, [r("b")]).view;
		v = applyHostRemovals(v, [], { workspaceId: "b", ok: true }).view;
		expect(isRemoving(v, "b")).toBe(true);
		v = pruneGone(v, new Set());
		expect(isRemoving(v, "b")).toBe(false);
	});

	it("is an ordinary row again after it failed", () => {
		let v = applyHostRemovals(EMPTY_REMOVALS, [r("b")]).view;
		v = applyHostRemovals(v, [], { workspaceId: "b", ok: false }).view;
		expect(isRemoving(v, "b")).toBe(false);
	});
});

describe("a reply lost with the Host's connection", () => {
	it("stays removing until the Host's next set decides", () => {
		let v = startPending(EMPTY_REMOVALS, "a");
		v = awaitHost(v, "a");
		expect(isRemoving(v, "a")).toBe(true);
		// The Host still runs it.
		v = applyHostRemovals(v, [r("a")]).view;
		expect(isRemoving(v, "a")).toBe(true);
		expect(v.awaitingHost.size).toBe(0);
		// Then it ends badly: an ordinary row again.
		v = applyHostRemovals(v, [], { workspaceId: "a", ok: false }).view;
		expect(isRemoving(v, "a")).toBe(false);
	});

	it("is recognised from the Host's error text", () => {
		expect(
			isConnectionLost(
				"the connection to the Host was lost; the action may have happened, so check before retrying",
			),
		).toBe(true);
		expect(isConnectionLost("not connected to build-box")).toBe(true);
		expect(isConnectionLost("the worktree 'wt' is locked")).toBe(false);
	});
});

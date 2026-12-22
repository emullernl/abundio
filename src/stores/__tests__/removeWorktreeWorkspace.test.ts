// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const remove = vi.fn();
const removals = vi.fn((..._a: unknown[]) => Promise.resolve([] as unknown[]));
const closeFileWindows = vi.fn((_ids: string[]) => Promise.resolve());
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../../lib/ipc", () => ({
	fileWindows: {
		close: (ids: string[]) => closeFileWindows(ids),
		dirty: vi.fn(() => Promise.resolve([])),
		restore: vi.fn(() => Promise.resolve()),
	},
	listen: vi.fn(() => Promise.resolve(() => {})),
	worktrees: {
		remove: (...a: unknown[]) => remove(...a),
		removals: (...a: unknown[]) => removals(...a),
	},
}));

import type { WorkspaceWithTabs } from "../../lib/types";
import { EMPTY_REMOVALS } from "../../lib/worktreeRemoval";
import { useWorkspaceStore } from "../workspaceStore";
import {
	isRemovingWorkspace,
	useWorktreeRemovalStore,
} from "../worktreeRemovalStore";

function workspace(id: string, rootFolder: string): WorkspaceWithTabs {
	return {
		id,
		name: id,
		rootFolder,
		agentPresetsJson: "{}",
		fileTabsJson: "[]",
		baseBranch: null,
		lastBranch: null,
		position: 0,
		profileId: "p1",
		createdAt: 0,
		updatedAt: 0,
		worktreeSetupCommands: "",
		tabs: [],
	};
}

function deferred() {
	let resolve!: () => void;
	let reject!: (e: unknown) => void;
	const promise = new Promise<void>((res, rej) => {
		resolve = res;
		reject = rej;
	});
	return { promise, resolve, reject };
}

describe("removeWorktreeWorkspace (ADR-0068)", () => {
	const closeWorkspace = vi.fn().mockResolvedValue(undefined);
	const deleteWorkspace = vi.fn().mockResolvedValue(undefined);
	const beginWorkspaceSwitch = vi.fn();

	beforeEach(() => {
		remove.mockReset();
		closeFileWindows.mockClear();
		closeWorkspace.mockClear();
		deleteWorkspace.mockClear();
		beginWorkspaceSwitch.mockClear();
		useWorktreeRemovalStore.setState({ view: EMPTY_REMOVALS, failure: null });
		useWorkspaceStore.setState({
			workspaces: [workspace("primary", "/repo"), workspace("wt", "/repo.wt")],
			activeWorkspaceId: "wt",
			switchingWorkspaceId: null,
			closeWorkspace,
			deleteWorkspace,
			beginWorkspaceSwitch,
		});
	});

	const start = () =>
		useWorkspaceStore
			.getState()
			.removeWorktreeWorkspace("wt", "/repo", "/repo.wt");

	it("leaves the worktree at once and tears down only on success", async () => {
		const d = deferred();
		remove.mockReturnValue(d.promise);
		const result = start();
		expect(remove).toHaveBeenCalledWith("/repo", "/repo.wt", "wt", null);
		expect(beginWorkspaceSwitch).toHaveBeenCalledWith("primary");
		expect(isRemovingWorkspace("wt")).toBe(true);
		expect(closeFileWindows).toHaveBeenCalledWith(["wt"]);
		// Its terminals keep running while the folder goes.
		expect(closeWorkspace).not.toHaveBeenCalled();
		expect(deleteWorkspace).not.toHaveBeenCalled();
		d.resolve();
		await expect(result).resolves.toEqual({ ok: true });
		// The Host deleted it already: no reach check (a link that just
		// dropped must not keep it in the list).
		expect(closeWorkspace).toHaveBeenCalledWith("wt", { afterRemoval: true });
		expect(deleteWorkspace).toHaveBeenCalledWith("wt", { afterRemoval: true });
		// Greyed until the Workspace leaves the list.
		expect(isRemovingWorkspace("wt")).toBe(true);
	});

	it("a failure keeps the session and says why", async () => {
		remove.mockRejectedValue("the worktree 'wt' is locked");
		await expect(start()).resolves.toEqual({
			ok: false,
			error: "the worktree 'wt' is locked",
		});
		expect(closeWorkspace).not.toHaveBeenCalled();
		expect(deleteWorkspace).not.toHaveBeenCalled();
		expect(isRemovingWorkspace("wt")).toBe(false);
	});

	it("a second removal of the same worktree does nothing", async () => {
		remove.mockReturnValue(new Promise(() => {}));
		void start();
		await expect(start()).resolves.toBeNull();
		expect(remove).toHaveBeenCalledTimes(1);
	});

	it("does not move a Window that shows another Workspace", () => {
		remove.mockReturnValue(new Promise(() => {}));
		useWorkspaceStore.setState({ activeWorkspaceId: "primary" });
		void start();
		expect(beginWorkspaceSwitch).not.toHaveBeenCalled();
	});

	it("a Removing worktree cannot be switched to", () => {
		remove.mockReturnValue(new Promise(() => {}));
		useWorkspaceStore.setState({
			activeWorkspaceId: "primary",
			beginWorkspaceSwitch:
				useWorkspaceStore.getInitialState().beginWorkspaceSwitch,
		});
		void start();
		useWorkspaceStore.getState().beginWorkspaceSwitch("wt");
		useWorkspaceStore.getState().setActiveWorkspace("wt");
		expect(useWorkspaceStore.getState().activeWorkspaceId).toBe("primary");
		expect(useWorkspaceStore.getState().switchingWorkspaceId).toBeNull();
	});
});

describe("removeWorktreeWorkspace over a dropped connection", () => {
	it("shows no failure and keeps the row removing", async () => {
		remove.mockReset();
		remove.mockRejectedValue(
			"the connection to the Host was lost; the action may have happened, so check before retrying",
		);
		useWorktreeRemovalStore.setState({ view: EMPTY_REMOVALS, failure: null });
		// The Host still runs it.
		removals.mockResolvedValueOnce([
			{
				workspaceId: "wt",
				profileId: "p1",
				primaryCwd: "/repo",
				worktreePath: "/repo.wt",
			},
		]);
		const r = await useWorkspaceStore
			.getState()
			.removeWorktreeWorkspace("wt", "/repo", "/repo.wt");
		expect(r).toBeNull();
		await Promise.resolve();
		expect(isRemovingWorkspace("wt")).toBe(true);
		expect(useWorktreeRemovalStore.getState().failure).toBeNull();
	});
});

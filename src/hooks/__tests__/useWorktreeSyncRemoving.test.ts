// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const list = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../../lib/ipc", () => ({
	worktrees: { list: (cwd: string) => list(cwd) },
	listen: vi.fn(() => Promise.resolve(() => {})),
}));

import type { WorkspaceWithTabs } from "../../lib/types";
import { useWorkspaceGitStore } from "../../stores/workspaceGitStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { reconcileRepo } from "../useWorktreeSync";

function ws(id: string, hostId?: string): WorkspaceWithTabs {
	return {
		id,
		name: id,
		rootFolder: `/${id}`,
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
		...(hostId ? { joined: { hostId } } : {}),
	};
}

const entry = (path: string, exists = true) => ({
	path,
	branch: "b",
	isPrimary: path === "/repo",
	exists,
});

describe("reconcileRepo (ADR-0017)", () => {
	const deleteWorkspace = vi.fn().mockResolvedValue(undefined);
	const add = vi.fn();

	const show = (workspaces: WorkspaceWithTabs[]) => {
		useWorkspaceStore.setState({
			workspaces,
			deleteWorkspace,
			addDiscoveredWorktree: add,
		});
		useWorkspaceGitStore.setState({
			worktreeFacts: Object.fromEntries(
				workspaces.map((w) => [
					w.id,
					{ worktreeGroupKey: "/repo/.git", isMainWorktree: w.id === "repo" },
				]),
			) as never,
		});
	};

	beforeEach(() => {
		vi.clearAllMocks();
		add.mockReset();
		add.mockResolvedValue(null);
	});

	it("never removes a Workspace: that is the Host's to decide", async () => {
		show([ws("repo"), ws("gone")]);
		list.mockResolvedValue([entry("/repo")]);
		await reconcileRepo("/repo/.git");
		expect(deleteWorkspace).not.toHaveBeenCalled();
	});

	it("goes on after one add fails, and skips a missing folder", async () => {
		show([ws("repo")]);
		list.mockResolvedValue([
			entry("/repo"),
			entry("/bad"),
			entry("/missing", false),
			entry("/good"),
		]);
		add.mockImplementation(async (_n: string, path: string) => {
			if (path === "/bad") throw new Error("no");
			return null;
		});
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		await reconcileRepo("/repo/.git");
		expect(add.mock.calls.map((c) => c[1])).toEqual(["/repo", "/bad", "/good"]);
		expect(warn).toHaveBeenCalled();
		warn.mockRestore();
	});

	it("adds nothing here for a Joined profile's repository", async () => {
		show([ws("repo", "box")]);
		list.mockResolvedValue([entry("/repo"), entry("/new")]);
		await reconcileRepo("/repo/.git");
		expect(add).not.toHaveBeenCalled();
	});
});

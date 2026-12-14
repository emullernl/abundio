// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";

const list = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../../lib/ipc", () => ({
	worktrees: { list: (cwd: string) => list(cwd) },
	listen: vi.fn(() => Promise.resolve(() => {})),
}));

import type { WorkspaceWithTabs } from "../../lib/types";
import { EMPTY_REMOVALS, startPending } from "../../lib/worktreeRemoval";
import { useWorkspaceGitStore } from "../../stores/workspaceGitStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { useWorktreeRemovalStore } from "../../stores/worktreeRemovalStore";
import { reconcileRepo } from "../useWorktreeSync";

function ws(id: string): WorkspaceWithTabs {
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
	};
}

describe("worktree sync and a Removing worktree (ADR-0068)", () => {
	it("leaves a Removing worktree git no longer lists to the Host", async () => {
		const deleteWorkspace = vi.fn().mockResolvedValue(undefined);
		const addDiscoveredWorktree = vi.fn().mockResolvedValue(null);
		useWorkspaceStore.setState({
			workspaces: [ws("repo"), ws("removing"), ws("gone")],
			deleteWorkspace,
			addDiscoveredWorktree,
		});
		const facts = (main: boolean) => ({
			worktreeGroupKey: "/repo/.git",
			isMainWorktree: main,
		});
		useWorkspaceGitStore.setState({
			worktreeFacts: {
				repo: facts(true),
				removing: facts(false),
				gone: facts(false),
			} as never,
		});
		useWorktreeRemovalStore.setState({
			view: startPending(EMPTY_REMOVALS, "removing"),
		});
		// Git lists only the main worktree now.
		list.mockResolvedValue([
			{ path: "/repo", branch: "main", isPrimary: true, exists: true },
		]);
		await reconcileRepo("/repo/.git");
		expect(deleteWorkspace).toHaveBeenCalledWith("gone");
		expect(deleteWorkspace).not.toHaveBeenCalledWith("removing");
	});
});

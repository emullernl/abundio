import { beforeEach, expect, it, vi } from "vitest";

const list = vi.hoisted(() => vi.fn());
vi.mock("../../lib/ipc", () => ({ worktrees: { list } }));
vi.mock("../../lib/removedWorktrees", () => ({}));
vi.mock("../../stores/hostLinkStore", () => ({}));
vi.mock("../../stores/joinedStore", () => ({}));
vi.mock("../../stores/profileStore", () => ({}));
const state = vi.hoisted(() => ({
	workspaces: [] as { id: string; rootFolder: string }[],
	facts: {} as Record<string, unknown>,
	add: vi.fn(),
}));
vi.mock("../../stores/workspaceStore", () => ({
	useWorkspaceStore: {
		getState: () => ({
			workspaces: state.workspaces,
			addDiscoveredWorktree: state.add,
		}),
	},
}));
vi.mock("../../stores/workspaceGitStore", () => ({
	useWorkspaceGitStore: { getState: () => ({ worktreeFacts: state.facts }) },
}));

import { reconcileRepo } from "../useWorktreeSync";

const KEY = "/repo/.git";
const member = (id: string, isMainWorktree: boolean) => {
	state.workspaces.push({ id, rootFolder: `/${id}` });
	state.facts[id] = { worktreeGroupKey: KEY, isMainWorktree };
};

beforeEach(() => {
	state.workspaces = [];
	state.facts = {};
	state.add.mockReset();
	list.mockReset().mockResolvedValue([{ path: "/new", exists: true }]);
});

it("a new worktree copies the main worktree's base branch, whatever is listed first", async () => {
	member("linked", false);
	member("repo", true);
	await reconcileRepo(KEY);
	expect(state.add).toHaveBeenCalledWith("new", "/new", "repo", "repo");
});

it("a new worktree never copies a linked one's base branch", async () => {
	member("linked", false);
	await reconcileRepo(KEY);
	expect(state.add).toHaveBeenCalledWith("new", "/new", "linked", null);
});

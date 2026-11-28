import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ label: "main" }),
}));
vi.mock("../../../lib/ipc", () => ({
	fileWindows: {
		close: vi.fn(() => Promise.resolve()),
		dirty: vi.fn(() => Promise.resolve([])),
		restore: vi.fn(() => Promise.resolve()),
	},
	listen: vi.fn(() => Promise.resolve(() => {})),
	worktrees: {
		dirty: vi.fn().mockResolvedValue(false),
		add: vi.fn(),
		remove: vi.fn(),
	},
	git: { workspacesSummary: vi.fn().mockResolvedValue([]) },
	workspaces: { update: vi.fn().mockResolvedValue(undefined) },
}));

import type { WorkspaceWithTabs } from "../../../lib/types";
import { EMPTY_REMOVALS, startPending } from "../../../lib/worktreeRemoval";
import { usePtyActivityStore } from "../../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import { useWorktreeRemovalStore } from "../../../stores/worktreeRemovalStore";
import { WorkspaceList } from "../WorkspaceList";

// WorkspaceItem measures its own height through a ResizeObserver (it publishes
// `--workspace-item-height` for the narrow sidebar's strips); jsdom has none.
class NoopResizeObserver {
	observe() {}
	unobserve() {}
	disconnect() {}
}
globalThis.ResizeObserver ??=
	NoopResizeObserver as unknown as typeof ResizeObserver;
(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

function workspace(id: string, name: string): WorkspaceWithTabs {
	return {
		id,
		name,
		rootFolder: `/repos/${name}`,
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

const OPENED = workspace("ws-opened", "abundio");
const DORMANT = workspace("ws-dormant", "other-repo");

describe("WorkspaceList — a Removing worktree (ADR-0068)", () => {
	let container: HTMLDivElement;
	let root: ReturnType<typeof createRoot>;
	const beginWorkspaceSwitch = vi.fn();

	beforeEach(() => {
		beginWorkspaceSwitch.mockClear();
		useWorkspaceStore.setState({
			workspaces: [
				{ ...OPENED, position: 0 },
				{ ...DORMANT, position: 1 },
			],
			activeWorkspaceId: OPENED.id,
			switchingWorkspaceId: null,
			beginWorkspaceSwitch,
		});
		usePtyActivityStore.setState({
			activities: {},
			panePtyMap: {},
			openedWorkspaceIds: new Set([OPENED.id]),
		});
		useWorktreeRemovalStore.setState({
			view: startPending(EMPTY_REMOVALS, DORMANT.id),
			failure: null,
		});
		container = document.createElement("div");
		document.body.appendChild(container);
		root = createRoot(container);
		act(() => {
			root.render(<WorkspaceList />);
		});
	});

	afterEach(() => {
		act(() => root.unmount());
		container.remove();
		useWorktreeRemovalStore.setState({ view: EMPTY_REMOVALS, failure: null });
	});

	const rowOf = (name: string) =>
		[...container.querySelectorAll("span")]
			.find((el) => el.textContent === name)
			?.closest('[role="button"]') as HTMLElement | null;

	it("is greyed with a spinner and Removing…", () => {
		const row = rowOf(DORMANT.name);
		expect(row?.getAttribute("aria-disabled")).toBe("true");
		expect(row?.textContent).toContain("Removing…");
		expect(rowOf(OPENED.name)?.getAttribute("aria-disabled")).toBeNull();
	});

	it("ignores clicks and its context menu", () => {
		const row = rowOf(DORMANT.name);
		act(() => {
			row?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
		});
		expect(beginWorkspaceSwitch).not.toHaveBeenCalled();
		const before = document.body.querySelectorAll("button").length;
		const menu = new MouseEvent("contextmenu", {
			bubbles: true,
			cancelable: true,
		});
		act(() => {
			row?.dispatchEvent(menu);
		});
		expect(menu.defaultPrevented).toBe(true);
		expect(document.body.querySelectorAll("button").length).toBe(before);
		// An ordinary row still opens.
		act(() => {
			rowOf(OPENED.name)?.dispatchEvent(
				new MouseEvent("click", { bubbles: true }),
			);
		});
		expect(beginWorkspaceSwitch).toHaveBeenCalledWith(OPENED.id);
	});

	it("shows a failure with Try again", () => {
		act(() => {
			useWorktreeRemovalStore.setState({
				view: EMPTY_REMOVALS,
				failure: {
					workspaceId: DORMANT.id,
					name: DORMANT.name,
					primaryCwd: "/repos/abundio",
					worktreePath: DORMANT.rootFolder,
					error: "the worktree is locked",
				},
			});
		});
		const text = document.body.textContent ?? "";
		expect(text).toContain("Couldn't remove worktree");
		expect(text).toContain("the worktree is locked");
		const labels = [...document.body.querySelectorAll("button")].map(
			(b) => b.textContent,
		);
		expect(labels).toContain("Try again");
		expect(labels).toContain("Close");
	});
});

import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ label: "main" }),
}));
vi.mock("../../../lib/ipc", () => ({
	listen: vi.fn(() => Promise.resolve(() => {})),
	worktrees: {
		dirty: vi.fn().mockResolvedValue(false),
		add: vi.fn(),
		remove: vi.fn(),
	},
	git: { workspacesSummary: vi.fn().mockResolvedValue([]) },
	workspaces: { update: vi.fn().mockResolvedValue(undefined) },
}));

import { buildRemoveWorkspaceMessage } from "../../../lib/removeWorkspaceMessage";
import type { WorkspaceWithTabs } from "../../../lib/types";
import { useJoinedStore } from "../../../stores/joinedStore";
import { usePtyActivityStore } from "../../../stores/ptyActivityStore";
import { useWindowUiStore } from "../../../stores/windowUiStore";
import { useWorkspaceGitStore } from "../../../stores/workspaceGitStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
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

const GROUP_KEY = "/repos/abundio/.git";

function workspace(
	id: string,
	name: string,
	position: number,
	ptyId?: string,
): WorkspaceWithTabs {
	return {
		id,
		name,
		rootFolder: `/repos/${name}`,
		agentPresetsJson: "{}",
		fileTabsJson: "[]",
		baseBranch: null,
		lastBranch: null,
		position,
		profileId: "p1",
		createdAt: 0,
		updatedAt: 0,
		worktreeSetupCommands: "",
		tabs: ptyId
			? [
					{
						id: `tab-${id}`,
						workspaceId: id,
						name: "Terminal",
						layoutJson: JSON.stringify({
							type: "terminal",
							id: `pane-${id}`,
							ptyId,
						}),
						position: 0,
						createdAt: 0,
						updatedAt: 0,
					},
				]
			: [],
	};
}

const PRIMARY = workspace("ws-primary", "abundio", 0, "pty-primary");
const LINKED_A = workspace("ws-a", "feat-a", 1, "pty-a");
const LINKED_B = workspace("ws-b", "feat-b", 2);
const STANDALONE = workspace("ws-solo", "other-repo", 3);

const JOINED_OPEN = {
	...workspace("j-open", "remote-open", 0),
	joined: { hostId: "h1", profileId: "rp" },
} as WorkspaceWithTabs;
const JOINED_CLOSED = {
	...workspace("j-closed", "remote-closed", 1),
	joined: { hostId: "h1", profileId: "rp" },
} as WorkspaceWithTabs;
const JOINED_ORCHESTRATOR = {
	...workspace("j-orch", "remote-orchestrator", 2),
	kind: "orchestrator",
	joined: { hostId: "h1", profileId: "rp" },
} as WorkspaceWithTabs;
const ORCHESTRATOR = {
	...workspace("ws-orch", "Orchestrator", 9),
	kind: "orchestrator",
} as WorkspaceWithTabs;

const OWN = [PRIMARY, LINKED_A, LINKED_B, STANDALONE];
const NAMES = [...OWN, JOINED_OPEN, JOINED_CLOSED, ORCHESTRATOR].map(
	(w) => w.name,
);

describe("WorkspaceList — Opened filter", () => {
	let container: HTMLDivElement;
	let root: ReturnType<typeof createRoot>;

	const setOpened = (...ids: string[]) =>
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set(ids) });
	const setFilter = (on: boolean) =>
		useWindowUiStore.setState({ openedWorkspacesOnly: on });

	beforeEach(() => {
		useWorkspaceStore.setState({
			workspaces: OWN,
			activeWorkspaceId: STANDALONE.id,
			switchingWorkspaceId: null,
			restoringOpened: false,
		});
		useWorkspaceGitStore.setState({
			worktreeFacts: {
				[PRIMARY.id]: { worktreeGroupKey: GROUP_KEY, isMainWorktree: true },
				[LINKED_A.id]: { worktreeGroupKey: GROUP_KEY, isMainWorktree: false },
				[LINKED_B.id]: { worktreeGroupKey: GROUP_KEY, isMainWorktree: false },
			},
			byWorkspaceId: {},
			uncommittedById: {},
		});
		usePtyActivityStore.setState({ activities: {}, panePtyMap: {} });
		setOpened(STANDALONE.id);
		useJoinedStore.setState({ entries: [], links: {} });
		useWindowUiStore.setState({
			foldedSetKeys: [],
			foldedSectionKeys: [],
			openedWorkspacesOnly: true,
		});
		container = document.createElement("div");
		document.body.appendChild(container);
		root = createRoot(container);
	});

	afterEach(() => {
		act(() => root.unmount());
		container.remove();
		useWindowUiStore.setState({ openedWorkspacesOnly: false });
		useJoinedStore.setState({ entries: [], links: {} });
	});

	function render(variant: "expanded" | "collapsed" = "expanded") {
		act(() => {
			root.render(<WorkspaceList variant={variant} />);
		});
	}

	const names = () =>
		[...container.querySelectorAll("span")]
			.map((el) => el.textContent ?? "")
			.filter((t) => NAMES.includes(t));
	const text = () => container.textContent ?? "";
	const row = (name: string) =>
		[...container.querySelectorAll("span")]
			.find((el) => el.textContent === name)
			?.closest<HTMLElement>('[role="button"]') as HTMLElement;
	const bodyButton = (label: string) =>
		[...document.body.querySelectorAll("button")].find(
			(b) => b.textContent === label,
		);
	const foldButton = () =>
		container.querySelector(
			'button[aria-label="Fold worktrees"], button[aria-label="Unfold worktrees"]',
		);
	const openMenu = (name: string) =>
		act(() => {
			row(name).dispatchEvent(
				new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
			);
		});

	it("turns on and off", () => {
		setFilter(false);
		render();
		expect(names()).toEqual(["abundio", "feat-a", "feat-b", "other-repo"]);
		expect(text()).toContain("4 workspaces");
		act(() => setFilter(true));
		expect(names()).toEqual(["other-repo"]);
		expect(text()).toContain("1 of 4 workspaces");
		act(() => setFilter(false));
		expect(names()).toEqual(["abundio", "feat-a", "feat-b", "other-repo"]);
	});

	it("follows a Workspace opening and closing", () => {
		render();
		act(() => setOpened(STANDALONE.id, LINKED_A.id));
		// The closed main worktree is there for context, and not counted.
		expect(names()).toEqual(["abundio", "feat-a", "other-repo"]);
		expect(text()).toContain("2 of 4 workspaces");
		act(() => setOpened(STANDALONE.id));
		expect(names()).toEqual(["other-repo"]);
	});

	it("shows the Active Workspace that cannot open, and one being switched to", () => {
		setOpened();
		render();
		expect(names()).toEqual(["other-repo"]);
		act(() => useWorkspaceStore.setState({ switchingWorkspaceId: PRIMARY.id }));
		expect(names()).toEqual(["abundio", "other-repo"]);
	});

	it("offers Show all when nothing is open", () => {
		setOpened();
		useWorkspaceStore.setState({ activeWorkspaceId: null });
		render();
		expect(text()).toContain("No opened workspaces");
		expect(text()).toContain("0 of 4 workspaces");
		act(() => bodyButton("Show all")?.click());
		expect(names()).toHaveLength(4);
		expect(text()).not.toContain("No opened workspaces");
	});

	it("says nothing about it while the Opened workspaces come back", () => {
		setOpened();
		useWorkspaceStore.setState({
			activeWorkspaceId: null,
			restoringOpened: true,
		});
		render();
		expect(text()).not.toContain("No opened workspaces");
		act(() => useWorkspaceStore.setState({ restoringOpened: false }));
		expect(text()).toContain("No opened workspaces");
	});

	it("never counts the Orchestrator workspace", () => {
		useWorkspaceStore.setState({ workspaces: [ORCHESTRATOR] });
		setOpened(ORCHESTRATOR.id);
		render();
		expect(text()).toContain("0 of 0 workspaces");
		expect(text()).toContain("No workspaces yet");
		expect(text()).not.toContain("No opened workspaces");
	});

	it("counts only the worktrees it would show in a Folded set", () => {
		setOpened(STANDALONE.id, PRIMARY.id, LINKED_A.id);
		useWindowUiStore.setState({ foldedSetKeys: [GROUP_KEY] });
		render();
		const chip = container.querySelector("[data-hidden-rollup]");
		expect(chip?.getAttribute("title")).toBe("feat-a — Idle");
		expect(names()).toEqual(["abundio", "other-repo"]);
	});

	it("draws a set with no visible Linked worktree as a plain row", () => {
		setOpened(STANDALONE.id, PRIMARY.id);
		useWindowUiStore.setState({ foldedSetKeys: [GROUP_KEY] });
		render();
		expect(foldButton()).toBeNull();
		expect(container.querySelector("[data-hidden-rollup]")).toBeNull();
		openMenu("abundio");
		expect(bodyButton("Add worktree…")).toBeTruthy();
		expect(bodyButton("Unfold worktrees")).toBeUndefined();
		// The remembered fold is untouched.
		expect(useWindowUiStore.getState().foldedSetKeys).toEqual([GROUP_KEY]);
	});

	it("still names the hidden worktrees when removing the main Workspace", () => {
		setOpened(STANDALONE.id, PRIMARY.id);
		render();
		openMenu("abundio");
		act(() => bodyButton("Remove Workspace…")?.click());
		expect(document.body.textContent).toContain(
			buildRemoveWorkspaceMessage("abundio", 2),
		);
		expect(bodyButton("Remove workspaces")).toBeTruthy();
	});

	it("shows the same Workspaces in the narrow sidebar", () => {
		setOpened(STANDALONE.id, LINKED_A.id);
		render("collapsed");
		expect(names()).toEqual(["abundio", "feat-a", "other-repo"]);
	});

	describe("a Joined profile", () => {
		beforeEach(() => {
			useJoinedStore.setState({
				entries: [
					{
						hostId: "h1",
						hostName: "server",
						remoteProfileId: "rp",
						remoteProfileName: "Remote",
						lastSeenMs: null,
					},
				],
				links: { h1: { state: "online" } },
			});
			useWorkspaceStore.setState({
				workspaces: [...OWN, JOINED_OPEN, JOINED_CLOSED, JOINED_ORCHESTRATOR],
			});
		});

		it("is filtered too, and counts without its Orchestrator", () => {
			setOpened(STANDALONE.id, JOINED_OPEN.id);
			render();
			expect(names()).toEqual(["other-repo", "remote-open"]);
			expect(text()).toContain("1 of 2 workspaces");
			act(() => setFilter(false));
			expect(text()).toContain("2 workspaces");
		});

		it("keeps its header, state and menu when nothing in it is open", () => {
			render();
			expect(names()).toEqual(["other-repo"]);
			expect(text()).toContain("server · Remote");
			expect(text()).toContain("0 of 2 workspaces");
			expect(container.querySelector('[aria-label="connected"]')).toBeTruthy();
			expect(
				container.querySelector('[aria-label="server menu"]'),
			).toBeTruthy();
			expect(text()).not.toContain("No opened workspaces");
		});

		it("has no divider in the narrow sidebar unless both sections draw", () => {
			render("collapsed");
			expect(container.querySelector("hr")).toBeNull();
			act(() => setOpened(STANDALONE.id, JOINED_OPEN.id));
			expect(container.querySelector("hr")).toBeTruthy();
			expect(names()).toEqual(["other-repo", "remote-open"]);
		});
	});

	describe("dragging", () => {
		const reorderWorkspaces = vi.fn();
		const solo = (id: string, position: number) =>
			workspace(id, `name-${id}`, position);

		beforeEach(() => {
			reorderWorkspaces.mockClear();
			useWorkspaceStore.setState({
				workspaces: ["a", "h1", "b", "h2"].map(solo),
				activeWorkspaceId: "a",
				reorderWorkspaces,
			});
			setOpened("a", "b");
			// Each block is 50 px high, in the order drawn.
			vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(
				function (this: Element) {
					const parent = this.parentElement;
					const blocks = parent
						? [...parent.children].filter((c) =>
								c.querySelector('[role="button"]'),
							)
						: [];
					const i = blocks.indexOf(this);
					return new DOMRect(0, Math.max(0, i) * 50, 200, 50);
				},
			);
		});
		afterEach(() => {
			vi.restoreAllMocks();
		});

		const mouse = (target: EventTarget, type: string, y: number) =>
			act(() => {
				target.dispatchEvent(
					new MouseEvent(type, { bubbles: true, button: 0, clientY: y }),
				);
			});

		it("keeps the hidden Workspaces in the complete order", () => {
			render();
			mouse(row("name-a"), "mousedown", 10);
			mouse(document, "mousemove", 60);
			mouse(document, "mousemove", 100);
			mouse(document, "mouseup", 100);
			expect(reorderWorkspaces).toHaveBeenCalledExactlyOnceWith([
				"h1",
				"b",
				"a",
				"h2",
			]);
		});

		it("saves the order as it is at the drop, with a hidden one added meanwhile", () => {
			render();
			mouse(row("name-a"), "mousedown", 10);
			mouse(document, "mousemove", 60);
			mouse(document, "mousemove", 100);
			act(() =>
				useWorkspaceStore.setState({
					workspaces: ["a", "h1", "b", "h2", "h3"].map(solo),
				}),
			);
			mouse(document, "mouseup", 100);
			expect(reorderWorkspaces).toHaveBeenCalledExactlyOnceWith([
				"h1",
				"b",
				"a",
				"h2",
				"h3",
			]);
		});

		it("ends without a change when the dragged row goes", () => {
			useWorkspaceStore.setState({ activeWorkspaceId: "b" });
			render();
			mouse(row("name-a"), "mousedown", 10);
			mouse(document, "mousemove", 60);
			mouse(document, "mousemove", 100);
			act(() => setOpened("b"));
			mouse(document, "mousemove", 100);
			mouse(document, "mouseup", 100);
			expect(reorderWorkspaces).not.toHaveBeenCalled();
		});
	});
});

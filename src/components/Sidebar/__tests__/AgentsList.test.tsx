import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../../../lib/terminalManager", () => ({
	getTerminal: () => undefined,
}));
const switchToPane = vi.fn();
vi.mock("../../../lib/paneLocation", () => ({
	switchToPane: (id: string) => switchToPane(id),
}));

const startOrchestratorFromList = vi.fn();
vi.mock("../../../lib/orchestratorSession", () => ({
	startOrchestratorFromList: () => startOrchestratorFromList(),
	restartOrchestrator: vi.fn(),
}));

import type { PaneNode, WorkspaceWithTabs } from "../../../lib/types";
import {
	BADGE_MIN_VISIBLE_MS,
	useControlBadgeStore,
} from "../../../stores/controlBadgeStore";
import { useOrchestratorStore } from "../../../stores/orchestratorStore";
import {
	type PtyActivityEntry,
	usePtyActivityStore,
} from "../../../stores/ptyActivityStore";
import { useSettingsStore } from "../../../stores/settingsStore";
import { useWindowUiStore } from "../../../stores/windowUiStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import { AgentsList } from "../AgentsList";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

function term(id: string, ptyId: string): PaneNode {
	return { type: "terminal", id, ptyId } as PaneNode;
}

function ws(
	id: string,
	name: string,
	tabs: [string, string, PaneNode][],
	position: number,
): WorkspaceWithTabs {
	return {
		id,
		name,
		rootFolder: `/code/${id}`,
		agentPresetsJson: "{}",
		fileTabsJson: "[]",
		baseBranch: null,
		lastBranch: null,
		position,
		profileId: "p1",
		createdAt: 0,
		updatedAt: 0,
		worktreeSetupCommands: "",
		tabs: tabs.map(([tabId, tabName, layout], i) => ({
			id: tabId,
			workspaceId: id,
			name: tabName,
			layoutJson: JSON.stringify(layout),
			position: i,
			createdAt: 0,
			updatedAt: 0,
		})),
	};
}

function entry(detectionMode: "agent" | "shell"): PtyActivityEntry {
	return {
		state: "idle",
		lastOutputAt: null,
		hasEverReceivedOutput: true,
		detectionMode,
		hookDriven: false,
		shellCommandRunning: false,
	} as PtyActivityEntry;
}

let container: HTMLDivElement;
let root: Root;

function render() {
	act(() => {
		root.render(<AgentsList />);
	});
}

function rows(): HTMLElement[] {
	return Array.from(container.querySelectorAll('[data-testid="agent-row"]'));
}

function stoppedRow(): HTMLElement | null {
	return container.querySelector('[data-testid="orchestrator-row-stopped"]');
}

function count(): string | null | undefined {
	return container.querySelector('[data-testid="agents-count"]')?.textContent;
}

beforeEach(() => {
	startOrchestratorFromList.mockClear();
	useOrchestratorStore.setState({ starting: false, agentChosen: null });
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
	switchToPane.mockClear();

	useWorkspaceStore.setState({
		workspaces: [
			ws("a", "alpha", [["a1", "Main", term("pa1", "x1")]], 0),
			ws(
				"b",
				"beta",
				[
					["b1", "Build", term("pb1", "y1")],
					["b2", "Shell", term("pb2", "y2")],
				],
				1,
			),
			ws("c", "gamma", [["c1", "Main", term("pc1", "z1")]], 2),
		],
		activeWorkspaceId: "b",
		focusedPaneId: "pb1",
	});
	usePtyActivityStore.setState({
		openedWorkspaceIds: new Set(["a", "b"]),
		panePtyMap: {},
		activities: {
			x1: entry("agent"),
			y1: entry("agent"),
			y2: entry("shell"),
			z1: entry("agent"), // in a Workspace that is not Opened
		},
		titles: { pb1: "Fix the flaky test" },
		detectedAgentIds: { x1: "codex", y1: "claude" },
	});
	useWindowUiStore.setState({
		agentsListCollapsed: false,
		pendingTiles: {},
		orchestratorViewOpen: false,
	});
	useSettingsStore.setState({ agentsListGrouped: true });
	useControlBadgeStore.setState({ badges: {} });
});

function groupLabels(): string[] {
	return Array.from(
		container.querySelectorAll('[data-testid="agents-group-label"]'),
	).map((el) => el.textContent ?? "");
}

const named = (id: string, ptyId: string, agentHandle: string) =>
	({ type: "terminal", id, ptyId, agentHandle }) as PaneNode;

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

describe("AgentsList", () => {
	it("lists agent-mode panes of Opened workspaces, grouped in sidebar order", () => {
		render();
		const r = rows();
		expect(r).toHaveLength(2);
		expect(groupLabels()).toEqual(["alpha", "beta"]);
		// The group names the Workspace, so the row has no location line;
		// the tooltip says where it is.
		expect(r[0].querySelector('[data-testid="agent-row-location"]')).toBeNull();
		expect(
			r[0].querySelector('[data-testid="agent-row-secondary"]')?.textContent,
		).not.toContain("Main");
		expect(r[0].getAttribute("title")).toMatch(/^Workspace alpha · Tab Main/);
		expect(r[1].getAttribute("title")).toMatch(/^Workspace beta · Tab Build/);
		expect(
			container.querySelector('[data-testid="agents-count"]')?.textContent,
		).toBe("· 2");
	});

	it("flat: sorts rows in Handle order across Workspaces", () => {
		useSettingsStore.setState({ agentsListGrouped: false });
		useWorkspaceStore.setState({
			workspaces: [
				ws("a", "alpha", [["a1", "Main", named("pa1", "x1", "Agent Ten")]], 0),
				ws(
					"b",
					"beta",
					[
						["b1", "Build", named("pb1", "y1", "Agent Two")],
						["b2", "Shell", term("pb2", "y2")],
					],
					1,
				),
			],
		});
		render();
		const r = rows();
		expect(groupLabels()).toEqual([]);
		const line = (el: Element, id: string) =>
			el.querySelector(`[data-testid="agent-row-${id}"]`)?.textContent;
		expect(line(r[0], "primary")).toBe("Agent Two");
		expect(line(r[0], "secondary")).toBe("Fix the flaky test");
		expect(line(r[0], "location")).toBe("beta · Build");
		expect(r[1].textContent).toContain("Agent Ten");
	});

	it("grouped: Handle order inside each Workspace, groups in sidebar order", () => {
		useWorkspaceStore.setState({
			workspaces: [
				ws(
					"a",
					"alpha",
					[
						["a1", "Main", named("pa1", "x1", "Agent Ten")],
						["a2", "Other", named("pa2", "x2", "Agent Three")],
					],
					0,
				),
				ws("b", "beta", [["b1", "Build", named("pb1", "y1", "Agent Two")]], 1),
			],
		});
		usePtyActivityStore.setState({
			activities: {
				x1: entry("agent"),
				x2: entry("agent"),
				y1: entry("agent"),
			},
		});
		render();
		expect(groupLabels()).toEqual(["alpha", "beta"]);
		const r = rows().map((el) => el.textContent ?? "");
		expect(r[0]).toContain("Agent Three");
		expect(r[1]).toContain("Agent Ten");
		expect(r[2]).toContain("Agent Two");
	});

	it("the header button switches between grouped and flat", () => {
		render();
		const toggle = container.querySelector(
			'[data-testid="agents-group-toggle"]',
		) as HTMLButtonElement;
		expect(toggle.getAttribute("aria-pressed")).toBe("true");
		act(() => toggle.click());
		expect(useSettingsStore.getState().agentsListGrouped).toBe(false);
		expect(toggle.getAttribute("aria-pressed")).toBe("false");
		expect(groupLabels()).toEqual([]);
		expect(rows()[0].textContent).toContain("alpha · Main");
		// It is not the collapse button.
		expect(useWindowUiStore.getState().agentsListCollapsed).toBe(false);
	});

	it("second line: the Agent's terminal title, else the Agent's name", () => {
		render();
		const [codex, claude] = rows().map((el) =>
			el.querySelector('[data-testid="agent-row-secondary"]'),
		) as HTMLElement[];
		const codexName =
			useSettingsStore.getState().agents.find((a) => a.id === "codex")?.name ??
			"";
		expect(codexName).not.toBe("");
		expect(codex.textContent).toContain(codexName);
		expect(claude.textContent).toContain("Fix the flaky test");
	});

	it("does not list a pending Fleet tile", () => {
		useWindowUiStore.setState({
			pendingTiles: { pb2: Date.now() },
		});
		render();
		expect(rows()).toHaveLength(2);
	});

	it("selects the Focused pane of the Active workspace only", () => {
		render();
		const [a, b] = rows();
		expect(b.getAttribute("aria-current")).toBe("true");
		expect(a.getAttribute("aria-current")).toBeNull();

		// The focused pane id points at a Background workspace's pane: no row
		// is selected, because the Active workspace's own pane is not focused.
		act(() => {
			useWorkspaceStore.setState({ activeWorkspaceId: "a" });
		});
		expect(rows().some((r) => r.getAttribute("aria-current"))).toBe(false);
	});

	it("clicking a row switches to its pane", () => {
		render();
		act(() => rows()[0].click());
		expect(switchToPane).toHaveBeenCalledWith("pa1");
	});

	it("right-clicking a row opens the Agent menu", () => {
		render();
		act(() => {
			rows()[1].dispatchEvent(
				new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
			);
		});
		const labels = Array.from(document.body.querySelectorAll("button"))
			.map((b) => b.textContent)
			.filter(Boolean);
		expect(labels).toContain("Switch To");
		expect(labels).toContain("Restart Agent…");
		expect(labels).toContain("Close Pane");
		expect(labels).not.toContain("Clear Attention Flag");
	});

	it("Open in Fleet Console focuses that Agent's tile", () => {
		useWindowUiStore.setState({
			fleetConsoleOpen: false,
			focusedTileId: null,
			spotlightTileId: null,
		});
		render();
		act(() => {
			rows()[0].dispatchEvent(
				new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
			);
		});
		const item = Array.from(document.body.querySelectorAll("button")).find(
			(b) => b.textContent === "Open in Fleet Console",
		);
		act(() => item?.click());
		const ui = useWindowUiStore.getState();
		expect(ui.fleetConsoleOpen).toBe(true);
		expect(ui.focusedTileId).toBe("pa1");
	});

	it("keeps its header and the dimmed Orchestrator row when no Agent runs", () => {
		usePtyActivityStore.setState({ activities: {} });
		render();
		expect(rows()).toHaveLength(0);
		expect(stoppedRow()?.textContent).toContain("Not running");
		expect(container.textContent).toContain("Agents");
		expect(count()).toBe("· 0");
	});

	describe("the Control badge", () => {
		const badge = (row: Element) =>
			row.querySelector('[data-testid="control-badge"]');
		const begin = (paneId: string, by: string) => {
			let end = () => {};
			act(() => {
				end = useControlBadgeStore.getState().begin(paneId, by);
			});
			return () => act(() => end());
		};
		afterEach(() => vi.useRealTimers());

		it("is on the driven pane's row only, grouped and flat", () => {
			begin("pa1", "Claude 2");
			for (const grouped of [true, false]) {
				useSettingsStore.setState({ agentsListGrouped: grouped });
				render();
				const driven = rows().filter((r) => badge(r));
				expect(driven).toHaveLength(1);
				expect(driven[0].title).toContain("Workspace alpha");
				expect(badge(driven[0])?.textContent).toBe("← Claude 2");
				// The row's tooltip names the caller; the badge has none of its own.
				expect(driven[0].title).toMatch(/\nClaude 2 is controlling this pane/);
				expect(badge(driven[0])?.hasAttribute("title")).toBe(false);
			}
		});

		it("goes away once the call is over and was seen", () => {
			vi.useFakeTimers();
			render();
			const end = begin("pa1", "Claude 2");
			end();
			expect(badge(rows()[0])).not.toBeNull();
			act(() => vi.advanceTimersByTime(BADGE_MIN_VISIBLE_MS));
			expect(badge(rows()[0])).toBeNull();
			expect(rows()[0].title).not.toContain("controlling");
		});

		it("does the row's Switch to on a click", () => {
			begin("pa1", "Claude 2");
			render();
			act(() => (badge(rows()[0]) as HTMLElement).click());
			expect(switchToPane).toHaveBeenCalledExactlyOnceWith("pa1");
		});
	});

	describe("the Orchestrator (ADR-0106)", () => {
		const orchestrator = (): WorkspaceWithTabs => ({
			...ws(
				"orch",
				"Orchestrator",
				[
					["o1", "Main", named("po", "o", "Orchestrator")],
					["o2", "Help", named("ph", "h", "Claude 7")],
				],
				9,
			),
			kind: "orchestrator",
		});
		const add = (running: string[]) => {
			useWorkspaceStore.setState((s) => ({
				workspaces: [...s.workspaces, orchestrator()],
			}));
			usePtyActivityStore.setState((s) => ({
				activities: {
					...s.activities,
					...Object.fromEntries(running.map((id) => [id, entry("agent")])),
				},
			}));
		};
		const primary = () =>
			rows().map(
				(r) =>
					r.querySelector('[data-testid="agent-row-primary"]')?.textContent,
			);

		it("is first with its helpers below, grouped and flat, and counted", () => {
			add(["o", "h"]);
			for (const grouped of [true, false]) {
				useSettingsStore.setState({ agentsListGrouped: grouped });
				render();
				expect(primary().slice(0, 2)).toEqual(["Orchestrator", "Claude 7"]);
				expect(stoppedRow()).toBeNull();
				expect(count()).toBe("· 4");
			}
			useSettingsStore.setState({ agentsListGrouped: true });
			render();
			// Its card carries no label.
			expect(groupLabels()).toEqual(["alpha", "beta"]);
		});

		it("shows the Control badge while another Agent drives it", () => {
			add(["o"]);
			act(() => {
				useControlBadgeStore.getState().begin("po", "Claude 2");
			});
			render();
			expect(
				rows()[0].querySelector('[data-testid="control-badge"]')?.textContent,
			).toBe("← Claude 2");
		});

		it("switches to its own pane on a click, and draws that row selected", () => {
			add(["o", "h"]);
			useWorkspaceStore.setState({
				activeWorkspaceId: "orch",
				focusedPaneId: "po",
			});
			render();
			expect(rows()[0].getAttribute("aria-current")).toBe("true");
			act(() => rows()[0].click());
			expect(switchToPane).toHaveBeenCalledWith("po");
			expect(startOrchestratorFromList).not.toHaveBeenCalled();
		});

		it("is dimmed above its helpers while it does not run, uncounted, and starts on a click", () => {
			add(["h"]);
			render();
			const first = container.querySelector('[data-testid="agents-group"]');
			expect(first?.firstElementChild).toBe(stoppedRow());
			expect(primary()[0]).toBe("Claude 7");
			expect(count()).toBe("· 3");
			act(() => stoppedRow()?.click());
			expect(startOrchestratorFromList).toHaveBeenCalledTimes(1);
		});

		it("says when it is starting, and when no Agent was chosen", () => {
			useOrchestratorStore.setState({ agentChosen: false });
			render();
			expect(stoppedRow()?.textContent).toContain(
				"Choose an agent to start it",
			);
			act(() => useOrchestratorStore.setState({ starting: true }));
			expect(stoppedRow()?.textContent).toContain("Starting…");
		});

		describe("the menu of its dimmed row", () => {
			const menuItems = () =>
				Array.from(document.body.querySelectorAll("button")).filter(
					(b) => !container.contains(b),
				);
			const item = (label: string) =>
				menuItems().find((b) => b.textContent === label);
			const openMenu = () => {
				const event = new MouseEvent("contextmenu", {
					bubbles: true,
					cancelable: true,
				});
				act(() => {
					stoppedRow()?.dispatchEvent(event);
				});
				return event;
			};
			const viewOpen = () => useWindowUiStore.getState().orchestratorViewOpen;

			it("opens in the grouped and the flat list, and starts nothing by itself", () => {
				for (const grouped of [true, false]) {
					useSettingsStore.setState({ agentsListGrouped: grouped });
					render();
					expect(openMenu().defaultPrevented).toBe(true);
					expect(menuItems().map((b) => b.textContent)).toEqual([
						"Start Orchestrator",
						"Open Orchestrator View",
					]);
					act(() => {
						document.dispatchEvent(
							new KeyboardEvent("keydown", { key: "Escape" }),
						);
					});
					expect(menuItems()).toEqual([]);
				}
				openMenu();
				act(() => {
					document.body.dispatchEvent(
						new MouseEvent("mousedown", { bubbles: true }),
					);
				});
				expect(menuItems()).toEqual([]);
				expect(startOrchestratorFromList).not.toHaveBeenCalled();
				expect(viewOpen()).toBe(false);
			});

			it("starts it once", () => {
				render();
				openMenu();
				act(() => item("Start Orchestrator")?.click());
				expect(startOrchestratorFromList).toHaveBeenCalledTimes(1);
				expect(viewOpen()).toBe(false);
				expect(menuItems()).toEqual([]);
			});

			it("opens its view without the row's start", () => {
				render();
				openMenu();
				act(() => item("Open Orchestrator View")?.click());
				expect(viewOpen()).toBe(true);
				expect(startOrchestratorFromList).not.toHaveBeenCalled();
				expect(menuItems()).toEqual([]);
			});

			it("greys out the start when one begins while it is open", () => {
				render();
				openMenu();
				expect(item("Start Orchestrator")?.disabled).toBe(false);
				act(() => useOrchestratorStore.setState({ starting: true }));
				expect(item("Start Orchestrator")?.disabled).toBe(true);
				act(() => item("Open Orchestrator View")?.click());
				expect(viewOpen()).toBe(true);
			});

			it("opens while it is starting", () => {
				useOrchestratorStore.setState({ starting: true });
				render();
				openMenu();
				expect(item("Start Orchestrator")?.disabled).toBe(true);
				expect(item("Open Orchestrator View")?.disabled).toBe(false);
			});

			it("has only the view while no Agent was chosen", () => {
				useOrchestratorStore.setState({ agentChosen: false });
				render();
				openMenu();
				expect(menuItems().map((b) => b.textContent)).toEqual([
					"Open Orchestrator View",
				]);
			});

			it("goes away with the row once the Orchestrator runs", () => {
				render();
				openMenu();
				expect(menuItems()).toHaveLength(2);
				act(() => add(["o"]));
				expect(stoppedRow()).toBeNull();
				expect(menuItems()).toEqual([]);
			});
		});

		it("has its view in the menu, and no rename", () => {
			add(["o"]);
			render();
			act(() => {
				rows()[0].dispatchEvent(
					new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
				);
			});
			const items = Array.from(document.body.querySelectorAll("button"));
			const labels = items.map((b) => b.textContent);
			expect(labels).not.toContain("Open in Fleet Console");
			expect(labels).not.toContain("Rename Agent…");
			act(() =>
				items.find((b) => b.textContent === "Open Orchestrator View")?.click(),
			);
			expect(useWindowUiStore.getState().orchestratorViewOpen).toBe(true);
		});
	});

	it("collapses to its header", () => {
		render();
		const header = container.querySelector("button[aria-expanded]");
		act(() => (header as HTMLButtonElement).click());
		expect(useWindowUiStore.getState().agentsListCollapsed).toBe(true);
		expect(rows()).toHaveLength(0);
		expect(
			container.querySelector('[data-testid="agents-count"]')?.textContent,
		).toBe("· 2");
	});
});

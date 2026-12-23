import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { OverviewBar, type OverviewBarProps } from "../OverviewBar";

function baseProps(): OverviewBarProps {
	return {
		openedWorkspaces: 0,
		totalWorkspaces: 0,
		idleAgents: 0,
		workingAgents: 0,
		waitingAgents: 0,
		readyAgents: 0,
		errorAgents: 0,
		subagentsByState: {
			error: 0,
			waiting: 0,
			ready: 0,
			working: 0,
			idle: 0,
		},
		idleShells: 0,
		workingShells: 0,
		errorShells: 0,
		reviewRequestedPrs: 0,
		myOpenPrs: 0,
		prRepoSlugsResolved: true,
		prPollingEnabled: true,
		showAgentWaiting: true,
		statisticsOpen: false,
		repeatingTasksOpen: false,
		onToggleRepeatingTasks: () => {},
		onToggleStatistics: () => {},
		fleetConsoleOpen: false,
		onToggleFleetConsole: () => {},
		orchestratorViewOpen: false,
		onToggleOrchestratorView: () => {},
	};
}

describe("OverviewBar", () => {
	let container: HTMLDivElement;
	let root: ReturnType<typeof createRoot>;

	beforeEach(() => {
		container = document.createElement("div");
		document.body.appendChild(container);
		root = createRoot(container);
	});

	afterEach(() => {
		act(() => {
			root.unmount();
		});
		container.remove();
	});

	it("renders the workspace tile with only the opened count; total lives in the tooltip", () => {
		act(() => {
			root.render(
				<OverviewBar
					{...baseProps()}
					openedWorkspaces={3}
					totalWorkspaces={8}
				/>,
			);
		});
		const tiles = Array.from(
			container.querySelectorAll("[title]"),
		) as HTMLElement[];
		const workspaceTile = tiles.find((el) =>
			el.getAttribute("title")?.includes("workspaces opened"),
		);
		expect(workspaceTile).toBeDefined();
		// Tile face shows only the opened count — the total is hidden in the tooltip.
		expect(workspaceTile?.textContent).toBe("3");
		expect(workspaceTile?.getAttribute("title")).toBe(
			"3 of 8 workspaces opened",
		);
	});

	it("puts each state's Subagents on that state's tile", () => {
		const base = baseProps();
		act(() => {
			root.render(
				<OverviewBar
					{...base}
					workingAgents={2}
					waitingAgents={1}
					subagentsByState={{ ...base.subagentsByState, working: 5 }}
				/>,
			);
		});
		const counts = container.querySelectorAll("[data-subagent-count]");
		expect(counts).toHaveLength(1);
		expect(counts[0].closest("[title]")?.getAttribute("title")).toBe(
			"Working agents — agent mid-turn (2) · 5 subagents running",
		);
	});

	it("renders all five agent counts and both PR counts", () => {
		act(() => {
			root.render(
				<OverviewBar
					{...baseProps()}
					openedWorkspaces={1}
					totalWorkspaces={2}
					idleAgents={4}
					workingAgents={2}
					waitingAgents={1}
					readyAgents={5}
					errorAgents={3}
					reviewRequestedPrs={9}
					myOpenPrs={7}
				/>,
			);
		});
		// Count chips: title attributes reliably identify each chip kind.
		const tooltipTexts = Array.from(container.querySelectorAll("[title]")).map(
			(el) => el.getAttribute("title") ?? "",
		);
		expect(tooltipTexts.some((t) => t.startsWith("Idle agents"))).toBe(true);
		expect(tooltipTexts.some((t) => t.startsWith("Working agents"))).toBe(true);
		expect(tooltipTexts.some((t) => t.startsWith("Waiting agents"))).toBe(true);
		expect(tooltipTexts.some((t) => t.startsWith("Ready agents"))).toBe(true);
		expect(tooltipTexts.some((t) => t.startsWith("Error agents"))).toBe(true);
		expect(tooltipTexts.some((t) => t.startsWith("Review requested"))).toBe(
			true,
		);
		expect(tooltipTexts.some((t) => t.startsWith("My open PRs"))).toBe(true);
	});

	it("dims chips with a zero count", () => {
		act(() => {
			root.render(
				<OverviewBar
					{...baseProps()}
					openedWorkspaces={2}
					totalWorkspaces={5}
					workingAgents={3}
				/>,
			);
		});
		const chips = Array.from(
			container.querySelectorAll("[title]"),
		) as HTMLElement[];
		const idleChip = chips.find((el) =>
			el.getAttribute("title")?.startsWith("Idle agents"),
		);
		const workingChip = chips.find((el) =>
			el.getAttribute("title")?.startsWith("Working agents"),
		);
		// Zero-count tiles drop to 0.4 — the "off" look. Active tiles render at
		// full opacity. The exact number matters because it's the contract for
		// the dimmed-zero treatment locked in design grilling.
		expect(idleChip?.style.opacity).toBe("0.4");
		expect(workingChip?.style.opacity).toBe("1");
	});

	it("mutes the workspace tile when no workspaces are opened, even if sidebar has some", () => {
		act(() => {
			root.render(
				<OverviewBar
					{...baseProps()}
					openedWorkspaces={0}
					totalWorkspaces={8}
				/>,
			);
		});
		const tiles = Array.from(
			container.querySelectorAll("[title]"),
		) as HTMLElement[];
		const workspaceTile = tiles.find((el) =>
			el.getAttribute("title")?.includes("workspaces opened"),
		);
		// Tile is muted because opened === 0, but the tooltip still reports
		// the true sidebar total so the user knows workspaces exist.
		expect(workspaceTile?.style.opacity).toBe("0.4");
		expect(workspaceTile?.getAttribute("title")).toBe(
			"0 of 8 workspaces opened",
		);
	});

	it("collapses counts > 99 to '99+' on the tile face; tooltip keeps the real number", () => {
		act(() => {
			root.render(
				<OverviewBar
					{...baseProps()}
					openedWorkspaces={150}
					totalWorkspaces={200}
					workingAgents={100}
					reviewRequestedPrs={42}
				/>,
			);
		});
		const tiles = Array.from(
			container.querySelectorAll("[title]"),
		) as HTMLElement[];
		const workspaceTile = tiles.find((el) =>
			el.getAttribute("title")?.includes("workspaces opened"),
		);
		const workingTile = tiles.find((el) =>
			el.getAttribute("title")?.startsWith("Working agents"),
		);
		const reviewTile = tiles.find((el) =>
			el.getAttribute("title")?.startsWith("Review requested"),
		);
		// Tile face: capped at 99+.
		expect(workspaceTile?.textContent).toBe("99+");
		expect(workingTile?.textContent).toBe("99+");
		// Under-100 counts render uncapped.
		expect(reviewTile?.textContent).toBe("42");
		// Tooltips keep the real numbers — capping is a display concern only.
		expect(workspaceTile?.getAttribute("title")).toBe(
			"150 of 200 workspaces opened",
		);
		expect(workingTile?.getAttribute("title")).toContain("(100)");
	});

	it("renders three shell tiles (Idle, Busy, Error) and no Finished tile — shells skip Ready (ADR-0009)", () => {
		act(() => {
			root.render(
				<OverviewBar
					{...baseProps()}
					idleShells={2}
					workingShells={1}
					errorShells={1}
				/>,
			);
		});
		const tooltipTexts = Array.from(container.querySelectorAll("[title]")).map(
			(el) => el.getAttribute("title") ?? "",
		);
		expect(tooltipTexts.some((t) => t.startsWith("Idle terminals"))).toBe(true);
		expect(tooltipTexts.some((t) => t.startsWith("Busy terminals"))).toBe(true);
		expect(tooltipTexts.some((t) => t.startsWith("Error terminals"))).toBe(
			true,
		);
		// No "Finished terminals" tile — shell-mode PTYs never enter Ready.
		expect(tooltipTexts.some((t) => t.startsWith("Finished terminals"))).toBe(
			false,
		);
	});

	it("hides the Waiting agent tile when showAgentWaiting is false", () => {
		act(() => {
			root.render(
				<OverviewBar
					{...baseProps()}
					showAgentWaiting={false}
					waitingAgents={3}
				/>,
			);
		});
		const tooltipTexts = Array.from(container.querySelectorAll("[title]")).map(
			(el) => el.getAttribute("title") ?? "",
		);
		// Idle agent tile still present, Waiting tile gone.
		expect(tooltipTexts.some((t) => t.startsWith("Idle agents"))).toBe(true);
		expect(tooltipTexts.some((t) => t.startsWith("Waiting agents"))).toBe(
			false,
		);
	});

	it("says the PR counts are profile-scoped, and waits for the repo set", () => {
		act(() => {
			root.render(
				<OverviewBar {...baseProps()} reviewRequestedPrs={4} myOpenPrs={2} />,
			);
		});
		const titleOf = (prefix: string) =>
			Array.from(container.querySelectorAll("[title]"))
				.map((el) => el.getAttribute("title") ?? "")
				.find((t) => t.startsWith(prefix)) ?? "";
		expect(titleOf("Review requested")).toContain("this profile's repos");
		expect(titleOf("My open PRs")).toContain("this profile's repos");

		// Before the repository set resolves, a count of 0 is structural, not
		// real — the tile says so instead of reading as "nothing to do".
		act(() => {
			root.render(<OverviewBar {...baseProps()} prRepoSlugsResolved={false} />);
		});
		expect(titleOf("Review requested")).toContain("resolving");
	});

	it("includes the count in each chip's tooltip", () => {
		act(() => {
			root.render(
				<OverviewBar
					{...baseProps()}
					workingAgents={2}
					reviewRequestedPrs={4}
				/>,
			);
		});
		const chips = Array.from(
			container.querySelectorAll("[title]"),
		) as HTMLElement[];
		const workingChip = chips.find((el) =>
			el.getAttribute("title")?.startsWith("Working agents"),
		);
		const reviewChip = chips.find((el) =>
			el.getAttribute("title")?.startsWith("Review requested"),
		);
		expect(workingChip?.getAttribute("title")).toContain("(2)");
		expect(reviewChip?.getAttribute("title")).toContain("(4)");
	});

	it("the Fleet Console button reports its state and toggles", () => {
		let clicks = 0;
		act(() => {
			root.render(
				<OverviewBar
					{...baseProps()}
					fleetConsoleOpen={true}
					onToggleFleetConsole={() => {
						clicks++;
					}}
				/>,
			);
		});
		const button = Array.from(container.querySelectorAll("button")).find((b) =>
			b.getAttribute("title")?.startsWith("Fleet Console"),
		);
		expect(button?.getAttribute("aria-pressed")).toBe("true");
		act(() => {
			button?.click();
		});
		expect(clicks).toBe(1);
	});

	it("the Orchestrator button carries the Orchestrator badge while an Agent runs there", () => {
		const orchTab = (layout: object) => ({
			id: "ot",
			workspaceId: "orch",
			name: "Orchestrator",
			layoutJson: JSON.stringify(layout),
			position: 0,
			createdAt: 0,
			updatedAt: 0,
		});
		useWorkspaceStore.setState({
			workspaces: [
				{
					id: "orch",
					kind: "orchestrator",
					tabs: [
						orchTab({
							type: "split",
							id: "s",
							direction: "horizontal",
							ratio: 0.5,
							first: {
								type: "terminal",
								id: "o1",
								ptyId: "p-o1",
								agentHandle: "Orchestrator",
							},
							second: { type: "terminal", id: "h1", ptyId: "p-h1" },
						}),
					],
				},
			] as never,
		});
		usePtyActivityStore.setState({
			panePtyMap: {},
			activities: {
				"p-o1": { state: "idle", detectionMode: "agent" },
				"p-h1": { state: "waiting", detectionMode: "agent" },
			} as never,
		});
		act(() => {
			root.render(<OverviewBar {...baseProps()} />);
		});
		const button = Array.from(container.querySelectorAll("button")).find((b) =>
			b.getAttribute("title")?.startsWith("Orchestrator"),
		);
		const badge = button?.querySelector("[data-testid=view-toggle-badge]");
		// A Waiting helper turns the badge to Waiting; the tooltip says who.
		expect(badge?.getAttribute("data-status")).toBe("skyblue");
		expect(button?.getAttribute("title")).toContain(
			"Orchestrator · Idle\nHelpers · 1 Waiting",
		);

		// No Agent there: no badge.
		act(() => {
			usePtyActivityStore.setState({ activities: {} });
		});
		expect(button?.querySelector("[data-testid=view-toggle-badge]")).toBeNull();
		useWorkspaceStore.setState({ workspaces: [] });
	});
});

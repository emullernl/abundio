// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { ORCHESTRATOR_TOP_DEFAULT, useWindowUiStore } from "../windowUiStore";

/** Fold state for Worktree sets — see the "Folded set" entry in GLOSSARY.md. */
describe("windowUiStore — folded sets", () => {
	beforeEach(() => {
		useWindowUiStore.setState({ foldedSetKeys: [] });
	});

	it("starts with nothing folded", () => {
		expect(useWindowUiStore.getState().foldedSetKeys).toEqual([]);
	});

	it("toggles a set folded and back", () => {
		const { toggleSetFolded } = useWindowUiStore.getState();
		toggleSetFolded("/repo/.git");
		expect(useWindowUiStore.getState().foldedSetKeys).toEqual(["/repo/.git"]);
		toggleSetFolded("/repo/.git");
		expect(useWindowUiStore.getState().foldedSetKeys).toEqual([]);
	});

	it("keeps sets independent", () => {
		const { toggleSetFolded } = useWindowUiStore.getState();
		toggleSetFolded("/a/.git");
		toggleSetFolded("/b/.git");
		toggleSetFolded("/a/.git");
		expect(useWindowUiStore.getState().foldedSetKeys).toEqual(["/b/.git"]);
	});

	it("setSetFolded is idempotent — no duplicate keys, no-op when unchanged", () => {
		const { setSetFolded } = useWindowUiStore.getState();
		setSetFolded("/repo/.git", true);
		const after = useWindowUiStore.getState().foldedSetKeys;
		setSetFolded("/repo/.git", true);
		// Same array identity: an unchanged call must not re-render subscribers.
		expect(useWindowUiStore.getState().foldedSetKeys).toBe(after);
		expect(after).toEqual(["/repo/.git"]);
		setSetFolded("/repo/.git", false);
		expect(useWindowUiStore.getState().foldedSetKeys).toEqual([]);
		setSetFolded("/never-folded/.git", false);
		expect(useWindowUiStore.getState().foldedSetKeys).toEqual([]);
	});

	it("persists fold state for this window", () => {
		useWindowUiStore.getState().toggleSetFolded("/repo/.git");
		const raw = localStorage.getItem("abundio-window-ui-main");
		expect(raw).toBeTruthy();
		expect(JSON.parse(raw as string).state.foldedSetKeys).toEqual([
			"/repo/.git",
		]);
	});
});

describe("windowUiStore — Opened filter", () => {
	it("is off by default, also for a stored state from before it", async () => {
		expect(useWindowUiStore.getInitialState().openedWorkspacesOnly).toBe(false);
		localStorage.setItem(
			"abundio-window-ui-main",
			JSON.stringify({ state: { sidebarCollapsed: true }, version: 3 }),
		);
		await useWindowUiStore.persist.rehydrate();
		expect(useWindowUiStore.getState().openedWorkspacesOnly).toBe(false);
		useWindowUiStore.setState({ sidebarCollapsed: false });
	});

	it("survives a reload of this Window", async () => {
		useWindowUiStore.getState().toggleOpenedWorkspacesOnly();
		const stored = localStorage.getItem("abundio-window-ui-main") as string;
		useWindowUiStore.setState({ openedWorkspacesOnly: false });
		localStorage.setItem("abundio-window-ui-main", stored);
		await useWindowUiStore.persist.rehydrate();
		expect(useWindowUiStore.getState().openedWorkspacesOnly).toBe(true);
		useWindowUiStore.setState({ openedWorkspacesOnly: false });
	});
});

/** Fleet Console vs Statistics overlay — see ADR-0040. */
describe("windowUiStore — Fleet Console", () => {
	beforeEach(() => {
		useWindowUiStore.setState({
			fleetConsoleOpen: false,
			statisticsOverlayOpen: false,
		});
	});

	it("toggles on and off", () => {
		const { toggleFleetConsole } = useWindowUiStore.getState();
		toggleFleetConsole();
		expect(useWindowUiStore.getState().fleetConsoleOpen).toBe(true);
		toggleFleetConsole();
		expect(useWindowUiStore.getState().fleetConsoleOpen).toBe(false);
	});

	it("opening the console closes Statistics", () => {
		useWindowUiStore.setState({ statisticsOverlayOpen: true });
		useWindowUiStore.getState().toggleFleetConsole();
		const s = useWindowUiStore.getState();
		expect(s.fleetConsoleOpen).toBe(true);
		expect(s.statisticsOverlayOpen).toBe(false);
	});

	it("Statistics covers the console and closing it reveals the console", () => {
		useWindowUiStore.getState().toggleFleetConsole();
		useWindowUiStore.getState().toggleStatisticsOverlay();
		expect(useWindowUiStore.getState().fleetConsoleOpen).toBe(true);
		useWindowUiStore.getState().toggleStatisticsOverlay();
		const s = useWindowUiStore.getState();
		expect(s.statisticsOverlayOpen).toBe(false);
		expect(s.fleetConsoleOpen).toBe(true);
	});

	it("the toggle pressed under Statistics shows the console, not hides it", () => {
		useWindowUiStore.getState().toggleFleetConsole();
		useWindowUiStore.getState().toggleStatisticsOverlay();
		useWindowUiStore.getState().toggleFleetConsole();
		const s = useWindowUiStore.getState();
		expect(s.statisticsOverlayOpen).toBe(false);
		expect(s.fleetConsoleOpen).toBe(true);
	});
});

describe("windowUiStore — Orchestrator view (ADR-0057)", () => {
	beforeEach(() => {
		useWindowUiStore.setState({
			fleetConsoleOpen: false,
			orchestratorViewOpen: false,
			statisticsOverlayOpen: false,
		});
	});

	it("is exclusive with the Fleet Console, both ways", () => {
		const ui = () => useWindowUiStore.getState();
		ui().toggleOrchestratorView();
		expect(ui().orchestratorViewOpen).toBe(true);
		ui().toggleFleetConsole();
		expect(ui().fleetConsoleOpen).toBe(true);
		expect(ui().orchestratorViewOpen).toBe(false);
		ui().setOrchestratorViewOpen(true);
		expect(ui().fleetConsoleOpen).toBe(false);
		ui().setFleetConsoleOpen(true);
		expect(ui().orchestratorViewOpen).toBe(false);
	});

	it("reveals itself from under Statistics instead of closing", () => {
		useWindowUiStore.setState({
			orchestratorViewOpen: true,
			statisticsOverlayOpen: true,
		});
		useWindowUiStore.getState().toggleOrchestratorView();
		const s = useWindowUiStore.getState();
		expect(s.orchestratorViewOpen).toBe(true);
		expect(s.statisticsOverlayOpen).toBe(false);
	});

	it("showWorkspaceView leaves both other views", () => {
		useWindowUiStore.setState({ orchestratorViewOpen: true });
		useWindowUiStore.getState().showWorkspaceView();
		expect(useWindowUiStore.getState().orchestratorViewOpen).toBe(false);
		useWindowUiStore.setState({ fleetConsoleOpen: true });
		useWindowUiStore.getState().showWorkspaceView();
		expect(useWindowUiStore.getState().fleetConsoleOpen).toBe(false);
	});

	it("gives the top area two thirds by default, the panes a third", () => {
		expect(ORCHESTRATOR_TOP_DEFAULT).toBeCloseTo(2 / 3);
	});

	const migrate = (state: object, version: number) => {
		const fn = useWindowUiStore.persist.getOptions().migrate;
		if (!fn) throw new Error("expected a migrate function");
		return fn(state, version) as Record<string, unknown>;
	};

	it("moves the old 50% default to the new one", () => {
		expect(migrate({ orchestratorTopRatio: 0.5 }, 2).orchestratorTopRatio).toBe(
			ORCHESTRATOR_TOP_DEFAULT,
		);
	});

	it("keeps a split the user dragged", () => {
		expect(migrate({ orchestratorTopRatio: 0.4 }, 2).orchestratorTopRatio).toBe(
			0.4,
		);
		expect(migrate({ orchestratorTopRatio: 0.5 }, 3).orchestratorTopRatio).toBe(
			0.5,
		);
	});

	it("leaves a state without the field alone, for merge to fill", () => {
		expect(migrate({}, 2)).not.toHaveProperty("orchestratorTopRatio");
	});

	it("runs a v1 state through both the v2 and the v3 steps", () => {
		const s = migrate(
			{ orchestratorTopRatio: 0.5, fleetGrid: { filmstripRatio: 0.25 } },
			1,
		);
		expect(s.orchestratorTopRatio).toBe(ORCHESTRATOR_TOP_DEFAULT);
		expect((s.fleetGrid as { filmstripRatio: number }).filmstripRatio).toBe(
			1 / 3,
		);
	});
});

describe("windowUiStore — the Peek's width", () => {
	beforeEach(() => {
		useWindowUiStore.setState({ peekTerminalWidth: null });
	});

	it("starts with no width of its own (half the area)", () => {
		expect(useWindowUiStore.getState().peekTerminalWidth).toBeNull();
	});

	it("keeps a dragged width, rounded and never under the terminal minimum", () => {
		const { setPeekTerminalWidth } = useWindowUiStore.getState();
		setPeekTerminalWidth(512.6);
		expect(useWindowUiStore.getState().peekTerminalWidth).toBe(513);
		setPeekTerminalWidth(10);
		expect(useWindowUiStore.getState().peekTerminalWidth).toBe(260);
		setPeekTerminalWidth(Number.NaN);
		expect(useWindowUiStore.getState().peekTerminalWidth).toBe(260);
	});
});

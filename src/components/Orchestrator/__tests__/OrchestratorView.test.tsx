import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
// The graph is not under test here, and React Flow needs layout APIs jsdom lacks.
vi.mock("../OrchestratorGraph", () => ({
	OrchestratorGraph: () => <div>GRAPH</div>,
}));
// The borrowed terminal is not under test here either.
vi.mock("../PeekPane", () => ({
	PeekPane: ({ paneId }: { paneId: string }) => <div>PEEK {paneId}</div>,
}));
vi.mock("../../FileViewer/FilePane", () => ({
	FilePane: ({ paneId }: { paneId: string }) => <div data-file={paneId} />,
}));

import { orchestrator } from "../../../lib/ipc";
import { closePeek, peekAgent } from "../../../lib/orchestratorActions";
import { useOrchestratorStore } from "../../../stores/orchestratorStore";
import { useWindowUiStore } from "../../../stores/windowUiStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import { layOutTabs, mouse } from "../../__tests__/tabDragHelpers";
import { OrchestratorView } from "../OrchestratorView";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

class NoResize {
	observe() {}
	disconnect() {}
	unobserve() {}
}

describe("OrchestratorView", () => {
	let host: HTMLDivElement;
	let root: Root;

	beforeEach(() => {
		(globalThis as { ResizeObserver?: unknown }).ResizeObserver = NoResize;
		useWindowUiStore.setState({
			orchestratorViewOpen: true,
			orchestratorTopCollapsed: false,
		});
		host = document.createElement("div");
		document.body.appendChild(host);
		root = createRoot(host);
	});

	afterEach(() => {
		act(() => root.unmount());
		host.remove();
	});

	const render = () =>
		act(() => root.render(<OrchestratorView topOffset={0} />));

	it("shows the picker over the pane once its Agent has exited", () => {
		useOrchestratorStore.setState({
			phase: "ready",
			agentId: "claude",
			changingAgent: false,
			exited: true,
		});
		render();
		expect(host.textContent).toContain("The Orchestrator has stopped");
		expect(host.textContent).not.toContain("Starting the Orchestrator");
	});

	it("shows nothing over the pane while the Orchestrator runs", () => {
		useOrchestratorStore.setState({
			phase: "ready",
			agentId: "claude",
			changingAgent: false,
			exited: false,
		});
		render();
		expect(host.textContent).not.toContain("has stopped");
		expect(host.textContent).not.toContain("Starting the Orchestrator");
	});

	it("peeks at an Agent beside the graph, and closes the Peek", () => {
		useOrchestratorStore.setState({
			phase: "ready",
			agentId: "claude",
			changingAgent: false,
			exited: false,
			peekPaneId: null,
			selectedPaneId: null,
		});
		render();
		act(() => peekAgent("p1"));
		expect(useOrchestratorStore.getState()).toMatchObject({
			peekPaneId: "p1",
			selectedPaneId: "p1",
		});
		// Another Agent replaces it.
		act(() => peekAgent("p2"));
		expect(useOrchestratorStore.getState().peekPaneId).toBe("p2");
		act(() => closePeek());
		expect(useOrchestratorStore.getState().peekPaneId).toBeNull();
	});

	describe("file tabs", () => {
		const ids = () => useOrchestratorStore.getState().fileTabs.map((t) => t.id);
		const tabEl = (id: string) =>
			host.querySelector(`[data-orchestrator-tab-id="${id}"]`) as HTMLElement;
		const menuItem = (label: string) =>
			Array.from(
				document.querySelectorAll<HTMLButtonElement>("[data-tab-menu] button"),
			).find((b) => b.textContent === label) as HTMLButtonElement;

		beforeEach(() => {
			vi.spyOn(orchestrator, "reorderTabs").mockImplementation((_id, order) =>
				Promise.resolve(order),
			);
			vi.spyOn(orchestrator, "removeTab").mockResolvedValue();
			useWorkspaceStore.setState({
				workspaces: [{ id: "w", name: "W", rootFolder: "/w", tabs: [] }],
			} as never);
			useOrchestratorStore.setState({
				phase: "ready",
				exited: false,
				selectedTabId: "c",
				fileTabs: ["c", "a", "b"].map((id) => ({
					id,
					workspaceId: "w",
					kind: "file" as const,
					path: `/w/${id}.md`,
					commitOid: null,
					view: null,
				})),
			});
			render();
			layOutTabs(host, "data-orchestrator-tab-id");
		});
		afterEach(async () => {
			// A drag swallows the click right after it.
			await act(() => new Promise((r) => setTimeout(r, 5)));
			act(() =>
				useOrchestratorStore.setState({ fileTabs: [], selectedTabId: null }),
			);
			vi.restoreAllMocks();
		});

		it("drags one, never before Agents, and leaves the files where they are", () => {
			const files = () =>
				Array.from(host.querySelectorAll("[data-file]"), (el) =>
					el.getAttribute("data-file"),
				);
			const before = files();
			const press = mouse(tabEl("b"), "mousedown", 250);
			expect(press.defaultPrevented).toBe(true);
			// Over the Agents tab, left of the strip.
			mouse(document, "mousemove", -10);
			mouse(document, "mouseup", -10);
			expect(ids()).toEqual(["b", "c", "a"]);
			expect(files()).toEqual(before);
			const strip = tabEl("b").parentElement?.parentElement;
			expect(strip?.firstElementChild?.textContent).toBe("Agents");
			expect(useOrchestratorStore.getState().selectedTabId).toBe("c");
		});

		it("moves and closes one from its menu, which Agents does not have", () => {
			const agents = tabEl("c").parentElement?.previousElementSibling;
			mouse(agents as Element, "contextmenu", 0);
			expect(document.querySelector("[data-tab-menu]")).toBeNull();
			mouse(tabEl("c"), "contextmenu", 10);
			expect(menuItem("Move Left").disabled).toBe(true);
			act(() => menuItem("Move Right").click());
			expect(ids()).toEqual(["a", "c", "b"]);
			expect(document.querySelector("[data-tab-menu]")).toBeNull();
			mouse(tabEl("a"), "contextmenu", 10);
			act(() => menuItem("Close").click());
			expect(ids()).toEqual(["c", "b"]);
		});
	});
});

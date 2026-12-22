// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../terminalManager", () => ({
	retryContainerRefusedPanes: vi.fn(() => Promise.resolve()),
	livePtyIdByPane: () => ({}),
	killUnmountedPanePty: vi.fn(),
	restartPanePty: vi.fn(() => Promise.resolve()),
}));

import { useAgentSignalsStore } from "../../stores/agentSignalsStore";
import { useContainerStore } from "../../stores/containerStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import {
	__isRemadeForTests,
	reportContainerFailure,
	takeContainerInfo,
} from "../containerSync";
import { clearPaneSignals } from "../paneRestart";
import type { ContainerInfo, WorkspaceWithTabs } from "../types";

const info = (phase: ContainerInfo["phase"]): ContainerInfo => ({
	workspaceId: "ws-a",
	enabled: true,
	phase,
	container: "abundio-a",
	source: "default",
	image: null,
	newerImage: false,
	message: null,
	copySkills: true,
	forwards: [],
	ownerId: "ws-b",
	members: ["ws-b", "ws-a"],
	groupKey: "ws-b",
});

beforeEach(() => {
	useWorkspaceStore.setState({
		workspaces: [
			{
				id: "ws-a",
				name: "a",
				rootFolder: "/a",
				tabs: [
					{
						id: "t1",
						name: "t",
						layoutJson: JSON.stringify({
							type: "terminal",
							id: "pane-1",
							ptyId: "pty-1",
						}),
					},
				],
			} as unknown as WorkspaceWithTabs,
		],
		ptyStatuses: {},
	});
	const act = usePtyActivityStore.getState();
	act.removePty("pty-1");
	act.initPty("pty-1", "agent");
	usePtyActivityStore.setState({
		panePtyMap: { "pane-1": "pty-1" },
		openedWorkspaceIds: new Set(["ws-a"]),
	});
	useAgentSignalsStore.getState().take({
		paneId: "pane-1",
		workspaceId: "ws-a",
		flag: { id: "f1", message: "look at this", at: 1, by: "Agent One" },
		progress: "step 2 of 5",
	});
	useContainerStore.setState({ byWorkspace: {} });
});

const signals = () => ({
	status: usePtyActivityStore.getState().activities["pty-1"],
	flag: useAgentSignalsStore.getState().flags["pane-1"],
	progress: useAgentSignalsStore.getState().progress["pane-1"],
});

describe("clearing a pane's signals (ABUNDIO-9)", () => {
	it("clearPaneSignals drops its status, Attention flag and Progress line", () => {
		clearPaneSignals("pane-1", "pty-1");
		expect(signals()).toEqual({
			status: undefined,
			flag: undefined,
			progress: undefined,
		});
	});

	it("a terminal that died with its Shared container shows nothing while it is made again", () => {
		takeContainerInfo(info("ready"));
		useWorkspaceStore.setState({
			ptyStatuses: { "pty-1": { type: "exited", code: 137 } } as never,
		});
		takeContainerInfo(info("preparing"));
		expect(signals().status).toBeUndefined();
		expect(signals().flag).toBeUndefined();
	});

	it("leaves a running terminal's signals alone", () => {
		takeContainerInfo(info("ready"));
		takeContainerInfo(info("preparing"));
		expect(signals().status).toBeDefined();
		expect(signals().flag).toBeDefined();
	});
});

describe("waiting for a Shared container to run again (ABUNDIO-9 review)", () => {
	const exited = () =>
		useWorkspaceStore.setState({
			ptyStatuses: { "pty-1": { type: "exited", code: 1 } } as never,
		});

	it("stops keeping exits quiet once the container failed", () => {
		takeContainerInfo(info("ready"));
		takeContainerInfo(info("preparing"));
		takeContainerInfo(info("failed"));
		exited();
		takeContainerInfo(info("failed"));
		expect(signals().status).toBeDefined();
		expect(signals().flag).toBeDefined();
	});

	it("stops waiting when the Workspace leaves the group", () => {
		takeContainerInfo(info("ready"));
		takeContainerInfo(info("preparing"));
		expect(__isRemadeForTests("ws-a")).toBe(true);
		takeContainerInfo({ ...info("preparing"), members: ["ws-a"] });
		expect(__isRemadeForTests("ws-a")).toBe(false);
	});

	it("stops waiting when the Workspace is closed in this Window", () => {
		takeContainerInfo(info("ready"));
		takeContainerInfo(info("preparing"));
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set() });
		takeContainerInfo(info("preparing"));
		expect(__isRemadeForTests("ws-a")).toBe(false);
	});
});

describe("reportContainerFailure", () => {
	it("shows a failed change on the Workspace's Container panel and log", () => {
		vi.spyOn(console, "warn").mockImplementation(() => {});
		useContainerStore.getState().apply(info("ready"));
		reportContainerFailure("ws-a", new Error("folder is gone"));
		const shown = useContainerStore.getState().byWorkspace["ws-a"];
		expect(shown.phase).toBe("failed");
		expect(shown.message).toBe("folder is gone");
		expect(
			useContainerStore.getState().logs["ws-a"]?.[
				useContainerStore.getState().logs["ws-a"].length - 1
			],
		).toContain("folder is gone");
	});
});

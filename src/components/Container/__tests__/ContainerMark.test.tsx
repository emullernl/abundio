import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { ContainerInfo, WorkspaceWithTabs } from "../../../lib/types";
import { useContainerStore } from "../../../stores/containerStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import { ContainerMark, PaneContainerMark } from "../ContainerMark";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

const info = (over: Partial<ContainerInfo> = {}): ContainerInfo => ({
	workspaceId: "boxed",
	enabled: true,
	phase: "ready",
	container: "abundio-boxed",
	source: "default",
	image: "img",
	newerImage: false,
	message: null,
	skillsOffered: false,
	forwards: [{ containerPort: 5173, localPort: 5173 }],
	...over,
});

const ws = (id: string, paneId: string) =>
	({
		id,
		name: id,
		rootFolder: `/${id}`,
		tabs: [
			{
				id: `t-${id}`,
				workspaceId: id,
				name: "T",
				layoutJson: JSON.stringify({ type: "terminal", id: paneId, ptyId: "" }),
				position: 0,
				createdAt: 0,
				updatedAt: 0,
			},
		],
	}) as unknown as WorkspaceWithTabs;

beforeEach(() => {
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
	useWorkspaceStore.setState({
		workspaces: [ws("boxed", "p-boxed"), ws("plain", "p-plain")],
	});
	useContainerStore.setState({
		byWorkspace: {
			boxed: info(),
			plain: info({ workspaceId: "plain", enabled: false, phase: "off" }),
		},
	});
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

const mark = () => container.querySelector("[data-container-mark]");

describe("ContainerMark (ABIO-16)", () => {
	it("marks a Container workspace, with its name, state and forwards", () => {
		act(() => root.render(<ContainerMark workspaceId="boxed" />));
		expect(mark()?.getAttribute("data-container-mark")).toBe("muted");
		expect(mark()?.getAttribute("title")).toBe(
			"Container: abundio-boxed\nRunning\nlocalhost:5173 → 5173",
		);
	});

	it("draws nothing for any other Workspace", () => {
		act(() => root.render(<ContainerMark workspaceId="plain" />));
		expect(mark()).toBeNull();
		act(() => root.render(<ContainerMark workspaceId="unknown" />));
		expect(mark()).toBeNull();
	});

	it("turns amber when the container cannot start", () => {
		useContainerStore.setState({
			byWorkspace: { boxed: info({ phase: "dockerUnavailable" }) },
		});
		act(() => root.render(<ContainerMark workspaceId="boxed" />));
		expect(mark()?.getAttribute("data-container-mark")).toBe("warning");
	});

	it("shows in a pane's title bar only for a Container workspace's pane", () => {
		act(() => root.render(<PaneContainerMark paneId="p-boxed" />));
		expect(mark()).not.toBeNull();
		act(() => root.render(<PaneContainerMark paneId="p-plain" />));
		expect(mark()).toBeNull();
	});
});

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ContainerInfo, WorkspaceWithTabs } from "../../lib/types";

const info = (over: Partial<ContainerInfo> = {}): ContainerInfo => ({
	workspaceId: "ws-1",
	enabled: false,
	phase: "off",
	container: null,
	source: null,
	image: null,
	newerImage: false,
	message: null,
	copySkills: true,
	forwards: [],
	...over,
});

const setEnabled = vi.fn<(id: string, on: boolean) => Promise<ContainerInfo>>();
const setCopySkills =
	vi.fn<(id: string, copy: boolean) => Promise<ContainerInfo>>();
const setCopyMcp =
	vi.fn<(id: string, copy: boolean) => Promise<ContainerInfo>>();
const setSharedWith =
	vi.fn<(id: string, owner: string | null) => Promise<ContainerInfo>>();
vi.mock("../../lib/ipc", async (importOriginal) => {
	const real = await importOriginal<typeof import("../../lib/ipc")>();
	return {
		...real,
		containersApi: {
			...real.containersApi,
			setEnabled: (id: string, on: boolean) => setEnabled(id, on),
			setCopySkills: (id: string, copy: boolean) => setCopySkills(id, copy),
			setCopyMcp: (id: string, copy: boolean) => setCopyMcp(id, copy),
			setSharedWith: (id: string, owner: string | null) =>
				setSharedWith(id, owner),
			dockerCheck: () => Promise.resolve({ installed: true, running: true }),
		},
	};
});
vi.mock("../../lib/paneRestart", () => ({
	collectLivePanes: () => [],
	restartWorkspacePtys: vi.fn(() => Promise.resolve()),
}));
vi.mock("../../lib/containerSync", () => ({
	takeContainerInfo: vi.fn(),
	prepareIfNeeded: vi.fn(() => Promise.resolve()),
}));
vi.mock("../../stores/workspaceEnvStore", () => ({
	useWorkspaceEnvStore: (sel: (s: unknown) => unknown) =>
		sel({ load: () => {}, reset: () => {} }),
}));

import { useContainerStore } from "../../stores/containerStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { WorkspaceSettingsDialog } from "../WorkspaceSettingsDialog";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
const onClose = vi.fn();

beforeEach(() => {
	setEnabled.mockReset();
	setCopySkills.mockReset();
	setCopySkills.mockResolvedValue(info({ copySkills: false }));
	setCopyMcp.mockReset();
	setCopyMcp.mockResolvedValue(info({ copyMcp: false }));
	setEnabled.mockResolvedValue(info({ enabled: true, phase: "stopped" }));
	onClose.mockReset();
	useWorkspaceStore.setState({
		workspaces: [
			{
				id: "ws-1",
				name: "api",
				rootFolder: "/src/api",
				kind: "work",
				worktreeSetupCommands: "",
				tabs: [],
			} as unknown as WorkspaceWithTabs,
		],
	});
	useContainerStore.setState({ byWorkspace: { "ws-1": info() } });
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

async function openContainerTab() {
	await act(async () => {
		root.render(
			<WorkspaceSettingsDialog
				workspaceId="ws-1"
				isMainWorktree={false}
				onClose={onClose}
			/>,
		);
	});
	const tab = [...container.querySelectorAll("button")].find(
		(b) => b.textContent === "Container",
	);
	await act(async () => {
		tab?.click();
	});
	// The tab's content swaps after its exit animation.
	let runSwitch: HTMLButtonElement | null = null;
	for (let i = 0; i < 50 && !runSwitch; i++) {
		await act(async () => {
			await new Promise((r) => setTimeout(r, 20));
		});
		runSwitch = container.querySelector<HTMLButtonElement>(
			'[aria-label="Run in container"]',
		);
	}
	await act(async () => {
		runSwitch?.click();
	});
	return runSwitch;
}

const done = () =>
	[...container.querySelectorAll("button")].find(
		(b) => b.textContent === "Done",
	);

describe("Workspace settings: Run in container (ABIO-16)", () => {
	it("waits for Done before switching", async () => {
		const runSwitch = await openContainerTab();
		expect(runSwitch?.getAttribute("aria-checked")).toBe("true");
		expect(setEnabled).not.toHaveBeenCalled();
		expect(container.querySelector("[data-container-pending]")).not.toBeNull();
		await act(async () => {
			done()?.click();
		});
		expect(setEnabled).toHaveBeenCalledWith("ws-1", true);
		expect(onClose).toHaveBeenCalled();
	});

	it("applies Copy my skills on Done too", async () => {
		useContainerStore.setState({
			byWorkspace: { "ws-1": info({ enabled: true, phase: "stopped" }) },
		});
		// Opening the tab flips Run in container off; turn it back on.
		const runSwitch = await openContainerTab();
		await act(async () => {
			runSwitch?.click();
		});
		const copy = container.querySelector<HTMLButtonElement>(
			'[data-copy-skills] [role="switch"]',
		);
		await act(async () => {
			copy?.click();
		});
		expect(copy?.getAttribute("aria-checked")).toBe("false");
		expect(setCopySkills).not.toHaveBeenCalled();
		await act(async () => {
			done()?.click();
		});
		expect(setCopySkills).toHaveBeenCalledWith("ws-1", false);
		expect(setEnabled).not.toHaveBeenCalled();
		expect(onClose).toHaveBeenCalled();
	});

	it("applies Copy my MCP servers on Done too", async () => {
		useContainerStore.setState({
			byWorkspace: { "ws-1": info({ enabled: true, phase: "stopped" }) },
		});
		const runSwitch = await openContainerTab();
		await act(async () => {
			runSwitch?.click();
		});
		const mcp = container.querySelector<HTMLButtonElement>(
			'[data-copy-mcp] [role="switch"]',
		);
		await act(async () => {
			mcp?.click();
		});
		expect(mcp?.getAttribute("aria-checked")).toBe("false");
		expect(setCopyMcp).not.toHaveBeenCalled();
		await act(async () => {
			done()?.click();
		});
		expect(setCopyMcp).toHaveBeenCalledWith("ws-1", false);
		expect(setCopySkills).not.toHaveBeenCalled();
		expect(onClose).toHaveBeenCalled();
	});

	it("drops the change on Escape", async () => {
		await openContainerTab();
		const dialog = container.querySelector('[role="dialog"]');
		await act(async () => {
			dialog?.dispatchEvent(
				new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
			);
		});
		expect(onClose).toHaveBeenCalled();
		expect(setEnabled).not.toHaveBeenCalled();
	});
});

describe("WorkspaceSettingsDialog: Cancel", () => {
	const button = (label: string) =>
		[...container.querySelectorAll("button")].find(
			(b) => b.textContent === label,
		);

	it("closes without applying the drafted switch", async () => {
		await openContainerTab();
		const toggle = container.querySelector<HTMLButtonElement>(
			'[aria-label="Run in container"]',
		);
		await act(async () => {
			toggle?.click();
		});
		await act(async () => {
			button("Cancel")?.click();
		});
		expect(onClose).toHaveBeenCalled();
		expect(setEnabled).not.toHaveBeenCalled();
	});

	it("closes on Escape when focus has left the dialog", async () => {
		await openContainerTab();
		(document.activeElement as HTMLElement | null)?.blur();
		await act(async () => {
			document.dispatchEvent(
				new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
			);
		});
		expect(onClose).toHaveBeenCalled();
	});
});

describe("WorkspaceSettingsDialog: Run in waits for Done (ADR-0084)", () => {
	const button = (label: string) =>
		[...document.querySelectorAll("button")].find(
			(b) => b.textContent === label,
		);

	beforeEach(() => {
		setSharedWith.mockReset();
		setSharedWith.mockResolvedValue(
			info({ enabled: true, ownerId: "ws-2", members: ["ws-2", "ws-1"] }),
		);
		useWorkspaceStore.setState({
			workspaces: [
				...useWorkspaceStore.getState().workspaces,
				{
					id: "ws-2",
					name: "web",
					rootFolder: "/src/web",
					kind: "work",
					tabs: [],
				} as unknown as WorkspaceWithTabs,
			],
		});
		useContainerStore.setState({
			byWorkspace: {
				// Not a Container workspace yet: opening the tab turns the
				// switch on (a draft), which shows Run in.
				"ws-1": info(),
				"ws-2": info({
					workspaceId: "ws-2",
					enabled: true,
					phase: "stopped",
					container: "c-web",
				}),
			},
		});
	});

	it("only drafts a choice, then asks and applies it on Done", async () => {
		await openContainerTab();
		const web = container.querySelector<HTMLButtonElement>(
			'[data-run-in-value="ws-2"]',
		);
		await act(async () => {
			web?.click();
		});
		expect(setSharedWith).not.toHaveBeenCalled();
		expect(
			container.querySelector("[data-run-in-pending]")?.textContent,
		).toContain("web's container when you press Done");

		await act(async () => {
			button("Done")?.click();
		});
		expect(setSharedWith).not.toHaveBeenCalled();
		await act(async () => {
			button("Join container")?.click();
		});
		expect(setSharedWith).toHaveBeenCalledWith("ws-1", "ws-2");
		expect(onClose).toHaveBeenCalled();
	});

	it("closes at once on Done, before the join has finished", async () => {
		setSharedWith.mockReturnValue(new Promise(() => {}));
		await openContainerTab();
		await act(async () => {
			container
				.querySelector<HTMLButtonElement>('[data-run-in-value="ws-2"]')
				?.click();
		});
		await act(async () => {
			button("Done")?.click();
		});
		await act(async () => {
			button("Join container")?.click();
		});
		expect(setSharedWith).toHaveBeenCalledWith("ws-1", "ws-2");
		expect(onClose).toHaveBeenCalled();
	});

	it("Cancel drops the choice", async () => {
		await openContainerTab();
		await act(async () => {
			container
				.querySelector<HTMLButtonElement>('[data-run-in-value="ws-2"]')
				?.click();
		});
		await act(async () => {
			button("Cancel")?.click();
		});
		expect(setSharedWith).not.toHaveBeenCalled();
		expect(onClose).toHaveBeenCalled();
	});
});

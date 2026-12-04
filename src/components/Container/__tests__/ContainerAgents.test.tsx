import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentVersion, ContainerInfo } from "../../../lib/types";

const agentVersions = vi.fn<(id: string) => Promise<AgentVersion[]>>();
const updateAgents = vi.fn<(id: string) => Promise<ContainerInfo>>();
const takeContainerInfo = vi.fn();
vi.mock("../../../lib/ipc", async (importOriginal) => {
	const real = await importOriginal<typeof import("../../../lib/ipc")>();
	return {
		...real,
		containersApi: {
			...real.containersApi,
			agentVersions: (id: string) => agentVersions(id),
			updateAgents: (id: string) => updateAgents(id),
		},
	};
});
vi.mock("../../../lib/containerSync", () => ({
	takeContainerInfo: (info: ContainerInfo) => takeContainerInfo(info),
}));

import { ContainerAgents } from "../ContainerAgents";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const info = (over: Partial<ContainerInfo> = {}): ContainerInfo => ({
	workspaceId: "ws-1",
	enabled: true,
	phase: "ready",
	container: "abundio-w",
	source: "default",
	image: "abundio-agents:0123456789ab",
	newerImage: false,
	message: null,
	skillsOffered: false,
	forwards: [],
	...over,
});

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
	agentVersions.mockReset();
	updateAgents.mockReset();
	takeContainerInfo.mockReset();
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

async function render(i: ContainerInfo) {
	await act(async () => {
		root.render(<ContainerAgents workspaceId="ws-1" info={i} />);
	});
}

const button = () =>
	[...container.querySelectorAll("button")].find((b) =>
		b.textContent?.includes("Agents"),
	);

describe("ContainerAgents (ABIO-16)", () => {
	it("lists each Agent with its version, or says it is missing", async () => {
		agentVersions.mockResolvedValue([
			{ agent: "claude", version: "2.1.0 (Claude Code)" },
			{ agent: "codex", version: null },
		]);
		await render(info());
		expect(agentVersions).toHaveBeenCalledWith("ws-1");
		const claude = container.querySelector('[data-agent="claude"]');
		expect(claude?.textContent).toBe("Claude Code2.1.0 (Claude Code)");
		expect(container.querySelector('[data-agent="codex"]')?.textContent).toBe(
			"CodexNot installed",
		);
	});

	it("updates, shows it running, and reads the versions again after", async () => {
		agentVersions.mockResolvedValue([{ agent: "claude", version: "2.0.0" }]);
		const running = info({ agentsUpdating: true });
		updateAgents.mockResolvedValue(running);
		await render(info());
		await act(async () => {
			button()?.click();
		});
		expect(updateAgents).toHaveBeenCalledWith("ws-1");
		expect(takeContainerInfo).toHaveBeenCalledWith(running);

		await render(running);
		expect(button()?.textContent).toBe("Updating Agents…");
		expect(button()?.disabled).toBe(true);

		agentVersions.mockResolvedValue([{ agent: "claude", version: "2.1.0" }]);
		await render(info({ agentsUpdating: false }));
		expect(agentVersions).toHaveBeenCalledTimes(2);
		expect(container.querySelector('[data-agent="claude"]')?.textContent).toBe(
			"Claude Code2.1.0",
		);
	});

	it("says why the last update failed", async () => {
		agentVersions.mockResolvedValue([]);
		await render(info({ agentsMessage: "the update stopped: no network" }));
		expect(container.querySelector('[role="alert"]')?.textContent).toBe(
			"Update Agents failed: the update stopped: no network",
		);
		expect(container.textContent).toContain(
			"No Agents are turned on in Settings.",
		);
	});
});

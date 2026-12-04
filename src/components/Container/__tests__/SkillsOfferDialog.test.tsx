import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../../lib/ipc", async (importOriginal) => {
	const real = await importOriginal<typeof import("../../../lib/ipc")>();
	return {
		...real,
		containersApi: {
			...real.containersApi,
			skillsAnswer: vi.fn(() => Promise.resolve()),
		},
	};
});

import type { ContainerInfo, WorkspaceWithTabs } from "../../../lib/types";
import { useContainerStore } from "../../../stores/containerStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import { SkillsOfferDialog } from "../SkillsOfferDialog";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
	useWorkspaceStore.setState({
		workspaces: [
			{ id: "ws-1", name: "api", tabs: [] } as unknown as WorkspaceWithTabs,
		],
	});
	useContainerStore.setState({
		skillsOffers: ["ws-1"],
		byWorkspace: {
			"ws-1": {
				workspaceId: "ws-1",
				container: "abundio-api",
			} as ContainerInfo,
		},
	});
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

describe("SkillsOfferDialog (ABIO-16)", () => {
	it("names the Workspace and the container the skills go to", async () => {
		await act(async () => {
			root.render(<SkillsOfferDialog />);
		});
		const target = document.body.querySelector("[data-skills-target]");
		expect(target?.textContent).toBe("WorkspaceapiContainerabundio-api");
	});
});

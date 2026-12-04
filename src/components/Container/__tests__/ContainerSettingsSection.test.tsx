import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ContainerInfo } from "../../../lib/types";

const setCopySkills =
	vi.fn<(id: string, copy: boolean) => Promise<ContainerInfo>>();
vi.mock("../../../lib/ipc", async (importOriginal) => {
	const real = await importOriginal<typeof import("../../../lib/ipc")>();
	return {
		...real,
		containersApi: {
			...real.containersApi,
			setCopySkills: (id: string, copy: boolean) => setCopySkills(id, copy),
			dockerCheck: () => Promise.resolve({ installed: true, running: true }),
		},
	};
});

import { useContainerStore } from "../../../stores/containerStore";
import { ContainerSettingsSection } from "../ContainerSettingsSection";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const info = (over: Partial<ContainerInfo> = {}): ContainerInfo => ({
	workspaceId: "ws-1",
	enabled: true,
	phase: "stopped",
	container: "abundio-w",
	source: "default",
	image: null,
	newerImage: false,
	message: null,
	copySkills: true,
	forwards: [],
	...over,
});

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
	setCopySkills.mockReset();
	useContainerStore.setState({ byWorkspace: { "ws-1": info() } });
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

const toggle = () =>
	container.querySelector<HTMLButtonElement>(
		'[data-copy-skills] [role="switch"]',
	);

describe("ContainerSettingsSection: Copy my skills (ABIO-16)", () => {
	it("is a switch, on by default, that the Host remembers", async () => {
		setCopySkills.mockResolvedValue(info({ copySkills: false }));
		await act(async () => {
			root.render(
				<ContainerSettingsSection
					workspaceId="ws-1"
					onDraftEnabled={() => {}}
				/>,
			);
		});
		expect(toggle()?.getAttribute("aria-checked")).toBe("true");
		await act(async () => {
			toggle()?.click();
		});
		expect(setCopySkills).toHaveBeenCalledWith("ws-1", false);
		expect(toggle()?.getAttribute("aria-checked")).toBe("false");
	});
});

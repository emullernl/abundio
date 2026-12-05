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
	it("is a switch, on by default, that only drafts the change", async () => {
		const onDraft = vi.fn();
		await act(async () => {
			root.render(
				<ContainerSettingsSection
					workspaceId="ws-1"
					onDraftEnabled={() => {}}
					onDraftCopySkills={onDraft}
					onDraftCopyMcp={() => {}}
				/>,
			);
		});
		expect(toggle()?.getAttribute("aria-checked")).toBe("true");
		await act(async () => {
			toggle()?.click();
		});
		expect(onDraft).toHaveBeenCalledWith(false);
		expect(setCopySkills).not.toHaveBeenCalled();
	});
});

describe("ContainerSettingsSection: Copy my MCP servers (ADR-0075)", () => {
	const mcpToggle = () =>
		container.querySelector<HTMLButtonElement>(
			'[data-copy-mcp] [role="switch"]',
		);
	const render = async (onDraft = vi.fn()) => {
		await act(async () => {
			root.render(
				<ContainerSettingsSection
					workspaceId="ws-1"
					onDraftEnabled={() => {}}
					onDraftCopySkills={() => {}}
					onDraftCopyMcp={onDraft}
				/>,
			);
		});
		return onDraft;
	};

	it("is a switch, on by default, that only drafts the change", async () => {
		const onDraft = await render();
		expect(mcpToggle()?.getAttribute("aria-checked")).toBe("true");
		await act(async () => {
			mcpToggle()?.click();
		});
		expect(onDraft).toHaveBeenCalledWith(false);
	});

	it("lists what the last copy did, each skipped server with its reason", async () => {
		useContainerStore.setState({
			byWorkspace: {
				"ws-1": info({
					copyMcp: true,
					mcp: {
						copied: [
							{ agent: "claude", name: "github" },
							{ agent: "codex", name: "docs" },
						],
						skipped: [
							{
								agent: "claude",
								name: "figma",
								reason:
									"its address http://localhost:3845 is this computer's own",
							},
						],
						errors: [],
					},
				}),
			},
		});
		await render();
		const report = container.querySelector("[data-mcp-report]");
		expect(report?.textContent).toContain(
			"Copied 2 MCP servers: github (Claude Code), docs (Codex).",
		);
		expect(report?.textContent).toContain("1 not copied");
		expect(
			container.querySelector('[data-mcp-skipped="figma"]')?.textContent,
		).toBe(
			"figma (Claude Code): its address http://localhost:3845 is this computer's own",
		);
	});

	it("shows no list while switched off", async () => {
		useContainerStore.setState({
			byWorkspace: {
				"ws-1": info({
					copyMcp: false,
					mcp: { copied: [], skipped: [], errors: [] },
				}),
			},
		});
		await render();
		expect(container.querySelector("[data-mcp-report]")).toBeNull();
		expect(mcpToggle()?.getAttribute("aria-checked")).toBe("false");
	});
});

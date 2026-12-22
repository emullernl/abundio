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
		profileContainersApi: {
			get: vi.fn(async (profileId: string) => ({
				profileId,
				profileName: "Default",
				enabled: false,
				members: [],
				phase: null,
				dockerContext: null,
			})),
			list: vi.fn(async () => []),
			plan: vi.fn(async () => ({ moves: [], leftOut: [] })),
			enable: vi.fn(async () => ({ moves: [], leftOut: [] })),
			disable: vi.fn(async () => []),
			onChanged: vi.fn(async () => () => {}),
			onMoved: vi.fn(async () => () => {}),
		},
		containersApi: {
			...real.containersApi,
			setCopySkills: (id: string, copy: boolean) => setCopySkills(id, copy),
			dockerCheck: () => Promise.resolve({ installed: true, running: true }),
		},
	};
});

import { useContainerStore } from "../../../stores/containerStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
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

describe("ContainerSettingsSection: Run in (ADR-0084)", () => {
	const render = async (draftEnabled?: boolean) => {
		await act(async () => {
			root.render(
				<ContainerSettingsSection
					workspaceId="ws-1"
					draftEnabled={draftEnabled}
					onDraftEnabled={() => {}}
					onDraftCopySkills={() => {}}
					onDraftCopyMcp={() => {}}
				/>,
			);
		});
	};
	const withOther = (self: Partial<ContainerInfo>) => {
		useWorkspaceStore.setState({
			workspaces: [
				{ id: "ws-1", name: "web", profileId: "p", tabs: [] },
				{ id: "ws-2", name: "api", profileId: "p", tabs: [] },
			] as never,
		});
		useContainerStore.setState({
			byWorkspace: {
				"ws-1": info(self),
				"ws-2": info({ workspaceId: "ws-2" }),
			},
		});
	};

	it("offers another workspace's container as soon as the switch is turned on", async () => {
		withOther({ enabled: false, container: null });
		await render(true);
		const runIn = container.querySelector("[data-run-in]");
		expect(runIn).not.toBeNull();
		expect(runIn?.textContent).toContain("Run in");
	});

	it("shows nothing while the switch is off", async () => {
		withOther({ enabled: false, container: null });
		await render(false);
		expect(container.querySelector("[data-run-in]")).toBeNull();
	});

	it("says what to do when no other workspace runs in a container", async () => {
		useWorkspaceStore.setState({
			workspaces: [
				{ id: "ws-1", name: "web", profileId: "p", tabs: [] },
			] as never,
		});
		useContainerStore.setState({
			byWorkspace: { "ws-1": info({ enabled: false, container: null }) },
		});
		await render(true);
		expect(container.querySelector("[data-run-in]")).toBeNull();
		expect(container.querySelector("[data-run-in-hint]")).not.toBeNull();
	});
});

describe("ContainerSettingsSection: Run in shows each container (ADR-0084)", () => {
	it("names each container it can run in", async () => {
		useWorkspaceStore.setState({
			workspaces: [
				{ id: "ws-1", name: "web", profileId: "p", tabs: [] },
				{ id: "ws-2", name: "api", profileId: "p", tabs: [] },
			] as never,
		});
		useContainerStore.setState({
			byWorkspace: {
				"ws-1": info({ container: "abundio-web" }),
				"ws-2": info({ workspaceId: "ws-2", container: "abundio-api" }),
			},
		});
		await act(async () => {
			root.render(
				<ContainerSettingsSection
					workspaceId="ws-1"
					onDraftEnabled={() => {}}
					onDraftCopySkills={() => {}}
					onDraftCopyMcp={() => {}}
				/>,
			);
		});
		const rows = [
			...container.querySelectorAll('[data-run-in] [role="radio"]'),
		];
		expect(rows.map((r) => r.textContent)).toEqual([
			"Its own containerabundio-web",
			"api's containerabundio-api",
		]);
		expect(rows[0].getAttribute("aria-checked")).toBe("true");
	});

	const profileOn = async (members: string[]) => {
		const { profileContainersApi } = await import("../../../lib/ipc");
		vi.mocked(profileContainersApi.get).mockResolvedValue({
			profileId: "p",
			profileName: "Default",
			enabled: true,
			members,
			phase: "ready",
			dockerContext: null,
		});
	};
	const renderWs1 = async () => {
		await act(async () => {
			root.render(
				<ContainerSettingsSection
					workspaceId="ws-1"
					onDraftEnabled={() => {}}
					onDraftCopySkills={() => {}}
					onDraftCopyMcp={() => {}}
				/>,
			);
		});
		return [...container.querySelectorAll('[data-run-in] [role="radio"]')];
	};

	it("lists the Profile container first, by that name, not by its owner (ADR-0086)", async () => {
		await profileOn(["api", "docs"]);
		useWorkspaceStore.setState({
			workspaces: [
				{ id: "ws-1", name: "web", profileId: "p", tabs: [] },
				{ id: "ws-2", name: "api", profileId: "p", tabs: [] },
				{ id: "ws-3", name: "docs", profileId: "p", tabs: [] },
			] as never,
		});
		useContainerStore.setState({
			byWorkspace: {
				"ws-1": info({ container: "abundio-web" }),
				"ws-2": info({
					workspaceId: "ws-2",
					container: "abundio-api",
					ownerId: "ws-2",
					members: ["ws-2", "ws-3"],
					profileContainer: true,
				}),
			},
		});
		const rows = await renderWs1();
		expect(rows.map((r) => r.textContent)).toEqual([
			"Profile containerabundio-api · with api, docs",
			"Its own containerabundio-web",
		]);
		expect(rows[1].getAttribute("aria-checked")).toBe("true");
	});

	it("marks the Profile container chosen for a member, and offers a container of its own", async () => {
		await profileOn(["web"]);
		useWorkspaceStore.setState({
			workspaces: [
				{ id: "ws-1", name: "web", profileId: "p", tabs: [] },
			] as never,
		});
		useContainerStore.setState({
			byWorkspace: {
				"ws-1": info({
					container: "abundio-p",
					ownerId: "ws-1",
					members: ["ws-1"],
					profileContainer: true,
				}),
			},
		});
		const rows = await renderWs1();
		expect(rows.map((r) => r.textContent)).toEqual([
			"Profile containerabundio-p · every workspace of this profile by default",
			"A container of its ownA new container, built when it starts",
		]);
		expect(rows[0].getAttribute("aria-checked")).toBe("true");
	});
});

describe("ContainerSettingsSection: the container's context (ADR-0085)", () => {
	const render = async () => {
		await act(async () => {
			root.render(
				<ContainerSettingsSection
					workspaceId="ws-1"
					onDraftEnabled={() => {}}
					onDraftCopySkills={() => {}}
					onDraftCopyMcp={() => {}}
				/>,
			);
		});
	};
	const row = () => container.querySelector("[data-docker-context]");

	it("names the context and says new containers go elsewhere", async () => {
		useContainerStore.setState({
			byWorkspace: {
				"ws-1": info({ dockerContext: "colima", contextInUse: "desktop" }),
			},
		});
		await render();
		expect(row()?.textContent).toContain("colima");
		expect(row()?.textContent).toContain("new containers are made on desktop");
	});

	it("names only the context when it is the one in use", async () => {
		useContainerStore.setState({
			byWorkspace: {
				"ws-1": info({ dockerContext: "colima", contextInUse: "colima" }),
			},
		});
		await render();
		expect(row()?.textContent).toBe("colima");
	});
});

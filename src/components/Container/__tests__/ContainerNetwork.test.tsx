import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ContainerInfo, Firewall } from "../../../lib/types";

const setFirewall =
	vi.fn<(id: string, f: Firewall | null) => Promise<ContainerInfo>>();
const setPort =
	vi.fn<
		(id: string, port: number, on: boolean | null) => Promise<ContainerInfo>
	>();
const blockedSites = vi.fn();
vi.mock("../../../lib/ipc", async (importOriginal) => {
	const real = await importOriginal<typeof import("../../../lib/ipc")>();
	return {
		...real,
		containersApi: {
			...real.containersApi,
			setFirewall: (id: string, f: Firewall | null) => setFirewall(id, f),
			setPort: (id: string, p: number, on: boolean | null) =>
				setPort(id, p, on),
			blockedSites: (id: string) => blockedSites(id),
		},
	};
});

import { ContainerFirewall, ContainerPorts } from "../ContainerNetwork";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const allow: Firewall = {
	mode: "allow",
	allow: ["example.com"],
	block: [],
	presets: [],
	exceptions: [],
};

const info = (over: Partial<ContainerInfo> = {}): ContainerInfo => ({
	workspaceId: "ws-1",
	enabled: true,
	phase: "ready",
	container: "abundio-w",
	source: "default",
	image: null,
	newerImage: false,
	message: null,
	copySkills: true,
	forwards: [{ containerPort: 5173, localPort: 5174 }],
	firewall: allow,
	firewallOwn: true,
	portPolicy: "forward",
	ports: [
		{ port: 5173, forwarded: true },
		{ port: 8080, forwarded: null },
	],
	...over,
});

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
	setFirewall.mockReset();
	setPort.mockReset();
	blockedSites.mockReset();
	blockedSites.mockResolvedValue([
		{ name: "github.com", count: 2, last: Math.floor(Date.now() / 1000) },
	]);
	setFirewall.mockImplementation(async (_, f) =>
		info({ firewall: f ?? allow }),
	);
	setPort.mockImplementation(async () => info());
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

describe("Container firewall (ADR-0077)", () => {
	it("adds a typed site to the allow list in its canonical form", async () => {
		await act(async () => root.render(<ContainerFirewall info={info()} />));
		const input = container.querySelector<HTMLInputElement>(
			'input[aria-label="Add to allowed sites"]',
		);
		expect(input).not.toBeNull();
		await act(async () => {
			const set = Object.getOwnPropertyDescriptor(
				HTMLInputElement.prototype,
				"value",
			)?.set;
			set?.call(input, "https://PyPI.org/simple");
			input?.dispatchEvent(new Event("input", { bubbles: true }));
		});
		await act(async () => {
			input?.dispatchEvent(
				new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
			);
		});
		expect(setFirewall).toHaveBeenCalledWith("ws-1", {
			...allow,
			allow: ["example.com", "pypi.org"],
		});
	});

	it("lists a blocked site with an Allow button", async () => {
		await act(async () => root.render(<ContainerFirewall info={info()} />));
		const row = container.querySelector('[data-blocked="github.com"]');
		expect(row?.textContent).toContain("2 times");
		const button = row?.querySelector("button");
		await act(async () => button?.click());
		expect(setFirewall).toHaveBeenCalledWith("ws-1", {
			...allow,
			allow: ["example.com", "github.com"],
		});
	});

	it("lists the always-allowed sites of the Host's Agents", async () => {
		await act(async () =>
			root.render(
				<ContainerFirewall
					info={info({
						firewall: { ...allow, allow: [] },
						firewallAgents: ["claude"],
					})}
				/>,
			),
		);
		expect(container.textContent).toContain("anthropic.com");
		await act(async () =>
			root.render(
				<ContainerFirewall
					info={info({ firewall: { ...allow, allow: [] }, firewallAgents: [] })}
				/>,
			),
		);
		expect(container.textContent).not.toContain("anthropic.com");
	});

	it("follows the default without an editor, and is not changed from here", async () => {
		await act(async () =>
			root.render(<ContainerFirewall info={info({ firewallOwn: false })} />),
		);
		expect(container.querySelector("[data-firewall-editor]")).toBeNull();
		const row = container.querySelector('[data-blocked="github.com"]');
		expect(row?.querySelector("button")).toBeNull();
	});
});

describe("Container ports", () => {
	it("shows each port's switch and where it is reachable", async () => {
		await act(async () => root.render(<ContainerPorts info={info()} />));
		expect(
			container.querySelector('[data-port="5173"]')?.textContent,
		).toContain("localhost:5174");
		expect(
			container.querySelector('[data-port="8080"]')?.textContent,
		).toContain("Waiting for your answer");
		const sw = container.querySelector<HTMLButtonElement>(
			'[data-port="5173"] [role="switch"]',
		);
		await act(async () => sw?.click());
		expect(setPort).toHaveBeenCalledWith("ws-1", 5173, false);
	});
});

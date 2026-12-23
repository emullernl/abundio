import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
	list: vi.fn(),
	check: vi.fn(),
	start: vi.fn(),
	removeService: vi.fn(),
	refreshLogin: vi.fn(),
}));
vi.mock("../../../lib/ipc", () => ({
	hostsApi: api,
	joinedApi: {},
	listenToThisWindow: () => Promise.resolve(() => {}),
	listen: () => Promise.resolve(() => {}),
}));

import type { HostCheck, HostCheckItem } from "../../../lib/ipc";
import { HostsSection } from "../HostsSection";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const check = (
	action: HostCheckItem["action"] | "none",
	probe: Partial<HostCheck["probe"]> = {},
): HostCheck => ({
	probe: {
		os: "Linux",
		arch: "x86_64",
		user: "dev",
		current: "4.7.0",
		installed: ["4.7.0"],
		running: true,
		panes: 2,
		agents: [],
		service: "systemd",
		...probe,
	},
	items:
		action === "none"
			? []
			: [
					{
						id: "session",
						label: "The server still uses an old login",
						state: "warn",
						fix: "Missing group: docker.",
						action,
					},
				],
	appVersion: "4.7.0",
});

let container: HTMLDivElement;
let root: Root;
const text = () => document.body.textContent ?? "";
const button = (label: string) =>
	[...document.querySelectorAll("button")].find(
		(b) => b.textContent === label,
	) as HTMLButtonElement;
const click = (label: string) => act(async () => button(label).click());

async function show(last: HostCheck) {
	api.check.mockResolvedValue(last);
	await act(async () => root.render(<HostsSection />));
	expect(api.check).not.toHaveBeenCalled();
	await click("Check");
}

beforeEach(() => {
	vi.clearAllMocks();
	localStorage.clear();
	api.list.mockResolvedValue([
		{ id: "h", name: "box", target: { kind: "ssh", destination: "box" } },
	]);
	for (const f of [api.start, api.removeService, api.refreshLogin])
		f.mockResolvedValue(check("none"));
	container = document.body.appendChild(document.createElement("div"));
	root = createRoot(container);
});
afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

describe("a Host whose server uses an old login", () => {
	it("refreshes it after a yes, and is Ready then", async () => {
		await show(check("refresh"));
		expect(text()).toContain("Needs attention");
		expect(text()).toContain("Missing group: docker.");
		await click("Restart with new login");
		expect(text()).toContain("2 panes are running on box");
		expect(text()).toContain("background user session on box restarts too");
		await click("Cancel");
		expect(api.refreshLogin).not.toHaveBeenCalled();

		let done = (_: HostCheck) => {};
		api.refreshLogin.mockReturnValue(
			new Promise<HostCheck>((r) => {
				done = r;
			}),
		);
		await click("Restart with new login");
		await click("Restart the server");
		expect(api.refreshLogin).toHaveBeenCalledWith("h", expect.any(Array));
		expect(text()).toContain("Restarting…");
		await act(async () => done(check("none")));
		expect(text()).toContain("Ready");
	});

	it("asks about the background session even with no panes", async () => {
		await show(check("refresh", { panes: 0 }));
		await click("Restart with new login");
		expect(text()).toContain("Restart your background session?");
		expect(api.refreshLogin).not.toHaveBeenCalled();
	});

	it("says nothing of a background session where there is none", async () => {
		await show(check("refresh", { service: null }));
		await click("Restart with new login");
		expect(text()).toContain("2 panes are running on box");
		expect(text()).not.toContain("background user session");
	});

	it("never stores the values of environment variables", async () => {
		const last = check("refresh");
		last.items[0].fix = "Login environment changed: P: old-secret → new.";
		await show(last);
		expect(text()).toContain("old-secret");
		const stored = JSON.stringify({ ...localStorage });
		expect(stored).toContain("still uses an old login");
		expect(stored).not.toContain("old-secret");
	});

	it("offers no Check while it restarts", async () => {
		await show(check("refresh"));
		api.refreshLogin.mockReturnValue(new Promise(() => {}));
		await click("Restart with new login");
		await click("Restart the server");
		expect(button("Check").disabled).toBe(true);
	});

	it("offers no button when it has to be done by hand", async () => {
		await show(check(null));
		expect(text()).toContain("Needs attention");
		expect(button("Restart with new login")).toBeUndefined();
	});

	it("restarts a service as one, and a server without one without", async () => {
		await show(check("restart"));
		await click("Restart server");
		await click("Restart the server");
		expect(api.start).toHaveBeenCalledWith("h", true, expect.any(Array));
		api.check.mockResolvedValue(check("restart", { service: null, panes: 0 }));
		await click("Check");
		await click("Restart server");
		expect(api.removeService).toHaveBeenCalledWith("h", expect.any(Array));
		expect(api.start).toHaveBeenCalledTimes(1);
	});
});

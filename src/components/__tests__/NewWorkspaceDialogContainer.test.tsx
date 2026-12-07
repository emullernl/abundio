import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const osDialog = vi.fn(() => Promise.resolve("/home/dev/app"));
vi.mock("../../lib/desktop", async (importOriginal) => ({
	...(await importOriginal<typeof import("../../lib/desktop")>()),
	openDialog: (...a: unknown[]) => osDialog(...(a as [])),
}));

const dir = (path: string) => ({
	name: path.slice(path.lastIndexOf("/") + 1),
	path,
	isDir: true,
	isSymlink: false,
	size: 0,
	extension: null,
});
const tree: Record<string, string[]> = {
	"/home/dev": ["/home/dev/app", "/home/dev/other"],
	"/home/dev/app": [],
	"/home/dev/other": [],
};
const listCalls: [string | null, string][] = [];
const folderCheck = vi.fn((..._a: unknown[]) => new Promise(() => {}));

vi.mock("../../lib/ipc", async (importOriginal) => {
	const real = await importOriginal<typeof import("../../lib/ipc")>();
	return {
		...real,
		workspaces: {
			...real.workspaces,
			folderCheck: (...a: unknown[]) => folderCheck(...a),
		},
		folderBrowse: {
			list: (hostId: string | null, path: string) => {
				listCalls.push([hostId, path]);
				const kids = tree[path];
				return kids
					? Promise.resolve(kids.map(dir))
					: Promise.reject(new Error("No such file or directory"));
			},
			home: () => Promise.resolve("/home/dev"),
			roots: () => Promise.resolve(["/"]),
			create: () => Promise.resolve(),
		},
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
			dockerCheck: vi.fn(() =>
				Promise.resolve({ installed: false, running: false, message: null }),
			),
		},
	};
});

import { useJoinedStore } from "../../stores/joinedStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { NewWorkspaceDialog } from "../NewWorkspaceDialog";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
	listCalls.length = 0;
	osDialog.mockClear();
	folderCheck.mockClear();
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
	useWorkspaceStore.setState({ workspaces: [] });
	useJoinedStore.setState({ entries: [], links: {} });
});

const flush = () => act(async () => {});

async function open(onSubmit: (args: unknown) => void = () => {}) {
	await act(async () => {
		root.render(
			<NewWorkspaceDialog isOpen onClose={() => {}} onSubmit={onSubmit} />,
		);
	});
	await flush();
}

const row = (path: string) =>
	container.querySelector<HTMLElement>(`[data-path="${path}"]`);
const nameInput = () => container.querySelector<HTMLInputElement>("#nw-name");
const button = (text: string) =>
	[...container.querySelectorAll("button")].find(
		(b) => b.textContent?.trim() === text,
	);

async function click(el: HTMLElement | null | undefined) {
	await act(async () => {
		el?.click();
	});
}

function typeName(value: string) {
	const input = nameInput();
	if (!input) throw new Error("no Name");
	const setter = Object.getOwnPropertyDescriptor(
		HTMLInputElement.prototype,
		"value",
	)?.set;
	act(() => {
		setter?.call(input, value);
		input.dispatchEvent(new Event("input", { bubbles: true }));
	});
}

describe("NewWorkspaceDialog (ABIO-29)", () => {
	it("asks for the folder first, then the name, container and launch", async () => {
		await open();
		const text = container.textContent ?? "";
		const at = (s: string) => text.indexOf(s);
		expect(at("Folder")).toBeGreaterThan(-1);
		expect(at("Folder")).toBeLessThan(at("Name"));
		expect(at("Name")).toBeLessThan(at("Run in container"));
		expect(at("Run in container")).toBeLessThan(at("Launch with"));
		// No Joined profiles: no Location question.
		expect(text).not.toContain("Location");
	});

	it("browses with its own picker, never the OS dialog", async () => {
		await open();
		expect(listCalls[0]).toEqual([null, "/home/dev"]);
		expect(row("/home/dev/app")).not.toBeNull();
		expect(osDialog).not.toHaveBeenCalled();
	});

	it("names the Workspace after each pick until the user types", async () => {
		await open();
		await click(row("/home/dev/app"));
		expect(nameInput()?.value).toBe("app");
		await click(row("/home/dev/other"));
		expect(nameInput()?.value).toBe("other");
		typeName("Mine");
		await click(row("/home/dev/app"));
		expect(nameInput()?.value).toBe("Mine");
	});

	it("checks the picked folder", async () => {
		await open();
		await click(row("/home/dev/app"));
		expect(folderCheck).toHaveBeenLastCalledWith(
			"/home/dev/app",
			expect.anything(),
			null,
		);
	});

	it("marks folders that already hold a Workspace", async () => {
		useWorkspaceStore.setState({
			workspaces: [
				{ id: "w1", name: "App work", rootFolder: "/home/dev/app" },
			] as never,
		});
		await open();
		expect(row("/home/dev/app")?.textContent).toContain("App work");
		expect(row("/home/dev/other")?.textContent).not.toContain("App work");
	});

	it("creates with the picked folder, the chosen tile and the machine", async () => {
		const onSubmit = vi.fn();
		await open(onSubmit);
		expect(button("Create")?.hasAttribute("disabled")).toBe(true);
		await click(row("/home/dev/app"));
		const tiles = container.querySelectorAll('[role="radio"]');
		expect(tiles[0]?.getAttribute("aria-checked")).toBe("true");
		expect(
			container.querySelector('[data-testid="launch-command"]')?.textContent,
		).toBe("$ shell");
		await click(button("Create"));
		expect(onSubmit).toHaveBeenCalledWith(
			expect.objectContaining({
				name: "app",
				folderPath: "/home/dev/app",
				choice: { kind: "terminal" },
				location: null,
				container: false,
				machine: "local",
			}),
		);
	});
});

describe("NewWorkspaceDialog: Location", () => {
	it("asks where first, and a new Location clears the folder", async () => {
		useJoinedStore.setState({
			entries: [
				{
					hostId: "host-1",
					hostName: "devbox",
					remoteProfileId: "rp",
					remoteProfileName: "Work",
					lastSeenMs: null,
				},
			],
			links: { "host-1": { state: "online" } },
		});
		const onSubmit = vi.fn();
		await open(onSubmit);
		const text = container.textContent ?? "";
		expect(text.indexOf("Location")).toBeGreaterThan(-1);
		expect(text.indexOf("Location")).toBeLessThan(text.indexOf("Folder"));
		await click(row("/home/dev/app"));
		expect(nameInput()?.value).toBe("app");

		const trigger = container.querySelector<HTMLElement>(
			'[aria-label="Location"]',
		);
		await click(trigger);
		const option = [
			...document.body.querySelectorAll<HTMLElement>('[role="option"]'),
		].find((o) => o.textContent?.includes("devbox"));
		await click(option);
		await flush();
		expect(listCalls).toContainEqual(["host-1", "/home/dev"]);
		expect(nameInput()?.value).toBe("");
		expect(button("Create")?.hasAttribute("disabled")).toBe(true);

		await click(row("/home/dev/other"));
		await click(button("Create"));
		expect(onSubmit).toHaveBeenCalledWith(
			expect.objectContaining({
				folderPath: "/home/dev/other",
				location: { hostId: "host-1", profileId: "rp" },
				machine: "host-1",
			}),
		);
	});
});

describe("NewWorkspaceDialog: Run in container (ABIO-16)", () => {
	async function pickAndCreate(onSubmit: (a: unknown) => void, on: boolean) {
		await open(onSubmit);
		await click(row("/home/dev/app"));
		const toggle = container.querySelector<HTMLButtonElement>(
			'[role="switch"][aria-label="Run in container"]',
		);
		expect(toggle?.getAttribute("aria-checked")).toBe("false");
		if (on) {
			await click(toggle);
			expect(toggle?.getAttribute("aria-checked")).toBe("true");
			// This Host has no Docker (mocked): said before the Workspace is made.
			expect(container.querySelector('[role="note"]')?.textContent).toContain(
				"Docker isn't installed",
			);
		}
		await click(button("Create"));
	}

	it("is off by default", async () => {
		const onSubmit = vi.fn();
		await pickAndCreate(onSubmit, false);
		expect(onSubmit).toHaveBeenCalledWith(
			expect.objectContaining({
				folderPath: "/home/dev/app",
				container: false,
			}),
		);
	});

	it("asks for a Container workspace when switched on", async () => {
		const onSubmit = vi.fn();
		await pickAndCreate(onSubmit, true);
		expect(onSubmit).toHaveBeenCalledWith(
			expect.objectContaining({ container: true }),
		);
	});

	it("goes into the Profile container by default while its switch is on (ADR-0086)", async () => {
		const { profileContainersApi } = await import("../../lib/ipc");
		const get = vi.mocked(profileContainersApi.get);
		get.mockResolvedValue({
			profileId: "p",
			profileName: "Default",
			enabled: true,
			members: ["api"],
			phase: "ready",
			dockerContext: null,
		});
		try {
			const onSubmit = vi.fn();
			await open(onSubmit);
			await click(row("/home/dev/app"));
			const toggle = container.querySelector<HTMLButtonElement>(
				'[role="switch"][aria-label="Run in container"]',
			);
			expect(toggle?.getAttribute("aria-checked")).toBe("true");
			const choices = [
				...container.querySelectorAll<HTMLElement>(
					'[data-run-in] [role="radio"]',
				),
			];
			expect(choices[0]?.textContent).toContain("Profile container");
			expect(choices[0]?.textContent).toContain("with api");
			expect(choices[0]?.getAttribute("aria-checked")).toBe("true");
			// Running: the user restarts it when it suits them.
			expect(
				container.querySelector("[data-profile-container-note]")?.textContent,
			).toContain("restart it");
			await click(button("Create"));
			expect(onSubmit).toHaveBeenCalledWith(
				expect.objectContaining({ container: true, containerOwner: "profile" }),
			);
		} finally {
			get.mockReset();
			get.mockImplementation(async (profileId: string) => ({
				profileId,
				profileName: "Default",
				enabled: false,
				members: [],
				phase: null,
				dockerContext: null,
			}));
		}
	});

	it("offers to turn the Profile container on, asks first, then goes into it (ADR-0086)", async () => {
		const { profileContainersApi } = await import("../../lib/ipc");
		const get = vi.mocked(profileContainersApi.get);
		const plan = vi.mocked(profileContainersApi.plan);
		const enable = vi.mocked(profileContainersApi.enable);
		const off = {
			profileId: "p",
			profileName: "Work",
			enabled: false,
			members: [],
			phase: null,
			dockerContext: null,
		};
		get.mockResolvedValue(off);
		plan.mockResolvedValue({
			moves: [
				{
					workspaceId: "w1",
					name: "api",
					oldContainer: false,
					reason: null,
					terminals: 1,
					agents: [],
				},
			],
			leftOut: [],
		});
		try {
			const onSubmit = vi.fn();
			await open(onSubmit);
			await click(row("/home/dev/app"));
			// Not while its terminals run on the host.
			expect(
				container.querySelector("[data-profile-container-offer]"),
			).toBeNull();
			await click(
				container.querySelector<HTMLElement>(
					'[role="switch"][aria-label="Run in container"]',
				),
			);
			const offer = container.querySelector("[data-profile-container-offer]");
			expect(offer?.textContent).toContain(
				"Put every workspace of profile 'Work' in one container",
			);
			await click(button("Turn on…"));
			expect(plan).toHaveBeenCalledWith("p", null);
			expect(
				document.querySelector("[data-profile-plan]")?.textContent,
			).toContain("api: 1 terminal restart");
			expect(enable).not.toHaveBeenCalled();

			get.mockResolvedValue({ ...off, enabled: true, members: ["api"] });
			const turnOn = [...document.querySelectorAll("button")].find(
				(b) => b.textContent === "Turn on",
			);
			await click(turnOn);
			await flush();
			expect(enable).toHaveBeenCalledWith("p", null);
			expect(
				container.querySelector("[data-profile-container-offer]"),
			).toBeNull();
			const first = container.querySelector('[data-run-in] [role="radio"]');
			expect(first?.textContent).toContain("Profile container");
			expect(first?.getAttribute("aria-checked")).toBe("true");
			await click(button("Create"));
			expect(onSubmit).toHaveBeenCalledWith(
				expect.objectContaining({ container: true, containerOwner: "profile" }),
			);
		} finally {
			plan.mockReset();
			enable.mockReset();
			get.mockReset();
			get.mockImplementation(async (profileId: string) => ({
				profileId,
				profileName: "Default",
				enabled: false,
				members: [],
				phase: null,
				dockerContext: null,
			}));
		}
	});
});

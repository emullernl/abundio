import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../../lib/ipc", () => ({
	containersApi: { dockerCheck: vi.fn() },
	profileContainersApi: { onChanged: () => Promise.resolve(() => {}) },
	listenToThisWindow: () => Promise.resolve(() => {}),
}));

import type { ProfileContainerState, ProfilePlan } from "../../../lib/types";
import {
	type ProfileContainerCalls,
	ProfileContainers,
} from "../ProfileContainers";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});
afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

const work = (enabled: boolean): ProfileContainerState => ({
	profileId: "p1",
	profileName: "Work",
	enabled,
	members: enabled ? ["api"] : [],
	phase: enabled ? "ready" : null,
	dockerContext: null,
});

const plan: ProfilePlan = {
	moves: [
		{
			workspaceId: "w1",
			name: "api",
			oldContainer: true,
			reason: null,
			terminals: 2,
			agents: ["Claude 1"],
		},
	],
	leftOut: [
		{
			workspaceId: "w2",
			name: "docs",
			oldContainer: false,
			reason: "its folder is missing",
			terminals: 0,
			agents: [],
		},
	],
};

function calls(enabled: boolean): ProfileContainerCalls {
	return {
		list: vi.fn(async () => [work(enabled)]),
		plan: vi.fn(async () => plan),
		enable: vi.fn(async () => plan),
		disable: vi.fn(async () => []),
		dockerCheck: vi.fn(async () => ({
			installed: true,
			running: false,
			message: null,
		})),
	};
}

const render = async (c: ProfileContainerCalls) => {
	await act(async () => {
		root.render(<ProfileContainers calls={c} />);
	});
};
const click = async (el: Element | null | undefined) => {
	await act(async () => {
		(el as HTMLElement).click();
	});
};
const button = (label: string) =>
	[...document.querySelectorAll("button")].find((b) => b.textContent === label);

describe("Settings ▸ Containers: one container per Profile (ADR-0086)", () => {
	it("lists each Profile with its switch and state, and says Docker is not running", async () => {
		await render(calls(true));
		const row = container.querySelector("[data-profile-container-row]");
		expect(row?.textContent).toContain("Work");
		expect(row?.textContent).toContain("1 workspace · Running");
		expect(
			row?.querySelector('[role="switch"]')?.getAttribute("aria-checked"),
		).toBe("true");
		expect(container.textContent).toContain("Docker isn't running");
	});

	it("asks before switching on, listing what moves and what is left out", async () => {
		const c = calls(false);
		await render(c);
		await click(container.querySelector('[role="switch"]'));
		expect(c.plan).toHaveBeenCalledWith("p1");
		const details = document.querySelector("[data-profile-plan]");
		expect(details?.textContent).toContain(
			"api: 2 terminals restart (Claude 1); its old container and home folder are deleted",
		);
		expect(details?.textContent).toContain("docs: its folder is missing");
		expect(c.enable).not.toHaveBeenCalled();
		await click(button("Turn on"));
		expect(c.enable).toHaveBeenCalledWith("p1");
	});

	it("switching off keeps it as a shared container unless told to remove it all", async () => {
		const c = calls(true);
		await render(c);
		await click(container.querySelector('[role="switch"]'));
		const choices = [
			...document.querySelectorAll<HTMLElement>(
				'[aria-label="What happens to the Profile container"] [role="radio"]',
			),
		];
		expect(choices[0].getAttribute("aria-checked")).toBe("true");
		await click(choices[1]);
		await click(button("Turn off"));
		expect(c.disable).toHaveBeenCalledWith("p1", "removeAll");
	});

	it("says which workspaces could not move after all", async () => {
		const c = calls(false);
		c.enable = vi.fn(async () => ({
			moves: [],
			leftOut: [
				...plan.leftOut,
				{ ...plan.moves[0], reason: "Docker is not running" },
			],
		}));
		await render(c);
		await click(container.querySelector('[role="switch"]'));
		await click(button("Turn on"));
		const alert = container.querySelector('[role="alert"]')?.textContent;
		expect(alert).toContain("api: Docker is not running");
		expect(alert).not.toContain("docs");
	});
});

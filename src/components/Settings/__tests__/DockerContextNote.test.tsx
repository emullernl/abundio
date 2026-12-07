import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { ContextUsage, DockerContext } from "../../../lib/types";
import { DockerContextPicker } from "../ContainersSection";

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

const contexts: DockerContext[] = [
	{
		name: "colima",
		endpoint: "unix:///c.sock",
		local: true,
		current: false,
		automatic: true,
	},
	{ name: "desktop", endpoint: "unix:///d.sock", local: true, current: true },
];
const usage: ContextUsage = {
	inUse: "colima",
	containers: [
		{ workspace: "api", context: "colima" },
		{ workspace: "web", context: "desktop" },
	],
};

const render = async (value: string | null) => {
	await act(async () => {
		root.render(
			<DockerContextPicker
				value={value}
				onChange={() => {}}
				listContexts={() => Promise.resolve(contexts)}
				loadUsage={() => Promise.resolve(usage)}
			/>,
		);
	});
};
const note = () => container.querySelector("[data-context-note]")?.textContent;

describe("Docker context picker: containers on another context (ADR-0085)", () => {
	it("names the containers that stay on another context", async () => {
		await render(null);
		expect(note()).toBe(
			"New containers are made on colima. 1 stays on desktop: web. Reset a workspace's container to move it.",
		);
	});

	it("follows the choice at once", async () => {
		await render("desktop");
		expect(note()).toContain("1 stays on colima: api");
	});
});

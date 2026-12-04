import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { UsedDockerfile } from "../../../lib/types";

const dockerfiles = vi.fn<(id: string) => Promise<UsedDockerfile[]>>();
vi.mock("../../../lib/ipc", async (importOriginal) => {
	const real = await importOriginal<typeof import("../../../lib/ipc")>();
	return {
		...real,
		containersApi: {
			...real.containersApi,
			dockerfiles: (id: string) => dockerfiles(id),
		},
	};
});

import { DockerfilesLink, NOT_RECORDED } from "../DockerfilesDialog";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
	dockerfiles.mockReset();
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});

afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

async function open() {
	await act(async () => {
		root.render(<DockerfilesLink workspaceId="ws-1" />);
	});
	await act(async () => {
		container
			.querySelector<HTMLButtonElement>("[data-dockerfiles-link]")
			?.click();
	});
	return document.body.querySelector('[role="dialog"]');
}

describe("DockerfilesLink (ABIO-16)", () => {
	it("shows the Dockerfiles used, in build order", async () => {
		dockerfiles.mockResolvedValue([
			{
				title: "Abundio's Default image",
				origin: null,
				image: "abundio-default:4.3.0",
				text: "FROM debian:bookworm-slim\n",
			},
			{
				title: "Agent layer",
				origin: null,
				image: "abundio-workspace-project1:0123456789ab",
				text: "FROM abundio-default:4.3.0\n",
			},
		]);
		const dialog = await open();
		expect(dockerfiles).toHaveBeenCalledWith("ws-1");
		const sections = [...(dialog?.querySelectorAll("[data-dockerfile]") ?? [])];
		expect(sections.map((s) => s.querySelector("h3")?.textContent)).toEqual([
			"1. Abundio's Default image",
			"2. Agent layer",
		]);
		expect(sections[1].querySelector("pre")?.textContent).toBe(
			"FROM abundio-default:4.3.0\n",
		);
		expect(sections[1].textContent).toContain("abundio-workspace-project1:0123456789ab");
	});

	it("says when an image is pulled with no Dockerfile", async () => {
		dockerfiles.mockResolvedValue([
			{
				title: "The project's image",
				origin: "/p/.devcontainer/devcontainer.json",
				image: "node:22",
				text: "",
			},
		]);
		const dialog = await open();
		expect(dialog?.textContent).toContain("Docker pulls this image as it is");
		expect(dialog?.textContent).toContain("/p/.devcontainer/devcontainer.json");
		expect(dialog?.querySelector("pre")).toBeNull();
	});

	it("says when nothing was recorded", async () => {
		dockerfiles.mockResolvedValue([]);
		const dialog = await open();
		expect(dialog?.textContent).toContain(NOT_RECORDED);
	});

	it("closes on its Close button", async () => {
		dockerfiles.mockResolvedValue([]);
		await open();
		await act(async () => {
			document.body
				.querySelector<HTMLButtonElement>('[aria-label="Close"]')
				?.click();
		});
		expect(document.body.querySelector('[role="dialog"]')).toBeNull();
	});
});

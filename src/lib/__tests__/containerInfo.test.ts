import { describe, expect, it } from "vitest";
import {
	containerMarkTone,
	containerPanelShown,
	containerTooltip,
	contextElsewhere,
	contextNote,
	dockerContextOptions,
	newForwards,
	phaseLabel,
	REMOTE_CONTEXT_HINT,
} from "../containerInfo";
import type { ContainerInfo, DockerContext } from "../types";

const info = (over: Partial<ContainerInfo> = {}): ContainerInfo => ({
	workspaceId: "w",
	enabled: true,
	phase: "ready",
	container: "abundio-w",
	source: "default",
	image: "img",
	newerImage: false,
	message: null,
	copySkills: true,
	forwards: [],
	...over,
});

describe("dockerContextOptions", () => {
	const contexts: DockerContext[] = [
		{
			name: "colima",
			endpoint: "unix:///c.sock",
			local: true,
			current: false,
			automatic: true,
		},
		{ name: "box", endpoint: "ssh://box", local: false, current: true },
	];

	it("puts Automatic first, naming the local context it keeps", () => {
		const opts = dockerContextOptions(contexts);
		expect(opts[0]).toEqual({ value: "", label: "Automatic (colima)" });
	});

	it("lists a remote context but never lets it be picked", () => {
		const box = dockerContextOptions(contexts).find((o) => o.value === "box");
		expect(box).toMatchObject({ disabled: true, hint: REMOTE_CONTEXT_HINT });
		const colima = dockerContextOptions(contexts).find(
			(o) => o.value === "colima",
		);
		expect(colima?.disabled).toBeUndefined();
	});

	it("still offers Automatic with nothing listed", () => {
		expect(dockerContextOptions([])).toEqual([
			{ value: "", label: "Automatic" },
		]);
	});
});

describe("containerMarkTone", () => {
	it("shows nothing for a Workspace that is no Container workspace", () => {
		expect(containerMarkTone(undefined)).toBeNull();
		expect(containerMarkTone(info({ enabled: false }))).toBeNull();
	});

	it("is muted when running, busy while preparing, a warning when it cannot start", () => {
		expect(containerMarkTone(info())).toBe("muted");
		expect(containerMarkTone(info({ phase: "stopped" }))).toBe("muted");
		expect(containerMarkTone(info({ phase: "preparing" }))).toBe("busy");
		expect(containerMarkTone(info({ phase: "failed" }))).toBe("warning");
		expect(containerMarkTone(info({ phase: "dockerUnavailable" }))).toBe(
			"warning",
		);
		expect(containerMarkTone(info({ phase: "dockerMissing" }))).toBe("warning");
		expect(phaseLabel("dockerMissing")).toBe("Docker isn't installed");
	});
});

describe("containerTooltip", () => {
	it("names the container, its state and its forwards", () => {
		expect(
			containerTooltip(
				info({ forwards: [{ containerPort: 5173, localPort: 5174 }] }),
			),
		).toBe("Container: abundio-w\nRunning\nlocalhost:5174 → 5173");
	});
});

describe("newForwards", () => {
	it("returns only the forwards that were not there before", () => {
		const a = { containerPort: 3000, localPort: 3000 };
		const b = { containerPort: 5173, localPort: 5173 };
		expect(newForwards([a], [a, b])).toEqual([b]);
		expect(newForwards(undefined, [a])).toEqual([a]);
		expect(newForwards([a, b], [a])).toEqual([]);
	});
});

describe("containerPanelShown", () => {
	it("covers the panes of a Container workspace until it is ready", () => {
		expect(containerPanelShown(info({ phase: "preparing" }))).toBe(true);
		expect(containerPanelShown(info())).toBe(false);
		expect(containerPanelShown(info({ enabled: false, phase: "off" }))).toBe(
			false,
		);
		expect(containerPanelShown(undefined)).toBe(false);
	});
});

describe("a container's context (ADR-0085)", () => {
	it("is elsewhere only when it differs from the one in use", () => {
		expect(
			contextElsewhere(
				info({ dockerContext: "colima", contextInUse: "desktop" }),
			),
		).toBe("colima");
		expect(
			contextElsewhere(
				info({ dockerContext: "colima", contextInUse: "colima" }),
			),
		).toBeNull();
		expect(contextElsewhere(info({ dockerContext: "colima" }))).toBeNull();
		expect(contextElsewhere(info({ contextInUse: "colima" }))).toBeNull();
	});

	it("is named in the tooltip when elsewhere", () => {
		expect(
			containerTooltip(
				info({ dockerContext: "colima", contextInUse: "desktop" }),
			),
		).toContain("On the Docker context colima");
		expect(
			containerTooltip(
				info({ dockerContext: "colima", contextInUse: "colima" }),
			),
		).not.toContain("colima\n");
	});

	it("says which containers stay on another context", () => {
		expect(
			contextNote("desktop", [
				{ workspace: "api", context: "colima" },
				{ workspace: "web", context: "colima" },
				{ workspace: "docs", context: "desktop" },
			]),
		).toBe(
			"New containers are made on desktop. 2 stay on colima: api, web. Reset a workspace's container to move it.",
		);
	});

	it("says nothing when every container is on the context in use", () => {
		expect(
			contextNote("colima", [{ workspace: "api", context: "colima" }]),
		).toBeNull();
		expect(
			contextNote(null, [{ workspace: "api", context: "colima" }]),
		).toBeNull();
	});
});

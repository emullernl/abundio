import { describe, expect, it } from "vitest";
import {
	containerMarkTone,
	containerPanelShown,
	containerTooltip,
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
	skillsOffered: false,
	forwards: [],
	...over,
});

describe("dockerContextOptions", () => {
	const contexts: DockerContext[] = [
		{ name: "colima", endpoint: "unix:///c.sock", local: true, current: true },
		{ name: "box", endpoint: "ssh://box", local: false, current: false },
	];

	it("puts the current context first, by name", () => {
		const opts = dockerContextOptions(contexts);
		expect(opts[0]).toEqual({ value: "", label: "Current context (colima)" });
	});

	it("lists a remote context but never lets it be picked", () => {
		const box = dockerContextOptions(contexts).find((o) => o.value === "box");
		expect(box).toMatchObject({ disabled: true, hint: REMOTE_CONTEXT_HINT });
		const colima = dockerContextOptions(contexts).find(
			(o) => o.value === "colima",
		);
		expect(colima?.disabled).toBeUndefined();
	});

	it("disables the current-context choice when that context is remote", () => {
		const opts = dockerContextOptions([
			{ name: "box", endpoint: "ssh://box", local: false, current: true },
		]);
		expect(opts[0]).toMatchObject({ value: "", disabled: true });
	});

	it("still offers the current context with nothing listed", () => {
		expect(dockerContextOptions([])).toEqual([
			{ value: "", label: "Current context" },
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

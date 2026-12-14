// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import {
	containerSpawnBlock,
	containerUnavailableReason,
} from "../containerUnavailable";
import { CONTAINER_UNAVAILABLE_PREFIX } from "../ipc";
import type { ContainerInfo } from "../types";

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

describe("containerUnavailableReason", () => {
	it("finds Rust's refusal inside an error", () => {
		expect(
			containerUnavailableReason(
				"PTY error: Container not ready: Docker isn't running",
			),
		).toBe("Container not ready: Docker isn't running");
		expect(
			containerUnavailableReason(new Error("Container not ready: preparing")),
		).toBe("Container not ready: preparing");
	});

	it("is null for any other failure", () => {
		expect(containerUnavailableReason("Folder not found: /x")).toBeNull();
		expect(containerUnavailableReason(undefined)).toBeNull();
	});
});

describe("containerSpawnBlock", () => {
	it("lets a pane spawn when the Workspace is no Container workspace, or unknown", () => {
		expect(containerSpawnBlock(undefined)).toBeNull();
		expect(
			containerSpawnBlock(info({ enabled: false, phase: "off" })),
		).toBeNull();
	});

	it("lets a pane spawn once the container is ready", () => {
		expect(containerSpawnBlock(info())).toBeNull();
	});

	it("blocks every other phase, worded as Rust words it", () => {
		for (const phase of [
			"off",
			"stopped",
			"preparing",
			"failed",
			"dockerUnavailable",
			"dockerMissing",
		] as const) {
			const line = containerSpawnBlock(info({ phase }));
			expect(line?.startsWith(CONTAINER_UNAVAILABLE_PREFIX)).toBe(true);
			expect(containerUnavailableReason(line)).toBe(line);
		}
		expect(
			containerSpawnBlock(info({ phase: "failed", message: "build broke" })),
		).toBe("Container not ready: build broke");
	});
});

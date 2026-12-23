// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import {
	fileNameProblem,
	hostErrorText,
	savePath,
	typedNewFile,
	visibleEntries,
} from "../hostFiles";

const entry = (name: string) => ({
	name,
	path: `/w/${name}`,
	isDir: false,
	isSymlink: false,
	size: 0,
	extension: null,
});

describe("hostFiles", () => {
	it("lists hidden entries only when shown", () => {
		const all = [entry(".env"), entry("a.txt")];
		expect(visibleEntries(all, true)).toHaveLength(2);
		expect(visibleEntries(all, false).map((e) => e.name)).toEqual(["a.txt"]);
	});

	it("refuses names that are not one file's name", () => {
		for (const bad of ["", "  ", ".", "..", "a/b", "a\\b"]) {
			expect(fileNameProblem(bad), bad).not.toBeNull();
		}
		for (const good of [".env", "prod.env", " prod.env "]) {
			expect(fileNameProblem(good), good).toBeNull();
		}
	});

	it("builds the save path in the folder's own style", () => {
		expect(savePath("/w", " prod.env ")).toBe("/w/prod.env");
		expect(savePath("/", "prod.env")).toBe("/prod.env");
		expect(savePath("C:\\w", "prod.env")).toBe("C:\\w\\prod.env");
		expect(savePath(null, "prod.env")).toBeNull();
		expect(savePath("/w", "a/b")).toBeNull();
	});

	it("reads a typed new path as a file only when it looks like one", () => {
		expect(typedNewFile("~/x/.env", "/home/me/x/.env")).toEqual({
			folder: "/home/me/x",
			name: ".env",
		});
		expect(typedNewFile("/w/projcts", "/w/projcts")).toBeNull();
		expect(typedNewFile("/w/v1.2/", "/w/v1.2")).toBeNull();
	});

	it("names the Host, not its id, when it is away", () => {
		expect(hostErrorText("Channel error: not connected to h1", "devbox")).toBe(
			"Not connected to devbox.",
		);
		expect(hostErrorText(new Error("IO error: No such file"), "devbox")).toBe(
			"No such file",
		);
	});
});

const invoke = vi.hoisted(() => vi.fn(() => Promise.resolve([])));
vi.mock("@tauri-apps/api/core", () => ({ invoke, Channel: class {} }));

describe("machineFs", () => {
	it("always says which machine, this computer included", async () => {
		const { machineFs } = await import("../ipc");
		await machineFs.read("local", "/w/.env");
		await machineFs.read("h1", "/w/.env");
		const args = { path: "/w/.env" };
		expect(invoke.mock.calls).toEqual([
			["host_call", { command: "fs_read_file", args, host: "local" }],
			["host_call", { command: "fs_read_file", args, host: "h1" }],
		]);
	});
});

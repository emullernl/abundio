import { describe, expect, it } from "vitest";
import {
	displayLocation,
	isInsideFolder,
	isOutsideFile,
	workspaceHoldingPath,
} from "../outsideFile";

describe("isOutsideFile", () => {
	it("tells inside from outside the folder", () => {
		expect(isOutsideFile("/p/app/src/a.ts", "/p/app")).toBe(false);
		expect(isOutsideFile("/p/app/src/a.ts", "/p/app/")).toBe(false);
		expect(isOutsideFile("/Users/me/Downloads/a.txt", "/p/app")).toBe(true);
	});

	it("does not take a sibling with the same prefix for inside", () => {
		expect(isOutsideFile("/p/app-two/a.ts", "/p/app")).toBe(true);
	});

	it("never calls a diff key or relative path outside", () => {
		expect(isOutsideFile("diff:src/a.ts", "/p/app")).toBe(false);
		expect(isOutsideFile("src/a.ts", "/p/app")).toBe(false);
	});

	it("handles Windows paths", () => {
		expect(isOutsideFile("C:\\p\\app\\a.ts", "C:\\p\\app")).toBe(false);
		expect(isOutsideFile("D:\\dl\\a.ts", "C:\\p\\app")).toBe(true);
		// Mixed separators and drive-letter case are the same folder.
		expect(isOutsideFile("C:\\proj\\src\\a.ts", "C:/proj")).toBe(false);
		expect(isOutsideFile("c:\\proj\\a.ts", "C:\\proj")).toBe(false);
	});
});

describe("displayLocation", () => {
	it("shortens the home folder to ~", () => {
		expect(displayLocation("/Users/me/Downloads/a.txt", "/Users/me")).toBe(
			"~/Downloads/a.txt",
		);
		expect(displayLocation("/tmp/a.txt", "/Users/me")).toBe("/tmp/a.txt");
		expect(displayLocation("/Users/meg/a.txt", "/Users/me")).toBe(
			"/Users/meg/a.txt",
		);
		expect(displayLocation("/tmp/a.txt", null)).toBe("/tmp/a.txt");
	});
});

describe("workspaceHoldingPath", () => {
	it("picks the innermost folder holding the file", () => {
		const list = [
			{ id: "repo", rootFolder: "/p/app" },
			{ id: "wt", rootFolder: "/p/app/.worktrees/x" },
		];
		expect(workspaceHoldingPath("/p/app/.worktrees/x/a.ts", list)).toBe("wt");
		expect(workspaceHoldingPath("/p/app/a.ts", list)).toBe("repo");
		expect(workspaceHoldingPath("/elsewhere/a.ts", list)).toBeNull();
		expect(isInsideFolder("/p/app", "/p/app")).toBe(true);
	});
});

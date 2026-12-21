import { describe, expect, it } from "vitest";
import {
	folderKey,
	isAbsolutePath,
	isRootPath,
	joinPath,
	lastPart,
	newFolderNameProblem,
	parentPath,
	pickableFolders,
	pickedFolder,
	resolveTypedPath,
	usedFolderNames,
	withRecentFolder,
} from "../remoteFolders";
import type { DirEntry } from "../types";

const entry = (name: string, isDir: boolean, isSymlink = false): DirEntry => ({
	name,
	path: `/h/${name}`,
	isDir,
	isSymlink,
	size: 0,
	extension: null,
});

describe("remote folder picking", () => {
	it("goes up to the root and no further", () => {
		expect(parentPath("/home/dev/src")).toBe("/home/dev");
		expect(parentPath("/home/dev/")).toBe("/home");
		expect(parentPath("/home")).toBe("/");
		expect(parentPath("/")).toBe("/");
	});
	it("names a folder by its last part", () => {
		expect(lastPart("/home/dev/my-app/")).toBe("my-app");
		expect(lastPart("/")).toBe("/");
	});
	it("lists folders and links, hidden ones on asking", () => {
		const list = [
			entry("src", true),
			entry(".git", true),
			entry("link", false, true),
			entry("README.md", false),
		];
		expect(pickableFolders(list, false).map((e) => e.name)).toEqual([
			"src",
			"link",
		]);
		expect(pickableFolders(list, true)).toHaveLength(3);
	});
});

describe("Windows paths", () => {
	it("goes up to the drive root and no further", () => {
		expect(parentPath("C:\\Users\\dev\\src")).toBe("C:\\Users\\dev");
		expect(parentPath("C:\\Users\\")).toBe("C:\\");
		expect(parentPath("C:\\Users")).toBe("C:\\");
		expect(parentPath("C:\\")).toBe("C:\\");
		expect(parentPath("C:")).toBe("C:\\");
		expect(parentPath("D:/work/app")).toBe("D:/work");
	});
	it("treats a network share as a root", () => {
		expect(parentPath("\\\\srv\\share\\proj")).toBe("\\\\srv\\share");
		expect(parentPath("\\\\srv\\share")).toBe("\\\\srv\\share");
		expect(isRootPath("\\\\srv\\share\\")).toBe(true);
	});
	it("names and joins in the path's own style", () => {
		expect(lastPart("C:\\Users\\dev\\my-app\\")).toBe("my-app");
		expect(lastPart("C:\\")).toBe("C:\\");
		expect(joinPath("C:\\Users", "new")).toBe("C:\\Users\\new");
		expect(joinPath("C:\\", "new")).toBe("C:\\new");
		expect(joinPath("/home/dev", "new")).toBe("/home/dev/new");
		expect(joinPath("/", "new")).toBe("/new");
	});
	it("compares Windows paths without case or slash style", () => {
		expect(folderKey("C:/Users/Dev/")).toBe(folderKey("c:\\users\\dev"));
		expect(folderKey("/Home/Dev/")).toBe("/Home/Dev");
		expect(folderKey("/home/dev")).not.toBe(folderKey("/Home/Dev"));
	});
});

describe("picking", () => {
	it("picks the highlighted folder, else the one being viewed", () => {
		expect(pickedFolder("/a/b", "/a")).toBe("/a/b");
		expect(pickedFolder(null, "/a")).toBe("/a");
		expect(pickedFolder(null, null)).toBeNull();
	});
	it("checks a New folder name", () => {
		expect(newFolderNameProblem("  ")).not.toBeNull();
		expect(newFolderNameProblem("a/b")).not.toBeNull();
		expect(newFolderNameProblem("a\\b")).not.toBeNull();
		expect(newFolderNameProblem("..")).not.toBeNull();
		expect(newFolderNameProblem("my-app")).toBeNull();
	});
});

describe("Recent folders", () => {
	it("keeps parents newest first, without duplicates, per machine", () => {
		let r: Record<string, string[]> = {};
		r = withRecentFolder(r, "local", "/code/a");
		r = withRecentFolder(r, "local", "/work/b");
		r = withRecentFolder(r, "local", "/code/c");
		r = withRecentFolder(r, "host-1", "/srv/x");
		expect(r.local).toEqual(["/code", "/work"]);
		expect(r["host-1"]).toEqual(["/srv"]);
	});
	it("keeps five", () => {
		let r: Record<string, string[]> = {};
		for (const p of ["a", "b", "c", "d", "e", "f"]) {
			r = withRecentFolder(r, "local", `/${p}/w`);
		}
		expect(r.local).toEqual(["/f", "/e", "/d", "/c", "/b"]);
	});
	it("treats Windows case and slashes as one folder", () => {
		let r: Record<string, string[]> = {};
		r = withRecentFolder(r, "local", "C:\\Code\\a");
		r = withRecentFolder(r, "local", "c:/code/b");
		expect(r.local).toEqual(["c:/code"]);
	});
});

describe("used folders", () => {
	it("maps each Workspace folder to its name", () => {
		const m = usedFolderNames([
			{ rootFolder: "/code/a/", name: "A" },
			{ rootFolder: "C:\\Code\\B", name: "B" },
		]);
		expect(m.get(folderKey("/code/a"))).toBe("A");
		expect(m.get(folderKey("c:/code/b"))).toBe("B");
	});
});

describe("typed paths", () => {
	it("expands ~ and resolves relative paths in the viewed folder", () => {
		expect(resolveTypedPath("~", "/x", "/home/dev")).toBe("/home/dev");
		expect(resolveTypedPath("~/code/", "/x", "/home/dev")).toBe(
			"/home/dev/code",
		);
		expect(resolveTypedPath("app", "/home/dev", null)).toBe("/home/dev/app");
		expect(resolveTypedPath("../other", "/home/dev/app", null)).toBe(
			"/home/dev/other",
		);
		expect(resolveTypedPath("/srv/./a/../b", null, null)).toBe("/srv/b");
		expect(resolveTypedPath("/../..", null, null)).toBe("/");
	});
	it("never makes a relative path when it can't resolve one", () => {
		expect(resolveTypedPath("code", null, "/home/dev")).toBeNull();
		expect(resolveTypedPath("~/code", "/x", null)).toBeNull();
		expect(resolveTypedPath("  ", "/x", "/h")).toBeNull();
	});
	it("handles Windows paths", () => {
		expect(resolveTypedPath("D:\\work\\..\\play", null, null)).toBe("D:\\play");
		expect(resolveTypedPath("app", "C:\\Users\\dev", null)).toBe(
			"C:\\Users\\dev\\app",
		);
		expect(resolveTypedPath("~\\code", null, "C:\\Users\\dev")).toBe(
			"C:\\Users\\dev\\code",
		);
		expect(isAbsolutePath("C:")).toBe(false);
	});
	it("refuses a drive-relative path and roots a \\path at the drive", () => {
		expect(resolveTypedPath("C:foo", "D:\\work", null)).toBeNull();
		expect(resolveTypedPath("C:", "D:\\work", null)).toBeNull();
		expect(resolveTypedPath("\\foo", "C:\\Users\\dev", null)).toBe("C:\\foo");
		expect(resolveTypedPath("/foo", "C:\\Users\\dev", null)).toBe("C:\\foo");
		expect(resolveTypedPath("\\foo", "\\\\srv\\share\\x", null)).toBe(
			"\\\\srv\\share\\foo",
		);
	});
});

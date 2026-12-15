import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const SCRIPT = resolve(import.meta.dirname, "../release.sh");

// The script checks the version first, then the branch. Run in an empty
// repository on another branch, an accepted version stops at the branch check,
// so nothing is ever changed or tagged.
let repo;
beforeAll(() => {
	repo = mkdtempSync(join(tmpdir(), "abundio-release-test-"));
	const git = (...args) => execFileSync("git", args, { cwd: repo });
	git("init", "--quiet", "--initial-branch=elsewhere");
	git(
		"-c",
		"user.name=test",
		"-c",
		"user.email=test@example.test",
		"-c",
		"commit.gpgsign=false",
		"commit",
		"--quiet",
		"--allow-empty",
		"-m",
		"x",
	);
});
afterAll(() => rmSync(repo, { recursive: true, force: true }));

const run = (version) =>
	spawnSync("bash", [SCRIPT, version], { cwd: repo, encoding: "utf8" }).stdout;

describe.skipIf(process.platform === "win32")("release.sh", () => {
	it.each(["1.2.3", "1.2.3-beta.1", "1.2.3-beta.12"])("accepts %s", (v) => {
		expect(run(v)).toContain("Must be on main branch");
	});

	it.each([
		"1.2",
		"v1.2.3",
		"1.2.3-beta",
		"1.2.3-beta.0",
		"1.2.3-beta.01",
		"1.2.3-beta.1.2",
		"1.2.3-rc.1",
	])("refuses %s", (v) => {
		expect(run(v)).toContain("Version must look like");
	});
});

import { describe, expect, it } from "vitest";
import type { Call, HandlerCall, HostCall } from "../commands";
import { COMMANDS, commandScope, isHandlerCommand } from "../commands";
import type { PtySpawnOptions } from "../ipc";

const BY = ["workspace", "tab", "pane", "pty", "path", "profile"];
const sections = Object.entries(COMMANDS);
const entries = sections.flatMap(([section, commands]) =>
	Object.entries(commands).map(([name, entry]) => ({ section, name, entry })),
);

const source = import.meta.glob<string>(
	[
		"/src/**/*.{ts,tsx}",
		"!/src/**/__tests__/**",
		"!/src/lib/demo/**",
		"!/src/lib/commands.ts",
	],
	{ query: "?raw", import: "default", eager: true },
);
const demo = import.meta.glob<string>("/src/lib/demo/mockInvoke.ts", {
	query: "?raw",
	import: "default",
	eager: true,
})["/src/lib/demo/mockInvoke.ts"];

describe("the command table", () => {
	it("has its four sections, each command in one of them", () => {
		expect(sections.map(([s]) => s)).toEqual([
			"desktop",
			"ownCommand",
			"handler",
			"namedHost",
		]);
		expect(new Set(entries.map((e) => e.name)).size).toBe(entries.length);
		expect(entries.length).toBeGreaterThan(200);
	});

	it("has well-formed entries", () => {
		for (const { section, name, entry } of entries) {
			const known = ["args", "demo", "note"];
			if (section === "handler") {
				known.push("route", "blocks");
				expect(entry.route, name).toBeDefined();
				expect(typeof entry.blocks, name).toBe("boolean");
			}
			expect(
				Object.keys(entry).filter((k) => !known.includes(k)),
				name,
			).toEqual([]);
			expect(["answer", "inert"], name).toContain(entry.demo);
			for (const [arg, value] of Object.entries(entry.args ?? {})) {
				expect(arg, name).toMatch(/^[a-z][a-zA-Z]*\??$/);
				expect([true, "routing"], name).toContain(value);
			}
		}
	});

	it("routes each command by an argument it declares", () => {
		for (const [name, { args = {}, route }] of Object.entries(
			COMMANDS.handler,
		)) {
			if (!route) throw new Error(name);
			const used: string[] = [];
			if ("split" in route) used.push(route.split);
			else if ("arg" in route) {
				used.push(route.arg);
				if (route.or) {
					expect(BY, name).toContain(route.or.by);
					used.push(route.or.arg);
				}
			}
			if (used.length) expect(BY, name).toContain(route.by);
			else expect(["own", "local"], name).toContain(route.by);
			const declared = Object.keys(args).map((a) => a.replace("?", ""));
			for (const arg of used) {
				expect(declared, name).toContain(arg.split(".")[0]);
			}
			// An argument only the router reads is one the route names.
			for (const [arg, value] of Object.entries(args)) {
				if (value === "routing") expect(used, name).toContain(arg);
			}
		}
	});

	it("declares no command nothing calls", () => {
		const text = Object.values(source).join("\n");
		const unused = entries
			.filter((e) => !text.includes(`"${e.name}"`))
			.map((e) => e.name);
		// Rust sends these to a Host itself: Agent control (`control_forward.rs`),
		// the PR poller (ADR-0095) and the image hand-off
		// (`pasted_image_handoff.rs`). So does the export of a Host Workspace's
		// Bundle (`env_export.rs`), whose text must never enter a webview.
		expect(unused.sort()).toEqual([
			"control_call",
			"control_cancel",
			"env_export_text",
			"pasted_image_save",
			"pr_host_fetch",
			"pr_host_mark_read",
		]);
	});

	it("has a demo case for every command that answers, and for no other", () => {
		const cases = [...demo.matchAll(/^\t\tcase "([^"]+)":/gm)].map((m) => m[1]);
		const answers = entries
			.filter((e) => e.entry.demo === "answer")
			.map((e) => e.name);
		expect(cases.sort()).toEqual(answers.sort());
	});

	it("keeps window and desktop-app commands on the desktop", () => {
		expect(commandScope("open_settings_window")).toBe("desktop");
		expect(commandScope("updater_check")).toBe("desktop");
		expect(commandScope("pty_spawn")).toBe("host");
		expect(commandScope("fs_read_file")).toBe("host");
		expect(commandScope("profile_list")).toBe("host");
		// The safe default for a command that touches a Workspace.
		expect(commandScope("something_new")).toBe("host");
	});

	it("sends only handler commands through the host handler", () => {
		expect(isHandlerCommand("pty_spawn")).toBe(true);
		expect(isHandlerCommand("profile_list")).toBe(false);
		expect(isHandlerCommand("updater_check")).toBe(false);
		expect(isHandlerCommand("pty_resync")).toBe(false);
	});
});

// Checked by `tsc`, not at run time: an `@ts-expect-error` with nothing to
// expect fails the type check.
describe("typed calls", () => {
	const call = (...c: Call) => c[0];
	const onHost = (...c: HostCall) => c[0];
	const handled = (...c: HandlerCall) => c[0];

	it("takes declared commands with their arguments", () => {
		call("open_docs");
		call("pty_write", { ptyId: "p", data: "x" });
		call("git_changed_files", { cwd: "/a" });
		call("git_changed_files", { cwd: "/a", baseBranch: "main" });
		onHost("pty_resync", { ptyIds: [] });
		onHost("host_settings_get", {});
	});

	it("refuses what the table does not declare", () => {
		// @ts-expect-error an unknown command
		call("pty_wirte", { ptyId: "p", data: "x" });
		// @ts-expect-error a missing argument
		call("pty_write", { data: "x" });
		// @ts-expect-error no arguments at all
		call("pty_write");
		// @ts-expect-error a misspelled optional argument
		call("git_changed_files", { cwd: "/a", basebranch: "main" });
		// @ts-expect-error an argument for a command that takes none
		call("open_docs", { page: "x" });
	});

	it("keeps each command to where it may go", () => {
		// @ts-expect-error desktop commands never go to a Host
		onHost("open_docs");
		// @ts-expect-error only ever sent to a Host by name
		call("pty_resync", { ptyIds: [] });
		// @ts-expect-error not answered by the host handler
		handled("profile_list");
	});

	it("declares every pty_spawn option (a spread hides extra ones)", () => {
		type Declared = Extract<Call, ["pty_spawn", unknown]>[1];
		const undeclared: Exclude<keyof PtySpawnOptions, keyof Declared>[] = [];
		expect(undeclared).toEqual([]);
	});
});

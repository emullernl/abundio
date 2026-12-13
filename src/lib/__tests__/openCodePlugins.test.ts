import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
// The Rust source that embeds both OpenCode plugins.
import agentHooksRs from "../../../src-tauri/crates/abundio-core/src/agent_hooks.rs?raw";

/**
 * Runs the two OpenCode plugins Abundio writes, with OpenCode, the clock and
 * the status server faked, for what they report about Subagents (ADR-0022).
 */

interface Posted {
	event: string | null;
	body: Record<string, unknown>;
}

let posted: Posted[];

/** The plugin's source out of `agent_hooks.rs`, as the value it exports. */
function load<T>(fn: string, exported: string): T {
	const start = agentHooksRs.indexOf(`fn ${fn}() -> String {`);
	const from = agentHooksRs.indexOf('r#"', start) + 3;
	const source = agentHooksRs
		.slice(from, agentHooksRs.indexOf('"#', from))
		.replace(exported, "return");
	const env = { ABUNDIO_PTY_ID: "p", ABUNDIO_HOOK_PORT: "1" };
	const fetch = async (url: string, init: { body: string }) => {
		const event = new URL(url).searchParams.get("event");
		posted.push({ event, body: JSON.parse(init.body) });
	};
	return new Function("process", "fetch", source)({ env }, fetch) as T;
}

const of = (event: string) => posted.filter((p) => p.event === event);

beforeEach(() => {
	posted = [];
	vi.useFakeTimers();
});
afterEach(() => {
	vi.useRealTimers();
});

describe("the OpenCode 2.x plugin", () => {
	type Listener = (e: { details: unknown }) => void;
	let status: Record<string, string>;
	let shown: string;
	let broken: boolean;
	let emit: (type: string, sessionID: string) => void;
	let stop: () => void;

	beforeEach(() => {
		status = { root: "running" };
		shown = "root";
		broken = false;
		let listener: Listener = () => {};
		const session = {
			root: (id: string) => (id.startsWith("child") ? "root" : id),
			family: () => {
				if (broken) throw new Error("not loaded");
				return Object.keys(status);
			},
			status: (id: string) => status[id],
			permission: { list: () => [] },
			form: { list: () => [] },
		};
		const plugin = load<{ setup(ctx: unknown): () => void }>(
			"opencode_tui_plugin",
			"export default",
		);
		stop = plugin.setup({
			ui: {
				router: { current: () => ({ type: "session", sessionID: shown }) },
			},
			data: {
				session,
				listen: (l: Listener) => {
					listener = l;
					return () => {};
				},
			},
		});
		emit = (type, sessionID) =>
			listener({ details: { type, data: { sessionID } } });
	});
	afterEach(() => stop());

	const lists = () =>
		of("abundio.subagents").map((p) =>
			(p.body.subagents as { id: string }[]).map((s) => s.id),
		);

	it("says nothing about Subagents while there are none", () => {
		vi.advanceTimersByTime(10 * 60_000);
		expect(lists()).toEqual([]);
	});

	it("reports a child that disappears without a stop as gone", () => {
		status["child-1"] = "running";
		emit("session.execution.started", "child-1");
		vi.advanceTimersByTime(300);
		expect(lists()).toEqual([["child-1"]]);
		expect(of("abundio.subagents")[0].body).toMatchObject({
			v: 2,
			scope: "self",
		});
		status["child-1"] = "idle";
		vi.advanceTimersByTime(300);
		expect(lists()).toEqual([["child-1"], []]);
	});

	it("repeats its list once a minute while one runs", () => {
		status["child-1"] = "running";
		vi.advanceTimersByTime(300);
		vi.advanceTimersByTime(59_000);
		expect(lists()).toHaveLength(1);
		vi.advanceTimersByTime(60 * 60_000);
		expect(lists().length).toBeGreaterThanOrEqual(58);
		expect(lists().length).toBeLessThanOrEqual(62);
	});

	it("repeats an emptied list for a few minutes only, in case one was lost", () => {
		status["child-1"] = "running";
		vi.advanceTimersByTime(300);
		status["child-1"] = "idle";
		vi.advanceTimersByTime(60 * 60_000);
		const empty = lists().filter((l) => l.length === 0);
		expect(empty.length).toBeGreaterThanOrEqual(2);
		expect(empty.length).toBeLessThanOrEqual(6);
	});

	it("sends no list when it cannot tell", () => {
		status["child-1"] = "running";
		vi.advanceTimersByTime(300);
		broken = true;
		vi.advanceTimersByTime(10 * 60_000);
		expect(lists()).toEqual([["child-1"]]);
	});

	it("reports a session's running Subagents with the switch to it", () => {
		status = { other: "idle", "child-9": "running" };
		shown = "other";
		vi.advanceTimersByTime(300);
		expect(of("abundio.session.shown")[1].body).toMatchObject({
			sessionID: "other",
			subagents: [{ id: "child-9" }],
		});
		// Not once more in a message that could overtake it.
		expect(lists()).toEqual([]);
		status["child-9"] = "idle";
		vi.advanceTimersByTime(300);
		expect(lists()).toEqual([[]]);
	});

	it("starts over with another session on screen", () => {
		status["child-1"] = "running";
		vi.advanceTimersByTime(300);
		status = { other: "running" };
		shown = "other";
		vi.advanceTimersByTime(10 * 60_000);
		expect(lists()).toEqual([["child-1"]]);
		expect(of("abundio.session.shown")).toHaveLength(2);
	});
});

describe("the OpenCode 1.x plugin", () => {
	let send: (type: string, properties: unknown) => void;

	beforeEach(async () => {
		const make = load<
			() => Promise<{ event(e: { event: unknown }): Promise<void> }>
		>("opencode_plugin", "export const AbundioStatus =");
		const plugin = await make();
		send = (type, properties) =>
			void plugin.event({ event: { type, properties } });
		send("session.created", { info: { id: "child", parentID: "root" } });
		posted = [];
	});

	it("passes on one sign of life a minute for each Subagent", () => {
		const part = { part: { sessionID: "child", text: "secret" } };
		send("message.part.updated", part);
		expect(posted).toEqual([]);
		vi.advanceTimersByTime(60_000);
		send("message.part.updated", part);
		send("session.status", {
			sessionID: "child",
			status: { type: "busy" },
		});
		expect(posted).toEqual([
			{ event: "message.part.updated", body: { sessionID: "child" } },
		]);
	});

	it("passes on a Subagent's end and its permission requests at once", () => {
		send("permission.updated", { sessionID: "child", id: "per_1" });
		send("permission.replied", { sessionID: "child" });
		send("session.idle", { sessionID: "child" });
		expect(posted.map((p) => p.event)).toEqual([
			"permission.updated",
			"permission.replied",
			"session.idle",
		]);
	});

	it("forgets a Subagent whose session is deleted", () => {
		const gone = { info: { id: "child", parentID: "root" } };
		send("session.deleted", gone);
		expect(posted).toEqual([{ event: "session.deleted", body: gone }]);
		// No longer known, so no longer held to one event a minute.
		send("session.status", { sessionID: "child" });
		expect(posted).toHaveLength(2);
	});

	it("leaves the pane's own events as they were", () => {
		const own = { sessionID: "root", status: { type: "busy" } };
		send("session.status", own);
		send("session.status", own);
		expect(posted).toEqual([
			{ event: "session.status", body: own },
			{ event: "session.status", body: own },
		]);
	});
});

// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

// Clear and Reset Terminal, the Window's side (ADR-0099): the pane's Host
// clears, and the Window follows what comes back in the pane's output.

const h = vi.hoisted(() => ({
	calls: [] as string[],
	clear: vi.fn(),
	spawn: vi.fn(),
	readLog: vi.fn(),
	resyncs: { current: 0 },
	unreachable: { current: null as string | null },
	output: new Map<string, (data: Uint8Array) => void>(),
}));

vi.mock("@tauri-apps/plugin-notification", () => ({
	isPermissionGranted: vi.fn(() => Promise.resolve(false)),
	requestPermission: vi.fn(),
	sendNotification: vi.fn(),
}));
vi.mock("../workspaceReach", () => ({
	paneUnreachable: () => h.unreachable.current,
}));
vi.mock("../ipc", async (orig) => {
	const real = await orig<typeof import("../ipc")>();
	const off = () => Promise.resolve(() => {});
	return {
		...real,
		pty: {
			...real.pty,
			spawn: (o: { ptyId: string; freshLog?: boolean }) => {
				h.calls.push(o.freshLog ? "spawn fresh" : "spawn");
				return h.spawn(o);
			},
			clear: (pane: string, redraw: boolean) => {
				h.calls.push(`clear ${redraw}`);
				return h.clear(pane, redraw);
			},
			kill: () => {
				h.calls.push("kill");
				return Promise.resolve();
			},
			write: () => Promise.resolve(),
			readLog: (pane: string) => h.readLog(pane),
			readSnapshot: () => Promise.resolve(null),
			writeSnapshot: () => Promise.resolve(),
			deleteLog: () => Promise.resolve(),
			resize: () => Promise.resolve(),
			redraw: () => Promise.resolve(),
			openOutput: () => Promise.resolve(),
			resyncCount: () => h.resyncs.current,
			onOutput: (id: string, cb: (data: Uint8Array) => void) => {
				h.output.set(id, cb);
				return Promise.resolve(() => {});
			},
			onActivity: off,
			onStatus: off,
		},
		statusApi: { apply: vi.fn(() => Promise.resolve([])) },
	};
});

import { useClearFailureStore } from "../../stores/clearFailureStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { RESYNC_MARK } from "../ptyResync";
import {
	clearTerminal,
	createTerminal,
	ensurePtySpawned,
	resetTerminal,
	teardownTerminal,
} from "../terminalManager";

// jsdom has no matchMedia, which xterm asks for the device pixel ratio.
window.matchMedia ??= ((query: string) => ({
	matches: false,
	media: query,
	addListener: () => {},
	removeListener: () => {},
	addEventListener: () => {},
	removeEventListener: () => {},
	onchange: null,
	dispatchEvent: () => false,
})) as typeof window.matchMedia;

const theme = { background: "#000000", foreground: "#ffffff" };

async function mount(paneId: string, ptyId = "") {
	const el = document.createElement("div");
	document.body.appendChild(el);
	const managed = await createTerminal(paneId, ptyId, "/w", el, {
		fontSize: 14,
		fontFamily: "monospace",
		theme,
		scrollback: 100,
	});
	ensurePtySpawned(paneId);
	return managed;
}

const text = (managed: Awaited<ReturnType<typeof mount>>) => {
	const buffer = managed.term.buffer.active;
	return Array.from({ length: buffer.length }, (_, i) =>
		buffer.getLine(i)?.translateToString(true),
	)
		.join("\n")
		.trim();
};
const bytes = (s: string) => new TextEncoder().encode(s);

describe("Clear and Reset Terminal (ADR-0099)", () => {
	beforeEach(() => {
		h.calls.length = 0;
		h.output.clear();
		h.resyncs.current = 0;
		h.unreachable.current = null;
		h.clear.mockReset();
		h.readLog.mockReset().mockResolvedValue(null);
		h.spawn
			.mockReset()
			.mockImplementation((o: { ptyId: string }) => Promise.resolve(o.ptyId));
		useWorkspaceStore.setState({ workspaces: [] });
		useClearFailureStore.setState({ failure: null });
	});

	async function running(pane: string) {
		const managed = await mount(pane);
		await vi.waitFor(() => expect(managed.ready).toBe(true));
		await new Promise<void>((r) => managed.term.write("old text\r\n", r));
		h.calls.length = 0;
		return managed;
	}

	it("clears when the Host's cleared screen comes, not before", async () => {
		const managed = await running("c-1");
		h.clear.mockImplementation(() => Promise.resolve(managed.ptyId));
		managed.wantedMouseModes.add(1002);
		expect(await clearTerminal("c-1")).toBe(true);
		expect(h.calls).toEqual(["clear true"]);
		expect(text(managed)).toContain("old text");
		const screen = new TextEncoder().encode("\x1bc$ ");
		h.output.get(managed.ptyId as string)?.(
			new Uint8Array([...RESYNC_MARK, ...screen]),
		);
		await vi.waitFor(() => expect(text(managed)).toBe("$"));
		// The program's modes are those the cleared screen sets again.
		expect([...managed.wantedMouseModes]).toEqual([]);
		teardownTerminal("c-1");
	});

	it("clears its own terminal when the Host has no PTY for the pane", async () => {
		const managed = await running("c-2");
		h.clear.mockResolvedValue(null);
		await clearTerminal("c-2");
		await vi.waitFor(() => expect(text(managed)).not.toContain("old text"));
		teardownTerminal("c-2");
	});

	it("does nothing while the Host is not connected", async () => {
		await running("c-3");
		h.unreachable.current = "Not connected to box";
		expect(await clearTerminal("c-3")).toBe(false);
		await resetTerminal("c-3");
		expect(h.calls).toEqual([]);
		teardownTerminal("c-3");
	});

	it("says so when saved text could not be removed", async () => {
		await running("c-4");
		h.clear.mockRejectedValue("IO error: disk full");
		await clearTerminal("c-4");
		expect(useClearFailureStore.getState().failure).toEqual({
			left: "saved",
			reason: "IO error: disk full",
		});
		teardownTerminal("c-4");
	});

	it("resets by clearing for everyone first, then starting afresh", async () => {
		const managed = await running("c-5");
		h.clear.mockResolvedValue(managed.ptyId);
		await Promise.all([resetTerminal("c-5"), resetTerminal("c-5")]);
		expect(h.calls).toEqual(["clear false", "kill", "spawn fresh"]);
		teardownTerminal("c-5");
	});

	it.each([
		["not connected to box", "nothing"],
		[
			"Channel error: the connection to the Host was lost; the action may have happened, so check before retrying",
			"unknown",
		],
		["Channel error: the Host did not answer in time", "unknown"],
	])("resets nothing when the Host gave no answer (%s)", async (error, left) => {
		await running("c-6");
		h.clear.mockRejectedValue(error);
		await resetTerminal("c-6");
		expect(h.calls).toEqual(["clear false"]);
		expect(useClearFailureStore.getState().failure?.left).toBe(left);
		teardownTerminal("c-6");
	});

	it("still starts, without the old text, when it cannot be read again", async () => {
		h.readLog.mockImplementationOnce(() => Promise.resolve(bytes("secret")));
		h.readLog.mockRejectedValue("not connected to box");
		const el = document.createElement("div");
		document.body.appendChild(el);
		const managed = await createTerminal("c-8", "running", "/w", el, {
			fontSize: 14,
			fontFamily: "monospace",
			theme,
			scrollback: 100,
		});
		h.resyncs.current = 1;
		ensurePtySpawned("c-8");
		await vi.waitFor(() => expect(h.output.has("running")).toBe(true));
		await vi.waitFor(() => expect(managed.ready).toBe(true));
		expect(text(managed)).toBe("");
		teardownTerminal("c-8");
	});

	it("reads the recording again when the pane was cleared since", async () => {
		h.readLog.mockImplementationOnce(() => Promise.resolve(bytes("secret")));
		h.readLog.mockImplementation(() => Promise.resolve(bytes("$ ")));
		const el = document.createElement("div");
		document.body.appendChild(el);
		const managed = await createTerminal("c-7", "running", "/w", el, {
			fontSize: 14,
			fontFamily: "monospace",
			theme,
			scrollback: 100,
		});
		// Between the read and the start: another Window clears.
		h.resyncs.current = 1;
		ensurePtySpawned("c-7");
		await vi.waitFor(() => expect(text(managed)).toBe("$"));
		expect(h.readLog).toHaveBeenCalledTimes(2);
		teardownTerminal("c-7");
	});
});

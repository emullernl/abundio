// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

// A pane has at most one running PTY, and `pty_spawn` decides (ADR-0096):
// a Window whose spawn comes back with another id attaches to that PTY and
// types no Agent line; a restart, and a pane started again after its PTY
// was killed, name the PTY they replace.

const { spawn, write, kill, readLog, resize } = vi.hoisted(() => ({
	spawn: vi.fn(),
	write: vi.fn((_id: string, _data: string) => Promise.resolve()),
	kill: vi.fn((_id: string) => Promise.resolve()),
	readLog: vi.fn((_pane: string) => Promise.resolve(null)),
	resize: vi.fn((_id: string, _c: number, _r: number) => Promise.resolve()),
}));

vi.mock("@tauri-apps/plugin-notification", () => ({
	isPermissionGranted: vi.fn(() => Promise.resolve(false)),
	requestPermission: vi.fn(),
	sendNotification: vi.fn(),
}));
vi.mock("../ipc", async (orig) => {
	const real = await orig<typeof import("../ipc")>();
	const off = () => Promise.resolve(() => {});
	return {
		...real,
		pty: {
			...real.pty,
			spawn: (o: unknown) => spawn(o),
			write: (id: string, data: string) => write(id, data),
			kill: (id: string) => kill(id),
			readLog: (pane: string) => readLog(pane),
			readSnapshot: () => Promise.resolve(null),
			writeSnapshot: () => Promise.resolve(),
			deleteLog: () => Promise.resolve(),
			resize: (id: string, c: number, r: number) => resize(id, c, r),
			redraw: () => Promise.resolve(true),
			onOutput: off,
			onActivity: off,
			onStatus: off,
		},
		statusApi: { apply: vi.fn(() => Promise.resolve([])) },
	};
});

import {
	applyRustUpdate,
	usePtyActivityStore,
} from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { setPendingAgent, setPendingTask } from "../pendingAgentRegistry";
import { __captureStatusOpsForTests, type CapturedOp } from "../statusSync";
import {
	attachNotice,
	createTerminal,
	ensurePtySpawned,
	followReplacedPty,
	getTerminal,
	killUnmountedPanePty,
	markSettled,
	restartPanePty,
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

async function mount(paneId: string) {
	const el = document.createElement("div");
	document.body.appendChild(el);
	const managed = await createTerminal(paneId, "", "/w", el, {
		fontSize: 14,
		fontFamily: "monospace",
		theme,
		scrollback: 100,
	});
	ensurePtySpawned(paneId);
	return managed;
}

const spawnArgs = (n: number) =>
	spawn.mock.calls[n][0] as {
		ptyId: string;
		logId: string;
		replacesPtyId?: string;
	};

describe("one PTY per pane, the Window's side (ADR-0096)", () => {
	beforeEach(() => {
		vi.useRealTimers();
		spawn.mockReset();
		write.mockClear();
		kill.mockClear();
		readLog.mockClear();
		useWorkspaceStore.setState({ workspaces: [] });
	});

	it("attaches to the PTY the pane already runs and types no Agent line", async () => {
		spawn.mockImplementation(() => Promise.resolve("running-elsewhere"));
		setPendingAgent("pane-a", { commands: ["claude --resume s1"] });
		const managed = await mount("pane-a");
		await vi.waitFor(() => expect(managed.ptyId).toBe("running-elsewhere"));
		await vi.waitFor(() => expect(managed.ready).toBe(true));
		expect(spawnArgs(0).logId).toBe("pane-a");
		expect(spawnArgs(0).ptyId).not.toBe("running-elsewhere");
		// Its log is the scrollback, as a reattach's is.
		expect(readLog).toHaveBeenCalledWith("pane-a");
		markSettled("pane-a");
		await new Promise((r) => setTimeout(r, 300));
		expect(write).not.toHaveBeenCalled();
		// The reattach sizes the running PTY to this view.
		expect(resize).toHaveBeenCalledWith(
			"running-elsewhere",
			expect.any(Number),
			expect.any(Number),
		);
		teardownTerminal("pane-a");
	});

	it("follows a PTY the backend put in place of the shown one (ADR-0103)", async () => {
		spawn.mockImplementation((o: { ptyId: string }) =>
			Promise.resolve(o.ptyId),
		);
		const managed = await mount("pane-r");
		await vi.waitFor(() => expect(managed.ready).toBe(true));
		const old = managed.ptyId;
		await followReplacedPty("pane-r", "run-2", "/w");
		expect(managed.ptyId).toBe("run-2");
		expect(managed.ready).toBe(true);
		const act = usePtyActivityStore.getState();
		expect(act.panePtyMap["pane-r"]).toBe("run-2");
		expect(act.activities[old]).toBeUndefined();
		// Nothing started, nothing killed.
		expect(spawn).toHaveBeenCalledTimes(1);
		expect(kill).not.toHaveBeenCalled();
		// The same one again changes nothing.
		readLog.mockClear();
		await followReplacedPty("pane-r", "run-2", "/w");
		expect(readLog).not.toHaveBeenCalled();
		teardownTerminal("pane-r");
	});

	it("types each queued command as a line of its own, in one write (ABUNDIO-60)", async () => {
		spawn.mockImplementation((o: { ptyId: string }) =>
			Promise.resolve(o.ptyId),
		);
		setPendingAgent("pane-q", { commands: ["pnpm install", "ls", "claude"] });
		const managed = await mount("pane-q");
		await vi.waitFor(() => expect(managed.ready).toBe(true));
		// The shell drew its prompt.
		managed.startupBuffer?.push(new TextEncoder().encode("$ "));
		managed.startupShellReady = true;
		markSettled("pane-q");
		await vi.waitFor(() => expect(write).toHaveBeenCalled());
		expect(write.mock.calls).toEqual([
			[managed.ptyId, "pnpm install\rls\rclaude\r"],
		]);
		expect(usePtyActivityStore.getState().agentPtyIds).toContain(managed.ptyId);
		expect(managed.awaitingTypedAgentStart).toBe(true);
		teardownTerminal("pane-q");
	});

	it("leaves the pane a plain shell's when only setup commands are typed (ABUNDIO-60)", async () => {
		spawn.mockImplementation((o: { ptyId: string }) =>
			Promise.resolve(o.ptyId),
		);
		setPendingAgent("pane-s", {
			commands: ["pnpm install", "ls"],
			noAgent: true,
		});
		const managed = await mount("pane-s");
		await vi.waitFor(() => expect(managed.ready).toBe(true));
		managed.startupBuffer?.push(new TextEncoder().encode("$ "));
		managed.startupShellReady = true;
		markSettled("pane-s");
		await vi.waitFor(() => expect(write).toHaveBeenCalled());
		expect(write.mock.calls).toEqual([[managed.ptyId, "pnpm install\rls\r"]]);
		expect(usePtyActivityStore.getState().agentPtyIds).not.toContain(
			managed.ptyId,
		);
		expect(managed.awaitingTypedAgentStart).toBe(false);
		teardownTerminal("pane-s");
	});

	it("asks which Agent runs in the PTY it attaches to and shows it (ABUNDIO-63)", async () => {
		const ops: CapturedOp[] = [];
		__captureStatusOpsForTests((op) => ops.push(op));
		spawn.mockImplementation(() => Promise.resolve("running-agent"));
		await mount("pane-i");
		await vi.waitFor(() =>
			expect(ops).toContainEqual({
				op: "init",
				ptyId: "running-agent",
				mode: null,
			}),
		);
		__captureStatusOpsForTests(null);
		applyRustUpdate(
			{
				ptyId: "running-agent",
				seq: 1,
				view: {
					state: "idle",
					mode: "agent",
					hookDriven: true,
					shellCommandRunning: false,
					workingSince: null,
					lastActivityAt: null,
					activeSubagents: [],
					stopHeldForSubagents: false,
					preErrorState: null,
					titleHeld: false,
				},
				change: null,
				agent: { state: "running", agentId: "codex", sessionId: "s1" },
			},
			false,
		);
		const s = usePtyActivityStore.getState();
		expect(s.agentPtyIds.has("running-agent")).toBe(true);
		expect(s.detectedAgentIds["running-agent"]).toBe("codex");
		expect(s.activities["running-agent"].detectionMode).toBe("agent");
		expect(write).not.toHaveBeenCalled();
		teardownTerminal("pane-i");
	});

	it("a restart names the PTY it replaces", async () => {
		spawn.mockImplementation((o: { ptyId: string }) =>
			Promise.resolve(o.ptyId),
		);
		const managed = await mount("pane-b");
		await vi.waitFor(() => expect(managed.ready).toBe(true));
		const first = managed.ptyId;
		expect(spawnArgs(0).replacesPtyId).toBeUndefined();
		await restartPanePty("pane-b", { cwd: "/w", preserveScrollback: false });
		expect(kill).toHaveBeenCalledWith(first);
		expect(spawnArgs(1).replacesPtyId).toBe(first);
		expect(getTerminal("pane-b")?.ptyId).toBe(spawnArgs(1).ptyId);
		teardownTerminal("pane-b");
	});

	it("a pane closed and opened again names the PTY it had", async () => {
		spawn.mockImplementation((o: { ptyId: string }) =>
			Promise.resolve(o.ptyId),
		);
		const managed = await mount("pane-c");
		await vi.waitFor(() => expect(managed.ready).toBe(true));
		const first = managed.ptyId;
		teardownTerminal("pane-c");
		const again = await mount("pane-c");
		await vi.waitFor(() => expect(again.ready).toBe(true));
		expect(spawnArgs(1).replacesPtyId).toBe(first);
		teardownTerminal("pane-c");
		// Named once: the spawn after that one names only what was killed since.
		killUnmountedPanePty("pane-d", "pty-d");
		const d = await mount("pane-d");
		await vi.waitFor(() => expect(d.ready).toBe(true));
		expect(spawnArgs(2).replacesPtyId).toBe("pty-d");
		teardownTerminal("pane-d");
	});

	const written = (paneId: string) =>
		vi
			.mocked(getTerminal(paneId)?.term.write as (d: unknown) => void)
			.mock.calls.map((c) => String(c[0]))
			.join("");

	it("a plain attach (after a server restart) says nothing", async () => {
		spawn.mockImplementation(() => Promise.resolve("running-elsewhere"));
		const managed = await mount("pane-e");
		vi.spyOn(managed.term, "write");
		await vi.waitFor(() => expect(managed.ptyId).toBe("running-elsewhere"));
		await vi.waitFor(() => expect(managed.ready).toBe(true));
		expect(written("pane-e")).not.toContain("Another window");
		teardownTerminal("pane-e");
	});

	it("a restart that ends in an attach says another window restarted the pane", async () => {
		spawn.mockImplementation((o: { ptyId: string }) =>
			Promise.resolve(o.ptyId),
		);
		const managed = await mount("pane-f");
		await vi.waitFor(() => expect(managed.ready).toBe(true));
		spawn.mockImplementation(() => Promise.resolve("restarted-elsewhere"));
		vi.spyOn(managed.term, "write");
		await restartPanePty("pane-f", {
			cwd: "/w",
			agentCommand: "claude --resume s1",
			preserveScrollback: true,
		});
		await vi.waitFor(() =>
			expect(written("pane-f")).toContain(
				"Another window already restarted this pane",
			),
		);
		expect(getTerminal("pane-f")?.ptyId).toBe("restarted-elsewhere");
		expect(write).not.toHaveBeenCalled();
		teardownTerminal("pane-f");
	});

	it("a pane closed and opened again that ends in an attach says nothing", async () => {
		spawn.mockImplementation((o: { ptyId: string }) =>
			Promise.resolve(o.ptyId),
		);
		const first = await mount("pane-h");
		await vi.waitFor(() => expect(first.ready).toBe(true));
		const old = first.ptyId;
		teardownTerminal("pane-h");
		spawn.mockImplementation(() => Promise.resolve("started-elsewhere"));
		const again = await mount("pane-h");
		vi.spyOn(again.term, "write");
		await vi.waitFor(() => expect(again.ptyId).toBe("started-elsewhere"));
		await vi.waitFor(() => expect(again.ready).toBe(true));
		expect(spawnArgs(1).replacesPtyId).toBe(old);
		expect(written("pane-h")).not.toContain("Another window");
		teardownTerminal("pane-h");
	});

	it("a Task that ends in an attach says its prompt was not sent", async () => {
		spawn.mockImplementation(() => Promise.resolve("running-elsewhere"));
		setPendingTask("pane-g", { agentId: "claude", argv: ["claude", "do it"] });
		const managed = await mount("pane-g");
		vi.spyOn(managed.term, "write");
		await vi.waitFor(() =>
			expect(written("pane-g")).toContain("The task prompt was not sent."),
		);
		teardownTerminal("pane-g");
	});

	it("words the notice", () => {
		expect(attachNotice({ restart: false, task: false })).toBeNull();
		expect(attachNotice({ restart: true, task: false })).toBe(
			"Another window already restarted this pane; it now shows that terminal.",
		);
		expect(attachNotice({ restart: true, task: true })).toMatch(/not sent\.$/);
	});
});

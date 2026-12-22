// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const handoff = vi.fn();
vi.mock("../ipc", async (orig) => ({
	...(await orig<typeof import("../ipc")>()),
	pastedImages: { handoff: (...a: unknown[]) => handoff(...a) },
}));

const terms = new Map<
	string,
	{ ptyId: string; term: { paste: ReturnType<typeof vi.fn> } }
>();
vi.mock("../terminalManager", () => ({
	getTerminal: (paneId: string) => terms.get(paneId),
}));

import { useContainerStore } from "../../stores/containerStore";
import { useImageHandoffStore } from "../../stores/imageHandoffStore";
import { usePasteTrayStore } from "../../stores/pasteTrayStore";
import { useProfileStore } from "../../stores/profileStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { setJoinedWorkspace } from "../hostRouting";
import {
	handoffTargetForPane,
	handoffTargetForWorkspace,
	needsHandoff,
} from "../imageHandoff";
import { handoffText, handoffToTerminal } from "../terminalImageHandoff";
import type { WorkspaceWithTabs } from "../types";

const PREVIEW = { thumb: "t", full: "f", width: 4, height: 2 };
const TARGET = { workspaceId: "box", host: null };

const workspace = (id: string, paneId: string, hostId?: string) =>
	({
		id,
		name: id,
		rootFolder: `/${id}`,
		tabs: [
			{
				id: `tab-${id}`,
				name: "t",
				layoutJson: JSON.stringify({
					type: "terminal",
					id: paneId,
					ptyId: `pty-${paneId}`,
				}),
			},
		],
		...(hostId ? { joined: { hostId } } : {}),
	}) as unknown as WorkspaceWithTabs;

function setMode(ptyId: string, detectionMode: "agent" | "shell") {
	usePtyActivityStore.setState((s) => ({
		activities: {
			...s.activities,
			[ptyId]: { ...(s.activities[ptyId] ?? {}), detectionMode } as never,
		},
	}));
}

function pane(paneId: string) {
	const paste = vi.fn();
	terms.set(paneId, { ptyId: `pty-${paneId}`, term: { paste } });
	setMode(`pty-${paneId}`, "agent");
	return paste;
}

beforeEach(() => {
	handoff.mockReset();
	terms.clear();
	usePasteTrayStore.setState({ trays: {} });
	useImageHandoffStore.setState({ byPane: {} });
	useSettingsStore.setState({ pasteTray: true, smartImageDrop: true });
	useWorkspaceStore.setState({
		workspaces: [
			workspace("local", "l"),
			workspace("joined", "j", "box"),
			workspace("ctr", "c"),
		],
	});
	setJoinedWorkspace("joined", "box");
	useContainerStore.setState({
		byWorkspace: { ctr: { workspaceId: "ctr", enabled: true } as never },
	});
	useProfileStore.setState({ remote: null });
});
afterEach(() => {
	setJoinedWorkspace("joined", null);
	useProfileStore.setState({ remote: null });
	vi.useRealTimers();
});

describe("when the hand-off is used", () => {
	it("needs a remote Window, a joined Workspace or a container", () => {
		expect(
			needsHandoff({ remoteWindow: false, joined: false, container: false }),
		).toBe(false);
		expect(
			needsHandoff({ remoteWindow: true, joined: false, container: false }),
		).toBe(true);
		expect(
			needsHandoff({ remoteWindow: false, joined: true, container: false }),
		).toBe(true);
		expect(
			needsHandoff({ remoteWindow: false, joined: false, container: true }),
		).toBe(true);
	});
	it("routes like the Workspace's other commands", () => {
		expect(handoffTargetForPane("l")).toBeNull();
		expect(handoffTargetForPane("j")).toEqual({
			workspaceId: "joined",
			host: "box",
		});
		expect(handoffTargetForPane("c")).toEqual({
			workspaceId: "ctr",
			host: null,
		});
		expect(handoffTargetForWorkspace(null)).toBeNull();
	});
	it("sends a joined Workspace to its Host even when the routing map lost it", () => {
		setJoinedWorkspace("joined", null);
		expect(handoffTargetForPane("j")).toEqual({
			workspaceId: "joined",
			host: "box",
		});
	});
	it("treats every Workspace of a remote Window as remote, on its own backend", () => {
		useProfileStore.setState({ remote: { hostId: "h" } as never });
		expect(handoffTargetForPane("l")).toEqual({
			workspaceId: "local",
			host: null,
		});
	});
});

describe("handoffText", () => {
	it("types the path alone for a paste and with a space for a drop", () => {
		expect(handoffText("/h/a.png", "paste")).toBe("/h/a.png");
		expect(handoffText("/h/a.png", "drop")).toBe("/h/a.png ");
		expect(handoffText("/h/a\n.png", "paste")).toBe("/h/a.png");
	});
});

describe("handoffToTerminal", () => {
	it("types the saved path as a paste and adds the thumbnail", async () => {
		const paste = pane("c");
		handoff.mockResolvedValue({
			path: "/home/u/.abundio/pasted-images/x.png",
			preview: PREVIEW,
		});
		const sent = handoffToTerminal(
			"c",
			TARGET,
			{ source: "clipboard" },
			"paste",
		);
		expect(useImageHandoffStore.getState().byPane.c?.kind).toBe("sending");
		await sent;
		expect(handoff).toHaveBeenCalledWith("box", null, { source: "clipboard" });
		expect(paste).toHaveBeenCalledWith("/home/u/.abundio/pasted-images/x.png");
		expect(usePasteTrayStore.getState().trays["pty-c"]?.[0]).toMatchObject(
			PREVIEW,
		);
		expect(useImageHandoffStore.getState().byPane.c).toBeUndefined();
	});
	it("adds no thumbnail with the tray off, but still sends", async () => {
		useSettingsStore.setState({ pasteTray: false });
		const paste = pane("c");
		handoff.mockResolvedValue({ path: "/p.png", preview: PREVIEW });
		await handoffToTerminal(
			"c",
			TARGET,
			{ source: "path", path: "/l/a.jpg" },
			"drop",
		);
		expect(paste).toHaveBeenCalledWith("/p.png ");
		expect(usePasteTrayStore.getState().trays["pty-c"]).toBeUndefined();
	});
	it("on failure types nothing, adds nothing and shows the plain reason", async () => {
		vi.spyOn(console, "warn").mockImplementation(() => {});
		const paste = pane("c");
		handoff.mockRejectedValue(
			"Invalid operation: E_PASTED_IMAGE_CONTAINER_NOT_READY: stopped",
		);
		await handoffToTerminal("c", TARGET, { source: "clipboard" }, "paste");
		expect(paste).not.toHaveBeenCalled();
		expect(usePasteTrayStore.getState().trays["pty-c"]).toBeUndefined();
		expect(useImageHandoffStore.getState().byPane.c).toMatchObject({
			kind: "error",
			message: "The image was not sent: the container is not running.",
		});
	});
	it("clears the error after a while", async () => {
		vi.useFakeTimers();
		vi.spyOn(console, "warn").mockImplementation(() => {});
		pane("c");
		handoff.mockRejectedValue("E_PASTED_IMAGE_HOST: gone");
		await handoffToTerminal("c", TARGET, { source: "clipboard" }, "paste");
		expect(useImageHandoffStore.getState().byPane.c?.kind).toBe("error");
		vi.advanceTimersByTime(8000);
		expect(useImageHandoffStore.getState().byPane.c).toBeUndefined();
	});
	it("ignores a second gesture while one is in flight", async () => {
		const paste = pane("c");
		let finish: (v: unknown) => void = () => {};
		handoff.mockReturnValueOnce(
			new Promise((r) => {
				finish = r;
			}),
		);
		const first = handoffToTerminal(
			"c",
			TARGET,
			{ source: "clipboard" },
			"paste",
		);
		await handoffToTerminal("c", TARGET, { source: "clipboard" }, "paste");
		expect(handoff).toHaveBeenCalledTimes(1);
		finish({ path: "/one.png", preview: PREVIEW });
		await first;
		expect(paste).toHaveBeenCalledTimes(1);
	});
	it("the next gesture clears an error shown", async () => {
		vi.spyOn(console, "warn").mockImplementation(() => {});
		pane("c");
		handoff.mockRejectedValueOnce("E_PASTED_IMAGE_HOST: x");
		await handoffToTerminal("c", TARGET, { source: "clipboard" }, "paste");
		let finish: (v: unknown) => void = () => {};
		handoff.mockReturnValueOnce(
			new Promise((r) => {
				finish = r;
			}),
		);
		const next = handoffToTerminal(
			"c",
			TARGET,
			{ source: "clipboard" },
			"paste",
		);
		expect(useImageHandoffStore.getState().byPane.c?.kind).toBe("sending");
		finish({ path: "/x.png", preview: PREVIEW });
		await next;
	});
	it("discards the result when the pane left agent mode or restarted", async () => {
		const paste = pane("c");
		let finish: (v: unknown) => void = () => {};
		handoff.mockReturnValueOnce(
			new Promise((r) => {
				finish = r;
			}),
		);
		const sent = handoffToTerminal(
			"c",
			TARGET,
			{ source: "clipboard" },
			"paste",
		);
		setMode("pty-c", "shell");
		finish({ path: "/x.png", preview: PREVIEW });
		await sent;
		expect(paste).not.toHaveBeenCalled();
		expect(usePasteTrayStore.getState().trays["pty-c"]).toBeUndefined();
		expect(useImageHandoffStore.getState().byPane.c).toBeUndefined();

		setMode("pty-c", "agent");
		handoff.mockReturnValueOnce(
			new Promise((r) => {
				finish = r;
			}),
		);
		const again = handoffToTerminal(
			"c",
			TARGET,
			{ source: "clipboard" },
			"paste",
		);
		terms.set("c", { ptyId: "pty-new", term: { paste } });
		finish({ path: "/x.png", preview: PREVIEW });
		await again;
		expect(paste).not.toHaveBeenCalled();
	});
	it("does nothing in a plain shell pane", async () => {
		pane("c");
		setMode("pty-c", "shell");
		await handoffToTerminal("c", TARGET, { source: "clipboard" }, "paste");
		expect(handoff).not.toHaveBeenCalled();
	});
});

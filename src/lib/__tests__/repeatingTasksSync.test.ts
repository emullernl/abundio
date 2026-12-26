// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const { list, claim, act, popUp, sendPanePopup, changed } = vi.hoisted(() => ({
	list: vi.fn(),
	claim: vi.fn(),
	act: vi.fn(),
	popUp: vi.fn(),
	sendPanePopup: vi.fn(),
	changed: { cb: (_: string | undefined) => {} },
}));
vi.mock("../ipc", async (orig) => ({
	...(await orig<typeof import("../ipc")>()),
	repeatingApi: {
		list,
		claimNotices: claim,
		act,
		onChanged: (cb: (h: string | undefined) => void) => {
			changed.cb = cb;
			return Promise.resolve(() => {});
		},
	},
}));
vi.mock("../popUp", () => ({ popUp }));
vi.mock("../agentControl/userSignals", () => ({ sendPanePopup }));
vi.mock("../paneLocation", () => ({
	findPaneLocation: (id: string) => (id === "p1" ? {} : null),
}));

import { useJoinedStore } from "../../stores/joinedStore";
import { useProfileStore } from "../../stores/profileStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import {
	isQuietPane,
	useRepeatingTasksStore,
} from "../../stores/repeatingTasksStore";
import { attentionCount } from "../attentionCount";
import { notePaneInput } from "../paneInput";
import type { RepeatingTask, RunState } from "../repeatingTasks";
import {
	actOnRepeatingTask,
	startRepeatingTasks,
	syncRepeatingTasks,
} from "../repeatingTasksSync";

const taskIn = (state: RunState, paneId = "p1") =>
	({ id: "t", lastRun: { id: 7, state, paneId } }) as unknown as RepeatingTask;
const joined = {
	hostId: "h1",
	hostName: "Box",
	remoteProfileId: "rp",
	remoteProfileName: "P",
	lastSeenMs: null,
};
const store = () => useRepeatingTasksStore.getState();

beforeEach(() => {
	for (const f of [list, claim, act, popUp, sendPanePopup]) f.mockReset();
	list.mockResolvedValue([]);
	claim.mockResolvedValue([]);
	act.mockResolvedValue(undefined);
	useRepeatingTasksStore.setState({
		bySource: {},
		errors: {},
		overRuns: new Set(),
	});
	useProfileStore.setState({ activeProfileId: "p", remote: null });
	useJoinedStore.setState({ entries: [joined] });
});

describe("syncRepeatingTasks", () => {
	it("keeps each backend's tasks apart and shows its notices", async () => {
		list.mockResolvedValue([taskIn("failed")]);
		claim.mockResolvedValue([
			{ taskId: "t", workspaceId: "w", paneId: "p1", text: "It failed" },
			{ taskId: "u", workspaceId: "w", paneId: "gone", text: "It ended" },
		]);
		await syncRepeatingTasks("h1", "rp");
		expect(Object.keys(store().bySource)).toEqual(["h1"]);
		expect(sendPanePopup).toHaveBeenCalledWith("p1", "It failed");
		expect(popUp).toHaveBeenCalledWith("It ended", { type: "repeating" });
	});

	it("keeps what it had when a read fails, and an older read never wins", async () => {
		await syncRepeatingTasks(null, "p");
		list.mockRejectedValueOnce("Invalid operation: no database");
		await syncRepeatingTasks(null, "p");
		expect(store().errors[""]).toBe("No database");
		expect(store().bySource[""]).toEqual([]);

		let late: (t: RepeatingTask[]) => void = () => {};
		list.mockReturnValueOnce(new Promise((r) => (late = r)));
		const first = syncRepeatingTasks(null, "p");
		list.mockResolvedValueOnce([taskIn("good")]);
		await syncRepeatingTasks(null, "p");
		late([]);
		await first;
		expect(store().bySource[""]).toHaveLength(1);
		expect(store().errors).toEqual({});
	});

	it("reads the backend whose tasks changed, and only that one", async () => {
		const stop = startRepeatingTasks();
		changed.cb(undefined);
		expect(list).toHaveBeenLastCalledWith(null, "p");
		changed.cb("h1");
		expect(list).toHaveBeenLastCalledWith("h1", "rp");
		changed.cb("elsewhere");
		expect(list).toHaveBeenCalledTimes(2);
		// A remote Window's own backend is a Host too.
		useProfileStore.setState({
			remote: { hostId: "h9" } as never,
			activeProfileId: "p9",
		});
		changed.cb("h9");
		expect(list).toHaveBeenLastCalledWith(null, "p9");
		// A Host the Profile leaves takes its tasks along.
		store().take("h1", [taskIn("good")]);
		useJoinedStore.setState({ entries: [] });
		expect(store().bySource.h1).toBeUndefined();
		stop();
	});

	it("reads again after a refused action, and passes the refusal on", async () => {
		act.mockRejectedValue("Invalid operation: busy");
		await expect(actOnRepeatingTask("h1", "w", "t", "runNow")).rejects.toBe(
			"Invalid operation: busy",
		);
		expect(list).toHaveBeenCalledWith("h1", "rp");
	});
});

describe("quiet Runs", () => {
	it("covers a Run and its good end until the user types there", () => {
		const stop = startRepeatingTasks();
		store().take("", [taskIn("running")]);
		expect(isQuietPane("p1")).toBe(true);
		notePaneInput("p1");
		expect(isQuietPane("p1")).toBe(true);
		store().take("", [taskIn("good")]);
		expect(isQuietPane("p1")).toBe(true);
		notePaneInput("p1");
		expect(isQuietPane("p1")).toBe(false);
		store().take("", [taskIn("failed", "p2")]);
		expect(isQuietPane("p2")).toBe(false);
		stop();
	});

	it("covers one with nothing to do as it does a good one", () => {
		const stop = startRepeatingTasks();
		store().take("", [taskIn("running")]);
		store().take("", [taskIn("nothingToDo")]);
		expect(isQuietPane("p1")).toBe(true);
		notePaneInput("p1");
		expect(isQuietPane("p1")).toBe(false);
		stop();
		useRepeatingTasksStore.setState({ bySource: {}, overRuns: new Set() });
		store().take("", [taskIn("nothingToDo")]);
		expect(isQuietPane("p1")).toBe(false);
	});

	it("ends with the pane's next Turn, whoever started it", () => {
		const activity = usePtyActivityStore.getState();
		usePtyActivityStore.setState({ panePtyMap: { p1: "pty" } });
		activity.initPty("pty", "agent");
		activity.applyHookEvent("pty", "active", true);
		store().take("", [taskIn("running")]);
		store().take("", [taskIn("good")]);
		activity.applyHookEvent("pty", "ready", false);
		expect(isQuietPane("p1")).toBe(true);
		activity.applyHookEvent("pty", "active", true);
		expect(isQuietPane("p1")).toBe(false);
	});

	it("does not cover a Run that ended before this Window read it", () => {
		store().take("", [taskIn("good")]);
		expect(isQuietPane("p1")).toBe(false);
	});

	it("leaves only the finished Turn out of the Attention count", () => {
		const entry = (state: string) => ({ state }) as never;
		const quiet = new Set(["a", "b", "c"]);
		expect(
			attentionCount(
				{
					a: entry("ready"),
					b: entry("waiting"),
					c: entry("error"),
					d: entry("ready"),
				},
				[],
				quiet,
			),
		).toBe(3);
	});
});

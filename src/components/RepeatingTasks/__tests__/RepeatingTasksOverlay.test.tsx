import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { doAct, runs } = vi.hoisted(() => ({
	doAct: vi.fn(),
	runs: vi.fn(),
}));
vi.mock("../../../lib/repeatingTasksSync", () => ({
	actOnRepeatingTask: doAct,
}));
vi.mock("../../../lib/ipc", async (orig) => ({
	...(await orig<typeof import("../../../lib/ipc")>()),
	repeatingApi: { runs },
}));

import type { RepeatingRun, RepeatingTask } from "../../../lib/repeatingTasks";
import { useJoinedStore } from "../../../stores/joinedStore";
import { useRepeatingTasksStore } from "../../../stores/repeatingTasksStore";
import { useWindowUiStore } from "../../../stores/windowUiStore";
import { RepeatingTasksOverlay } from "../RepeatingTasksOverlay";

const task = (change: Partial<RepeatingTask> = {}): RepeatingTask => ({
	id: "t1",
	workspaceId: "w1",
	name: "Check the tests",
	input: "Check the tests",
	prompt: "Check the tests",
	agentId: "claude",
	targetPaneId: null,
	schedule: { kind: "interval", minutes: 60 },
	maxRuns: null,
	endsAt: null,
	timeLimitMinutes: null,
	state: "active",
	stateReason: null,
	nextAt: Date.now() + 600_000,
	runsStarted: 0,
	createdAt: 0,
	createdBy: null,
	changedBy: null,
	waiting: false,
	held: false,
	lastRun: null,
	...change,
});

describe("RepeatingTasksOverlay", () => {
	let box: HTMLDivElement;
	let root: ReturnType<typeof createRoot>;
	const draw = () =>
		act(async () => root.render(<RepeatingTasksOverlay topOffset={0} />));
	const button = (label: string, inside: ParentNode = document) =>
		[...inside.querySelectorAll("button")].find(
			(b) => (b.getAttribute("aria-label") ?? b.textContent?.trim()) === label,
		);
	const click = (el: Element | undefined) =>
		act(async () => {
			el?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
		});

	beforeEach(() => {
		box = document.body.appendChild(document.createElement("div"));
		root = createRoot(box);
		doAct.mockReset().mockResolvedValue(undefined);
		runs.mockReset().mockResolvedValue([]);
		useRepeatingTasksStore.setState({
			bySource: {},
			errors: {},
			overRuns: new Set(),
		});
		useJoinedStore.setState({ entries: [], links: {} });
		useWindowUiStore.setState({
			repeatingTasksOpen: true,
			newTaskRequest: null,
		});
	});
	afterEach(() => {
		act(() => root.unmount());
		box.remove();
	});

	it("says there are none, and shows nothing while closed", async () => {
		await draw();
		expect(box.textContent).toContain("No repeating tasks yet.");
		await act(async () =>
			useWindowUiStore.getState().setRepeatingTasksOpen(false),
		);
		expect(box.textContent).toBe("");
	});

	it("offers what each state allows and shows a refusal", async () => {
		useRepeatingTasksStore.getState().take("", [task()]);
		await draw();
		expect(button("Stop run")).toBeUndefined();
		doAct.mockRejectedValueOnce("Invalid operation: its agent is busy");
		await click(button("Run now"));
		expect(doAct).toHaveBeenCalledWith(null, "w1", "t1", "runNow");
		expect(box.textContent).toContain("Its agent is busy");
		await act(async () =>
			useRepeatingTasksStore
				.getState()
				.take("", [
					task({ state: "ended", stateReason: "Its one run is done" }),
				]),
		);
		expect(button("Run now")).toBeUndefined();
		expect(button("Resume")).toBeDefined();
		expect(box.textContent).toContain("Its one run is done");
	});

	it("names the Agents that made or changed a task, and nobody else", async () => {
		useRepeatingTasksStore
			.getState()
			.take("", [
				task(),
				task({ id: "t2", createdBy: "Claude 2", changedBy: "<b>Codex</b>" }),
			]);
		await draw();
		const [mine, theirs] = box.querySelectorAll("article");
		expect(mine.textContent).not.toMatch(/made by|changed by/i);
		expect(theirs.textContent).toContain(
			"Made by Claude 2 · changed by <b>Codex</b>",
		);
	});

	it("asks before it deletes", async () => {
		useRepeatingTasksStore.getState().take("", [task()]);
		await draw();
		await click(button("Delete"));
		expect(doAct).not.toHaveBeenCalled();
		await click(
			[...document.querySelectorAll("button")].filter(
				(b) => b.textContent?.trim() === "Delete",
			)[0],
		);
		expect(doAct).toHaveBeenCalledWith(null, "w1", "t1", "delete");
	});

	it("shows a joined Host's tasks apart, and only shows them while it is away", async () => {
		useJoinedStore.setState({
			entries: [
				{
					hostId: "h1",
					hostName: "Box",
					remoteProfileId: "rp",
					remoteProfileName: "Work",
					lastSeenMs: null,
				},
			],
			links: { h1: { state: "offline", reason: "gone" } } as never,
		});
		useRepeatingTasksStore.getState().take("h1", [task()]);
		await draw();
		expect(box.textContent).toContain("Box · Work · not connected");
		expect(button("Run now")?.hasAttribute("disabled")).toBe(true);
		await act(async () =>
			useJoinedStore.setState({ links: { h1: { state: "online" } } as never }),
		);
		await click(button("Pause"));
		expect(doAct).toHaveBeenCalledWith("h1", "w1", "t1", "pause");
	});

	it("opens a past run's final text", async () => {
		runs.mockResolvedValue([
			{
				id: 1,
				taskId: "t1",
				state: "good",
				startedAt: 0,
				endedAt: 1000,
				reason: null,
				finalText: "All\ngreen",
				paneId: null,
				times: 1,
				firstStartedAt: 0,
			},
		]);
		useRepeatingTasksStore.getState().take("", [task()]);
		await draw();
		await click(button("Runs"));
		await click(box.querySelector("[data-run-state] button") ?? undefined);
		expect(box.querySelector("pre")?.textContent).toBe("All\ngreen");
	});

	it("shows a line of runs with nothing to do, and why", async () => {
		const run: RepeatingRun = {
			id: 1,
			taskId: "t1",
			state: "nothingToDo",
			startedAt: Date.now() - 60_000,
			endedAt: Date.now(),
			reason: "No open items",
			finalText: "No open items\nI looked twice",
			paneId: null,
			times: 7,
			firstStartedAt: Date.now() - 3_600_000,
		};
		runs.mockResolvedValue([run]);
		useRepeatingTasksStore
			.getState()
			.take("", [task({ lastRun: { ...run, finalText: null } })]);
		await draw();
		expect(box.textContent).toContain("Next run in 10 min");
		expect(box.textContent).toContain("nothing to do — No open items");
		await click(button("Runs"));
		const line = box.querySelector('[data-run-state="nothingToDo"] button');
		expect(line?.textContent).toMatch(/^Nothing to do.*7 times since /);
		await click(line ?? undefined);
		expect(box.querySelector("pre")?.textContent).toContain("I looked twice");
	});

	it("edits in the New task dialog", async () => {
		const t = task();
		useRepeatingTasksStore.getState().take("", [t]);
		await draw();
		await click(button("Edit"));
		expect(useWindowUiStore.getState().newTaskRequest).toMatchObject({
			workspaceId: "w1",
			repeating: t,
		});
	});

	it("shares the screen with Statistics one at a time", () => {
		const ui = () => useWindowUiStore.getState();
		ui().toggleStatisticsOverlay();
		expect([ui().statisticsOverlayOpen, ui().repeatingTasksOpen]).toEqual([
			true,
			false,
		]);
		ui().toggleRepeatingTasks();
		expect([ui().statisticsOverlayOpen, ui().repeatingTasksOpen]).toEqual([
			false,
			true,
		]);
		// Asking for the console uncovers it.
		ui().toggleFleetConsole();
		expect(ui().repeatingTasksOpen).toBe(false);
	});
});

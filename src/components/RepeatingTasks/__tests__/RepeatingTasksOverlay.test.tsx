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
import { useSettingsStore } from "../../../stores/settingsStore";
import { useWindowUiStore } from "../../../stores/windowUiStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import { NothingListed } from "../NothingListed";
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
			repeatingTasksWorkspaceIds: [],
		});
		useSettingsStore.setState({
			repeatingTasksSort: { by: "name", reversed: false },
		});
		useWorkspaceStore.setState({ workspaces: [] });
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

	const names = () =>
		[...box.querySelectorAll("article")].map((a) =>
			a.getAttribute("aria-label"),
		);
	const option = (label: string) =>
		[...document.querySelectorAll('[role="option"]')].find((o) =>
			o.textContent?.startsWith(label),
		);
	const picked = () => useWindowUiStore.getState().repeatingTasksWorkspaceIds;
	/** Two own Workspaces, and one on the joined Host "Box". */
	const takeSeveral = () => {
		useWorkspaceStore.setState({
			workspaces: ["One", "Two", "Three"].map((name, i) => ({
				id: `w${i + 1}`,
				name,
				rootFolder: `/dev/${name}`,
				tabs: [],
			})) as never,
		});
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
			links: { h1: { state: "online" } } as never,
		});
		const { take } = useRepeatingTasksStore.getState();
		take("", [
			task({ id: "b", name: "Beta", nextAt: Date.now() + 60_000 }),
			task({ id: "a", name: "Alpha", workspaceId: "w2" }),
		]);
		take("h1", [task({ id: "c", name: "Gamma", workspaceId: "w3" })]);
	};

	it("filters by Workspace over every section, and clears in one click", async () => {
		takeSeveral();
		await draw();
		expect(names()).toEqual(["Alpha", "Beta", "Gamma"]);
		expect(button("Clear filter")).toBeUndefined();
		await click(button("All workspaces"));
		await click(option("Three"));
		expect(names()).toEqual(["Gamma"]);
		expect(box.querySelectorAll("section")).toHaveLength(1);
		await click(option("One"));
		expect(names()).toEqual(["Beta", "Gamma"]);
		await click(button("Clear filter"));
		expect(names()).toEqual(["Alpha", "Beta", "Gamma"]);
	});

	it("keeps an unreadable section's error under a filter", async () => {
		takeSeveral();
		useRepeatingTasksStore.getState().fail("h1", "Timed out");
		useWindowUiStore.setState({ repeatingTasksWorkspaceIds: ["w1"] });
		await draw();
		expect(names()).toEqual(["Beta"]);
		expect(box.textContent).toContain("Timed out");
	});

	it("drops a picked Workspace for good once its last task is gone", async () => {
		takeSeveral();
		await draw();
		await act(async () =>
			useWindowUiStore.getState().setRepeatingTasksWorkspaceIds(["w3"]),
		);
		const { take } = useRepeatingTasksStore.getState();
		await act(async () => take("h1", []));
		expect(names()).toEqual(["Alpha", "Beta"]);
		expect(picked()).toEqual([]);
	});

	it("forgets the filter however it closes", async () => {
		takeSeveral();
		const ui = useWindowUiStore.getState();
		for (const leave of [
			() => ui.setRepeatingTasksOpen(false),
			() => ui.setStatisticsOverlayOpen(true),
			() => ui.showWorkspaceView(),
		]) {
			await act(async () => ui.setRepeatingTasksOpen(true));
			await draw();
			await act(async () => ui.setRepeatingTasksWorkspaceIds(["w1"]));
			expect(names()).toEqual(["Beta"]);
			await act(async () => leave());
			expect(picked()).toEqual([]);
		}
	});

	it("offers no filter or sort without tasks, and tells none from no match", async () => {
		await draw();
		expect(box.querySelector('[aria-label="Filter and sort"]')).toBeNull();
		const clear = vi.fn();
		await act(async () =>
			root.render(<NothingListed filtered onClear={clear} />),
		);
		expect(box.textContent).not.toContain("No repeating tasks yet.");
		await click(button("Clear filter"));
		expect(clear).toHaveBeenCalled();
	});

	it("sorts, reverses, and starts another sort in its usual order", async () => {
		takeSeveral();
		await draw();
		await click(button("Sorted A to Z. Reverse the order"));
		// Within each section: the Host's stays below.
		expect(names()).toEqual(["Beta", "Alpha", "Gamma"]);
		await click(button("Sort by: Name"));
		await click(option("Next run"));
		expect(useSettingsStore.getState().repeatingTasksSort).toEqual({
			by: "nextRun",
			reversed: false,
		});
		expect(names()).toEqual(["Beta", "Alpha", "Gamma"]);
		expect(button("Sorted soonest first. Reverse the order")).toBeDefined();
	});

	it("keeps a card's opened Runs when it moves", async () => {
		takeSeveral();
		await draw();
		const card = box.querySelector('[aria-label="Beta"]');
		await click(button("Runs", card as Element));
		await act(async () =>
			useRepeatingTasksStore
				.getState()
				.take("", [
					task({ id: "b", name: "Aardvark" }),
					task({ id: "a", name: "Alpha", workspaceId: "w2" }),
				]),
		);
		expect(names()).toEqual(["Aardvark", "Alpha", "Gamma"]);
		expect(box.querySelector('[aria-label="Aardvark"]')).toBe(card);
		expect(card?.textContent).toContain("No runs yet.");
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

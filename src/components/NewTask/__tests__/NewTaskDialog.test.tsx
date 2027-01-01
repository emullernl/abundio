import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { save, restart, issueList } = vi.hoisted(() => ({
	save: vi.fn(),
	restart: vi.fn(),
	issueList: vi.fn(),
}));
vi.mock("../../../lib/repeatingTasksSync", () => ({ saveRepeatingTask: save }));
vi.mock("../../../lib/paneRestart", () => ({ restartPaneWithTask: restart }));
vi.mock("../../../lib/ipc", async (orig) => ({
	...(await orig<typeof import("../../../lib/ipc")>()),
	shells: { default: async () => "/bin/zsh" },
	issues: { list: issueList },
}));

import { BUILTIN_AGENTS } from "../../../lib/agents";
import { openNewTask } from "../../../lib/openNewTask";
import { localTimeZone, type RepeatingTask } from "../../../lib/repeatingTasks";
import type { WorkspaceWithTabs } from "../../../lib/types";
import {
	type PtyActivityEntry,
	usePtyActivityStore,
} from "../../../stores/ptyActivityStore";
import { useSettingsStore } from "../../../stores/settingsStore";
import { useWindowUiStore } from "../../../stores/windowUiStore";
import { useWorkspaceGitStore } from "../../../stores/workspaceGitStore";
import { useWorkspaceStore } from "../../../stores/workspaceStore";
import { NewTaskDialog } from "../NewTaskDialog";

/** A Workspace with one Tab for each of `panes`: pane id → Handle. */
const ws = (
	id: string,
	panes: Record<string, string> = {},
	more: Partial<WorkspaceWithTabs> = {},
): WorkspaceWithTabs =>
	({
		id,
		name: `Repo ${id}`,
		rootFolder: `/${id}`,
		profileId: "p",
		tabs: Object.entries(panes).map(([pane, handle], i) => ({
			id: `tab-${pane}`,
			workspaceId: id,
			name: `Tab ${pane}`,
			layoutJson: JSON.stringify({
				type: "terminal",
				id: pane,
				ptyId: `pty-${pane}`,
				agentHandle: handle,
			}),
			position: i,
			createdAt: 0,
			updatedAt: 0,
		})),
		...more,
	}) as WorkspaceWithTabs;

const entry = (state: PtyActivityEntry["state"]): PtyActivityEntry => ({
	state,
	lastOutputAt: null,
	hasEverReceivedOutput: true,
	detectionMode: "agent",
	hookDriven: true,
	shellCommandRunning: false,
});

/** Runs an Agent in each pane: pane id → its kind (null: not recognised). */
function runAgents(agents: Record<string, string | null>) {
	const ids = Object.keys(agents);
	usePtyActivityStore.setState({
		panePtyMap: Object.fromEntries(ids.map((p) => [p, `pty-${p}`])),
		agentPtyIds: new Set(ids.map((p) => `pty-${p}`)),
		detectedAgentIds: Object.fromEntries(
			ids.flatMap((p) => (agents[p] ? [[`pty-${p}`, agents[p]]] : [])),
		),
		activities: Object.fromEntries(ids.map((p) => [`pty-${p}`, entry("idle")])),
	});
}

const saved = (change: Partial<RepeatingTask> = {}): RepeatingTask => ({
	id: "t1",
	workspaceId: "b",
	name: "Check",
	input: "Check",
	prompt: "Check",
	agentId: "claude",
	targetPaneId: null,
	schedule: { kind: "interval", minutes: 60 },
	maxRuns: null,
	endsAt: null,
	timeLimitMinutes: null,
	state: "active",
	stateReason: null,
	nextAt: null,
	runsStarted: 0,
	createdAt: 0,
	createdBy: null,
	changedBy: null,
	waiting: false,
	held: false,
	lastRun: null,
	...change,
});

describe("NewTaskDialog", () => {
	let box: HTMLDivElement;
	let root: ReturnType<typeof createRoot>;

	const draw = () =>
		act(async () => {
			const request = useWindowUiStore.getState().newTaskRequest;
			if (request) root.render(<NewTaskDialog request={request} />);
		});
	const open = (opts?: Parameters<typeof openNewTask>[0]) => {
		openNewTask(opts);
		return draw();
	};
	const edit = (task: RepeatingTask) => {
		useWindowUiStore.getState().requestNewTask({
			workspaceId: task.workspaceId,
			fromFleet: false,
			repeating: task,
		});
		return draw();
	};
	const text = () => document.body.textContent ?? "";
	const picker = () =>
		document.querySelector<HTMLElement>('[role="combobox"]') as HTMLElement;
	const click = (el: Element | null | undefined) =>
		act(async () => {
			if (!el) throw new Error("nothing to click");
			(el as HTMLElement).click();
		});
	const button = (label: string) =>
		[...document.querySelectorAll("button")].find((b) =>
			b.textContent?.trim().startsWith(label),
		);
	const pickWorkspace = async (name: string) => {
		await click(picker());
		await click(
			[...document.querySelectorAll('[role="option"]')].find((o) =>
				o.textContent?.startsWith(name),
			),
		);
	};
	const type = (el: Element | null, value: string) =>
		act(async () => {
			const proto =
				el instanceof HTMLTextAreaElement
					? HTMLTextAreaElement.prototype
					: HTMLInputElement.prototype;
			Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, value);
			el?.dispatchEvent(new Event("input", { bubbles: true }));
		});
	const taskText = () =>
		document.querySelector("textarea") as HTMLTextAreaElement;
	const rows = () => [
		...document.querySelectorAll<HTMLButtonElement>(
			'[aria-label="Existing agent"] [role="radio"]',
		),
	];
	const checked = () =>
		rows()
			.filter((r) => r.getAttribute("aria-checked") === "true")
			.map((r) => r.textContent);
	const endDate = () =>
		document.querySelector<HTMLInputElement>('[aria-label="End date"]');
	/** The buttons that choose the kind of Agent. */
	const kinds = () =>
		[...document.querySelectorAll("button[aria-pressed]")].filter((b) =>
			BUILTIN_AGENTS.some((a) => a.name === b.textContent),
		);
	const submit = () => button("Save") as HTMLButtonElement;
	const repeatInExisting = async () => {
		await type(taskText(), "Fix it");
		await click(button("On an interval"));
		await click(button("Existing agent"));
	};

	beforeEach(() => {
		// jsdom has no layout, so no scrollIntoView.
		Element.prototype.scrollIntoView = vi.fn();
		save.mockReset().mockResolvedValue(undefined);
		restart.mockReset().mockResolvedValue(undefined);
		issueList.mockReset().mockResolvedValue([]);
		useSettingsStore.setState({
			agents: BUILTIN_AGENTS.map((a) => ({ ...a, enabled: a.id !== "codex" })),
			shellPath: "/bin/zsh",
			taskDestination: "newTab",
		});
		useWorkspaceGitStore.setState({
			worktreeFacts: {},
			repoSlugsById: {},
			byWorkspaceId: {},
		});
		useWorkspaceStore.setState({
			workspaces: [
				ws("a", { a1: "Claude 1" }),
				ws("b", { b1: "Claude 2", b2: "Copilot 1", b3: "Kimi 1" }),
				ws("gone"),
			],
			activeWorkspaceId: "a",
			focusedPaneId: null,
			missingFolderIds: new Set(["gone"]),
		});
		useWindowUiStore.setState({
			newTaskRequest: null,
			fleetConsoleOpen: false,
			focusedTileId: null,
			repeatingTasksOpen: false,
			repeatingTasksWorkspaceIds: [],
		});
		usePtyActivityStore.setState({ openedWorkspaceIds: new Set(["a", "b"]) });
		runAgents({ a1: "claude", b1: "claude", b2: "copilot", b3: "kimi" });
		box = document.body.appendChild(document.createElement("div"));
		root = createRoot(box);
	});
	afterEach(() => {
		act(() => root.unmount());
		box.remove();
	});

	const remount = () => {
		act(() => root.unmount());
		root = createRoot(box);
	};
	const nameField = () =>
		[...document.querySelectorAll("label")]
			.find((l) => l.textContent === "Name (optional)")
			?.querySelector("input") ?? null;
	const savedName = () => save.mock.calls[0][2].name;
	const LONG = "Run the end-to-end tests and fix what fails";
	const LONG_NAME = "Run the end-to-end tests and…";

	it("asks a name only for a task that repeats, and makes one if left empty", async () => {
		await open();
		await type(taskText(), LONG);
		expect(nameField()).toBeNull();
		await click(button("On an interval"));
		expect(nameField()?.placeholder).toBe(LONG_NAME);
		await click(submit());
		expect(savedName()).toBe(LONG_NAME);
	});

	it("saves a typed name, and refuses one that is too long", async () => {
		await open();
		await type(taskText(), LONG);
		await click(button("On an interval"));
		await type(nameField(), "x".repeat(201));
		expect(text()).toContain("The name is too long");
		expect(submit().disabled).toBe(true);
		await type(nameField(), " Nightly tests ");
		await click(submit());
		expect(savedName()).toBe("Nightly tests");
	});

	it("keeps a typed name when the text changes, until it is emptied", async () => {
		await edit(saved({ name: "Nightly" }));
		expect(nameField()?.value).toBe("Nightly");
		await type(taskText(), "Other text");
		await click(submit());
		expect(savedName()).toBe("Nightly");
		save.mockClear();
		remount();
		await edit(saved({ name: "Nightly", input: LONG }));
		await type(nameField(), "");
		await click(submit());
		expect(savedName()).toBe(LONG_NAME);
	});

	it("lets an automatic name follow the text", async () => {
		await edit(saved());
		expect(nameField()?.value).toBe("");
		await type(taskText(), "Other text");
		await click(submit());
		expect(savedName()).toBe("Other text");
	});

	it("sets, shows and checks working hours, but not for set times", async () => {
		const toggle = () =>
			[...document.querySelectorAll("label")]
				.find((l) => l.textContent?.startsWith("Working hours"))
				?.querySelector("input") ?? null;
		const to = () =>
			document.querySelector<HTMLInputElement>(
				'[aria-label="Working hours to"]',
			);
		const hours = {
			days: [1, 2, 3, 4, 5],
			from: "09:00",
			to: "18:00",
			timeZone: localTimeZone(),
		};
		await open();
		await type(taskText(), "Fix it");
		await click(button("At set times"));
		expect(toggle()).toBeNull();
		await click(button("Back-to-back"));
		expect(toggle()?.checked).toBe(false);
		expect(to()).toBeNull();
		await click(toggle());
		await click(submit());
		const schedule = { kind: "backToBack", pauseMinutes: 0, hours } as const;
		expect(save.mock.calls[0][2].schedule).toEqual(schedule);

		save.mockClear();
		remount();
		await edit(saved({ schedule }));
		expect(toggle()?.checked).toBe(true);
		await type(to(), "09:00");
		expect(text()).toContain("must end at another time");
		expect(submit().disabled).toBe(true);
		await click(toggle());
		await click(submit());
		expect(save.mock.calls[0][2].schedule).not.toHaveProperty("hours");
	});

	it("clears the overview's filter only when it hides a new task", async () => {
		const ui = useWindowUiStore.getState;
		const saveNew = async () => {
			await open();
			await type(taskText(), "Fix it");
			await click(button("On an interval"));
			await click(submit());
		};
		ui().setRepeatingTasksWorkspaceIds(["a", "b"]);
		await saveNew();
		expect(ui().repeatingTasksWorkspaceIds).toEqual(["a", "b"]);
		remount();
		ui().setRepeatingTasksWorkspaceIds(["b"]);
		await saveNew();
		expect(ui().repeatingTasksWorkspaceIds).toEqual([]);
		remount();
		ui().setRepeatingTasksWorkspaceIds(["a"]);
		await edit(saved());
		await click(submit());
		expect(ui().repeatingTasksWorkspaceIds).toEqual(["a"]);
	});

	it("starts on the Active workspace and lists every one", async () => {
		await open();
		expect(picker().textContent).toBe("Repo a");
		await click(picker());
		const options = [...document.querySelectorAll('[role="option"]')];
		expect(options.map((o) => o.textContent)).toEqual([
			"Repo a",
			"Repo b",
			"Repo goneFolder not found",
		]);
		expect(options[2].getAttribute("aria-disabled")).toBe("true");
	});

	it("starts on a Workspace asked for, and says when its folder is missing", async () => {
		await open({ workspaceId: "gone" });
		expect(picker().textContent).toBe("Repo gone");
		expect(text()).toContain("Folder not found: /gone");
		await type(taskText(), "Fix it");
		expect((button("Start task") as HTMLButtonElement).disabled).toBe(true);
		await pickWorkspace("Repo b");
		expect((button("Start task") as HTMLButtonElement).disabled).toBe(false);
	});

	it("starts on a listed Workspace from the Orchestrator view", async () => {
		useWorkspaceStore.setState((s) => ({
			workspaces: [ws("orch", {}, { kind: "orchestrator" }), ...s.workspaces],
			activeWorkspaceId: "orch",
		}));
		await open();
		expect(picker().textContent).toBe("Repo a");
	});

	it("falls back to the first Workspace as listed, worktrees grouped", async () => {
		const facts = (group: string, isMainWorktree: boolean) => ({
			worktreeGroupKey: group,
			isMainWorktree,
		});
		// Stored first, but listed under its repository.
		useWorkspaceStore.setState({
			workspaces: [ws("linked"), ws("main")],
			activeWorkspaceId: null,
		});
		useWorkspaceGitStore.setState({
			worktreeFacts: { linked: facts("g", false), main: facts("g", true) },
		});
		await open();
		expect(picker().textContent).toBe("Repo main");
	});

	it("moves through the Agents that can be used with the arrow keys", async () => {
		await open({ workspaceId: "b" });
		await repeatInExisting();
		expect(rows().map((r) => r.tabIndex)).toEqual([0, -1, -1]);
		const press = (key: string) =>
			act(async () => {
				document.activeElement?.dispatchEvent(
					new KeyboardEvent("keydown", { key, bubbles: true }),
				);
			});
		rows()[0].focus();
		await press("ArrowDown");
		expect(checked()).toEqual(["Copilot 1Tab b2Idle"]);
		expect(document.activeElement).toBe(rows()[1]);
		// Past the one that cannot be used, back to the first.
		await press("ArrowDown");
		expect(checked()).toEqual(["Claude 2Tab b1Idle"]);
		expect(rows().map((r) => r.tabIndex)).toEqual([0, -1, -1]);
	});

	it("shows the list from the Fleet Console, on the Focused tile's Workspace", async () => {
		useWindowUiStore.setState({ fleetConsoleOpen: true, focusedTileId: "b2" });
		await open();
		expect(useWindowUiStore.getState().newTaskRequest?.fromFleet).toBe(true);
		expect(picker().textContent).toBe("Repo b");
	});

	it("keeps the text and repeat settings, not the Agent, on another Workspace", async () => {
		await open({ workspaceId: "b" });
		await repeatInExisting();
		await type(document.querySelector('[aria-label="Every"]'), "7");
		await click(rows()[1]);
		expect(checked()).toHaveLength(1);
		await pickWorkspace("Repo a");
		expect(taskText().value).toBe("Fix it");
		expect(
			document.querySelector<HTMLInputElement>('[aria-label="Every"]')?.value,
		).toBe("7");
		await pickWorkspace("Repo b");
		expect(checked()).toEqual([]);
	});

	it("wants a pick among several Agents, and saves that pane with its kind", async () => {
		await open({ workspaceId: "b" });
		await repeatInExisting();
		expect(kinds()).toEqual([]);
		expect(rows().map((r) => r.textContent)).toEqual([
			"Claude 2Tab b1Idle",
			"Copilot 1Tab b2Idle",
			"Kimi 1Tab b3Cannot take a task",
		]);
		expect(rows().map((r) => r.disabled)).toEqual([false, false, true]);
		expect(checked()).toEqual([]);
		expect(submit().disabled).toBe(true);
		expect(text()).toContain("Pick the agent that runs this task.");

		await click(rows()[1]);
		expect(submit().disabled).toBe(false);
		await click(submit());
		expect(save).toHaveBeenCalledWith(
			null,
			"b",
			expect.objectContaining({
				agentId: "copilot",
				targetPaneId: "b2",
				endsAt: null,
			}),
			undefined,
		);
	});

	it("preselects the only Agent that can be used", async () => {
		runAgents({ b1: "claude", b2: null, b3: "kimi" });
		await open({ workspaceId: "b" });
		await repeatInExisting();
		expect(checked()).toEqual(["Claude 2Tab b1Idle"]);
		expect(submit().disabled).toBe(false);
	});

	it("still shows Agents when none can be used, but not when none runs", async () => {
		runAgents({ b3: "kimi" });
		await open({ workspaceId: "b" });
		await repeatInExisting();
		expect(rows()).toHaveLength(1);
		expect(text()).toContain("No agent here can run this task.");
		expect(submit().disabled).toBe(true);
		await pickWorkspace("Repo a");
		expect(rows()).toHaveLength(0);
		expect((button("Existing agent") as HTMLButtonElement).disabled).toBe(true);
		expect(text()).toContain("No agent runs here");
		expect(kinds().length).toBeGreaterThan(0);
	});

	it("in a new Tab asks only the kind, and opens a closed Workspace", async () => {
		const markWorkspaceOpened = vi.fn();
		usePtyActivityStore.setState({
			openedWorkspaceIds: new Set(["a"]),
			markWorkspaceOpened,
		});
		await open();
		await pickWorkspace("Repo b");
		await type(taskText(), "Fix it");
		await click(button("Back-to-back"));
		expect(rows()).toHaveLength(0);
		await click(kinds().find((k) => k.textContent?.includes("Copilot")));
		await click(submit());
		expect(save.mock.calls[0][1]).toBe("b");
		expect(save.mock.calls[0][2]).toMatchObject({
			agentId: "copilot",
			targetPaneId: null,
		});
		expect(markWorkspaceOpened).toHaveBeenCalledWith("b");
	});

	it("ends never by default, and on a date only when chosen", async () => {
		await open();
		await type(taskText(), "Fix it");
		await click(button("Back-to-back"));
		expect(endDate()).toBeNull();
		await click(button("On a date"));
		const day = new Date();
		day.setDate(day.getDate() + 7);
		day.setHours(23, 59, 0, 0);
		await click(submit());
		expect(save.mock.calls[0][2].endsAt).toBe(day.getTime());
	});

	it("shows an edited task as saved, with its Workspace fixed", async () => {
		await edit(saved({ targetPaneId: "b2", agentId: "copilot", endsAt: 4e12 }));
		expect(picker()?.textContent).not.toBe("Repo b");
		expect(text()).toContain("in Repo b");
		expect(checked()).toEqual(["Copilot 1Tab b2Idle"]);
		expect(endDate()).not.toBeNull();
		await click(button("Never"));
		expect(endDate()).toBeNull();
		await click(submit());
		expect(save).toHaveBeenCalledWith(
			null,
			"b",
			expect.objectContaining({
				agentId: "copilot",
				targetPaneId: "b2",
				endsAt: null,
			}),
			"t1",
		);
	});

	it("keeps an edited task's pane while no Agent runs there", async () => {
		runAgents({ b1: "claude" });
		await edit(saved({ targetPaneId: "b2", agentId: "copilot" }));
		expect(checked()).toEqual(["Copilot 1Tab b2Not running now"]);
		await click(submit());
		expect(save.mock.calls[0][2]).toMatchObject({
			agentId: "copilot",
			targetPaneId: "b2",
		});
	});

	it("does not move an edited task to another Agent by itself", async () => {
		runAgents({ b1: "claude" });
		await edit(saved({ targetPaneId: "closed" }));
		expect(checked()).toEqual([]);
		expect(submit().disabled).toBe(true);
	});

	it("restarts an Agent once as another kind", async () => {
		await open();
		await type(taskText(), "Fix it");
		await click(button("Restart agent"));
		expect(rows()).toHaveLength(0);
		await click(kinds().find((k) => k.textContent?.includes("Copilot")));
		await click(button("Restart with task"));
		expect(restart).toHaveBeenCalledWith(
			"a1",
			expect.objectContaining({ agentId: "copilot" }),
		);
	});

	it("keeps the picked Agent when the same Workspace is picked again", async () => {
		await open({ workspaceId: "b" });
		await repeatInExisting();
		await click(rows()[0]);
		await pickWorkspace("Repo b");
		expect(checked()).toHaveLength(1);
	});

	it("does not start from Ctrl+Enter in the open Workspace list, but does after", async () => {
		const createTab = vi.fn().mockRejectedValue("no");
		useWorkspaceStore.setState({ createTab });
		await open();
		await type(taskText(), "Fix it");
		const ctrlEnter = (el: Element | null) =>
			act(async () => {
				el?.dispatchEvent(
					new KeyboardEvent("keydown", {
						key: "Enter",
						ctrlKey: true,
						bubbles: true,
						cancelable: true,
					}),
				);
			});
		await click(picker());
		await act(async () => {
			document
				.querySelector('[role="listbox"]')
				?.dispatchEvent(
					new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
				);
		});
		await ctrlEnter(document.querySelector('[role="listbox"]'));
		expect(createTab).not.toHaveBeenCalled();
		expect(picker().textContent).toBe("Repo b");
		await ctrlEnter(picker());
		expect(createTab.mock.calls[0][0]).toBe("b");
	});

	it("derives the worktree folder again for another Workspace", async () => {
		useWorkspaceGitStore.setState({
			worktreeFacts: Object.fromEntries(
				["a", "b"].map((id) => [
					id,
					{ worktreeGroupKey: `/${id}/.git`, isMainWorktree: true },
				]),
			),
		});
		await open();
		await click(button("New worktree"));
		const field = (label: string) =>
			[...document.querySelectorAll("label")]
				.find((l) => l.textContent?.startsWith(label))
				?.querySelector("input") as HTMLInputElement;
		await type(field("Branch"), "fix");
		await type(field("Folder"), "../a.worktrees/mine");
		await pickWorkspace("Repo b");
		expect(field("Folder").value).toBe("../b.worktrees/fix");
	});

	it("drops the last Workspace's issues when the next has none", async () => {
		issueList.mockResolvedValue([
			{ number: 7, title: "Login fails", url: "u", labels: [] },
		]);
		useWorkspaceGitStore.setState({ repoSlugsById: { b: [] } });
		await open();
		await click(button("GitHub issue"));
		expect(text()).toContain("Login fails");
		await pickWorkspace("Repo b");
		expect(text()).not.toContain("Login fails");
		expect(text()).toContain("This workspace has no GitHub remote.");
	});
});

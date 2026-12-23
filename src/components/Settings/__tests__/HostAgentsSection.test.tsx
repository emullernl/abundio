import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../../lib/ipc", () => ({
	hostsApi: { list: () => Promise.resolve([]) },
	joinedApi: {},
	listenToThisWindow: () => Promise.resolve(() => {}),
	listen: () => Promise.resolve(() => {}),
}));

import type { HostSettings } from "../../../lib/hostSettings";
import { joinedApi } from "../../../lib/ipc";
import { useSettingsHostStore } from "../../../stores/settingsHostStore";
import { HostAgentsSection } from "../HostAgentsSection";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const mine = {
	id: "custom-1",
	name: "Mine",
	command: "my-agent",
	builtin: false,
	enabled: true,
};
const BEFORE: HostSettings = {
	agentSwitches: { claude: false, codex: true },
	customAgents: [mine],
	agentHooksEnabled: true,
	agentSkillEnabled: true,
	shellPath: null,
	scrollback: null,
	declinedAgents: ["claude"],
};

let container: HTMLDivElement;
let root: Root;
/** The Host: what it answers, and the writes it was sent. */
let installed: string[];
let pathResolved: boolean;
let failing: string | null;
let onScan: () => void;
let writes: [string, Record<string, unknown>][];

const settingsWritten = () =>
	writes.filter(([c]) => c === "host_settings_set").map(([, a]) => a.settings);
const shown = () => useSettingsHostStore.getState().settings;

beforeEach(async () => {
	installed = ["claude"];
	pathResolved = true;
	failing = null;
	onScan = () => {};
	writes = [];
	Object.assign(joinedApi, {
		callOn: async (
			host: string,
			command: string,
			args: Record<string, unknown> = {},
		) => {
			expect(host).toBe("box");
			if (command === failing) throw new Error("connection lost");
			switch (command) {
				case "list_installed_agent_commands":
					onScan();
					return installed;
				case "agents_path_is_resolved":
					return pathResolved;
				case "agent_hook_status":
					return [];
				case "agent_control_enabled":
					return true;
				default:
					writes.push([command, args]);
					return null;
			}
		},
	});
	useSettingsHostStore.setState({
		hostId: "box",
		hostName: "Build box",
		link: { state: "ready" },
		settings: BEFORE,
	});
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
	await act(async () => root.render(<HostAgentsSection />));
});
afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

const match = async () => {
	const button = Array.from(container.querySelectorAll("button")).find(
		(b) => b.textContent?.trim() === "Match to installed",
	);
	expect(button).toBeDefined();
	await act(async () => button?.click());
};

describe("Bring agents back on a Host", () => {
	it("is on until it is switched off, and written there", async () => {
		const label = Array.from(container.querySelectorAll("div")).find(
			(e) => e.textContent === "Bring agents back after the server restarts",
		);
		const toggle = label
			?.closest(".rounded-lg")
			?.querySelector<HTMLElement>("button");
		expect(toggle).toBeTruthy();
		await act(async () => toggle?.click());
		expect(settingsWritten()).toMatchObject([{ bringAgentsBack: false }]);
	});
});

describe("Match to installed on a Host", () => {
	it("switches the built-ins, clears Never, and writes hooks and skill", async () => {
		await match();
		const [after] = settingsWritten() as HostSettings[];
		expect(after.agentSwitches).toMatchObject({ claude: true, codex: false });
		expect(after.customAgents).toEqual([mine]);
		expect(after.declinedAgents).toEqual([]);
		const on = { enabled: true, enabledAgents: ["claude"] };
		expect(writes.slice(1)).toEqual([
			["agent_hooks_provision", on],
			["agent_skill_provision", on],
		]);
		expect(container.textContent).toContain("now match what's installed");
	});

	it("says so when everything matches, and still clears Never", async () => {
		installed = ["codex"];
		await match();
		expect(container.textContent).toContain("Already matching.");
		expect(settingsWritten()).toMatchObject([
			{ agentSwitches: { claude: false, codex: true }, declinedAgents: [] },
		]);
	});

	it("writes nothing when nothing would change", async () => {
		installed = ["codex"];
		await act(async () =>
			useSettingsHostStore.setState({
				settings: { ...BEFORE, declinedAgents: undefined },
			}),
		);
		await match();
		expect(container.textContent).toContain("Already matching.");
		expect(writes).toEqual([]);
	});

	it("changes nothing on an empty scan", async () => {
		installed = [];
		await match();
		expect(container.textContent).toContain("Couldn't read your shell's PATH");
		expect(writes).toEqual([]);
	});

	it("changes nothing on the stand-in PATH", async () => {
		pathResolved = false;
		await match();
		expect(container.textContent).toContain("Couldn't read your shell's PATH");
		expect(writes).toEqual([]);
	});

	it.each([
		"list_installed_agent_commands",
		"agents_path_is_resolved",
		"host_settings_set",
	])("says it failed, and changes nothing, when %s fails", async (command) => {
		failing = command;
		await match();
		expect(container.textContent).toContain("Couldn't match");
		expect(writes).toEqual([]);
		expect(shown()).toEqual(BEFORE);
	});

	it("writes nothing to a Host picked while it scanned", async () => {
		onScan = () => {
			onScan = () => {};
			useSettingsHostStore.setState({ hostId: "elsewhere" });
		};
		const real = joinedApi.callOn;
		const asked: string[] = [];
		Object.assign(joinedApi, {
			callOn: (host: string, command: string, args: never) => {
				if (host === "box") return real(host, command as never, args);
				asked.push(command);
				return Promise.resolve(
					command === "agents_path_is_resolved" ? false : [],
				);
			},
		});
		await match();
		// Not "couldn't read the PATH", which is about the other Host.
		expect(container.textContent).toContain("Couldn't match");
		expect(writes).toEqual([]);
		expect(asked).not.toContain("host_settings_set");
	});
});

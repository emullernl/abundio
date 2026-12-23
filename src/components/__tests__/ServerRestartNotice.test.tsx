import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({ switched: [] as string[], there: true }));
vi.mock("../../lib/paneLocation", async (original) => ({
	...(await original<object>()),
	findPaneLocation: () => (h.there ? {} : null),
	switchToPane: (id: string) => h.switched.push(id),
}));

import { useProfileStore } from "../../stores/profileStore";
import { useServerRestartStore } from "../../stores/serverRestartStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { ServerRestartNotice } from "../ServerRestartNotice";

const need = (paneId: string, profileId: string, profileName: string) => ({
	paneId,
	workspaceId: "w",
	workspaceName: "App",
	profileId,
	profileName,
	name: `Claude ${paneId}`,
	why: "Was waiting for your answer when the server restarted.",
});

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

describe("ServerRestartNotice", () => {
	it("lists the panes that need the user, goes to one, and stays until closed", () => {
		useProfileStore.setState({ activeProfileId: "a" });
		useServerRestartStore.setState({
			notices: [
				{
					hostId: null,
					hostName: "build-box",
					restart: {
						id: "r1",
						at: Date.now(),
						phase: "retrying",
						cameBack: 3,
						continued: 1,
						needsYou: [need("1", "a", "Work"), need("2", "b", "Home")],
						notStarted: [],
						retrying: [
							{
								workspaceId: "x",
								workspaceName: "api",
								profileId: "a",
								profileName: "Work",
								agents: 1,
								why: "Docker isn't running",
							},
						],
						crashLimit: false,
						notified: false,
					},
				},
			],
		});
		const container = document.createElement("div");
		const root = createRoot(container);
		act(() => root.render(<ServerRestartNotice />));
		const text = () => container.textContent ?? "";
		const click = (title: string) =>
			act(() =>
				container
					.querySelector<HTMLButtonElement>(
						`[title="${title}"], [aria-label="${title}"]`,
					)
					?.click(),
			);
		expect(text()).toContain("3 agents came back, 1 continued");
		expect(text()).toContain("Claude 1 in App");
		expect(text()).not.toContain("Claude 2 in App");
		expect(text()).toContain("1 more in Home");
		expect(text()).toContain("api: 1 agent waiting, Docker");
		click("Go to Claude 1");
		// The Orchestrator is in its own view.
		const find = useWorkspaceStore.getState().findWorkspaceForPane;
		const opened = vi.fn();
		useWindowUiStore.setState({ setOrchestratorViewOpen: opened });
		useWorkspaceStore.setState({
			findWorkspaceForPane: () => ({ kind: "orchestrator" }) as never,
		});
		click("Go to Claude 1");
		expect(opened).toHaveBeenCalledWith(true);
		useWorkspaceStore.setState({ findWorkspaceForPane: find });
		h.there = false;
		click("Go to Claude 1");
		expect(h.switched).toEqual(["1"]);
		click("Close");
		expect(text()).toBe("");
		act(() => root.unmount());
	});
});

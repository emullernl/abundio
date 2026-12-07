import { describe, expect, it } from "vitest";
import {
	enableFailureText,
	enableMessage,
	leftOutLine,
	moveLine,
	profileStateLine,
} from "../profileContainer";
import type { ProfileContainerState, ProfilePlanWorkspace } from "../types";

const state = (
	over: Partial<ProfileContainerState> = {},
): ProfileContainerState => ({
	profileId: "p",
	profileName: "Work",
	enabled: true,
	members: [],
	phase: null,
	dockerContext: null,
	...over,
});

const ws = (
	over: Partial<ProfilePlanWorkspace> = {},
): ProfilePlanWorkspace => ({
	workspaceId: "w",
	name: "api",
	oldContainer: false,
	reason: null,
	terminals: 0,
	agents: [],
	...over,
});

describe("Profile container texts (ADR-0086)", () => {
	it("says how the Profile container stands", () => {
		expect(profileStateLine(state({ enabled: false }))).toBe("Off");
		expect(profileStateLine(state())).toBe(
			"On · waits for its first workspace",
		);
		expect(
			profileStateLine(
				state({ members: ["a", "b"], phase: "ready", dockerContext: "colima" }),
			),
		).toBe("2 workspaces · Running · colima");
		expect(profileStateLine(state({ members: ["a"], phase: "stopped" }))).toBe(
			"1 workspace · Stopped",
		);
	});

	it("lists what restarts and what is deleted for each moving workspace", () => {
		expect(moveLine(ws())).toBe("api");
		expect(moveLine(ws({ terminals: 1 }))).toBe("api: 1 terminal restart");
		expect(
			moveLine(
				ws({ terminals: 3, agents: ["Claude 1", "codex"], oldContainer: true }),
			),
		).toBe(
			"api: 3 terminals restart (Claude 1, codex); its old container and home folder are deleted",
		);
		expect(leftOutLine(ws({ reason: "its folder is missing" }))).toBe(
			"api: its folder is missing",
		);
	});

	it("says how many move, and that the others stay", () => {
		expect(enableMessage({ moves: [ws(), ws()], leftOut: [] })).toMatch(
			/^2 workspaces move into one Profile container\..*stay as they are/,
		);
		expect(enableMessage({ moves: [], leftOut: [] })).toMatch(
			/^No workspace moves now/,
		);
	});

	it("names only the workspaces that failed beyond the plan", () => {
		const planned = {
			moves: [ws()],
			leftOut: [ws({ workspaceId: "d", name: "docs", reason: "gone" })],
		};
		expect(enableFailureText(planned, planned)).toBeNull();
		expect(enableFailureText(planned, null)).toBeNull();
		expect(
			enableFailureText(planned, {
				moves: [],
				leftOut: [...planned.leftOut, ws({ reason: "Docker is not running" })],
			}),
		).toBe(
			"Some workspaces could not move and stay on the host: api: Docker is not running",
		);
	});
});

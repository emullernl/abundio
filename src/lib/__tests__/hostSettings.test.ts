import { describe, expect, it } from "vitest";
import { hostSettingsFromApp, resumesSessions } from "../hostSettings";
import type { CodingAgent } from "../types";

const agent = (
	id: string,
	builtin: boolean,
	enabled: boolean,
): CodingAgent => ({
	id,
	name: id,
	command: id,
	builtin,
	enabled,
});

describe("hostSettingsFromApp", () => {
	it("keeps the built-ins' switches and the custom Agents whole", () => {
		const mine = agent("my-agent", false, true);
		const s = hostSettingsFromApp({
			agents: [
				agent("claude", true, true),
				agent("opencode", true, false),
				mine,
			],
			agentHooksEnabled: true,
			agentSkillEnabled: false,
			shellPath: "/bin/zsh",
			terminalScrollback: 5000,
			declinedWatchOffers: ["codex"],
		});
		expect(s).toEqual({
			agentSwitches: { claude: true, opencode: false },
			customAgents: [mine],
			agentHooksEnabled: true,
			agentSkillEnabled: false,
			shellPath: "/bin/zsh",
			scrollback: 5000,
			declinedAgents: ["codex"],
			dockerContext: null,
			resumeAgentSessions: true,
		});
	});

	it("carries this computer's Session resume over; none chosen is on", () => {
		const app = {
			agents: [],
			agentHooksEnabled: true,
			agentSkillEnabled: true,
			shellPath: null,
			terminalScrollback: 1000,
			declinedWatchOffers: [],
		};
		const off = hostSettingsFromApp({ ...app, resumeAgentSessions: false });
		expect(resumesSessions(off)).toBe(false);
		expect(resumesSessions({ resumeAgentSessions: null })).toBe(true);
		expect(resumesSessions(null)).toBe(true);
	});
});

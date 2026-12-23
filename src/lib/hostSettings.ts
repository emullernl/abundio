import type { CodingAgent } from "./types";

/**
 * **Host settings** (ADR-0064, `GLOSSARY.md`), as a Host keeps them
 * (`host_settings.rs`): which built-in Agents are on there, its custom
 * Agents, whether Abundio writes its hooks and skill into them, its default
 * shell and scrollback, and **Session resume**.
 */
export interface HostSettings {
	/** Built-in Agent id → on here. One not listed is off. */
	agentSwitches: Record<string, boolean>;
	customAgents: CodingAgent[];
	agentHooksEnabled: boolean;
	agentSkillEnabled: boolean;
	/** `null`: the user's login shell. */
	shellPath: string | null;
	/** `null`: the app's default. */
	scrollback: number | null;
	/** Built-in Agents answered *Never* in a **Watch offer**. Missing from
	 *  an older Host's record. */
	declinedAgents?: string[];
	/** The **Docker context** for Container workspaces; `null`: the current
	 *  one, if it is on this Host. Missing from an older Host's record. */
	dockerContext?: string | null;
	/** **Session resume** (ADR-0050): relaunched Agents go on in their own
	 *  session. `null` or missing: never chosen there, which is on. */
	resumeAgentSessions?: boolean | null;
	/** Its Abundio server brings its Agents back after it restarts
	 *  (ADR-0101). `null` or missing: never chosen there, which is on. */
	bringAgentsBack?: boolean | null;
}

/** Whether a Host's server brings its Agents back after a restart. */
export function bringsAgentsBack(
	s: Pick<HostSettings, "bringAgentsBack"> | null | undefined,
): boolean {
	return s?.bringAgentsBack ?? true;
}

/** Whether a Host's relaunched Agents resume their session. */
export function resumesSessions(
	s: Pick<HostSettings, "resumeAgentSessions"> | null | undefined,
): boolean {
	return s?.resumeAgentSessions ?? true;
}

/** This computer's Host settings as the app kept them until now, in its own
 *  storage: written once into this computer's database (phase 10d-1). */
export function hostSettingsFromApp(app: {
	agents: CodingAgent[];
	agentHooksEnabled: boolean;
	agentSkillEnabled: boolean;
	shellPath: string | null;
	terminalScrollback: number;
	declinedWatchOffers: string[];
	dockerContext?: string | null;
	resumeAgentSessions?: boolean;
}): HostSettings {
	const agentSwitches: Record<string, boolean> = {};
	for (const a of app.agents) if (a.builtin) agentSwitches[a.id] = a.enabled;
	return {
		agentSwitches,
		customAgents: app.agents.filter((a) => !a.builtin),
		agentHooksEnabled: app.agentHooksEnabled,
		agentSkillEnabled: app.agentSkillEnabled,
		shellPath: app.shellPath,
		scrollback: app.terminalScrollback,
		declinedAgents: app.declinedWatchOffers,
		dockerContext: app.dockerContext ?? null,
		resumeAgentSessions: app.resumeAgentSessions ?? true,
	};
}

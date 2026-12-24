import agentsJson from "../../src-tauri/crates/abundio-core/agents.json";
import type { CodingAgent } from "./types";

/** The one element of `CodingAgent.taskArgs` that the Task prompt replaces. */
export const TASK_PROMPT_PLACEHOLDER = "{prompt}";

/** The text in `CodingAgent.resumeArgs` that an Agent session id replaces. */
export const SESSION_ID_PLACEHOLDER = "{session}";

// Task-capable forms (see **Task-capable** in GLOSSARY.md). Each keeps the
// Agent interactive; the one-shot flags (`-p`, `exec`, `run`, `--single`)
// would print an answer and exit. Kimi Code has no such form, so it carries
// no `taskArgs`. Note Qwen and Antigravity: a bare positional prompt there is
// one-shot, so it needs `-i` even though Claude/Codex/Grok/Vibe take it bare
// (Vibe's one-shot form is `-p`).

/** A built-in Agent as `agents.json` declares it. */
interface BuiltinAgentEntry {
	id: string;
	name: string;
	command: string;
	/** Its **Handle prefix** ("Claude" in "Claude 1"). */
	handlePrefix: string;
	taskArgs?: string[];
	resumeArgs?: string[];
	/** Its `resumeArgs` and `taskArgs` work together, for an **Interrupted
	 *  agent** (ADR-0101). Only an Abundio server uses it. */
	resumeTakesPrompt?: boolean;
}

/**
 * The built-in Agents, declared once for both languages (ADR-0100): the
 * backend starts Agents itself (`agent_defs.rs`), so it reads the same file.
 * An Agent's id is its command, as Rust's lists assume.
 */
export const BUILTIN_AGENT_ENTRIES: readonly BuiltinAgentEntry[] = agentsJson;

export const BUILTIN_AGENTS: CodingAgent[] = BUILTIN_AGENT_ENTRIES.map(
	({ handlePrefix: _prefix, resumeTakesPrompt: _takes, ...agent }) => ({
		...agent,
		builtin: true,
		enabled: true,
	}),
);

/**
 * Check if a terminal title matches any enabled agent's command.
 * Uses word-boundary matching to avoid false positives (e.g. "claudette" shouldn't match "claude").
 */
export function matchTitleToAgent(
	title: string,
	agents: CodingAgent[],
): CodingAgent | null {
	if (!title) return null;
	const lower = title.toLowerCase();
	for (const agent of agents) {
		if (!agent.enabled) continue;
		const cmd = agent.command.toLowerCase();
		const re = new RegExp(`(?:^|[/\\\\\\s])${escapeRegExp(cmd)}(?:\\s|$)`);
		if (re.test(lower)) return agent;
	}
	return null;
}

/**
 * Check if a process name matches any enabled agent's command.
 * Compares the process executable name directly against agent commands.
 */
export function matchProcessToAgent(
	processName: string,
	agents: CodingAgent[],
): CodingAgent | null {
	if (!processName) return null;
	const lower = processName.toLowerCase();
	for (const agent of agents) {
		if (!agent.enabled) continue;
		if (lower === agent.command.toLowerCase()) return agent;
	}
	return null;
}

/**
 * Returns the command strings of all enabled agents.
 */
export function getEnabledAgentCommands(agents: CodingAgent[]): string[] {
	return agents.filter((a) => a.enabled).map((a) => a.command);
}

/**
 * **Retired built-ins**: Agents an earlier release shipped as built-in and this
 * one no longer does, keyed by id. See the *Retired built-in* entry in
 * GLOSSARY.md and ADR-0044.
 *
 * `mergeAgentsWithBuiltins` converts a persisted, Watched one into a custom
 * Agent with the **same id**, so saved Panes (`agentId` on the layout),
 * prompt-action scopes and Statistics history keep pointing at it. The id is
 * kept on purpose even though it lacks the `custom-` prefix `addAgent` gives
 * new custom Agents; nothing depends on that prefix.
 */
export const RETIRED_BUILTINS: Readonly<
	Record<string, Pick<CodingAgent, "name" | "command">>
> = {
	aider: { name: "Aider", command: "aider" },
};

/** The built-ins added after settings version 18. The others are older, and
 *  the move to version 18 saved the whole list, so an install that ran it has
 *  them saved. Left out on purpose: someone who skipped every version 18
 *  release may find an older one (Mistral Vibe) off, and is offered it when
 *  they type it. Never add a later built-in: those arrive switched off
 *  (ADR-0037). */
const SWITCHED_ON_BEFORE_V19: readonly string[] = ["agy", "lumo"];

/**
 * Settings version 19: write Antigravity and Lumo Code as on when an older
 * saved list lacks them. An update switched them on without saving it, since
 * the list is saved only when a setting changes, and the merge below would
 * now switch them off. A listed Agent and an empty list are left alone.
 *
 * Run by both reads of the saved settings (the synchronous first-render one
 * and persist's `migrate`), before `mergeAgentsWithBuiltins`.
 */
export function keepAgentsFromBeforeV19(
	persisted: CodingAgent[],
	version: number,
): CodingAgent[] {
	if (version >= 19 || persisted.length === 0) return persisted;
	const saved = new Set(persisted.map((a) => a.id));
	const missing = BUILTIN_AGENTS.filter(
		(a) => SWITCHED_ON_BEFORE_V19.includes(a.id) && !saved.has(a.id),
	);
	return [...persisted, ...missing];
}

/**
 * Merge persisted agents with current builtins. Keeps user customizations
 * (enabled state, custom agents) while adding any new builtins from app
 * updates, switched **off**: the user never chose them, and the **Watch
 * offer** makes them easy to find (ADR-0037, update 2026-12-24). An empty
 * list counts as no list and gives the defaults, so damaged settings do not
 * switch every built-in off.
 *
 * A persisted **retired built-in** (still `builtin: true`, its id in
 * `RETIRED_BUILTINS`) becomes a custom Agent marked `retiredBuiltin` when it
 * was Watched, and is dropped when it was not. The rule lives here, not in a
 * persist `migrate` step, because every settings load path (the synchronous
 * first-render read, `migrate` and `merge`) runs this function; a later
 * migrate step would run after the others had already dropped it. Pure and
 * idempotent: the converted Agent is `builtin: false`, so a second pass keeps
 * it as any other custom Agent.
 */
export function mergeAgentsWithBuiltins(
	persisted: CodingAgent[],
): CodingAgent[] {
	if (persisted.length === 0) return [...BUILTIN_AGENTS];
	const result: CodingAgent[] = [];
	const persistedById = new Map(persisted.map((a) => [a.id, a]));
	const builtinIds = new Set(BUILTIN_AGENTS.map((a) => a.id));

	// Add all builtins, preserving enabled state from persisted
	for (const builtin of BUILTIN_AGENTS) {
		const saved = persistedById.get(builtin.id);
		result.push({
			// `taskArgs` comes from `builtin` (code), never from `saved`: it is
			// not a user setting for built-ins, and a CLI changing its flags
			// must reach users with the app update.
			...builtin,
			enabled: saved ? saved.enabled : false,
		});
	}

	// Add user-created agents, and convert Watched retired built-ins into them
	for (const saved of persisted) {
		const agent = withoutLegacyFields(saved);
		if (!agent.builtin) {
			result.push(agent);
			continue;
		}
		if (builtinIds.has(agent.id) || !agent.enabled) continue;
		const retired = RETIRED_BUILTINS[agent.id];
		if (!retired) continue;
		// Spread the persisted row so any field a built-in could carry
		// (none today: Settings only lets the user toggle one) survives.
		// `retiredBuiltin` marks it for `pruneRetiredBuiltins`.
		result.push({
			...agent,
			name: retired.name,
			command: retired.command,
			builtin: false,
			enabled: true,
			retiredBuiltin: true,
		});
	}

	return result;
}

/**
 * A persisted Agent without the fields a later release dropped:
 * `continueArgs`, the "most recent session in this folder" form that
 * ADR-0060 removed. Stripped so stale data does not linger in settings.
 */
function withoutLegacyFields(agent: CodingAgent): CodingAgent {
	const { continueArgs: _dropped, ...rest } = agent as CodingAgent & {
		continueArgs?: unknown;
	};
	return rest;
}

/**
 * The shell command that launches an agent, or undefined when the agent no
 * longer exists (a deleted custom agent leaves its id stamped on the layout).
 *
 * Single source of truth for the launch string: `seedPendingAgentsForLayout`,
 * the LaunchPicker, the command palette and pane restart all go through here,
 * so a change to how args are joined cannot apply to some paths but not others.
 */
export function agentCommandFor(
	agents: CodingAgent[],
	agentId: string | undefined,
): string | undefined {
	if (!agentId) return undefined;
	const agent = agents.find((a) => a.id === agentId);
	if (!agent) return undefined;
	return [agent.command, ...(agent.args ?? [])].join(" ");
}

/**
 * An **Agent session id** safe to type into a shell. The id comes from a hook
 * payload, which any process in the pane could forge, and the relaunch line is
 * typed, so anything else is treated as no id at all. The first character
 * must be a letter or digit: an id starting with `-` would be read as an
 * option (`claude --resume --dangerously-skip-permissions`), because several
 * resume flags take an optional value. Every built-in's ids fit (UUIDs,
 * `ses_…`, `session_<uuid>`).
 */
const SAFE_SESSION_ID = /^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/;

export function isSafeSessionId(id: string | undefined): id is string {
	return id !== undefined && SAFE_SESSION_ID.test(id);
}

export interface RelaunchOptions {
	/** The Pane's remembered **Agent session id**, if any. */
	sessionId?: string;
	/** The global **Session resume** setting. */
	resume: boolean;
}

/**
 * The line typed to relaunch an Agent on Workspace open or a Bundle restart:
 * a **Session resume** when one is possible, else the plain launch command
 * (ADR-0050, ADR-0060). Undefined when the Agent is gone.
 *
 * Only the Pane's remembered session id resumes. With no id the Agent starts
 * fresh: there is no "most recent session in this folder" fallback, so
 * whether a Pane resumes never depends on what other Panes share its folder.
 *
 * There is deliberately no `|| <plain>` fallback. A shell cannot tell "the
 * resume failed" from "the user quit the resumed Agent with a non-zero exit"
 * (Copilot exits 1 on Ctrl+C), so a fallback would start an unasked-for fresh
 * Agent. A failed resume instead leaves the Agent's error in a plain shell;
 * the Agent process has exited, so the pane also forgets it and its session,
 * and the next relaunch does not retry it.
 */
export function agentRelaunchCommandFor(
	agents: CodingAgent[],
	agentId: string | undefined,
	opts: RelaunchOptions,
): string | undefined {
	const plain = agentCommandFor(agents, agentId);
	if (!plain || !opts.resume) return plain;
	const agent = agents.find((a) => a.id === agentId);
	if (!agent) return plain;
	if (isSafeSessionId(opts.sessionId) && isResumeForm(agent.resumeArgs)) {
		const id = opts.sessionId;
		const resumeArgs = agent.resumeArgs.map((a) =>
			a.replace(SESSION_ID_PLACEHOLDER, id),
		);
		return [plain, ...resumeArgs].join(" ");
	}
	return plain;
}

/**
 * `agentRelaunchCommandFor` as an argv, for a launch that rides the PTY
 * spawn instead of being typed (the Orchestrator, ADR-0057). The command is
 * split on spaces as `agentTaskArgvFor` does. Undefined when the Agent is
 * gone.
 */
export function agentRelaunchArgvFor(
	agents: CodingAgent[],
	agentId: string | undefined,
	opts: RelaunchOptions,
): string[] | undefined {
	const agent = agents.find((a) => a.id === agentId);
	if (!agent) return undefined;
	const plain = [
		...agent.command.trim().split(/\s+/).filter(Boolean),
		...(agent.args ?? []),
	];
	if (!opts.resume) return plain;
	if (isSafeSessionId(opts.sessionId) && isResumeForm(agent.resumeArgs)) {
		const id = opts.sessionId;
		return [
			...plain,
			...agent.resumeArgs.map((a) => a.replace(SESSION_ID_PLACEHOLDER, id)),
		];
	}
	return plain;
}

/** A resume form with the session placeholder exactly once. */
function isResumeForm(args: string[] | undefined): args is string[] {
	if (!args) return false;
	return args.join(" ").split(SESSION_ID_PLACEHOLDER).length === 2;
}

/** True of an Agent that can start with a Task prompt and stay interactive. */
export function isTaskCapable(agent: CodingAgent): boolean {
	return (
		agent.taskArgs !== undefined &&
		agent.taskArgs.filter((a) => a === TASK_PROMPT_PLACEHOLDER).length === 1
	);
}

/**
 * The argv that starts an Agent with `prompt` as its first prompt, or
 * undefined when the Agent is gone or not Task-capable. The prompt is one
 * argv element, never joined into a command string: it reaches the Agent
 * without passing through a shell parser (ADR-0042). Single source of truth
 * for a Task launch, as `agentCommandFor` is for a plain one.
 */
export function agentTaskArgvFor(
	agents: CodingAgent[],
	agentId: string | undefined,
	prompt: string,
): string[] | undefined {
	const agent = agents.find((a) => a.id === agentId);
	if (!agent || !isTaskCapable(agent)) return undefined;
	return [
		// A custom Agent's command may be several words (`npx my-agent`,
		// `gh copilot`). The typed launch lets the shell split it; argv must
		// do the same or the whole string becomes one program name.
		...agent.command.trim().split(/\s+/).filter(Boolean),
		...(agent.args ?? []),
		...(agent.taskArgs ?? []).map((a) =>
			a === TASK_PROMPT_PLACEHOLDER ? optionSafePrompt(prompt) : a,
		),
	];
}

/**
 * A prompt that starts with `-` (a bullet list, `--dry-run please`) is read as
 * an option by every Task-capable CLI's argument parser, which then exits:
 * Claude `unknown option`, Codex and Grok `unexpected argument`, Gemini and
 * Qwen a missing `-i` value, Copilot `Invalid command format`. `--` is no
 * general cure — it cannot follow an option that takes the prompt as its
 * value (`-i`, `--prompt`). One leading space is: every parser checked then
 * takes it as a value, and the Agent sees the same prompt.
 */
export function optionSafePrompt(prompt: string): string {
	return prompt.startsWith("-") ? ` ${prompt}` : prompt;
}

/**
 * Parse the task argument form a user types for a custom Agent (for example
 * `-i {prompt}`). Empty input means "not Task-capable" (`taskArgs: undefined`); anything
 * without exactly one standalone `{prompt}` is an error message.
 */
export function parseTaskArgsForm(
	form: string,
): { taskArgs: string[] | undefined } | { error: string } {
	const parts = form.trim().split(/\s+/).filter(Boolean);
	if (parts.length === 0) return { taskArgs: undefined };
	const count = parts.filter((p) => p === TASK_PROMPT_PLACEHOLDER).length;
	if (count !== 1) {
		return {
			error: `Include ${TASK_PROMPT_PLACEHOLDER} exactly once, on its own (for example: -i ${TASK_PROMPT_PLACEHOLDER})`,
		};
	}
	return { taskArgs: parts };
}

function escapeRegExp(s: string): string {
	return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

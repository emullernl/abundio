import { type Chord, formatChord } from "./chords";
import type { ActionMeta, KeyAction, ShortcutCategory } from "./keybindings";
import type { CodingAgent } from "./types";

/**
 * The User guide's two generated reference pages (ADR-0083): the keyboard
 * shortcuts and the supported Agents, built from the code so they cannot
 * drift. Pure: `guideReference.test.ts` feeds it each platform's defaults and
 * compares the result with the committed pages in `docs/guide/reference/`.
 *
 * Regenerate after changing a default Shortcut or a built-in Agent:
 * `UPDATE_GUIDE_REFERENCE=1 npx vitest run src/lib/__tests__/guideReference.test.ts`
 */

const GENERATED_NOTE =
	"<!-- Generated from the app's code by src/lib/guideReference.ts. Do not edit by hand: run UPDATE_GUIDE_REFERENCE=1 npx vitest run src/lib/__tests__/guideReference.test.ts -->";

/** The order the shortcut page lists its sections in. */
export const CATEGORY_ORDER: readonly ShortcutCategory[] = [
	"Panes",
	"Tabs",
	"Workspaces",
	"Panels",
	"Fleet Console",
	"Terminal",
	"Files",
	"App",
	"Prompt actions",
	"Navigator",
];

const CATEGORY_NOTES: Partial<Record<ShortcutCategory, string>> = {
	"Fleet Console":
		"These work only while the Fleet Console is on screen. There, **Cmd+=** / **Cmd+-** (macOS) or **Ctrl+=** / **Ctrl+-** (Windows/Linux) zoom the tiles instead of changing the font size.",
	"Prompt actions":
		"Each number fires the button in that place on the focused pane's Action bar.",
	Navigator: "These work only while the Navigator is open.",
};

/** Keys the page spells as words on both platforms; the app's own labels
 *  use glyphs (↩, ⇥) or short forms (PgDn), which read badly in a table and
 *  miss a search for "Enter". Arrows keep their arrows. */
const KEY_WORDS: Record<string, string> = {
	Enter: "Enter",
	Tab: "Tab",
	PageUp: "PageUp",
	PageDown: "PageDown",
	Home: "Home",
	End: "End",
	Backspace: "Backspace",
	Delete: "Delete",
	Insert: "Insert",
};

/** Spell a Chord for the page in words: `Ctrl+Cmd+]`, `Ctrl+Shift+PageDown`. */
export function spellChord(c: Chord, mac: boolean): string {
	const key =
		KEY_WORDS[c.key] ??
		formatChord(
			{ ...c, ctrl: false, alt: false, shift: false, meta: false },
			mac,
		);
	const parts: string[] = [];
	if (c.ctrl) parts.push("Ctrl");
	if (c.alt) parts.push(mac ? "Option" : "Alt");
	if (mac && c.meta) parts.push("Cmd");
	if (c.shift) parts.push("Shift");
	if (!mac && c.meta) parts.push("Win");
	parts.push(key);
	return parts.join("+");
}

export interface PlatformDefaults {
	/** Every action that exists on the platform, in binding order. */
	actions: readonly KeyAction[];
	/** The action's default Chord there, or null when it has none. */
	chord(action: KeyAction): Chord | null;
}

export interface ShortcutRow {
	action: KeyAction;
	label: string;
	category: ShortcutCategory;
	mac: string | null;
	other: string | null;
}

/** One row per action with a default on at least one platform, in the
 *  Windows/Linux binding order (a superset of macOS's: it adds copy/paste). */
export function shortcutRows(
	meta: Record<KeyAction, ActionMeta>,
	mac: PlatformDefaults,
	other: PlatformDefaults,
): ShortcutRow[] {
	const order: KeyAction[] = [];
	for (const a of [...other.actions, ...mac.actions])
		if (!order.includes(a)) order.push(a);
	const rows: ShortcutRow[] = [];
	for (const action of order) {
		const m = mac.chord(action);
		const o = other.chord(action);
		if (!m && !o) continue;
		rows.push({
			action,
			label: meta[action].label,
			category: meta[action].category,
			mac: m ? spellChord(m, true) : null,
			other: o ? spellChord(o, false) : null,
		});
	}
	return rows;
}

function cell(spelled: string | null, action: KeyAction): string {
	if (spelled) return `\`${spelled}\``;
	// macOS copies and pastes with the system's own Cmd+C / Cmd+V.
	if (action === "copy") return "`Cmd+C` (system)";
	if (action === "paste") return "`Cmd+V` (system)";
	return "—";
}

export function keyboardShortcutsPage(rows: ShortcutRow[]): string {
	const out: string[] = [
		"---",
		"title: Keyboard shortcuts",
		"description: Every default keyboard shortcut in Abundio, on macOS and on Windows and Linux.",
		"sidebar:",
		"  order: 1",
		"---",
		"",
		GENERATED_NOTE,
		"",
		"These are the default shortcuts. Most use **Cmd** on macOS where Windows and Linux use **Ctrl**, but some differ by more than that, to stay clear of keys the terminal, the code editor or the system already use. So check the column for your platform.",
		"",
		"You can change or remove any of them in **Settings ▸ Keyboard**, where the code editor's own shortcuts are listed too.",
		"",
		":::note",
		"On Windows and Linux the split shortcuts use **Ctrl+Alt**. Some Linux window managers keep **Ctrl+Alt** keys for themselves, and on many European keyboard layouts **Ctrl+Alt** works as **AltGr** and types a character instead. If a split shortcut does nothing, that is usually why: give it another key in Settings ▸ Keyboard.",
		":::",
	];
	for (const category of CATEGORY_ORDER) {
		const inCategory = rows.filter((r) => r.category === category);
		if (inCategory.length === 0) continue;
		out.push("", `## ${category}`, "");
		const note = CATEGORY_NOTES[category];
		if (note) out.push(note, "");
		out.push("| Action | macOS | Windows / Linux |", "| --- | --- | --- |");
		for (const r of inCategory)
			out.push(
				`| ${r.label} | ${cell(r.mac, r.action)} | ${cell(r.other, r.action)} |`,
			);
	}
	const missing = rows.filter((r) => !CATEGORY_ORDER.includes(r.category));
	if (missing.length > 0)
		throw new Error(
			`Shortcut categories missing from CATEGORY_ORDER: ${[...new Set(missing.map((r) => r.category))].join(", ")}`,
		);
	return `${out.join("\n")}\n`;
}

/** What the guide says about each built-in Agent that the code does not
 *  hold. Every built-in must have an entry: the test fails otherwise, so a
 *  new Agent cannot reach a release without its line in the guide. */
export interface AgentDocs {
	url: string;
	/** A footnote on how its live status works, when it differs. */
	statusNote?: string;
}

export const AGENT_DOCS: Record<string, AgentDocs> = {
	claude: { url: "https://docs.claude.com/en/docs/claude-code" },
	copilot: { url: "https://github.com/github/copilot-cli" },
	gemini: { url: "https://github.com/google-gemini/gemini-cli" },
	codex: { url: "https://github.com/openai/codex" },
	opencode: { url: "https://opencode.ai/" },
	qwen: { url: "https://github.com/QwenLM/qwen-code" },
	kimi: { url: "https://github.com/MoonshotAI/kimi-code" },
	grok: { url: "https://docs.x.ai/build/overview" },
	vibe: {
		url: "https://docs.mistral.ai/vibe/code/cli",
		statusNote:
			"Mistral Vibe 3 and later announces its state to the terminal itself, and Abundio shows that. For an older Vibe, Abundio reads the sign Vibe puts at the start of its terminal title (`>> ` working, `? ` waiting), and one hook marks a finished turn. Both need Vibe's tab status setting (`experimental_enable_tab_status`), which is on by default. Without it, Abundio guesses from the terminal's output. From Vibe 3.1.1, two more hooks tell Abundio which session to resume.",
	},
	agy: {
		url: "https://antigravity.google/docs/cli/reference/",
		statusNote:
			'Antigravity sends no hook while it waits for your approval ("Run this command?"), so Abundio reads that question from the pane\'s screen. Its hooks are written to `~/.gemini/config/hooks.json`, under one entry named `abundio`.',
	},
	lumo: {
		url: "https://lumo.proton.me/",
		statusNote:
			"Lumo Code tells the terminal when it works, when it waits for you and when its turn is over, and Abundio shows that. A hook says whether the reply was finished. A reply that failed and one you stopped look the same to Abundio: both show as idle, not as an error. With Lumo's `LUMO_NO_PROGRESS` set, Abundio guesses from the terminal's output. Its hooks are written to `~/.lumo/hooks.json`, beside your own.",
	},
};

export function supportedAgentsPage(agents: readonly CodingAgent[]): string {
	const missing = agents.filter((a) => !AGENT_DOCS[a.id]);
	if (missing.length > 0)
		throw new Error(
			`Add these built-in Agents to AGENT_DOCS: ${missing.map((a) => a.id).join(", ")}`,
		);
	const notes: string[] = [];
	const rows = agents.map((a) => {
		const docs = AGENT_DOCS[a.id];
		let status = "Yes";
		if (docs.statusNote) {
			notes.push(docs.statusNote);
			status = `Yes [${notes.length}]`;
		}
		const task = a.taskArgs ? "Yes" : "No";
		const resume = a.resumeArgs ? "Yes" : "No";
		return `| [${a.name}](${docs.url}) | \`${a.command}\` | ${status} | ${task} | ${resume} |`;
	});
	const out = [
		"---",
		"title: Supported agents",
		"description: The AI coding agents Abundio knows, and what it does for each.",
		"sidebar:",
		"  order: 2",
		"---",
		"",
		GENERATED_NOTE,
		"",
		"Abundio knows these AI coding agents. When one is installed (its command is on your `PATH`), Abundio finds it by itself and you can start it in a pane from the Launch picker. You do not need to set anything up. In **Settings ▸ Agents** you choose which agents Abundio watches for: a watched agent is offered in the launch menus, recognised when you type its command in a terminal, and given status hooks. An agent that an Abundio update adds starts switched off there.",
		"",
		"| Agent | Command | Live status | Starts with a task | Resumes its session |",
		"| --- | --- | --- | --- | --- |",
		...rows,
		"",
		"What the columns mean:",
		"",
		"- **Live status**: Abundio adds small hooks to the agent's own settings, so the pane's status icon follows what the agent really does: working, waiting for you, finished or failed. It stays on working while the agent's background helpers still run. You can turn the hooks off with **Agent status hooks** in **Settings ▸ Agents**; the status icon then follows the terminal's activity only, which cannot tell when an agent waits for you.",
		"- **Starts with a task**: a [New task](../features/new-task.md) can start this agent with your task as its first prompt.",
		"- **Resumes its session**: when its Workspace opens again, the agent comes back in the conversation it last had in that pane. You can turn this off with **Resume the last session when agents relaunch** in **Settings ▸ Agents**.",
	];
	if (notes.length > 0) {
		out.push("", "Notes:", "");
		for (const [i, n] of notes.entries()) out.push(`${i + 1}. ${n}`);
	}
	out.push(
		"",
		"## Other agents",
		"",
		"You can add any other command-line agent in **Settings ▸ Agents** as a custom agent, with a name and a command. Abundio finds it on your `PATH` and shows whether it is busy by watching its output, but it gets no hooks, so its status is a good guess rather than exact, and it does not resume its session.",
	);
	return `${out.join("\n")}\n`;
}

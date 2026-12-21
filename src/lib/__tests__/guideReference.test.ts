import { describe, expect, it, vi } from "vitest";
import { BUILTIN_AGENTS } from "../agents";
import {
	AGENT_DOCS,
	keyboardShortcutsPage,
	type PlatformDefaults,
	shortcutRows,
	spellChord,
	supportedAgentsPage,
} from "../guideReference";
import type { KeyAction } from "../keybindings";

/**
 * The User guide's generated reference pages must equal what the code says
 * (ADR-0083). Regenerate after changing a default Shortcut or a built-in Agent:
 * `UPDATE_GUIDE_REFERENCE=1 npx vitest run src/lib/__tests__/guideReference.test.ts`
 */

const NODE_FS = "node:fs";

/** `keybindings.ts` builds its defaults from `isMac` when it loads, so each
 *  platform needs a fresh copy of the module under its own `platform` mock. */
async function defaultsFor(mac: boolean) {
	vi.resetModules();
	vi.doMock("../platform", () => ({
		isMac: mac,
		isWindows: false,
		sc: (m: string, o: string) => (mac ? m : o),
	}));
	const kb = await import("../keybindings");
	vi.doUnmock("../platform");
	const defaults: PlatformDefaults = {
		actions: kb.APP_ACTIONS,
		chord: kb.defaultChord,
	};
	return { defaults, meta: kb.ACTION_META };
}

async function generated() {
	const mac = await defaultsFor(true);
	const other = await defaultsFor(false);
	const rows = shortcutRows(mac.meta, mac.defaults, other.defaults);
	return {
		rows,
		mac: mac.defaults,
		other: other.defaults,
		shortcuts: keyboardShortcutsPage(rows),
		agents: supportedAgentsPage(BUILTIN_AGENTS),
	};
}

type Proc = { env?: Record<string, string>; cwd(): string };
const proc = (globalThis as unknown as { process?: Proc }).process;

async function fs() {
	return (await import(/* @vite-ignore */ NODE_FS)) as {
		readFileSync(path: string, enc: "utf8"): string;
		writeFileSync(path: string, data: string): void;
	};
}

const PAGES = {
	shortcuts: "docs/guide/reference/keyboard-shortcuts.md",
	agents: "docs/guide/reference/supported-agents.md",
} as const;

describe("guide reference pages", () => {
	it("lists every default Shortcut on both platforms and skips unbound ones", async () => {
		const g = await generated();
		const listed = new Set(g.rows.map((r) => r.action));
		for (const p of [g.mac, g.other])
			for (const a of p.actions)
				expect(listed.has(a)).toBe(p.chord(a) !== null);
		expect(listed.has("open-markdown-window" as KeyAction)).toBe(false);
		const split = g.rows.find((r) => r.action === "split-horizontal");
		expect(split).toMatchObject({ mac: "Cmd+Shift+H", other: "Ctrl+Alt+H" });
		const copy = g.rows.find((r) => r.action === "copy");
		expect(copy).toMatchObject({ mac: null, other: "Ctrl+Shift+C" });
		expect(g.shortcuts).toContain("| Copy (terminal) | `Cmd+C` (system) |");
	});

	it("lists every built-in Agent", async () => {
		const page = supportedAgentsPage(BUILTIN_AGENTS);
		for (const a of BUILTIN_AGENTS) {
			expect(AGENT_DOCS[a.id]).toBeDefined();
			expect(page).toContain(`[${a.name}](`);
			expect(page).toContain(`\`${a.command}\``);
		}
	});

	it("refuses a built-in Agent the guide does not describe", () => {
		expect(() =>
			supportedAgentsPage([
				{
					id: "new",
					name: "New",
					command: "new",
					builtin: true,
					enabled: true,
				},
			]),
		).toThrow(/AGENT_DOCS: new/);
	});

	it("spells named keys in words on both platforms", () => {
		const enter = {
			key: "Enter",
			meta: true,
			ctrl: false,
			shift: true,
			alt: false,
		};
		expect(spellChord(enter, true)).toBe("Cmd+Shift+Enter");
		const pgdn = {
			key: "PageDown",
			meta: false,
			ctrl: true,
			shift: true,
			alt: false,
		};
		expect(spellChord(pgdn, false)).toBe("Ctrl+Shift+PageDown");
	});

	it("spells chords in words on macOS", () => {
		expect(
			spellChord(
				{ key: "]", meta: true, ctrl: true, shift: false, alt: false },
				true,
			),
		).toBe("Ctrl+Cmd+]");
	});

	it("matches the committed pages", async () => {
		const g = await generated();
		const f = await fs();
		const root = proc?.cwd() ?? ".";
		if (proc?.env?.UPDATE_GUIDE_REFERENCE) {
			f.writeFileSync(`${root}/${PAGES.shortcuts}`, g.shortcuts);
			f.writeFileSync(`${root}/${PAGES.agents}`, g.agents);
			return;
		}
		expect(f.readFileSync(`${root}/${PAGES.shortcuts}`, "utf8")).toBe(
			g.shortcuts,
		);
		expect(f.readFileSync(`${root}/${PAGES.agents}`, "utf8")).toBe(g.agents);
	});
});

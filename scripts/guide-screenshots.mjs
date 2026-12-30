#!/usr/bin/env node
// Makes the User guide's screenshots (docs/guide/images/) from demo mode, so
// a rerun brings every picture in line with the current app. See ADR-0083.
//
//   pnpm docs:screenshots            every shot
//   pnpm docs:screenshots navigator  only the named ones
//
// It starts the browser demo (Vite with VITE_ABUNDIO_DEMO=true), opens it in
// Playwright's WebKit, and for each shot reloads the page, waits for the
// demo's Workspaces to settle, opens one view by firing the app's own
// actions, and saves a PNG. No real PTY, git or file is touched.
//
// First run: `npx playwright install webkit` downloads the browser.

import { spawn } from "node:child_process";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { webkit } from "playwright";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const OUT = join(ROOT, "docs/guide/images");
const PORT = Number(process.env.GUIDE_SCREENSHOT_PORT ?? 5199);
const URL = `http://localhost:${PORT}/`;
const VIEWPORT = { width: 1440, height: 900 };
/** Time for the demo's transcripts, status icons and animations to settle. */
const SETTLE_MS = 2500;

/**
 * Each shot: the file name (the pages link to these names) and what to open.
 * `actions` are app action ids fired through the Keymap's `triggerAction`,
 * the same path a shortcut takes, so a shot never depends on the key.
 * `run` is then run in the page, `until` is waited for (an expression in
 * the page), and `wait` overrides how long the view then settles. `clip`
 * returns the part of the page to keep, for a picture of a detail.
 */
const noText = (text) => `!document.body.innerText.toLowerCase().includes(${JSON.stringify(text.toLowerCase())})`;
const SHOTS = [
	{ name: "workspace", actions: [] },
	// The console gathers its tiles before it draws them, one batch per
	// smooth stretch of frames, and headless WebKit draws one frame a second.
	{ name: "fleet-console", actions: ["toggle-fleet-console"], until: noText("Gathering") },
	// A first visit asks which Agent is the Orchestrator: answer as the
	// picker's button does.
	{
		name: "orchestrator",
		actions: ["toggle-orchestrator-view"],
		run: async () => (await import("/src/lib/orchestratorSession.ts")).pickOrchestratorAgent("claude"),
		wait: 8000,
	},
	{
		name: "subagents",
		actions: [],
		clip: () => {
			const shown = [...document.querySelectorAll('[data-testid="agent-row"]')].slice(0, 3);
			// The Orchestrator's row above them can push the last one off screen.
			shown[2].scrollIntoView({ block: "end" });
			const rows = shown.map((e) => e.getBoundingClientRect());
			const x = Math.min(...rows.map((r) => r.left)) - 8;
			// Ordinary Agents: the Orchestrator does not run in the demo, and its
			// dimmed row is no agent-row. From the Workspace name above the first.
			const y = rows[0].top - 20;
			return {
				x,
				y,
				width: Math.max(...rows.map((r) => r.right)) + 8 - x,
				height: rows[rows.length - 1].bottom + 8 - y,
			};
		},
	},
	{ name: "git-changes", actions: ["toggle-right-sidebar-git"] },
	{ name: "navigator", actions: ["open-navigator"] },
	{ name: "new-task", actions: ["new-task"] },
	{ name: "repeating-tasks", actions: ["toggle-repeating-tasks"] },
	// The overlay with a Statistics filter on: Claude Code only.
	{
		name: "statistics",
		actions: ["toggle-statistics-overlay"],
		run: async () => (await import("/src/stores/telemetryStore.ts")).useTelemetryStore.getState().setAgentIds(["claude"]),
	},
];

function startDemo() {
	const vite = spawn(
		join(ROOT, "node_modules/.bin/vite"),
		["--port", String(PORT), "--strictPort"],
		{
			cwd: ROOT,
			env: { ...process.env, VITE_ABUNDIO_DEMO: "true" },
			stdio: ["ignore", "pipe", "pipe"],
		},
	);
	const ready = new Promise((resolve, reject) => {
		const timer = setTimeout(
			() => reject(new Error("The demo did not start within 60 s.")),
			60_000,
		);
		const onData = (chunk) => {
			if (String(chunk).includes(`localhost:${PORT}`)) {
				clearTimeout(timer);
				resolve();
			}
		};
		vite.stdout.on("data", onData);
		vite.stderr.on("data", (c) => process.stderr.write(c));
		vite.on("exit", (code) => {
			clearTimeout(timer);
			reject(new Error(`Vite exited early (code ${code}).`));
		});
	});
	return { vite, ready };
}

async function openApp(page) {
	try {
		await page.goto(URL, { waitUntil: "load", timeout: 120_000 });
	} catch (e) {
		// Vite reloads the page once when it has optimised a new dependency;
		// that reload is the navigation we wanted, so wait for it instead.
		if (!String(e.message).includes("interrupted by another navigation")) throw e;
		await page.waitForLoadState("load");
	}
	// The demo opens its Workspaces once they have loaded; wait for a pane.
	// Hidden terminals of other Tabs are in the page too, so wait for one
	// that is actually on screen.
	await page.waitForFunction(
		() => [...document.querySelectorAll(".xterm")].some((e) => e.getBoundingClientRect().width > 0),
		null,
		{ timeout: 60_000 },
	);
	await page.waitForTimeout(SETTLE_MS);
}

async function fire(page, actions) {
	for (const action of actions) {
		await page.evaluate(async (a) => {
			// Vite serves the module instance the app itself uses.
			const kb = await import("/src/lib/keybindings.ts");
			kb.triggerAction(a);
		}, action);
		await page.waitForTimeout(400);
	}
}

async function main() {
	const only = new Set(process.argv.slice(2));
	const shots = only.size ? SHOTS.filter((s) => only.has(s.name)) : SHOTS;
	const unknown = [...only].filter((n) => !SHOTS.some((s) => s.name === n));
	if (unknown.length) {
		console.error(
			`Unknown shot(s): ${unknown.join(", ")}. Known: ${SHOTS.map((s) => s.name).join(", ")}`,
		);
		process.exit(1);
	}
	mkdirSync(OUT, { recursive: true });

	const { vite, ready } = startDemo();
	let browser;
	try {
		await ready;
		browser = await webkit.launch();
		for (const shot of shots) {
			// A fresh context per shot: the app remembers views in its
			// storage, and one shot's open panel must not leak into the next.
			const context = await browser.newContext({
				viewport: VIEWPORT,
				// Sharp on a high-density screen, without multi-megabyte files.
				deviceScaleFactor: 1.5,
				colorScheme: "dark",
			});
			const page = await context.newPage();
			await openApp(page);
			await fire(page, shot.actions);
			if (shot.run) await page.evaluate(shot.run);
			if (shot.until) await page.waitForFunction(shot.until, null, { timeout: 120_000 });
			await page.waitForTimeout(shot.wait ?? SETTLE_MS);
			const file = join(OUT, `${shot.name}.png`);
			const clip = shot.clip ? await page.evaluate(shot.clip) : undefined;
			await page.screenshot({ path: file, clip });
			console.log(`saved ${file.slice(ROOT.length + 1)}`);
			await context.close();
		}
	} finally {
		await browser?.close();
		vite.kill();
	}
}

main().catch((e) => {
	console.error(e.message ?? e);
	if (String(e.message).includes("Executable doesn't exist"))
		console.error("Run `npx playwright install webkit` once, then try again.");
	process.exit(1);
});

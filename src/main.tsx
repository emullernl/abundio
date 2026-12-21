import React from "react";
import ReactDOM from "react-dom/client";
import { App } from "./App";
import { WebLoginGate } from "./components/WebLoginGate";
import { FileWindowApp } from "./FileWindowApp";
import { currentWindowLabel } from "./lib/appWindow";
import { isDemoMode } from "./lib/demo";
import { disableNativeTextAssist } from "./lib/disableNativeTextAssist";
import { hostsApi } from "./lib/ipc";
import { initNotificationListener } from "./lib/notificationRouter";
import { primaryFontFamily } from "./lib/terminalManager";
import { SettingsApp, setupCrossWindowSync } from "./SettingsApp";
import "./lib/windowFocus";
import { isWebMode } from "./lib/webMode";
import "./styles/globals.css";

// A development console helper: put this Window on an Abundio server by
// hand, then reload it. The app itself uses File ▸ Open Remote Profile.
//   await __abundioHost.connect("box", { kind: "ssh", destination: "localhost" })
//   await __abundioHost.bind("box"); location.reload()
if (import.meta.env.DEV && !isDemoMode()) {
	(window as unknown as { __abundioHost: typeof hostsApi }).__abundioHost =
		hostsApi;
}

// The cross-window settings bridge runs in every window (App and Settings) so
// theme/font changes propagate live. Registered explicitly here — once per
// window — rather than as a module-eval side effect. (See SettingsApp.tsx.)
setupCrossWindowSync();

// macOS auto-capitalizes / autocorrects text fields unless each one opts out.
// Stamp the opt-out attributes globally on focus instead of per component.
disableNativeTextAssist();

// In a real build the label decides. In `pnpm demo:web` there is no Tauri
// window, so `currentWindowLabel()` always answers "main" and the Settings
// window is unreachable — `?window=settings` opens it there. Demo-gated: the
// query string must never be able to reroute a real window.
const IS_SETTINGS_WINDOW =
	currentWindowLabel() === "settings" ||
	((isDemoMode() || isWebMode()) &&
		new URLSearchParams(window.location.search).get("window") === "settings");

// A File window (ADR-0046). Same reasoning as Settings: no Workspaces,
// PTYs or notification routing of its own. Never reachable in the browser
// demo, where every label reads "main".
const IS_FILE_WINDOW = currentWindowLabel().startsWith("md-");

// The settings window doesn't need the workspace notification router — it
// has no workspaces / PTYs / notification routing of its own.
if (!isWebMode() && !IS_SETTINGS_WINDOW && !IS_FILE_WINDOW) {
	initNotificationListener();
}

// Probe only the main window. `!IS_SETTINGS_WINDOW` is also true for every
// `window-*` profile window, so gating on it would fan out a capture request
// per restored window on a multi-window launch (windows.json restoration).
// Skipped in the browser demo: there is no WKWebView TCC prompt to trigger,
// and the denial would just be console noise.
if (currentWindowLabel() === "main" && !isDemoMode() && !isWebMode()) {
	probeMicrophoneAccess();
}

// Diagnostic probe: on app start, ask for microphone access so macOS shows its
// one-time TCC permission prompt (and so we can see, in the console, exactly
// where the chain breaks). `navigator.mediaDevices` is `undefined` in a
// WKWebView that isn't a secure context — surfaced separately from a denial so
// the two failure modes don't get confused. Stops the track immediately; we
// only want to trigger the prompt, not keep the mic open.
function probeMicrophoneAccess(): void {
	if (!navigator.mediaDevices?.getUserMedia) {
		console.error(
			"[mic-probe] navigator.mediaDevices.getUserMedia is unavailable — " +
				"webview is not a secure context (no NSMicrophoneUsageDescription " +
				"reached, or custom protocol not treated as secure).",
		);
		return;
	}
	navigator.mediaDevices
		.getUserMedia({ audio: true })
		.then((stream) => {
			console.log("[mic-probe] microphone access granted");
			for (const track of stream.getTracks()) track.stop();
		})
		.catch((err) => {
			console.error(
				`[mic-probe] microphone access denied or error: ${err?.name ?? "Error"}: ${err?.message ?? err}`,
			);
		});
}

// Pause all CSS animations when the app is hidden to reduce GPU usage.
document.addEventListener("visibilitychange", () => {
	document.documentElement.classList.toggle("app-hidden", document.hidden);
});

// Block React render until the configured terminal font is fully loaded.
// createTerminal() also has its own preload as a safety net, but loading the
// font here means the very first paint of every terminal already has correct
// glyphs in the WebGL atlas — no flicker.
async function preloadTerminalFont(): Promise<void> {
	let fontFamily = "JetBrainsMonoNL Nerd Font Mono";
	let fontSize = 14;
	try {
		const raw = localStorage.getItem("abundio-settings");
		if (raw) {
			const parsed = JSON.parse(raw);
			const stored = parsed?.state?.terminalFontFamily;
			if (typeof stored === "string") {
				const primary = primaryFontFamily(stored);
				if (primary) fontFamily = primary;
			}
			if (typeof parsed?.state?.fontSize === "number") {
				fontSize = parsed.state.fontSize;
			}
		}
	} catch {
		// Fall back to defaults
	}
	// Quote the family to avoid the , monospace fallback ever short-circuiting
	// FontFaceSet.load (monospace is always loadable, so a comma list returns
	// immediately without actually fetching the bundled @font-face .ttf).
	const spec = `${fontSize}px "${fontFamily}"`;
	// 3s safety net so a totally broken environment can't wedge startup forever.
	// createTerminal()'s own preload is the real safety net for individual panes.
	await Promise.race([
		Promise.all([
			document.fonts.load(spec),
			document.fonts.load(`bold ${spec}`),
			document.fonts.load(`italic ${spec}`),
		]),
		new Promise((r) => setTimeout(r, 3000)),
	]).catch(() => {});
}

function renderRoot() {
	const root = ReactDOM.createRoot(
		document.getElementById("root") as HTMLElement,
	);
	const app = IS_SETTINGS_WINDOW ? (
		<SettingsApp />
	) : IS_FILE_WINDOW ? (
		<FileWindowApp />
	) : (
		<App />
	);
	root.render(
		<React.StrictMode>
			{isWebMode() ? <WebLoginGate>{app}</WebLoginGate> : app}
		</React.StrictMode>,
	);
}

if (IS_SETTINGS_WINDOW || IS_FILE_WINDOW) {
	// Settings and File windows don't render terminals — skip the
	// heavyweight font preload and mount immediately.
	renderRoot();
} else {
	preloadTerminalFont().finally(renderRoot);
}

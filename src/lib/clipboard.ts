import {
	readText as tauriReadText,
	writeText as tauriWriteText,
} from "@tauri-apps/plugin-clipboard-manager";
import { isDemoMode } from "./demo";
import { isWebMode } from "./webMode";

// WebKitGTK (Linux) gates `navigator.clipboard.readText()` behind permission /
// user-gesture checks that the Tauri webview doesn't satisfy, so right-click
// Paste silently read nothing. Route clipboard access through the Tauri
// clipboard-manager plugin, which uses native APIs and works across platforms.
// Demo and Web mode have no Tauri runtime, so use the browser API there.

export async function readClipboardText(): Promise<string> {
	if (isDemoMode() || isWebMode()) {
		try {
			return await navigator.clipboard.readText();
		} catch {
			return "";
		}
	}
	return (await tauriReadText()) ?? "";
}

export async function writeClipboardText(text: string): Promise<void> {
	if (isDemoMode() || isWebMode()) {
		try {
			await navigator.clipboard.writeText(text);
		} catch {
			// Clipboard write may be blocked without a user gesture.
		}
		return;
	}
	await tauriWriteText(text);
}

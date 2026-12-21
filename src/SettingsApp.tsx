import { useEffect } from "react";
import { SettingsPanel } from "./components/SettingsPanel";
import { SshPromptHost } from "./components/SshPromptDialog";
import { Titlebar } from "./components/Titlebar";
import { useSystemReduceTransparency } from "./hooks/useSystemReduceTransparency";
import { appWindow, currentWindowLabel } from "./lib/appWindow";
import { startHostSettingsMirror } from "./lib/hostSettingsMirror";
import { emit, listen, profiles as profilesApi, updates } from "./lib/ipc";
import { broadcastSliceOf } from "./lib/settingsBroadcast";
import { isWebMode } from "./lib/webMode";
import { useProfileStore } from "./stores/profileStore";
import {
	usePromptActionStore,
	watchPromptActions,
} from "./stores/promptActionStore";
import {
	initialSettingsHost,
	startSettingsHostSync,
	useSettingsHostStore,
} from "./stores/settingsHostStore";
import { useSettingsStore } from "./stores/settingsStore";
import { useUpdateStore } from "./stores/updateStore";

/**
 * Root component for the singleton Settings window (label="settings").
 *
 * Renders only the SettingsPanel — no sidebar, no workspaces, no PTYs. The
 * window's title bar uses the same Overlay chrome as profile windows so the
 * native traffic lights float over a `bg-secondary` strip.
 *
 * Cross-window settings sync is handled by `setupCrossWindowSync` at the bottom
 * of this file — it uses Tauri events in the desktop app and browser storage
 * events in Web mode.
 */
export function SettingsApp() {
	useSystemReduceTransparency();
	// The Host the per-Host sections edit (ADR-0064): the opening Window's.
	useEffect(() => {
		startSettingsHostSync();
		useSettingsHostStore
			.getState()
			.pick(initialSettingsHost(window.location.search));
		return startHostSettingsMirror();
	}, []);
	// Load the profile list so the Profiles section in SettingsPanel has
	// data to render. The settings window has NO active profile of its own
	// — calling profileStore.loadProfiles() would reconcile-and-push an
	// activeProfileId, registering this window as an owner of (typically)
	// the first profile and conflicting with the main window. So we hit
	// the IPC directly here: fetch the list, write it into the store,
	// fetch the ownership map for "Open in another window" tooltips.
	useEffect(() => {
		(async () => {
			try {
				const list = await profilesApi.list();
				useProfileStore.setState({
					profiles: list,
					profilesLoaded: true,
					activeProfileId: null,
				});
			} catch {
				/* ignore */
			}
			useProfileStore
				.getState()
				.refreshOwnershipMap()
				.catch(() => {});
		})();
	}, []);

	// Keep this window's view of the world live: profile list changes (via
	// any window's create/rename/delete) and ownership map changes (a new
	// profile window opening, a profile window closing) need to push fresh
	// data into the settings window's stores so the Profiles section and
	// delete-confirm message reflect reality.

	// Prompt actions live in SQLite, not settingsStore (ADR-0039), so each root
	// loads them itself and subscribes to the payload-free change broadcast.
	// Tauri events do not propagate between webview roots, so App and
	// SettingsApp each need their own listener.
	useEffect(() => {
		void usePromptActionStore.getState().load();
		const unwatch = watchPromptActions();
		return () => {
			unwatch.then((fn) => fn()).catch(() => {});
		};
	}, []);

	useEffect(() => {
		const unlistenOwnership = listen("profile-ownership-changed", () => {
			useProfileStore
				.getState()
				.refreshOwnershipMap()
				.catch(() => {});
		});
		const unlistenProfiles = listen("profiles-changed", () => {
			useProfileStore
				.getState()
				.refreshProfiles()
				.catch(() => {});
		});
		return () => {
			unlistenOwnership.then((fn) => fn()).catch(() => {});
			unlistenProfiles.then((fn) => fn()).catch(() => {});
		};
	}, []);

	// Keep the Updates section current while Settings stays open: Rust says
	// when what it holds changes (a background check found a newer release, a
	// download finished in another Window). Settings only — Profile windows'
	// prompt follows `update-available`, which reaches one Window by design.
	useEffect(() => {
		const unlisten = updates.onStateChanged(() => {
			useUpdateStore
				.getState()
				.hydrate({ respectSuppression: false })
				.catch(() => {});
		});
		return () => {
			unlisten.then((fn) => fn()).catch(() => {});
		};
	}, []);

	function handleClose() {
		appWindow()
			?.close()
			.catch(() => {});
	}

	return (
		<>
			<Titlebar title="Settings" />
			<div
				style={{
					position: "fixed",
					top: 28,
					left: 0,
					right: 0,
					bottom: 0,
					display: "flex",
				}}
			>
				<SettingsPanel onClose={handleClose} />
			</div>
			{/* What ssh asks while Settings ▸ Hosts checks or installs a Host. */}
			<SshPromptHost />
		</>
	);
}

/**
 * Cross-window settings sync via Tauri events.
 *
 * The browser-native `storage` event is documented to fire across same-origin
 * browsing contexts, but in practice on Tauri 2 (WKWebView on macOS) it
 * doesn't propagate reliably between WebviewWindows. So we use Tauri's own
 * event system instead.
 *
 * The bridge is SYMMETRIC — every window both publishes and applies changes:
 * - Each window subscribes to its own zustand store and, on every change to the
 *   broadcast slice, emits `settings-store-changed` to all windows.
 * - Each window listens for that event, writes the payload into THIS window's
 *   localStorage in the shape zustand's `persist` middleware expects (other
 *   windows can't read our localStorage — Tauri 2 isolates it per WKWebView on
 *   macOS, so the data rides in the payload), then calls `rehydrate()`. The
 *   store's `onRehydrateStorage` hook re-applies theme CSS variables, xterm
 *   theme, and fonts.
 *
 * Symmetry is what lets a theme picked via the command palette (which runs in a
 * normal Profile window, not the Settings window) reach its siblings — the old
 * design only let the Settings window publish.
 *
 * `lastSerialized` breaks the echo loop. Tauri's `emit` also delivers to the
 * emitting window, and an applied change triggers rehydrate → store update →
 * our own subscribe. We compare a CANONICAL fingerprint produced by
 * `stableStringify` (recursive key sort) rather than `JSON.stringify`: Tauri
 * round-trips payloads through serde_json, which re-orders object keys
 * alphabetically — including the keys INSIDE each agent object. A key-order-
 * sensitive comparison would never match what we sent (locally rebuilt in
 * insertion order by `mergeAgentsWithBuiltins`), so the fingerprint would
 * flip-flop and the self-echo would spin forever, freezing the UI.
 *
 * Exposed as an explicit, idempotent setup function (called once per window
 * from main.tsx) rather than a module-eval side effect, so the registration is
 * observable and repeated imports (HMR / tests importing this module) don't
 * fan out duplicate subscribers and listeners. Web mode uses the browser
 * storage event; desktop windows use Tauri events.
 */
let crossWindowSyncInstalled = false;
export function setupCrossWindowSync(): void {
	if (typeof window === "undefined" || crossWindowSyncInstalled) return;
	crossWindowSyncInstalled = true;
	if (isWebMode()) {
		window.addEventListener("storage", (event) => {
			if (event.key === "abundio-settings") {
				useSettingsStore.persist.rehydrate();
			}
		});
		return;
	}
	// The slice is DERIVED from the store's persisted keys minus an explicit
	// denylist (see lib/settingsBroadcast.ts) rather than hand-listed here. A
	// hand-list fails closed — three settings silently stopped propagating
	// because nobody remembered to add them — whereas a denylist fails open.
	//
	// Update suppression (`skippedUpdateVersion` / `updateSnoozedUntil`) rides
	// along: skipping or snoozing in one Window must reach the others, since the
	// Rust check emits the prompt to the focused Window only. See ADR-0014.
	const sliceOf = broadcastSliceOf;
	// Fully order-independent serialization: sorts object keys recursively so a
	// payload that round-tripped through serde_json (alphabetized keys, incl.
	// inside agent objects) fingerprints identically to the locally-built slice.
	const stableStringify = (value: unknown): string => {
		if (Array.isArray(value)) {
			return `[${value.map(stableStringify).join(",")}]`;
		}
		if (value && typeof value === "object") {
			const obj = value as Record<string, unknown>;
			return `{${Object.keys(obj)
				.sort()
				.map((k) => `${JSON.stringify(k)}:${stableStringify(obj[k])}`)
				.join(",")}}`;
		}
		return JSON.stringify(value) ?? "null";
	};
	const canonical = (slice: Record<string, unknown>) => stableStringify(slice);

	let lastSerialized = "";

	// Publish local changes to every window.
	useSettingsStore.subscribe((state) => {
		const slice = sliceOf(state as unknown as Record<string, unknown>);
		const json = canonical(slice);
		if (json === lastSerialized) return;
		lastSerialized = json;
		emit("settings-store-changed", slice).catch(() => {});
	});

	// A Window that just opened asks for the current settings: its webview's
	// localStorage may be empty or stale (isolated per WKWebView). Every other
	// Window answers with its slice; the asker never answers itself, or its
	// stale copy would reach everyone else.
	const self = currentWindowLabel();
	listen<{ from?: string }>("settings-store-request", (event) => {
		if (event.payload?.from === self) return;
		const slice = sliceOf(
			useSettingsStore.getState() as unknown as Record<string, unknown>,
		);
		emit("settings-store-changed", slice).catch(() => {});
	}).catch(() => {});

	// Apply changes broadcast by any window (including our own echo, which the
	// canonical guard short-circuits).
	listen<Record<string, unknown>>("settings-store-changed", (event) => {
		const partial = event.payload;
		if (!partial || typeof partial !== "object") return;
		// Only this computer's Windows change its settings, never a Host
		// (ADR-0065; the desktop drops such events, this is a second guard).
		if ("fromHost" in partial) return;
		const json = canonical(sliceOf(partial));
		if (json === lastSerialized) return;
		// Record BEFORE rehydrate so the resulting store update doesn't echo.
		lastSerialized = json;
		try {
			// MERGE the incoming slice into this Window's existing persisted state
			// rather than replacing it — otherwise every non-synced key (skipped
			// update version, sidebar widths, shell path, …) is dropped from
			// localStorage and reset to defaults on the next launch. Preserve the
			// stored persist version so rehydrate doesn't re-run migrations; fall
			// back to the store's current version (never a literal that could
			// drift from the persist config) when nothing is stored yet.
			const raw = localStorage.getItem("abundio-settings");
			const existing = raw ? JSON.parse(raw) : {};
			const prevState =
				existing?.state && typeof existing.state === "object"
					? existing.state
					: {};
			const version =
				typeof existing?.version === "number"
					? existing.version
					: (useSettingsStore.persist.getOptions().version ?? 0);
			localStorage.setItem(
				"abundio-settings",
				JSON.stringify({ state: { ...prevState, ...partial }, version }),
			);
		} catch {
			// localStorage read/write failure — best effort, rehydrate may
			// pick up stale data but at least won't crash.
		}
		useSettingsStore.persist.rehydrate();
	}).catch(() => {});
}

/** Asks the other Windows for the current settings. A newly opened auxiliary
 *  Window calls this once, after `setupCrossWindowSync`. */
export function requestSettingsSnapshot(): void {
	emit("settings-store-request", { from: currentWindowLabel() }).catch(
		() => {},
	);
}

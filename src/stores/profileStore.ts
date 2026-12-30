import { create } from "zustand";
import { appWindow } from "../lib/appWindow";
import { setOwnHost } from "../lib/hostRouting";
import {
	hostsApi,
	profiles as profilesApi,
	type RemoteBinding,
	windowSession,
} from "../lib/ipc";
import { clearKept } from "../lib/keptWorkspaces";
import type { Profile } from "../lib/types";
import { DEFAULT_PROFILE_ID } from "../lib/types";
// Static cycle with workspaceStore / ptyActivityStore: both import
// `fallbackProfileId` / `currentNotificationTitle` from this module, and we
// import their stores here. ES-module live bindings make the cycle benign
// because all cross-store references are used inside function bodies, never
// at module top-level — by the time `switchProfile` runs, every module has
// finished initializing. Previously these were dynamic imports for that
// reason, but they triggered Rolldown's INEFFECTIVE_DYNAMIC_IMPORT warning
// (the modules are statically imported elsewhere, so the dynamic version
// wasn't actually splitting any chunks).
import { usePtyActivityStore } from "./ptyActivityStore";
import { beginOpenedRestore, useWorkspaceStore } from "./workspaceStore";

/** Window-title format — must match `window_title_for` on the Rust side
 *  (window_management.rs). Also used as the notification title (see
 *  `currentNotificationTitle`) so the OS-level identification of any Abundio
 *  notification carries the same profile context as the window it came from. */
export function profileQualifiedTitle(profileName: string): string {
	const remote = useProfileStore.getState().remote;
	// A Remote profile names its Host (`remote_windows::title_for`).
	return remote
		? `Abundio - ${profileName} profile ☁ ${remote.hostName}`
		: `Abundio - ${profileName} profile`;
}

function applyWindowTitle(profileName: string | null): void {
	if (!profileName) return;
	// No-op outside Tauri (jsdom tests, the browser demo) — there is no OS
	// window to title.
	// `?.` on the method too: unit tests stub `getCurrentWindow` with just a
	// label, so the object exists but the method may not.
	appWindow()
		?.setTitle?.(profileQualifiedTitle(profileName))
		?.catch?.(() => {});
}

/** Returns the notification-bar title to use for this Window's notifications.
 *  Falls back to plain "Abundio" only when the profile name isn't resolvable
 *  yet (very early startup before profiles loaded). */
export function currentNotificationTitle(): string {
	const state = useProfileStore.getState();
	const active = state.profiles.find((p) => p.id === state.activeProfileId);
	return active ? profileQualifiedTitle(active.name) : "Abundio";
}

interface ProfileState {
	profiles: Profile[];
	activeProfileId: string | null;
	profilesLoaded: boolean;
	/** profileId → windowLabel for every Profile currently owned by some
	 *  Window in this app process. The current window's profile is also in
	 *  this map (mapped to its own label). Refreshed on the
	 *  `profile-ownership-changed` Tauri event. */
	ownershipMap: Record<string, string>;
	/** Set when this Window shows a **Remote profile** (phase 7d): its Host,
	 *  and the Profile there. Its Profiles are the Host's, never claimed in
	 *  the local Window ↔ Profile map. */
	remote: RemoteBinding | null;
	/** Why the Host's Profiles could not be read (not connected yet). */
	remoteError: string | null;

	loadProfiles: () => Promise<void>;
	/** Pulls the latest profile list from Rust and re-applies this window's
	 *  title from the (possibly renamed) active profile's name. Called from
	 *  every root on the `profiles-changed` Tauri event so a rename in one
	 *  window updates the title chrome of the window that owns the profile. */
	refreshProfiles: () => Promise<void>;
	createProfile: (name: string) => Promise<Profile>;
	renameProfile: (id: string, name: string) => Promise<void>;
	deleteProfile: (id: string) => Promise<void>;
	reorderProfiles: (ids: string[]) => Promise<void>;

	/** Refresh the ownership map from Rust. Called on startup and on every
	 *  `profile-ownership-changed` event. */
	refreshOwnershipMap: () => Promise<void>;

	/** Set the active profile id locally and notify Rust for native-menu sync.
	 *  Does NOT trigger workspace reloading or close-opened-workspaces — that
	 *  is the responsibility of the caller (see switchProfile). */
	setActiveProfileIdLocal: (id: string | null) => Promise<void>;

	/** Switches *this window* to the given profile: claims it in Rust, closes
	 *  any opened workspaces, swaps activeProfileId, reloads workspaces. A no-op
	 *  when another Window already owns the profile (Rust refuses the claim). Callers
	 *  should show a confirm dialog first when Opened workspaces exist — see
	 *  requestSwitchProfile. */
	switchProfile: (id: string) => Promise<void>;

	getActiveProfile: () => Profile | undefined;
}

export const useProfileStore = create<ProfileState>((set, get) => ({
	profiles: [],
	activeProfileId: null,
	profilesLoaded: false,
	ownershipMap: {},
	remote: null,
	remoteError: null,

	loadProfiles: async () => {
		const remote = await hostsApi.remoteProfileForWindow().catch(() => null);
		if (remote) {
			await loadRemote(remote);
			return;
		}
		const list = await profilesApi.list();
		set({ profiles: list, profilesLoaded: true });

		// The Rust side seeds this window's profile during app setup (from
		// windows.json or the first-profile fallback). Pull it down so this
		// frontend store reflects the canonical value.
		const fromRust = await profilesApi
			.getActiveProfileForWindow()
			.catch(() => null);

		// Reconcile: if Rust has an id for us, use it; otherwise fall back to
		// the first unowned profile and push it back to Rust.
		const ownership = await profilesApi.getOwnershipMap().catch(() => ({}));
		set({ ownershipMap: ownership });

		let next: string | null = fromRust;
		const valid = next && list.some((p) => p.id === next);
		if (!valid) {
			// Either the Rust seed pointed at a profile that no longer exists,
			// or there was no seed. Pick the first profile not owned by another
			// window. Exclude our own window's entry from the "owned" set since
			// any id we hold here is the stale value we're about to overwrite.
			// `null` outside Tauri — no label to exclude.
			const ownLabel = appWindow()?.label ?? null;
			const ownedByOthers = new Set(
				Object.entries(ownership)
					.filter(([_pid, label]) => label !== ownLabel)
					.map(([pid]) => pid),
			);
			next =
				list.find((p) => !ownedByOthers.has(p.id))?.id ?? list[0]?.id ?? null;
		}

		set({ activeProfileId: next });
		await profilesApi.setActiveProfileId(next).catch(() => {});

		// Sync the window title to the active profile's name. The Rust side
		// already set this at spawn time; we re-apply here for two reasons:
		// (a) the main window is spawned by tauri.conf.json with a static
		// title BEFORE this loadProfiles call resolves, so it may still show
		// the conf title on first paint; (b) frontend-driven renames need
		// the frontend to be the source of truth.
		const activeProfile = list.find((p) => p.id === next);
		applyWindowTitle(activeProfile?.name ?? null);
	},

	refreshProfiles: async () => {
		const list = await (get().remote
			? hostsApi.serverProfiles()
			: profilesApi.list()
		).catch(() => null);
		if (!list) return;
		set({ profiles: list });
		const activeId = get().activeProfileId;
		const active = list.find((p) => p.id === activeId);
		applyWindowTitle(active?.name ?? null);
	},

	createProfile: async (name: string) => {
		const profile = await profilesApi.create(name);
		set((s) => ({ profiles: [...s.profiles, profile] }));
		return profile;
	},

	renameProfile: async (id, name) => {
		await profilesApi.update(id, { name });
		set((s) => ({
			profiles: s.profiles.map((p) => (p.id === id ? { ...p, name } : p)),
		}));
		// If the renamed profile is the active one for this window, update
		// the window title immediately.
		if (get().activeProfileId === id) {
			applyWindowTitle(name);
		}
	},

	deleteProfile: async (id) => {
		await profilesApi.delete(id);
		set((s) => ({ profiles: s.profiles.filter((p) => p.id !== id) }));
	},

	reorderProfiles: async (ids) => {
		const byId = new Map(get().profiles.map((p) => [p.id, p]));
		const reordered = ids
			.map((id) => byId.get(id))
			.filter((p): p is Profile => p !== undefined);
		set({ profiles: reordered });
		await profilesApi.reorder(ids).catch(() => {});
	},

	refreshOwnershipMap: async () => {
		const ownership = await profilesApi.getOwnershipMap().catch(() => ({}));
		set({ ownershipMap: ownership });
	},

	setActiveProfileIdLocal: async (id) => {
		if (get().activeProfileId === id) return;
		set({ activeProfileId: id });
		await profilesApi.setActiveProfileId(id).catch(() => {});
	},

	switchProfile: async (id: string) => {
		const { activeProfileId } = get();
		if (id === activeProfileId && !get().remote) return;
		// A Remote profile's Window stays on its Host: a local Profile opens
		// in its own Window (or the one showing it comes forward).
		if (get().remote) {
			await get().refreshOwnershipMap();
			const owner = get().ownershipMap[id];
			if (owner) await windowSession.focus(owner).catch(() => {});
			else await profilesApi.openWindowWithProfile(id).catch(() => {});
			return;
		}

		// Claim the profile in Rust *before* closing anything. Rust refuses it
		// when another Window already owns it (e.g. that Window switched first
		// while this one's confirm dialog was up); stop here with this Window's
		// workspaces untouched rather than show a Profile twice, and bring the
		// owning Window forward so the click visibly did something. Any other
		// failure is not a conflict: log and rethrow rather than leave the click
		// silently dead.
		try {
			await profilesApi.setActiveProfileId(id);
		} catch (err) {
			await get().refreshOwnershipMap();
			const owner = get().ownershipMap[id];
			const ownLabel = appWindow()?.label ?? null;
			if (owner && owner !== ownLabel) {
				await windowSession.focus(owner).catch(() => {});
				return;
			}
			console.error("[abundio] profile claim failed", err);
			throw err;
		}

		const openedIds = Array.from(
			usePtyActivityStore.getState().openedWorkspaceIds,
		);
		const wsStore = useWorkspaceStore.getState();
		// They close here and the new Profile's open at the end of its load.
		const endRestore = beginOpenedRestore();
		for (const wid of openedIds) {
			// A Joined profile's Workspace is not closed: its Agents keep
			// working on its Host, and the joins reload below only stop
			// showing it (phase 10).
			if (wsStore.workspaces.find((w) => w.id === wid)?.joined) continue;
			// Kept on the old Profile's restore list: it reopens when that
			// Profile is opened again (ADR-0052).
			await wsStore.closeWorkspace(wid, { forget: false }).catch(() => {});
		}
		// What this Window closed while another kept it running belonged to
		// the old Profile; its next load reads whether those still run.
		clearKept();

		set({ activeProfileId: id });
		try {
			await useWorkspaceStore.getState().loadWorkspaces();
		} finally {
			// The load ends its own; this is for one that failed before that.
			endRestore();
		}
		// And the new Profile's Joined profiles (phase 10).
		void import("./joinedStore").then((m) =>
			m.useJoinedStore.getState().loadJoined(),
		);

		// Re-sync the window title to the new active profile.
		const newActive = get().profiles.find((p) => p.id === id);
		applyWindowTitle(newActive?.name ?? null);
	},

	getActiveProfile: () => {
		const { profiles, activeProfileId } = get();
		return profiles.find((p) => p.id === activeProfileId);
	},
}));

/** Load this remote Window's Profiles from its Host. Until the Host is
 *  connected (at app start it connects in the background) the Window shows
 *  its Remote profile with no Workspaces and loads again once it is. */
async function loadRemote(remote: RemoteBinding): Promise<void> {
	useProfileStore.setState({ remote, activeProfileId: remote.profileId });
	try {
		const list = await hostsApi.serverProfiles();
		useProfileStore.setState({
			profiles: list,
			profilesLoaded: true,
			remoteError: null,
		});
		await hostsApi.setClientProfile(remote.profileId).catch(() => {});
		const name = list.find((p) => p.id === remote.profileId)?.name;
		applyWindowTitle(name ?? remote.profileName);
	} catch (e) {
		useProfileStore.setState({
			profiles: [],
			profilesLoaded: true,
			remoteError: String(e),
		});
		applyWindowTitle(remote.profileName);
		// Loaded again once the Host connects (`RemoteHostBanner`).
	}
}

/** Initial fallback profile id used before profilesLoaded — kept for tests
 *  and the brief window-startup gap where workspaceStore may need *some*
 *  profile_id. In production, profileStore.loadProfiles() resolves first. */
export function fallbackProfileId(): string {
	return useProfileStore.getState().activeProfileId ?? DEFAULT_PROFILE_ID;
}

// Which backend this Window's own is, for checking where events come from
// (ADR-0065).
useProfileStore.subscribe((s, prev) => {
	if (s.remote !== prev.remote) setOwnHost(s.remote?.hostId ?? null);
});

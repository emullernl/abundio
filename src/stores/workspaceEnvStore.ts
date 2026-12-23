// Per-Workspace Environment Bundles: bundle list, variable metadata, and the
// single revealed plaintext slot.
//
// PLAINTEXT INVARIANT: this store holds at most ONE decrypted value at a time,
// in `revealed`. That is a single slot rather than a map on purpose — it is what
// structurally prevents the settings dialog from accumulating every secret in
// the JS heap as the user clicks around. Everything else here is names, sizes
// and flags.
//
// The one partial exception is `EnvVarMeta.prefix` — four characters of each
// value, carried by `env_list` for the collapsed row (ADR-0048). It is a
// deliberate, bounded break: the full value is still only ever in `revealed`,
// and **Export** never enters this store at all, because Rust resolves and
// writes the file in one step.

import { create } from "zustand";
import type { ParsedEnvEntry } from "../lib/dotenvParse";
import { sentByOwnerOf } from "../lib/hostRouting";
import type { EnvBundleMeta, EnvInjectedSummary, EnvVarMeta } from "../lib/ipc";
import { env, listen } from "../lib/ipc";

interface RevealedValue {
	workspaceId: string;
	bundle: string;
	name: string;
	value: string;
}

interface WorkspaceEnvState {
	bundles: EnvBundleMeta[];
	vars: EnvVarMeta[];
	selectedBundle: string;
	/** Non-null when the OS credential store is unavailable, locked or denied. */
	keyError: string | null;
	bytesUsed: number;
	bytesBudget: number;
	loading: boolean;
	/** Last operation's error message, surfaced inline by the section. */
	error: string | null;

	/** The one decrypted value currently on screen. See the invariant above. */
	revealed: RevealedValue | null;

	/** Workspace ids whose INJECTED bundle changed this session — gates the
	 *  "Apply to running terminals" affordance. On-demand bundles are read fresh
	 *  on every `abundio-env` call, so they never need a restart. */
	dirtyInjected: Set<string>;

	/** Per-Workspace answer to "what does a new terminal get?", keyed by
	 *  Workspace id. `null` means injection is off. Undefined means not asked
	 *  yet. Kept outside `bundles` because the status pill needs it for the
	 *  active Workspace whether or not the settings dialog was ever opened. */
	injectedSummary: Record<string, EnvInjectedSummary | null>;

	/** Where each summarised Workspace inherits Bundles from, as last passed to
	 *  `loadInjectedSummary`. Lets an injection change fan out to the linked
	 *  worktrees it also affects. */
	summaryInheritFrom: Record<string, string | null>;

	/** Which Workspace `bundles`/`vars` currently describe. The list is a single
	 *  global slot, so "is a list loaded?" is not the same question as "is THIS
	 *  workspace's list loaded?". */
	loadedWorkspaceId: string | null;

	/** Refresh `injectedSummary` for one Workspace. Cheap and key-free. */
	loadInjectedSummary: (
		workspaceId: string,
		inheritFrom: string | null,
	) => Promise<void>;

	/** Refresh every known summary after an injection change on `changed`. */
	refreshInjectedSummaries: (changed: string) => Promise<void>;

	/** Stop injecting anything into new terminals in this Workspace. */
	clearInjected: (
		workspaceId: string,
		inheritFrom: string | null,
	) => Promise<void>;

	load: (
		workspaceId: string,
		inheritFrom: string | null,
		bundle?: string | null,
	) => Promise<void>;
	selectBundle: (
		workspaceId: string,
		inheritFrom: string | null,
		bundle: string,
	) => Promise<void>;
	reveal: (
		workspaceId: string,
		inheritFrom: string | null,
		bundle: string,
		name: string,
	) => Promise<void>;
	clearRevealed: () => void;
	upsert: (
		workspaceId: string,
		inheritFrom: string | null,
		bundle: string,
		name: string,
		value: string,
	) => Promise<boolean>;
	importMany: (
		workspaceId: string,
		inheritFrom: string | null,
		bundle: string,
		entries: ParsedEnvEntry[],
	) => Promise<boolean>;
	/** Write a Bundle to `path` as a `.env` file. Resolved and written in Rust,
	 *  so no plaintext enters this store. Resolves to null on success, or the
	 *  refusal reason — which the dialog shows inline. */
	exportBundle: (
		workspaceId: string,
		bundle: string,
		workspaceName: string,
		path: string,
	) => Promise<string | null>;
	/** `exportBundle` for a Workspace on the Host `hostId`, to a file on this
	 *  computer. */
	exportBundleHere: (
		workspaceId: string,
		bundle: string,
		workspaceName: string,
		path: string,
		hostId: string,
	) => Promise<string | null>;
	remove: (
		workspaceId: string,
		inheritFrom: string | null,
		bundle: string,
		name: string,
	) => Promise<void>;
	createBundle: (
		workspaceId: string,
		inheritFrom: string | null,
		name: string,
	) => Promise<boolean>;
	renameBundle: (
		workspaceId: string,
		inheritFrom: string | null,
		from: string,
		to: string,
	) => Promise<boolean>;
	setInjected: (
		workspaceId: string,
		inheritFrom: string | null,
		name: string,
	) => Promise<void>;
	deleteBundle: (
		workspaceId: string,
		inheritFrom: string | null,
		name: string,
	) => Promise<boolean>;
	retryKey: (workspaceId: string, inheritFrom: string | null) => Promise<void>;
	/** Drop the revealed value and any error. Called when the dialog closes. */
	reset: () => void;
	markInjectedDirty: (workspaceId: string) => void;
	/** Mark dirty only when `bundle` is the injected one — edits to an
	 *  on-demand Bundle change nothing about a running terminal. */
	markDirtyIfInjected: (workspaceId: string, bundle: string) => void;
	clearInjectedDirty: (workspaceId: string) => void;
}

const message = (e: unknown): string =>
	typeof e === "string" ? e : e instanceof Error ? e.message : String(e);

/** An export's outcome: null when written, else why it was refused. Refused
 *  exports (an unreadable row, a locked keychain) arrive with the names of
 *  what blocked them, and nothing was written. The reason is returned rather
 *  than only stored: the list that shows `error` is behind the dialog. */
async function exported(
	set: (state: { error: string | null }) => void,
	writing: Promise<string>,
): Promise<string | null> {
	const reason = await writing.then(() => null, message);
	set({ error: reason });
	return reason;
}

export const useWorkspaceEnvStore = create<WorkspaceEnvState>((set, get) => ({
	bundles: [],
	vars: [],
	selectedBundle: "default",
	keyError: null,
	bytesUsed: 0,
	bytesBudget: 0,
	loading: false,
	error: null,
	revealed: null,
	dirtyInjected: new Set<string>(),
	injectedSummary: {},
	summaryInheritFrom: {},
	loadedWorkspaceId: null,

	loadInjectedSummary: async (workspaceId, inheritFrom) => {
		// Remember where this Workspace inherits from: an injection change on a
		// main worktree has to refresh its linked worktrees too, and only the
		// caller knows that relationship.
		set((s) => ({
			summaryInheritFrom: {
				...s.summaryInheritFrom,
				[workspaceId]: inheritFrom,
			},
		}));
		try {
			const summary = await env.injectedSummary(workspaceId, inheritFrom);
			set((s) => ({
				injectedSummary: { ...s.injectedSummary, [workspaceId]: summary },
			}));
		} catch {
			// A summary is decoration, not state the app depends on — a failure
			// here must not surface as an error banner over the terminal.
		}
	},

	/** Re-fetch every summary we have ever fetched, and mark the Workspaces that
	 *  inherit from `changed` dirty as well. Injection is inherited, so a change
	 *  on a main worktree silently alters what its linked worktrees inject. */
	refreshInjectedSummaries: async (changed) => {
		const sources = { ...get().summaryInheritFrom };
		for (const [workspaceId, inheritFrom] of Object.entries(sources)) {
			if (workspaceId !== changed && inheritFrom === changed) {
				get().markInjectedDirty(workspaceId);
			}
		}
		await Promise.all(
			Object.entries(sources).map(([workspaceId, inheritFrom]) =>
				get().loadInjectedSummary(workspaceId, inheritFrom),
			),
		);
	},

	clearInjected: async (workspaceId, inheritFrom) => {
		try {
			await env.clearInjected(workspaceId);
			// Running terminals keep the environment they were spawned with.
			get().markInjectedDirty(workspaceId);
			set({ error: null });
			// Callable from the status pill with the settings dialog closed, or
			// while a dialog is open for a DIFFERENT workspace — reloading the list
			// then would overwrite that dialog's data mid-edit.
			if (get().loadedWorkspaceId === workspaceId) {
				await get().load(workspaceId, inheritFrom, get().selectedBundle);
			} else {
				await get().loadInjectedSummary(workspaceId, inheritFrom);
			}
			await get().refreshInjectedSummaries(workspaceId);
		} catch (e) {
			set({ error: message(e) });
		}
	},

	load: async (workspaceId, inheritFrom, bundle = null) => {
		set({ loading: true });
		try {
			const result = await env.list(workspaceId, inheritFrom, bundle);
			set({
				bundles: result.bundles,
				vars: result.vars,
				selectedBundle: result.selectedBundle,
				keyError: result.keyError,
				bytesUsed: result.bytesUsed,
				bytesBudget: result.bytesBudget,
				loading: false,
				loadedWorkspaceId: workspaceId,
			});
			// Every mutation funnels through `load`, so refreshing here is what
			// keeps the status pill honest without a subscription of its own.
			void get().loadInjectedSummary(workspaceId, inheritFrom);
		} catch (e) {
			set({ loading: false, error: message(e) });
		}
	},

	selectBundle: async (workspaceId, inheritFrom, bundle) => {
		// Revealing is scoped to one variable; changing bundle drops it.
		set({ revealed: null, selectedBundle: bundle });
		await get().load(workspaceId, inheritFrom, bundle);
	},

	reveal: async (workspaceId, inheritFrom, bundle, name) => {
		try {
			const value = await env.reveal(workspaceId, inheritFrom, bundle, name);
			// Assigning replaces any previously revealed value — the single-slot
			// invariant, enforced here rather than left to callers.
			set({ revealed: { workspaceId, bundle, name, value }, error: null });
		} catch (e) {
			set({ error: message(e) });
		}
	},

	clearRevealed: () => set({ revealed: null }),

	upsert: async (workspaceId, inheritFrom, bundle, name, value) => {
		try {
			await env.upsert(workspaceId, inheritFrom, bundle, name, value);
			set({ error: null });
			get().markDirtyIfInjected(workspaceId, bundle);
			await get().load(workspaceId, inheritFrom, bundle);
			return true;
		} catch (e) {
			set({ error: message(e) });
			return false;
		}
	},

	importMany: async (workspaceId, inheritFrom, bundle, entries) => {
		try {
			await env.upsertMany(workspaceId, inheritFrom, bundle, entries);
			set({ error: null });
			get().markDirtyIfInjected(workspaceId, bundle);
			await get().load(workspaceId, inheritFrom, bundle);
			return true;
		} catch (e) {
			set({ error: message(e) });
			return false;
		}
	},

	exportBundle: (workspaceId, bundle, workspaceName, path) =>
		exported(set, env.exportToPath(workspaceId, bundle, workspaceName, path)),

	exportBundleHere: (workspaceId, bundle, workspaceName, path, hostId) =>
		exported(
			set,
			env.exportToLocalPath(workspaceId, bundle, workspaceName, path, hostId),
		),

	remove: async (workspaceId, inheritFrom, bundle, name) => {
		try {
			await env.remove(workspaceId, bundle, name);
			set({ error: null, revealed: null });
			get().markDirtyIfInjected(workspaceId, bundle);
			await get().load(workspaceId, inheritFrom, bundle);
		} catch (e) {
			set({ error: message(e) });
		}
	},

	createBundle: async (workspaceId, inheritFrom, name) => {
		try {
			await env.createBundle(workspaceId, inheritFrom, name);
			set({ error: null });
			await get().load(workspaceId, inheritFrom, name);
			return true;
		} catch (e) {
			set({ error: message(e) });
			return false;
		}
	},

	renameBundle: async (workspaceId, inheritFrom, from, to) => {
		try {
			await env.renameBundle(workspaceId, from, to);
			set({ error: null, revealed: null });
			await get().load(workspaceId, inheritFrom, to);
			return true;
		} catch (e) {
			set({ error: message(e) });
			return false;
		}
	},

	setInjected: async (workspaceId, inheritFrom, name) => {
		try {
			await env.setInjected(workspaceId, inheritFrom, name);
			// Which bundle is injected changes what every new PTY receives.
			get().markInjectedDirty(workspaceId);
			set({ error: null });
			await get().load(workspaceId, inheritFrom, name);
			await get().refreshInjectedSummaries(workspaceId);
		} catch (e) {
			set({ error: message(e) });
		}
	},

	deleteBundle: async (workspaceId, inheritFrom, name) => {
		try {
			const wasInjected = get().bundles.find((b) => b.name === name)?.injected;
			await env.deleteBundle(workspaceId, name);
			if (wasInjected) get().markInjectedDirty(workspaceId);
			set({ error: null, revealed: null });
			await get().load(workspaceId, inheritFrom, null);
			if (wasInjected) await get().refreshInjectedSummaries(workspaceId);
			return true;
		} catch (e) {
			set({ error: message(e) });
			return false;
		}
	},

	retryKey: async (workspaceId, inheritFrom) => {
		try {
			await env.retryKey();
		} catch {
			// A failed retry is not an error state of its own — the reload below
			// reports whether the key is available now.
		}
		await get().load(workspaceId, inheritFrom, get().selectedBundle);
	},

	reset: () =>
		set({
			revealed: null,
			error: null,
			bundles: [],
			vars: [],
			keyError: null,
			loadedWorkspaceId: null,
		}),

	markInjectedDirty: (workspaceId) =>
		set((s) => ({ dirtyInjected: new Set(s.dirtyInjected).add(workspaceId) })),

	markDirtyIfInjected: (workspaceId, bundle) => {
		if (get().bundles.find((b) => b.name === bundle)?.injected) {
			get().markInjectedDirty(workspaceId);
		}
	},

	clearInjectedDirty: (workspaceId) =>
		set((s) => {
			const next = new Set(s.dirtyInjected);
			next.delete(workspaceId);
			return { dirtyInjected: next };
		}),
}));

// A spawn-time credential failure must surface even when the settings dialog is
// closed, so the banner is not the only way to learn the feature is degraded.
// Registered at module load, mirroring the other app-wide listeners.
listen<{ workspaceId: string; reason: string; fromHost?: string }>(
	"env-vars-unavailable",
	(event) => {
		// A Host speaks only for its own Workspaces (ADR-0065): its reason never
		// reaches this computer's credential-store banner.
		const p = event.payload;
		if (!sentByOwnerOf(p.fromHost, "workspace", p.workspaceId)) return;
		useWorkspaceEnvStore.setState({ keyError: p.reason });
	},
).catch(() => {
	// Not fatal: the dialog's own `env.list` also reports key availability.
});

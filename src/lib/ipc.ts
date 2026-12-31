import { Channel, invoke as realInvoke } from "@tauri-apps/api/core";
import {
	emit as realEmit,
	emitTo as realEmitTo,
	listen as realListen,
	type UnlistenFn,
} from "@tauri-apps/api/event";
import { isHostOffline } from "../stores/hostLinkStore";
import { appWebview } from "./appWindow";
import { decodeBase64 } from "./base64";
import {
	type Call,
	type HandlerCall,
	type HostCall,
	isHandlerCommand,
} from "./commands";
import { isDemoMode } from "./demo";
import { mockInvoke } from "./demo/mockInvoke";
import { mockListen } from "./demo/mockListen";
import {
	joinAnyAnswers,
	joinSettledAnswers,
	mergeAnswers,
	type RoutedCall,
	routeCall,
	sentByOwnerOf,
	sentByOwnerOfPath,
} from "./hostRouting";
import type { HostSettings } from "./hostSettings";
import type { LayoutOp } from "./layoutOps";
import type { LayoutState } from "./layoutSync";
import type { PdfPosition } from "./pdfView";
import { resyncSnapshot } from "./ptyResync";
import type {
	RepeatingAction,
	RepeatingNotice,
	RepeatingRun,
	RepeatingTask,
	RepeatingTaskInput,
} from "./repeatingTasks";
import type { StatusOp, StatusUpdate } from "./statusSync";
import type {
	AgentVersion,
	AppMetrics,
	AvailableShell,
	BlockedSite,
	BranchInfo,
	CommitFile,
	CommitHistory,
	ContainerInfo,
	ContextUsage,
	DetectedDevEnvironment,
	DirEntry,
	DockerCheck,
	DockerContext,
	FetchOutcome,
	FileContent,
	FileEntry,
	Firewall,
	GitChangedFile,
	GitFileDiff,
	LaunchFile,
	MarkdownView,
	PortPolicy,
	PrChange,
	Profile,
	ProfileContainerOff,
	ProfileContainerState,
	ProfilePlan,
	ProfileUpdate,
	PromptActionCreate,
	PromptActionRow,
	PromptActionUpdate,
	PrStatePayload,
	PrUnreadCleared,
	PtyActivityType,
	PtyStatusType,
	PullOutcome,
	SearchFileResult,
	SearchResult,
	Tab,
	TabUpdate,
	UpstreamState,
	UsedDockerfile,
	WindowRepository,
	WorkspaceUpdate,
	WorkspaceWithTabs,
	WorktreeEntry,
	WorktreeRemoval,
} from "./types";

// Demo-mode chokepoint. In normal builds these are zero-overhead pass-throughs
// to Tauri; when `VITE_ABUNDIO_DEMO=true` they route every command/event to
// in-memory fixtures so the whole app renders fictional data. Every IPC call
// in this file funnels through these, so no call site below needs to change.
// The command and its argument names are checked against the command table
// (`commands.ts`); the result type is the wrapper's word.
function invoke<T>(...[cmd, args]: Call): Promise<T> {
	if (isDemoMode()) return mockInvoke<T>(cmd, args);
	// The host commands run through one handler (`host_api.rs`), the same
	// code an Abundio server runs for a remote Profile (phase 7b).
	if (isHandlerCommand(cmd)) {
		// To the backend of the Workspace it concerns: a Joined profile's
		// Host, or the Window's own (phase 10, `hostRouting.ts`).
		const calls = routeCall(cmd, args ?? {});
		const run = (c: RoutedCall) =>
			realInvoke<T>(
				"host_call",
				c.host
					? { command: cmd, args: c.args, host: c.host }
					: { command: cmd, args: c.args },
			);
		if (calls.length === 1) return run(calls[0]);
		// A Workspace summary split across backends: each backend answers by
		// itself, so one offline Host never fails the others. The Workspaces of
		// a backend that failed are simply absent from the joined list, and
		// `workspaceGitStore` keeps what it knew for them. Other split commands
		// keep rejecting on any failure.
		if (cmd === "git_workspaces_summary") {
			return Promise.allSettled(calls.map(run)).then(
				(results) => joinSettledAnswers(results) as T,
			);
		}
		if (cmd === "status_apply") {
			return Promise.allSettled(calls.map(run)).then(
				(results) => joinAnyAnswers(results) as T,
			);
		}
		return Promise.all(calls.map(run)).then((a) => mergeAnswers(a) as T);
	}
	return realInvoke<T>(cmd, args);
}
/** Subscribe to a Tauri event — demo-aware, like `invoke` above. Exported for
 *  the few app-level listeners that live outside this file (App/Settings
 *  roots, workspaceEnvStore): importing `listen` straight from
 *  `@tauri-apps/api/event` bypasses the demo mocks *and* throws in a plain
 *  browser, which is how `pnpm demo:web` used to fill its console. */
export function listen<T>(
	event: string,
	cb: (e: { payload: T }) => void,
): Promise<UnlistenFn> {
	return isDemoMode()
		? mockListen<T>(event, cb)
		: (realListen<T>(event, cb) as Promise<UnlistenFn>);
}

/** Broadcast an app event to every Window (the Settings window's store
 *  sync). A no-op in the browser demo, which has one window only. */
export function emit(event: string, payload?: unknown): Promise<void> {
	return isDemoMode() ? Promise.resolve() : realEmit(event, payload);
}

/** Send an event to one window by its label (`listenToThisWindow` there). */
function emitToWindow(
	label: string,
	event: string,
	payload: unknown,
): Promise<void> {
	return isDemoMode()
		? Promise.resolve()
		: realEmitTo({ kind: "WebviewWindow", label }, event, payload);
}

/** The **User guide** on the website (ADR-0083). Rust holds the URL and opens
 *  it in the system browser, as Help ▸ Abundio Documentation does. */
export const userGuide = {
	open: (): Promise<void> => invoke<void>("open_docs"),
};

/** The computer's own **Reduce transparency** option (ADR-0087), read on
 *  this computer whatever the Profile's Host. macOS also sends
 *  `SYSTEM_REDUCE_TRANSPARENCY_CHANGED` when it changes. */
export const systemAppearance = {
	reduceTransparency: (): Promise<boolean> =>
		invoke<boolean>("system_reduce_transparency"),
};
/** Must equal Rust's `system_appearance::CHANGED_EVENT` (a Rust test
 *  checks it). */
export const SYSTEM_REDUCE_TRANSPARENCY_CHANGED =
	"system-reduce-transparency-changed";

/** The Settings window: its own OS window, never a modal (CLAUDE.md). */
export const settingsWindow = {
	/** Open it, or focus it, optionally at one section. */
	open: (section?: string): Promise<void> =>
		invoke<void>(
			"open_settings_window",
			section === undefined ? undefined : { section },
		),
	/** Settings ▸ Hosts on This computer, checking that Host, so its
	 *  checklist offers Update. */
	checkHost: (hostId: string): Promise<void> =>
		invoke<void>("open_settings_window", { checkHost: hostId }),
};

/** Subscribe to an event Rust aims at *this* Window with `emit_to(label, …)`.
 *
 *  The global `listen` above has target `Any`, and Tauri delivers every event
 *  to an `Any` listener whatever the emit's target — so `emit_to("main", …)`
 *  reaches a global listener in *every* Window. Anything Rust sends to one
 *  Window must be heard through this instead: it listens on the current
 *  webview, which receives only events aimed at its label plus true
 *  broadcasts (`app.emit`). Falls back to the global listener outside Tauri
 *  (the browser demo, jsdom), where there is only one "window" anyway. */
export function listenToThisWindow<T>(
	event: string,
	cb: (e: { payload: T }) => void,
): Promise<UnlistenFn> {
	if (isDemoMode()) return mockListen<T>(event, cb);
	const webview = appWebview();
	return webview
		? webview.listen<T>(event, cb)
		: (realListen<T>(event, cb) as Promise<UnlistenFn>);
}

export interface PtySpawnOptions {
	cwd: string;
	cols: number;
	rows: number;
	/** Run this instead of the login shell. Unused in production — an agent is
	 *  typed into a normal shell rather than spawned as the PTY process. */
	command?: string;
	shell?: string;
	logId?: string;
	ptyId?: string;
	workspaceName?: string;
	windowLabel?: string;
	/** Whose injected Environment Bundle to place in the child's environment. */
	workspaceId?: string;
	/** Main worktree to inherit Bundles from, from `inheritSourceWorkspaceId`. */
	inheritFromWorkspaceId?: string;
	/** A **New task** launch: the shell runs this argv (prompt included, as one
	 *  element) after optional setup commands. zsh and bash only. ADR-0042. */
	task?: {
		argv: string[];
		setup?: string;
		fallback?: string;
		fallbackWithinSecs?: number;
	};
	/** The pane's PTY this spawn replaces (a deliberate restart). Without
	 *  it, a pane that already runs a PTY gets that one's id back, and the
	 *  caller attaches to it (ADR-0096). */
	replacesPtyId?: string;
	/** **Reset Terminal** (ADR-0099): start with nothing saved of the pane's
	 *  old PTY. An attach removes nothing. */
	freshLog?: boolean;
}

/** Read one PTY output message off the Window's channel: a byte with the pty
 *  id's length, the id (ASCII), then the output. Mirrors Rust's
 *  `event_sink::frame_pty_output`. `null` for a malformed frame. */
export function parsePtyOutputFrame(
	frame: ArrayBuffer | Uint8Array,
): { ptyId: string; data: Uint8Array } | null {
	const bytes = frame instanceof Uint8Array ? frame : new Uint8Array(frame);
	if (bytes.length < 1) return null;
	const idLen = bytes[0];
	if (bytes.length < 1 + idLen) return null;
	let ptyId = "";
	for (let i = 1; i <= idLen; i++) ptyId += String.fromCharCode(bytes[i]);
	return { ptyId, data: bytes.subarray(1 + idLen) };
}

/** The Window's one PTY output channel, opened on first use and shared by
 *  every listener; each frame goes to the listeners of its pty id. */
const ptyOutputHub = (() => {
	const listeners = new Map<string, Set<(data: Uint8Array) => void>>();
	/** Per PTY, how often its whole screen was sent anew (`ptyResync.ts`),
	 *  also while nobody here listened to it. */
	const resyncs = new Map<string, number>();
	let opened: Promise<void> | null = null;
	const open = () => {
		if (!opened) {
			const channel = new Channel<ArrayBuffer>();
			channel.onmessage = (message) => {
				const frame = parsePtyOutputFrame(message);
				if (!frame) return;
				if (resyncSnapshot(frame.data)) {
					resyncs.set(frame.ptyId, (resyncs.get(frame.ptyId) ?? 0) + 1);
				}
				const set = listeners.get(frame.ptyId);
				if (!set) return;
				for (const cb of [...set]) cb(frame.data);
			};
			opened = invoke<void>("pty_output_subscribe", { channel }).catch((e) => {
				opened = null;
				throw e;
			});
		}
		return opened;
	};
	return {
		open,
		resyncs: (ptyId: string) => resyncs.get(ptyId) ?? 0,
		/** The PTY is gone for good: nobody asks about it again. */
		forget: (ptyId: string) => resyncs.delete(ptyId),
		async listen(
			ptyId: string,
			cb: (data: Uint8Array) => void,
		): Promise<UnlistenFn> {
			let set = listeners.get(ptyId);
			if (!set) {
				set = new Set();
				listeners.set(ptyId, set);
			}
			set.add(cb);
			try {
				await open();
			} catch (e) {
				set.delete(cb);
				throw e;
			}
			return () => {
				const current = listeners.get(ptyId);
				if (!current) return;
				current.delete(cb);
				if (current.size === 0) listeners.delete(ptyId);
			};
		},
	};
})();

/** The Rust status store, the authority for pane status (`lib/statusSync.ts`). */
export const statusApi = {
	apply: (ops: StatusOp[]) => invoke<StatusUpdate[]>("status_apply", { ops }),
	/** The **Activity byte threshold** setting, for Rust's output heuristic. */
	setByteThreshold: (bytes: number) =>
		invoke<void>("status_byte_threshold_set", { bytes }),
};

/** The Agents a command typed at a prompt can start, for Rust's shell
 *  integration (`lib/agentCommandsSync.ts`). */
export const agentCommandsApi = {
	/** The Agent list, and what the **Watch offer** reads: the Status Hooks
	 *  setting and the Agents declined with *Never*. */
	set: (
		list: { id: string; command: string; enabled: boolean }[],
		offer?: { hooksEnabled: boolean; declined: string[] },
	) =>
		invoke<void>("agent_commands_set", {
			list,
			...(offer
				? { hooksEnabled: offer.hooksEnabled, declined: offer.declined }
				: {}),
		}),
};

/** A **Watch offer** (docs/plans/watch-offer.md): Rust offers to Watch an
 *  Agent typed at a pane's prompt, or to restart one whose hooks it just
 *  wrote. */
export interface WatchOfferEvent {
	ptyId: string;
	agentId: string;
	kind: "watch" | "restart";
}

export interface WatchOfferClosedEvent {
	agentId: string;
	watched?: boolean;
	paneId?: string;
	/** Only `paneId`'s banner: a restart offer is each pane's own. */
	paneOnly?: boolean;
	fromHost?: string;
}

export const watchOfferApi = {
	/** Raised for one of this Window's PTYs. */
	onOffer: (cb: (e: WatchOfferEvent) => void) =>
		listenToThisWindow<WatchOfferEvent & { fromHost?: string }>(
			"watch-offer",
			(e) => {
				if (
					sentByOwnerOf(e.payload.fromHost, "pty", e.payload.ptyId, {
						unknownOk: true,
					})
				)
					cb(e.payload);
			},
		),
	/** Answered somewhere (any Window, any Client of the Host), in `paneId`.
	 *  `fromHost` says whose answer it was: only that Host's panes follow
	 *  it (`sentByOwnerOf`). */
	onClosed: (cb: (e: WatchOfferClosedEvent) => void) =>
		listen<WatchOfferClosedEvent>("watch-offer-closed", (e) => cb(e.payload)),
	/** Close every banner for `agentId`; `snooze` (*Not now*) also stops
	 *  offering it until the Host starts again, and `watched` (Enable) turns
	 *  the other panes' banners into a restart offer. `paneId`'s own closes
	 *  in every Window showing it, and with `paneOnly` no other does. Sent to the pane's Host. */
	close: (
		paneId: string,
		agentId: string,
		opts: { snooze?: boolean; watched?: boolean; paneOnly?: boolean },
	) =>
		invoke<void>("watch_offer_close", {
			paneId,
			agentId,
			snooze: !!opts.snooze,
			watched: !!opts.watched,
			paneOnly: !!opts.paneOnly,
		}),
};

/** How the desktop reaches a remote Host (Rust's `host_router::HostTarget`). */
export type HostTarget =
	| { kind: "ssh"; destination: string }
	| { kind: "direct"; server: string; dataDir?: string };

/** Remote Hosts (docs/plans/remote-hosts.md phase 7c): connect once per
 *  Host, then put this Window on it; its host commands, events and PTY
 *  output then come from there. */
/** **Host settings** (ADR-0064) of the Window's own Host. */
export const hostSettingsApi = {
	/** `null` before they were ever written (this computer, before 10d-1). */
	get: () => invoke<HostSettings | null>("host_settings_get"),
	set: (settings: HostSettings) =>
		invoke<void>("host_settings_set", { settings }),
	onChanged: (cb: (settings: HostSettings) => void): Promise<UnlistenFn> =>
		listen<HostSettings>("host-settings-changed", (e) => cb(e.payload)),
};

/** A Joined profile as this app keeps it (`joined_profiles.rs`). */
export interface JoinedProfileRow {
	hostId: string;
	remoteProfileId: string;
	remoteProfileName: string;
	/** The Workspaces as the Host last listed them. */
	workspacesJson: string;
	lastSeenMs: number | null;
}

/** **Joined profiles** (phase 10): the Remote profiles a local Profile shows. */
export const joinedApi = {
	list: (profileId: string) =>
		invoke<JoinedProfileRow[]>("joined_profiles_list", { profileId }),
	add: (
		profileId: string,
		hostId: string,
		remoteProfileId: string,
		remoteProfileName: string,
	) =>
		invoke<void>("joined_profile_add", {
			profileId,
			hostId,
			remoteProfileId,
			remoteProfileName,
		}),
	remove: (profileId: string, hostId: string) =>
		invoke<void>("joined_profile_remove", { profileId, hostId }),
	seen: (
		profileId: string,
		hostId: string,
		remoteProfileName: string,
		workspacesJson: string,
	) =>
		invoke<void>("joined_profile_seen", {
			profileId,
			hostId,
			remoteProfileName,
			workspacesJson,
		}),
	/** Put this Window on the Host for its joined Profile, connecting first
	 *  (`ask`: ssh may ask in Abundio's dialog). */
	join: (hostId: string, remoteProfileId: string, ask: boolean) =>
		invoke<void>("host_join", { hostId, remoteProfileId, ask }),
	/** Put this Window (Settings) on a Host without showing one of its
	 *  Profiles, connecting first (`ask`: ssh may ask in Abundio's dialog). */
	attach: (hostId: string, ask: boolean) =>
		invoke<void>("host_attach", { hostId, ask }),
	/** A host command on a joined Host, before its Workspaces are known to
	 *  the router (`hostRouting.ts`). */
	callOn: <T>(hostId: string, ...[command, args = {}]: HostCall) =>
		isDemoMode()
			? Promise.reject(new Error("no Hosts in the demo"))
			: realInvoke<T>("host_call", { command, args, host: hostId }),
};

export const hostsApi = {
	connect: (host: string, target: HostTarget) =>
		invoke<string>("host_connect", { host, target }),
	bind: (host: string | null) => invoke<void>("host_bind", { host }),
	/** The Hosts the user added (Settings ▸ Hosts, phase 7d). */
	list: () => invoke<HostEntry[]>("hosts_list"),
	add: (name: string, target: HostTarget) =>
		invoke<HostEntry>("hosts_add", { name, target }),
	remove: (id: string) => invoke<void>("hosts_remove", { id }),
	/** Connect to an added Host; resolves with its server's version. */
	connectSaved: (hostId: string) =>
		invoke<string>("host_connect_saved", { hostId }),
	/** Run a host command on a Host this Window is not on. */
	request: <T>(hostId: string, ...[command, args = {}]: HostCall) =>
		invoke<T>("host_request", { hostId, command, args }),
	/** Open a Remote profile in a Window of its own (or focus the one that
	 *  shows it). Refused while a Window has it joined. */
	openRemoteProfile: (hostId: string, profileId: string, profileName: string) =>
		invoke<string>("open_remote_profile_window", {
			hostId,
			profileId,
			profileName,
		}),
	/** What this Window shows when it is on a remote Host. */
	remoteProfileForWindow: () =>
		invoke<RemoteBinding | null>("remote_profile_for_window"),
	/** A remote Window's Profiles, on its Host. */
	serverProfiles: () => invoke<Profile[]>("server_profile_list"),
	/** Probe a Host and make its checklist (phase 8). `agents`: the commands
	 *  of the user's Agents, to look for there. */
	check: (hostId: string, agents: string[]) =>
		invoke<HostCheck>("host_check", { hostId, agents }),
	/** Install this app's server on a Host (phase 8b), for the platform its
	 *  last Check found; resolves with the new checklist. */
	/** Install this app's own server there (phase 15: bundled with the
	 *  app), gzipped unless the Host's last check found no `gzip`. */
	install: (
		hostId: string,
		os: string,
		arch: string,
		agents: string[],
		gzip = true,
	) => invoke<HostCheck>("host_install", { hostId, os, arch, agents, gzip }),
	/** Start the installed server on a Host as a service (phase 8c);
	 *  `restart` stops the running one first. Resolves with the new
	 *  checklist. */
	start: (hostId: string, restart: boolean, agents: string[]) =>
		invoke<HostCheck>("host_start", { hostId, restart, agents }),
	/** Remove the service Abundio set up there (systemd or a Mac's
	 *  LaunchAgent); the server runs on detached until the Host reboots. */
	removeService: (hostId: string, agents: string[]) =>
		invoke<HostCheck>("host_start", {
			hostId,
			restart: true,
			agents,
			noService: true,
		}),
	/** Start the server again with the login its user has now (ADR-0102): new
	 *  groups, limits and environment. Resolves with the new checklist, which
	 *  says what to do by hand when that cannot be done from here. */
	refreshLogin: (hostId: string, agents: string[]) =>
		invoke<HostCheck>("host_refresh_login", { hostId, agents }),
	/** Stop the server on a Host and delete ~/.abundio-server (phase 8d). */
	uninstall: (hostId: string) => invoke<void>("host_uninstall", { hostId }),
	/** The user's answer to an SSH prompt (`null`: cancelled). */
	answerPrompt: (id: string, answer: string | null) =>
		invoke<boolean>("ssh_prompt_answer", { id, answer }),
	/** Tell the Host which of its Profiles this Window shows, and the time
	 *  zone here: Agents make Repeating tasks there with no app connected. */
	setClientProfile: (profileId: string) =>
		invoke<void>("client_profile_set", {
			profileId,
			timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
		}),
};

export interface HostEntry {
	id: string;
	name: string;
	target: HostTarget;
}

/** One line of a Host's checklist (Rust's `host_setup::CheckItem`). */
export interface HostCheckItem {
	id: string;
	label: string;
	state: "ok" | "warn" | "error" | "info";
	fix: string | null;
	action:
		| "install"
		| "update"
		| "start"
		| "service"
		| "unservice"
		| "refresh"
		| "restart"
		| null;
}

/** What Host setup's probe found, and its checklist. */
export interface HostCheck {
	probe: {
		os: string;
		arch: string;
		user: string;
		current: string | null;
		installed: string[];
		running: boolean;
		/** The panes a running server has. */
		panes: number | null;
		agents: string[];
		/** `gzip` is there, so Install uploads the server gzipped. */
		gzip?: boolean;
		/** The Host's home folder. */
		home?: string;
		/** `systemd` or `launchd`: the service Abundio set up there. */
		service?: string | null;
		/** Linux: whether the user lingers (their services run while logged out). */
		linger?: boolean | null;
	};
	items: HostCheckItem[];
	appVersion: string;
}

/** What the user's `ssh` asks while connecting (Rust's `askpass::Prompt`). */
export interface SshPrompt {
	id: string;
	host: string;
	text: string;
	kind: "secret" | "confirm" | "info";
}

export interface RemoteBinding {
	hostId: string;
	hostName: string;
	profileId: string;
	profileName: string;
}

export const layoutApi = {
	/** Apply edits to a Tab's layout in Rust, the authority (`layoutSync.ts`). */
	apply: (tabId: string, ops: LayoutOp[]) =>
		invoke<LayoutState>("layout_apply", { tabId, ops }),
};

export const pty = {
	/** Spawn a PTY. Takes an options object rather than positional arguments —
	 *  there are eleven of them and almost all are optional. Resolves the
	 *  pane's PTY: the one asked for, or (ADR-0096) the one the pane
	 *  (`logId`) already runs, which the caller must use instead. */
	spawn: (options: PtySpawnOptions) =>
		invoke<string>("pty_spawn", { ...options }),

	/** Dropped, never queued, while a remote Window's Host is not connected
	 *  (its panes are frozen; docs/plans/remote-hosts.md phase 7d). */
	write: (ptyId: string, data: string) =>
		isHostOffline()
			? Promise.resolve()
			: invoke<void>("pty_write", { ptyId, data }),

	resize: (ptyId: string, cols: number, rows: number) =>
		invoke<void>("pty_resize", { ptyId, cols, rows }),

	/** Ask the program in the PTY to draw its screen again, at the size it
	 *  has. Its Host does it (`pty_redraw.rs`); resolves once it is asked. */
	redraw: (ptyId: string) => invoke<void>("pty_redraw", { ptyId }),

	/** **Clear Terminal** (ADR-0099): remove a pane's old text on its Host and
	 *  in every Window, which hear it in the pane's output. Resolves the PTY
	 *  that was cleared, `null` when the pane has none there. Rejects when
	 *  saved text could not be removed. `redraw`: ask an Agent or a
	 *  full-screen program to draw its screen again. */
	clear: (paneId: string, redraw: boolean) =>
		invoke<string | null>("pty_clear", { paneId, redraw }),

	kill: (ptyId: string) => {
		ptyOutputHub.forget(ptyId);
		return invoke<void>("pty_kill", { ptyId });
	},
	/** Which of these PTYs still run where the Window's backend is: on a
	 *  Host, those a Window reattaches to instead of starting afresh. */
	alive: (ptyIds: string[]) => invoke<string[]>("pty_alive", { ptyIds }),

	/** The PTY's screen as text, from its Rust emulator (ADR-0063): wrapped
	 *  rows joined, blank rows at the end dropped, a dim suggestion after the
	 *  cursor left out. `visible` reads only the screen. */
	readScreen: (ptyId: string, visible: boolean, lines: number | null) =>
		invoke<string[]>("pty_read_screen", { ptyId, visible, lines }),

	/** Lines of scrollback every PTY's Rust screen keeps (the setting). */
	setScrollback: (lines: number) =>
		invoke<void>("pty_set_scrollback", { lines }),

	/** Open the Window's output channel, so `resyncCount` misses nothing. */
	openOutput: async (): Promise<void> => {
		if (!isDemoMode()) await ptyOutputHub.open();
	},

	/** How often a PTY's whole screen was sent anew (a clear, skip-ahead),
	 *  listened to or not: a recording read before that is out of date. */
	resyncCount: (ptyId: string): number => ptyOutputHub.resyncs(ptyId),

	/** Every chunk of the PTY's output, in order. Resolves once the listener
	 *  is in place, so a caller that awaits it before spawning misses nothing. */
	onOutput: (
		ptyId: string,
		callback: (data: Uint8Array) => void,
	): Promise<UnlistenFn> => {
		if (isDemoMode()) {
			return mockListen<{ data: string }>(`pty-output-${ptyId}`, (event) => {
				callback(decodeBase64(event.payload.data));
			});
		}
		return ptyOutputHub.listen(ptyId, callback);
	},

	onStatus: (
		ptyId: string,
		callback: (status: PtyStatusType) => void,
	): Promise<UnlistenFn> =>
		listen<PtyStatusType>(`pty-status-${ptyId}`, (event) =>
			callback(event.payload),
		),

	onActivity: (
		ptyId: string,
		callback: (activity: PtyActivityType) => void,
	): Promise<UnlistenFn> =>
		listen<PtyActivityType>(`pty-activity-${ptyId}`, (event) =>
			callback(event.payload),
		),

	/** An Agent's hook, applied in Rust (phase 6d): what this Window keeps
	 *  besides the status, which follows as `status-updates`. */
	onHookApplied: (
		callback: (notice: HookNotice) => void,
	): Promise<UnlistenFn> =>
		listenToThisWindow<HookNotice & { fromHost?: string }>(
			"agent-hook-applied",
			(event) => {
				// A Host speaks only for its own panes (ADR-0065).
				const p = event.payload;
				if (sentByOwnerOf(p.fromHost, "pty", p.ptyId, { unknownOk: true }))
					callback(p);
			},
		),

	readLog: async (logId: string): Promise<Uint8Array | null> => {
		const data = await invoke<string | null>("pty_read_log", { logId });
		if (!data) return null;
		return decodeBase64(data);
	},

	writeSnapshot: (paneId: string, data: string) =>
		invoke<void>("pty_write_snapshot", { paneId, data }),

	readSnapshot: (paneId: string) =>
		invoke<string | null>("pty_read_snapshot", { paneId }),

	deleteLog: (logId: string) => invoke<void>("pty_delete_log", { logId }),

	cleanupStaleLogs: (paneIds: string[]) =>
		invoke<void>("pty_cleanup_stale_logs", { paneIds }),
};

/** The Profile's Orchestrator workspace and its Agent choice (ADR-0057). */
export const orchestrator = {
	/** Creates (first time) and returns the Profile's Orchestrator workspace,
	 *  rewriting its instruction files. */
	ensure: async (profileId: string) => {
		const ws = await invoke<WorkspaceWithTabs>("orchestrator_ensure", {
			profileId,
		});
		// Its suggested questions on this computer, whatever its Host:
		// Prompt actions are this computer's (ADR-0064).
		void invoke<void>("prompt_actions_seed_orchestrator").catch(() => {});
		return ws;
	},
	agent: (profileId: string) =>
		invoke<string | null>("orchestrator_agent_get", { profileId }),
	setAgent: (profileId: string, agentId: string | null) =>
		invoke<void>("orchestrator_agent_set", { profileId, agentId }),
	/** The Profile's **Orchestrator tabs** holding files (ADR-0058) and the
	 *  selected one (`null`: the graph). */
	tabs: (profileId: string) =>
		invoke<{ tabs: OrchestratorFileTab[]; selected: string | null }>(
			"orchestrator_tabs_list",
			{ profileId },
		),
	addTab: (profileId: string, tab: NewOrchestratorFileTab) =>
		invoke<OrchestratorFileTab>("orchestrator_tab_add", { profileId, tab }),
	/** A file the user dropped into the view; it may lie outside every
	 *  Workspace folder (ADR-0067). */
	addDroppedTab: (profileId: string, workspaceId: string, path: string) =>
		invoke<OrchestratorFileTab>("orchestrator_tab_add_dropped", {
			profileId,
			workspaceId,
			path,
		}),
	removeTab: (profileId: string, id: string) =>
		invoke<void>("orchestrator_tab_remove", { profileId, id }),
	/** Put the file tabs in this order. Answers the order they ended up in,
	 *  with tabs this Window does not know yet at the end. */
	reorderTabs: (profileId: string, ids: string[]) =>
		invoke<string[]>("orchestrator_tab_reorder", { profileId, ids }),
	selectTab: (profileId: string, id: string | null) =>
		invoke<void>("orchestrator_tab_select", { profileId, id }),
	setTabView: (profileId: string, id: string, view: MarkdownView) =>
		invoke<void>("orchestrator_tab_set_view", { profileId, id, view }),
	setTabPdfPosition: (profileId: string, id: string, position: PdfPosition) =>
		invoke<void>("orchestrator_tab_set_pdf_position", {
			profileId,
			id,
			position,
		}),
	/** The Profile's **Orchestrator folder** (ADR-0059). */
	folder: (profileId: string) =>
		invoke<OrchestratorFolder>("orchestrator_folder_get", { profileId }),
	/** Chooses it (`null`: back to the default). Rust refuses a folder that is
	 *  not empty and not an Orchestrator folder, or belongs to a Workspace;
	 *  every Window hears `orchestrator-folder-changed`. */
	setFolder: (profileId: string, path: string | null) =>
		invoke<OrchestratorFolder>("orchestrator_folder_set", { profileId, path }),
};

/** A Profile's **Orchestrator folder**: `isDefault` when it is inside
 *  Abundio's data folder (deleted with the Profile), not one the user chose. */
export interface OrchestratorFolder {
	path: string;
	isDefault: boolean;
	/** Where Reset to default puts it (`orchestrator/<Profile name>`). */
	defaultPath: string;
}

/** One **Orchestrator tab** holding a file. `path` is absolute for `file`,
 *  Workspace-relative for `diff` and `commit`. */
export interface OrchestratorFileTab {
	id: string;
	workspaceId: string;
	kind: "file" | "diff" | "commit";
	path: string;
	commitOid: string | null;
	/** A markdown file's view (ADR-0061); null: follow the setting. */
	view: MarkdownView | null;
	/** A PDF's page and zoom; null: the first page at fit width. */
	pdfPosition?: PdfPosition | null;
}

/** `view` on a tab already open replaces its own (`file open --preview`). */
export type NewOrchestratorFileTab = Omit<
	OrchestratorFileTab,
	"id" | "commitOid" | "view" | "pdfPosition"
> & { commitOid?: string | null; view?: MarkdownView | null };

/** See `workspaces.folderCheck`. */
export interface FolderCheck {
	takenBy: { id: string; name: string } | null;
	orchestrator: boolean;
	otherProfiles: string[];
}

export const workspaces = {
	/** `hostId`: in a Joined profile, on its Host. */
	create: (
		name: string,
		rootFolder: string,
		profileId: string,
		hostId: string | null = null,
	) =>
		onHost<WorkspaceWithTabs>(hostId, "workspace_create", {
			name,
			rootFolder,
			profileId,
		}),

	list: (profileId: string) =>
		invoke<WorkspaceWithTabs[]>("workspace_list", { profileId }),

	/** What a Workspace of `profileId` would meet in `rootFolder`: another
	 *  of its Workspaces there, an Orchestrator folder (both refused), or
	 *  other Profiles' Workspaces (allowed). Rust enforces the refusals on
	 *  create and on a folder change too. */
	folderCheck: (
		rootFolder: string,
		profileId: string,
		hostId: string | null = null,
	) =>
		onHost<FolderCheck>(hostId, "workspace_folder_check", {
			rootFolder,
			profileId,
		}),

	update: (id: string, updates: WorkspaceUpdate) =>
		invoke<void>("workspace_update", { id, updates }),

	delete: (id: string) => invoke<void>("workspace_delete", { id }),

	reorder: (ids: string[]) => invoke<void>("workspace_reorder", { ids }),

	/** Ids of the Profile's Workspaces whose folder is missing right now
	 *  (**Missing folder**, ADR-0053). */
	missingFolders: (profileId: string) =>
		invoke<string[]>("workspace_missing_folders", { profileId }),

	/** A Profile's **Workspace restore** list (ADR-0052). Rust leaves out
	 *  Workspaces whose folder is missing right now, but keeps them on the
	 *  list, so they come back once the folder does. */
	restoreSet: (profileId: string) =>
		invoke<WorkspaceRestoreSet>("workspace_restore_set", { profileId }),

	/** `opened`: also tells the Workspace's backend that this Window has it
	 *  open, which keeps its terminals running when another Window closes it
	 *  (ADR-0097). */
	setRestoreOpened: (id: string, opened: boolean) =>
		invoke<void>("workspace_set_restore_opened", { id, opened }),

	/** What closing a Workspace would do, asked of its backend before the
	 *  warning (ADR-0097): whether another connected Window has it open, and
	 *  the status of each of its live terminals, also those this Window never
	 *  showed. */
	closeCheck: (id: string) =>
		invoke<WorkspaceCloseCheck>("workspace_close_check", { id }),

	/** **Close workspace** on its backend (ADR-0097): `ended` when its
	 *  terminals ended, `kept` when another connected Window has it open.
	 *  `forget`: take it off the Profile's restore list (not on a Profile
	 *  switch). `onlyIfKept`: the caller skipped its warning because the
	 *  check said another Window has it open; if none does any more, nothing
	 *  changes and the answer is `wouldEnd`. */
	close: (id: string, forget: boolean, onlyIfKept = false) =>
		invoke<WorkspaceCloseAnswer>("workspace_close", {
			id,
			forget,
			...(onlyIfKept ? { onlyIfKept } : {}),
		}),

	setRestoreActive: (profileId: string, id: string | null) =>
		invoke<void>("workspace_set_restore_active", { profileId, id }),
};

/** How Rust words a spawn refused for a **Missing folder** (ADR-0053),
 *  followed by the folder's path. Matches `AbundioError::FolderMissing`. */
export const FOLDER_MISSING_PREFIX = "Folder not found: ";

/** How Rust words a pane spawn refused because the Workspace's container is
 *  not ready (**Container workspace**, ABIO-16), followed by why. Matches
 *  `AbundioError::ContainerUnavailable`. Nothing falls back to the Host. */
export const CONTAINER_UNAVAILABLE_PREFIX = "Container not ready: ";

/** **Run all Workspaces in one container** (ADR-0086), per Profile, on the
 *  Profile's Host. */
export const profileContainersApi = {
	/** One Profile's switch. `hostId`: in a Joined profile, on its Host. */
	get: (profileId: string, hostId: string | null = null) =>
		onHost<ProfileContainerState>(hostId, "profile_container_get", {
			profileId,
		}),
	/** Every Profile of this backend's Host (Settings ▸ Containers). */
	list: () => invoke<ProfileContainerState[]>("profile_container_list"),
	/** What switching on would move and leave out. */
	plan: (profileId: string, hostId: string | null = null) =>
		onHost<ProfilePlan>(hostId, "profile_container_plan", { profileId }),
	/** Switch on: what moved and what was left out. */
	enable: (profileId: string, hostId: string | null = null) =>
		onHost<ProfilePlan>(hostId, "profile_container_enable", { profileId }),
	/** Switch off: the Workspaces taken out of containers. */
	disable: (profileId: string, mode: ProfileContainerOff) =>
		invoke<string[]>("profile_container_disable", { profileId, mode }),
	/** A Profile's switch or its Profile container's members changed. */
	onChanged: (cb: (profileId: string) => void): Promise<UnlistenFn> =>
		listen<{ profileId: string }>("profile-container-changed", (e) =>
			cb(e.payload.profileId),
		),
	/** Workspaces moved into the Profile container (`into`) or out of
	 *  containers: each Window restarts its own of them. */
	onMoved: (
		cb: (moved: {
			profileId: string;
			workspaceIds: string[];
			into: boolean;
		}) => void,
	): Promise<UnlistenFn> =>
		listen<{ profileId: string; workspaceIds: string[]; into: boolean }>(
			"profile-container-moved",
			(e) => cb(e.payload),
		),
};

/** **Container workspaces** (ABIO-16, docs/plans/container-workspaces.md):
 *  host commands, run where the Workspace's PTYs run. */
export const containersApi = {
	get: (workspaceId: string) =>
		invoke<ContainerInfo>("container_get", { workspaceId }),
	setEnabled: (workspaceId: string, enabled: boolean) =>
		invoke<ContainerInfo>("container_set_enabled", { workspaceId, enabled }),
	/** Build or start it; the work goes on in the background, reported by
	 *  `container-changed` and `container-log`. */
	prepare: (workspaceId: string) =>
		invoke<ContainerInfo>("container_prepare", { workspaceId }),
	/** A new worktree's Workspace becomes a Container workspace when the one
	 *  it was added from is; `true` when it did. `madeBy`: the Workspace whose
	 *  Agent made it (`worktree new`). */
	inherit: (
		workspaceId: string,
		fromWorkspaceId: string,
		madeBy: string | null,
	) =>
		invoke<boolean>("container_inherit", {
			workspaceId,
			fromWorkspaceId,
			madeBy,
		}),
	/** **Reset container**: remove it and its home folder (for every
	 *  Workspace of a **Shared container**). */
	reset: (workspaceId: string) =>
		invoke<ContainerInfo>("container_reset", { workspaceId }),
	/** **Restart container**: make the running container again now, with
	 *  every member's folder. Every member's panes stop with it. */
	restart: (workspaceId: string) =>
		invoke<ContainerInfo>("container_restart", { workspaceId }),
	/** **Run in** (ADR-0084): run in `ownerWorkspaceId`'s container, or
	 *  (`null`) in one of its own again. Joining deletes the Workspace's own
	 *  container and home, and makes a running shared one again. */
	setSharedWith: (workspaceId: string, ownerWorkspaceId: string | null) =>
		invoke<ContainerInfo>("container_set_shared_with", {
			workspaceId,
			ownerWorkspaceId,
		}),
	/** Into its Profile's **Profile container** (ADR-0086). `restart`: a
	 *  running one is made again at once (a **Run in** move); else the
	 *  Workspace waits for **Restart the shared container**. */
	joinProfile: (workspaceId: string, restart: boolean) =>
		invoke<ContainerInfo>("container_join_profile", { workspaceId, restart }),
	/** **Copy now**: the user's skills, and the MCP servers while that
	 *  switch is on. */
	copyNow: (workspaceId: string) =>
		invoke<void>("container_copy_now", { workspaceId }),
	/** Copy the user's own skills in each time the container starts. */
	setCopySkills: (workspaceId: string, copy: boolean) =>
		invoke<ContainerInfo>("container_set_copy_skills", { workspaceId, copy }),
	/** Copy this computer's MCP servers in each time the container starts
	 *  (**Shared MCP servers**, ADR-0075); off removes what was copied. */
	setCopyMcp: (workspaceId: string, copy: boolean) =>
		invoke<ContainerInfo>("container_set_copy_mcp", { workspaceId, copy }),
	/** Give the Workspace its own **Container firewall**, or (`null`) the
	 *  Host's default again; a running container gets it at once. */
	setFirewall: (workspaceId: string, firewall: Firewall | null) =>
		invoke<ContainerInfo>("container_set_firewall", { workspaceId, firewall }),
	/** The Host's default Container firewall. */
	defaultFirewall: () => invoke<Firewall>("container_default_firewall"),
	setDefaultFirewall: (firewall: Firewall) =>
		invoke<Firewall>("container_set_default_firewall", { firewall }),
	/** The sites the container asked for and the firewall refused. */
	blockedSites: (workspaceId: string) =>
		invoke<BlockedSite[]>("container_blocked_sites", { workspaceId }),
	/** Switch a Port forward on or off; `null` forgets the choice (Not now). */
	setPort: (workspaceId: string, port: number, forwarded: boolean | null) =>
		invoke<ContainerInfo>("container_set_port", {
			workspaceId,
			port,
			forwarded,
		}),
	setPortPolicy: (workspaceId: string, policy: PortPolicy) =>
		invoke<ContainerInfo>("container_set_port_policy", { workspaceId, policy }),
	/** A port appeared that the **Port policy** says to ask about. */
	onPortAsk: (
		cb: (ask: { workspaceId: string; port: number }) => void,
	): Promise<UnlistenFn> =>
		listen<{ workspaceId: string; port: number; fromHost?: string }>(
			"container-port-ask",
			(e) => {
				const p = e.payload;
				if (sentByOwnerOf(p.fromHost, "workspace", p.workspaceId)) cb(p);
			},
		),
	/** A port's question was answered (here or on another Client). */
	onPortAnswered: (
		cb: (ask: { workspaceId: string; port: number }) => void,
	): Promise<UnlistenFn> =>
		listen<{ workspaceId: string; port: number; fromHost?: string }>(
			"container-port-answered",
			(e) => {
				const p = e.payload;
				if (sentByOwnerOf(p.fromHost, "workspace", p.workspaceId)) cb(p);
			},
		),
	log: (workspaceId: string) =>
		invoke<string[]>("container_log", { workspaceId }),
	/** Each Agent turned on, with its version in the running container. */
	agentVersions: (workspaceId: string) =>
		invoke<AgentVersion[]>("container_agent_versions", { workspaceId }),
	/** **Update Agents**: their newest releases, installed in the running
	 *  container; `agentsUpdating` says when it is done. */
	updateAgents: (workspaceId: string) =>
		invoke<ContainerInfo>("container_update_agents", { workspaceId }),
	/** The Dockerfiles the container was built from, in build order. */
	dockerfiles: (workspaceId: string) =>
		invoke<UsedDockerfile[]>("container_dockerfiles", { workspaceId }),
	dockerContexts: () => invoke<DockerContext[]>("docker_contexts"),
	contextUsage: () => invoke<ContextUsage>("container_context_usage"),
	/** Whether the Profile's Host can run containers right now. `hostId`:
	 *  in a Joined profile, on its Host. */
	dockerCheck: (profileId: string, hostId: string | null = null) =>
		onHost<DockerCheck>(hostId, "docker_check", { profileId }),
	onChanged: (cb: (info: ContainerInfo) => void): Promise<UnlistenFn> =>
		listen<ContainerInfo & { fromHost?: string }>("container-changed", (e) => {
			const p = e.payload;
			if (sentByOwnerOf(p.fromHost, "workspace", p.workspaceId)) cb(p);
		}),
	onLog: (
		cb: (entry: { workspaceId: string; line: string }) => void,
	): Promise<UnlistenFn> =>
		listen<{ workspaceId: string; line: string; fromHost?: string }>(
			"container-log",
			(e) => {
				const p = e.payload;
				if (sentByOwnerOf(p.fromHost, "workspace", p.workspaceId)) cb(p);
			},
		),
};

/** One live terminal of a Workspace, as its backend's status store has
 *  it (`workspace_close_check`). `state` and `mode` are null when the backend
 *  has no status for it. The states are the canonical ones (`working`, not
 *  the store's legacy `active`). */
export interface HostPtyStatus {
	ptyId: string;
	state: "idle" | "working" | "waiting" | "ready" | "error" | null;
	mode: "agent" | "shell" | null;
	shellCommandRunning: boolean;
}

/** See `workspaces.closeCheck`. */
export interface WorkspaceCloseCheck {
	openElsewhere: boolean;
	ptys: HostPtyStatus[];
}

/** See `workspaces.close`. */
export type WorkspaceCloseAnswer = "ended" | "kept" | "wouldEnd";

/** See `workspaces.restoreSet`. `opened` is in sidebar order. */
export interface WorkspaceRestoreSet {
	opened: string[];
	active: string | null;
}

/** A Workspace's note as its backend has it: TipTap JSON (`""`: none yet),
 *  and its revision, one more with every save (ADR-0100). */
export interface Note {
	content: string;
	revision: number;
}

/** What a save got: the new revision, or, when it was made from an older
 *  one than the backend has, the note as it is there. */
export type NoteSaveAnswer =
	| { saved: true; revision: number }
	| { saved: false; note: Note };

export const notes = {
	/** Fetch a workspace's note. */
	get: (workspaceId: string) => invoke<Note>("note_get", { workspaceId }),

	/** Save a workspace's note, made from revision `baseRevision`. Refused
	 *  when the note is newer than that (ADR-0100). */
	set: (workspaceId: string, content: string, baseRevision: number) =>
		invoke<NoteSaveAnswer>("note_set", { workspaceId, content, baseRevision }),
};

export const profiles = {
	list: () => invoke<Profile[]>("profile_list"),

	create: (name: string) => invoke<Profile>("profile_create", { name }),

	update: (id: string, updates: ProfileUpdate) =>
		invoke<void>("profile_update", { id, updates }),

	delete: (id: string) => invoke<void>("profile_delete", { id }),

	reorder: (ids: string[]) => invoke<void>("profile_reorder", { ids }),

	/** Notify the Rust side of the active profile id for the calling window
	 *  (Tauri injects the window automatically). The Rust side updates its
	 *  per-window ownership map, rebuilds the native menu, and emits
	 *  `profile-ownership-changed` to all windows. */
	setActiveProfileId: (profileId: string | null) =>
		invoke<void>("set_active_profile_id", { profileId }),

	/** Returns the profile id this window was spawned with, or null if the
	 *  Rust map has no entry for this window. */
	getActiveProfileForWindow: () =>
		invoke<string | null>("get_active_profile_for_window"),

	/** Returns a profileId → windowLabel map. Used by Settings to compute
	 *  "open in another window" disabled states. */
	getOwnershipMap: () =>
		invoke<Record<string, string>>("get_profile_ownership_map"),

	/** Opens a new application Window with the given profile. Rejects if the
	 *  profile is already open in another window. */
	openWindowWithProfile: (profileId: string) =>
		invoke<string>("open_window_with_profile", { profileId }),

	/** Creates a fresh "Untitled" profile (auto-numbered on collision) and
	 *  opens it in a new application Window. */
	createUntitledProfileInNewWindow: () =>
		invoke<string>("create_untitled_profile_in_new_window"),
};

/** Per-Window session reporting — pushes state the Rust side needs to aggregate
 *  across Windows. See ADR-0016. */
export const windowSession = {
	/** Report this Window's busy tally — Working agents, Waiting agents and
	 *  running commands. The Rust side mirrors it into a per-window map and sums
	 *  across all Windows at quit time to decide whether to show the quit
	 *  confirmation, and what it should say. Sent only when the tuple changes.
	 *  See ADR-0034. */
	reportBusyCounts: (counts: {
		working: number;
		waiting: number;
		commands: number;
	}) => invoke<void>("report_busy_counts", { counts }),

	/** Report this Window's share of the **Attention count** (0 when the App
	 *  icon badge is off). Rust sums every Window's share and draws the badge.
	 *  Sent only when the number changes. */
	reportAttentionCount: (count: number) =>
		invoke<void>("report_attention_count", { count }),

	/** Report the paths of this Window's unsaved File panes, so the quit
	 *  confirmation can offer Save and Quit across every Window. Sent only
	 *  when the list changes. */
	reportUnsavedFiles: (paths: string[]) =>
		invoke<void>("report_unsaved_files", { paths }),

	/** Save and Quit: Rust asks this Window to save every unsaved File pane.
	 *  Aimed at one Window, so heard on this webview. */
	onSaveAllBeforeQuit: (callback: () => void) =>
		listenToThisWindow<void>("save-all-before-quit", () => callback()),

	/** Bring another Window to the front — used when the Profile asked for is
	 *  already open there (ADR-0007). */
	focus: (label: string) => invoke<void>("focus_window", { label }),
};

export const tabs = {
	create: (workspaceId: string, name: string) =>
		invoke<Tab>("tab_create", { workspaceId, name }),

	list: (workspaceId: string) => invoke<Tab[]>("tab_list", { workspaceId }),

	update: (id: string, updates: TabUpdate) =>
		invoke<void>("tab_update", { id, updates }),

	delete: (id: string) => invoke<void>("tab_delete", { id }),

	/** Put a Workspace's Tabs in this order. Answers the order they ended up
	 *  in, with Tabs this Window does not know yet at the end. */
	reorder: (workspaceId: string, ids: string[]) =>
		invoke<string[]>("tab_reorder", { workspaceId, ids }),
};

/** A suspended multi-step git operation. Read-only: Abundio never continues
 *  or aborts one — it only reports that finishing it is still the user's move. */
export type GitOperation = "merge" | "rebase" | "cherry_pick" | "revert";

/** The index's conflict stages for one unmerged path. `ours`/`theirs` keep
 *  git's index vocabulary on this side of the boundary; the UI says Current /
 *  Incoming, and for marker-less conflicts names neither side (ADR-0029). */
export interface GitConflictFile {
	filePath: string;
	kind:
		| "both_modified"
		| "deleted_by_us"
		| "deleted_by_them"
		| "both_added"
		| "added_by_us"
		| "added_by_them"
		| "none";
	isBinary: boolean;
	base: string | null;
	ours: string | null;
	theirs: string | null;
}

export interface GitFetchBundle {
	changedFiles: GitChangedFile[];
	branchInfo: BranchInfo;
	statusFingerprint: string;
	operationInProgress: GitOperation | null;
	/** Null when the base branch cannot be resolved to a commit. */
	commitHistory: CommitHistory | null;
	/** Null when the branch has no Upstream. */
	upstream: UpstreamState | null;
}

/** Line/file churn between two worktree tree snapshots — a per-Turn working-tree
 *  diff (see ADR-0021). Each field is independently non-negative. */
export interface TreeDiffStats {
	additions: number;
	deletions: number;
	files: number;
}

/** Discriminated union pushed by the Rust `GitScheduler` on every refresh.
 *  Single channel for success and failure — keeps state-update ordering
 *  trivial on the frontend (one listener, one switch). */
export type GitStateEvent =
	| { kind: "bundle"; bundle: GitFetchBundle }
	| { kind: "error"; message: string; notGitRepo: boolean };

export const git = {
	changedFiles: (cwd: string, baseBranch?: string | null) =>
		invoke<GitChangedFile[]>("git_changed_files", {
			cwd,
			baseBranch: baseBranch ?? null,
		}),

	/** Single-IPC bundle replacing the 3 separate calls (changedFiles +
	 *  branchInfo + statusFingerprint). Internally runs them in parallel
	 *  via scoped threads — see `git_fetch_bundle` in src-tauri. The
	 *  single round-trip is the dominant cost savings on macOS/WKWebView
	 *  where each `invoke` has significant per-call main-thread overhead. */
	fetchBundle: (cwd: string, baseBranch?: string | null) =>
		invoke<GitFetchBundle>("git_fetch_bundle", {
			cwd,
			baseBranch: baseBranch ?? null,
		}),

	fileDiff: (
		cwd: string,
		filePath: string,
		section: string,
		baseBranch?: string | null,
	) =>
		invoke<GitFileDiff>("git_file_diff", {
			cwd,
			filePath,
			section,
			baseBranch: baseBranch ?? null,
		}),

	/** Files one commit touched (first parent → commit). Immutable per oid. */
	commitFiles: (cwd: string, oid: string) =>
		invoke<CommitFile[]>("git_commit_files", { cwd, oid }),

	/** One file as one commit changed it — the **Commit diff pane**'s content. */
	commitFileDiff: (cwd: string, oid: string, filePath: string) =>
		invoke<GitFileDiff>("git_commit_file_diff", { cwd, oid, filePath }),

	/** The conflict stages of an unmerged path. The inline UX needs none of
	 *  these — the working file already carries both sides — so this is for the
	 *  conflict *kind*, binary detection, and the Merge view's side panes. */
	conflictFile: (cwd: string, filePath: string) =>
		invoke<GitConflictFile>("git_conflict_file", { cwd, filePath }),

	/** Fetch the remote the current branch's Upstream lives on (ADR-0066).
	 *  Never throws for a network failure: that is a `failed` outcome. Every
	 *  Workspace of the repository gets a fresh bundle afterwards. */
	fetchUpstream: (cwd: string, background = false) =>
		invoke<FetchOutcome>("git_fetch_upstream", { cwd, background }),

	/** Fetch, then fast-forward to the Upstream, or say why not (ADR-0066). */
	pullFf: (cwd: string) => invoke<PullOutcome>("git_pull_ff", { cwd }),

	/** `git add <path>` — one of Abundio's three writes to git (with Pull).
	 *
	 *  Callers MUST follow this with an explicit `fetchChanges`: `.git/index` is
	 *  deliberately excluded from the file watcher (read-only git commands touch
	 *  it constantly), so the Rust scheduler never sees a staging write. */
	stagePath: (cwd: string, filePath: string) =>
		invoke<void>("git_stage_path", { cwd, filePath }),

	branchInfo: (cwd: string) => invoke<BranchInfo>("git_branch_info", { cwd }),

	listBranches: (cwd: string) => invoke<string[]>("git_list_branches", { cwd }),

	statusFingerprint: (cwd: string) =>
		invoke<string>("git_status_fingerprint", { cwd }),

	workspacesSummary: (
		requests: { workspaceId: string; cwd: string; baseBranch: string | null }[],
	) => invoke<WorkspaceGitSummary[]>("git_workspaces_summary", { requests }),

	/** Start the per-workspace Rust GitScheduler. Fires an immediate refresh
	 *  on start, then pushes a `git-state-<workspaceId>` event on every
	 *  meaningful change. Idempotent — calling twice with the same id is a no-op.
	 *  To change `baseBranch`, call `schedulerStop` then `schedulerStart` again. */
	schedulerStart: (
		workspaceId: string,
		rootPath: string,
		baseBranch?: string | null,
	) =>
		invoke<void>("git_scheduler_start", {
			workspaceId,
			rootPath,
			baseBranch: baseBranch ?? null,
		}),

	schedulerStop: (workspaceId: string) =>
		invoke<void>("git_scheduler_stop", { workspaceId }),

	/** Subscribe to the per-workspace state stream pushed by the Rust scheduler.
	 *  Replaces the JS-driven `fetchChanges`-on-every-event loop that caused
	 *  the WKWebView `invoke()` freeze on `git stash`. */
	onGitState: (
		workspaceId: string,
		callback: (event: GitStateEvent) => void,
	): Promise<UnlistenFn> =>
		listen<GitStateEvent>(`git-state-${workspaceId}`, (event) => {
			callback(event.payload);
		}),

	/** GitHub `owner/repo` for a workspace folder, or null. Drives the
	 *  client-side All-vs-Repo PR filter (ADR-0019). */
	repoSlug: (cwd: string) => invoke<string | null>("git_repo_slug", { cwd }),

	/** Snapshot the worktree to a git tree OID for per-Turn churn measurement
	 *  (ADR-0021). Null for a non-git workspace. Never touches the staging area. */
	snapshotWorktree: (cwd: string) =>
		invoke<string | null>("git_snapshot_worktree", { cwd }),

	/** Line/file churn between two worktree tree snapshots (per-Turn diff). */
	diffTrees: (cwd: string, startOid: string, endOid: string) =>
		invoke<TreeDiffStats>("git_diff_trees", { cwd, startOid, endOid }),
};

export type WorkspaceGitSummary = {
	workspaceId: string;
	isGitRepo: boolean;
	currentBranch: string | null;
	changedFileCount: number;
	additions: number;
	deletions: number;
	/** Stable per-repository key shared by all worktrees of one repo. Null when
	 *  not a git repo. Drives the sidebar Worktree set grouping. */
	worktreeGroupKey: string | null;
	/** True when this workspace's folder is the repository's main worktree. */
	isMainWorktree: boolean;
	/** Canonicalized worktree root — compared against canonical
	 *  `list_repo_worktrees` paths so symlinked folders don't mis-reconcile. */
	worktreeRoot: string | null;
	/** Every GitHub `owner/repo` this workspace's remotes point at (empty when
	 *  none). All remotes, not just `origin`, so a fork's upstream counts too.
	 *  Feeds the Profile-scoped PR filter — see ADR-0028. */
	repoSlugs: string[];
	/** The working tree holds uncommitted work — a **Dirty workspace**. Commits
	 *  ahead of the base branch do not count. False for a non-repo. */
	isDirty: boolean;
};

// ── Agent telemetry ──
//
// One AgentTurnRecord per Turn (a single prompt → turn-finished cycle). The
// frontend Turn tracker (agentTurnTracker.ts) records rows; the Statistics
// overlay queries Profile-scoped rollups. See ADR-0018 and
// docs/plans/agent-turn-telemetry-and-statistics-overlay.md.
//
// Timestamps are Unix ms (except `createdAt`, Unix seconds). Line counts are
// `null` when unattributed (e.g. two Turns overlapped in one Workspace).

/** How a **Turn** ended. `presumed_end` is the one Abundio *inferred* from
 *  silence rather than observed from a hook (ADR-0027); the rest are observed.
 *  Widened only in lockstep with `agentTurnTracker` — the DB column is a bare
 *  TEXT with no CHECK, so this union is the only thing keeping a typo from
 *  landing an unrenderable string in `agent_turn`. Rows written before ADR-0027
 *  may carry a backstopped boundary as `"stop"`; there is no way to tell. */
export type AgentTurnEndReason =
	| "stop"
	| "error"
	| "presumed_end"
	| "session_end"
	| "pty_exit"
	| "app_quit";

export interface AgentTurnRecord {
	id: string;
	sessionId: string | null;
	profileId: string;
	workspaceId: string | null;
	workspacePath: string;
	workspaceName: string;
	agentId: string;
	ptyId: string;
	startedAt: number;
	endedAt: number | null;
	durationMs: number | null;
	workingMs: number | null;
	waitingMs: number | null;
	endReason: AgentTurnEndReason | null;
	permissionRequestsCount: number;
	errorCount: number;
	linesAdded: number | null;
	linesDeleted: number | null;
	filesChanged: number | null;
	gitAddedStart: number | null;
	gitDeletedStart: number | null;
	gitAddedEnd: number | null;
	gitDeletedEnd: number | null;
	createdAt: number;
	/** What each model used, largest first; null when the Turn's tokens were
	 *  not measured (ADR-0093). The Host fills it in a moment after the Turn
	 *  is recorded; left out when recording one. */
	tokens?: ModelTokens[] | null;
}

/** What one model used in a Turn. "Tokens in" is `input + cacheWrite`. */
export interface ModelTokens {
	model: string;
	input: number;
	cacheWrite: number;
	cacheRead: number;
	output: number;
}

/** What one model used over many Turns. */
export interface ModelUsage {
	model: string;
	turnCount: number;
	tokensIn: number;
	tokensOut: number;
	tokensCached: number;
}

/** Which of a pane's Turn starts a recorded Turn took in, in the Host's time,
 *  so the Host can read its tokens. Both must be the Host's own event
 *  times, given back as they came: it finds a Turn start by its exact time,
 *  so one by this computer's clock makes the Turn "not measured". */
export interface TurnTokenSpan {
	since: number;
	lastStart: number;
}

export interface AgentTurnBucket {
	bucket: string;
	agentId: string | null;
	workspaceId: string | null;
	workspaceName: string | null;
	turnCount: number;
	/** Turns whose line counts are attributed (non-null). */
	attributedTurnCount: number;
	totalDurationMs: number;
	totalWorkingMs: number;
	totalWaitingMs: number;
	totalLinesAdded: number;
	totalLinesDeleted: number;
	totalFilesChanged: number;
	totalPermissionRequests: number;
	totalErrors: number;
	/** Turns whose tokens were measured; the sums below are of these. "In"
	 *  includes what was written to the cache, not what was read from it. */
	tokenTurnCount: number;
	totalTokensIn: number;
	totalTokensOut: number;
	totalTokensCached: number;
}

export interface AgentTurnTotals {
	turnCount: number;
	attributedTurnCount: number;
	sessionCount: number;
	totalDurationMs: number;
	totalWorkingMs: number;
	totalWaitingMs: number;
	totalLinesAdded: number;
	totalLinesDeleted: number;
	totalFilesChanged: number;
	totalPermissionRequests: number;
	totalErrors: number;
	longestTurnMs: number;
	/** Turns whose tokens were measured; the sums below are of these. "In"
	 *  includes what was written to the cache, not what was read from it. */
	tokenTurnCount: number;
	totalTokensIn: number;
	totalTokensOut: number;
	totalTokensCached: number;
}

export type TelemetryBucket = "day" | "month" | "year";
export type TelemetryGroupBy = "none" | "agent" | "workspace";

/** A host command on the Window's own backend, or on `hostId` (a Joined
 *  profile's Host: a Profile id alone names a Profile only within one
 *  backend). */
function onHost<T>(hostId: string | null, ...call: HandlerCall): Promise<T> {
	return hostId ? joinedApi.callOn<T>(hostId, ...call) : invoke<T>(...call);
}

/** A **Statistics filter**: only Turns of one of `agentIds` and in one of
 *  `workspaceIds`. A missing or empty list means no filter on that dimension.
 *  `UNKNOWN_WORKSPACE_KEY` (`telemetryFilter.ts`) picks the Turns with no
 *  Workspace id. */
export interface TelemetryFilter {
	agentIds?: readonly string[];
	workspaceIds?: readonly string[];
}

/** A Workspace the filter menu lists: `id` null for Turns with none; the
 *  name and folder of its latest Turn in the range. */
export interface TelemetryWorkspace {
	id: string | null;
	name: string;
	path: string;
}

/** What the filter menus list: the Agents and Workspaces with finished Turns
 *  in the range, whatever the filter. */
export interface TelemetryDimensions {
	agents: string[];
	workspaces: TelemetryWorkspace[];
}

/** The filter as command arguments: an empty list is left out. */
function filterArgs(filter: TelemetryFilter): {
	agentIds?: readonly string[];
	workspaceIds?: readonly string[];
} {
	const out: {
		agentIds?: readonly string[];
		workspaceIds?: readonly string[];
	} = {};
	if (filter.agentIds?.length) out.agentIds = filter.agentIds;
	if (filter.workspaceIds?.length) out.workspaceIds = filter.workspaceIds;
	return out;
}

export const telemetry = {
	/** Fires in every Window when a Host saved a Turn's tokens, seconds after
	 *  the Turn ended. Payload-free: the receiver reads again. */
	onTokensSaved: (callback: () => void) =>
		listen<unknown>("turn-tokens-saved", () => callback()),

	/** Persist a finalized Turn (idempotent by id). With `tokens`, its Host
	 *  then reads and saves the tokens it used. */
	recordTurn: (turn: AgentTurnRecord, tokens?: TurnTokenSpan) =>
		invoke<void>("telemetry_record_turn", tokens ? { turn, tokens } : { turn }),

	/** Bucketed rollups for one Profile in the `[fromMs, toMs)` window.
	 *  `hostId`: a Joined profile's, read from its Host. */
	buckets: (
		profileId: string,
		fromMs: number,
		toMs: number,
		bucket: TelemetryBucket,
		groupBy: TelemetryGroupBy,
		hostId: string | null = null,
		filter: TelemetryFilter = {},
	) =>
		onHost<AgentTurnBucket[]>(hostId, "telemetry_buckets", {
			profileId,
			fromMs,
			toMs,
			bucket,
			groupBy,
			...filterArgs(filter),
		}),

	/** Overall totals for one Profile in the window. */
	totals: (
		profileId: string,
		fromMs: number,
		toMs: number,
		hostId: string | null = null,
		filter: TelemetryFilter = {},
	) =>
		onHost<AgentTurnTotals>(hostId, "telemetry_totals", {
			profileId,
			fromMs,
			toMs,
			...filterArgs(filter),
		}),

	/** Tokens per model, largest first. */
	models: (
		profileId: string,
		fromMs: number,
		toMs: number,
		hostId: string | null = null,
		filter: TelemetryFilter = {},
	) =>
		onHost<ModelUsage[]>(hostId, "telemetry_models", {
			profileId,
			fromMs,
			toMs,
			...filterArgs(filter),
		}),

	/** Raw Turn rows (drill-down table), newest first. */
	listTurns: (
		profileId: string,
		fromMs: number,
		toMs: number,
		hostId: string | null = null,
		filter: TelemetryFilter = {},
	) =>
		onHost<AgentTurnRecord[]>(hostId, "telemetry_list_turns", {
			profileId,
			fromMs,
			toMs,
			...filterArgs(filter),
		}),

	/** The Agents and Workspaces with Turns in the window, for the filter
	 *  menus. Ignores any filter. */
	dimensions: (
		profileId: string,
		fromMs: number,
		toMs: number,
		hostId: string | null = null,
	) =>
		onHost<TelemetryDimensions>(hostId, "telemetry_dimensions", {
			profileId,
			fromMs,
			toMs,
		}),
};

export const worktrees = {
	/** Every worktree of the repository `cwd` belongs to (primary first). */
	list: (cwd: string) =>
		invoke<WorktreeEntry[]>("list_repo_worktrees", { cwd }),

	/** Create a worktree of the primary's repo, checking out `branch` (created
	 *  from the primary's HEAD if it doesn't exist) at absolute `path`. */
	add: (
		primaryCwd: string,
		branch: string,
		path: string,
		/** In a Joined profile, on its Host. */
		hostId: string | null = null,
	) =>
		onHost<WorktreeEntry>(hostId, "worktree_add", {
			primaryCwd,
			branch,
			path,
		}),

	/** Remove the worktree whose folder is `worktreePath` (deletes the folder,
	 *  prunes git's admin link, keeps the branch). With `workspaceId` it is a
	 *  **Removing worktree** (ADR-0068): the Host lists it as removing while it
	 *  runs and, on success, deletes the Workspace and kills its PTYs itself.
	 *  Without, it only cleans up after a failed create. */
	remove: (
		primaryCwd: string,
		worktreePath: string,
		workspaceId?: string,
		hostId: string | null = null,
	) =>
		onHost<void>(hostId, "worktree_remove", {
			primaryCwd,
			worktreePath,
			workspaceId,
		}),

	/** The Profile's Removing worktrees, for a Window that opens or reloads
	 *  while one runs. */
	removals: (profileId: string) =>
		invoke<WorktreeRemoval[]>("worktree_removals_list", { profileId }),

	/** Drop this Profile's Workspaces whose worktree git no longer lists and
	 *  whose folder is gone (`lib/removedWorktrees.ts`). */
	dropRemoved: (profileId: string) =>
		invoke<void>("worktrees_drop_removed", { profileId }),

	/** True if the worktree at `cwd` has uncommitted/untracked changes. */
	dirty: (cwd: string, hostId: string | null = null) =>
		onHost<boolean>(hostId, "worktree_dirty", { cwd }),

	/** Set this Window's desired set of watched repository common dirs. The
	 *  Rust watcher emits `worktrees-changed` when a CLI add/remove touches one. */
	watchSet: (commonDirs: string[]) =>
		invoke<void>("worktree_watch_set", { commonDirs }),

	/** Fires when a watched repo's worktree set changes on disk. `fromHost`
	 *  is the Host it is on (`null`: this computer). `known`: that backend
	 *  owns the folder as far as this Window knows (ADR-0065); a path no
	 *  Workspace holds counts as the Window's own backend's. */
	onChanged: (
		callback: (
			commonDir: string,
			fromHost: string | null,
			known: boolean,
		) => void,
	): Promise<UnlistenFn> =>
		listen<{ commonDir: string; fromHost?: string }>(
			"worktrees-changed",
			(event) => {
				const p = event.payload;
				callback(
					p.commonDir,
					p.fromHost ?? null,
					sentByOwnerOfPath(p.fromHost, p.commonDir),
				);
			},
		),
};

/** An open GitHub issue, as **New task** lists it. See `gh_commands.rs`. */
export interface GithubIssue {
	number: number;
	title: string;
	url: string;
	updatedAt: string;
	labels: string[];
	assignedToMe: boolean;
}

export const issues = {
	/** Open issues of the repository `cwd` belongs to, highest number first,
	 *  assigned-to-me ones marked. git names the repository where the folder
	 *  is (on its Host); this computer's gh lists them, whatever the Host.
	 *  Rejects with a one-line reason the dialog shows as-is. */
	list: async (cwd: string) => {
		const repo = await git.repoSlug(cwd);
		if (!repo) throw new Error("This folder has no GitHub remote.");
		return invoke<GithubIssue[]>("gh_list_issues", { repo });
	},
};

// The native application menu.
export const appMenu = {
	/** The accelerator shown on (and fired by) the menu's Settings… item —
	 *  the **Open settings** Shortcut spelled for Tauri. Null removes it, for
	 *  an Unbound Shortcut. Rust rebuilds the menu only when it changes. */
	setSettingsAccelerator: (accelerator: string | null) =>
		invoke<void>("set_settings_accelerator", { accelerator }),
};

// GitHub PR data is fetched by the app-global Rust poller (ADR-0019). The
// frontend only hydrates from the cached snapshot, listens for pushes, and
// forwards the user's manual Refresh / settings changes.
export const pr = {
	/** Last poll result cached in Rust, for new Windows to paint instantly
	 *  without triggering a gh call. Null until the first poll completes. */
	snapshot: () => invoke<PrStatePayload | null>("pr_poller_snapshot"),

	/** Force an immediate one-shot poll (manual Refresh). Bypasses the enabled
	 *  flag and the min-gap, and re-checks gh auth. */
	refresh: () => invoke<void>("pr_poller_refresh"),

	/** Mark a PR's notification thread read on GitHub. Rust clears the marker
	 *  in every Window's cache first, then sends the PATCH — to the Host's
	 *  account when `hostId` names one (a **Host-account PR**). */
	markRead: (threadId: string, hostId: string | null) =>
		invoke<void>("pr_mark_read", { threadId, hostId }),

	/** Tell the poller which repositories this Window shows, their Host and
	 *  whether each is its Workspace's main remote. Sent when the set changes. */
	setRepositories: (repositories: WindowRepository[]) =>
		invoke<void>("pr_set_repositories", { repositories }),

	/** Push the persisted polling config: enabled + focused interval (minutes). */
	setConfig: (enabled: boolean, minutes: number) =>
		invoke<void>("pr_poller_set_config", { enabled, minutes }),

	/** Broadcast PR lists pushed by the poller — every Window receives these. */
	onPrState: (
		callback: (payload: PrStatePayload) => void,
	): Promise<UnlistenFn> =>
		listen<PrStatePayload>("pr-state", (event) => callback(event.payload)),

	/** A thread was marked read (from any Window): clear its marker locally.
	 *  Deliberately not a `pr-state` — that one ends a Refresh spin. */
	onUnreadCleared: (
		callback: (cleared: PrUnreadCleared) => void,
	): Promise<UnlistenFn> =>
		listen<PrUnreadCleared>("pr-unread-cleared", (event) =>
			callback(event.payload),
		),

	/** Notification descriptors — emitted to ONE Window so N Windows don't
	 *  each fire duplicate OS notifications. */
	onPrChanges: (callback: (changes: PrChange[]) => void): Promise<UnlistenFn> =>
		listenToThisWindow<PrChange[]>("pr-changes", (event) =>
			callback(event.payload),
		),
};

/**
 * What the **Folder picker** browses with (ADR-0081): the Window's own
 * backend (`hostId` null: this computer, or a Remote profile's Host), or a
 * Joined profile's Host.
 */
export const folderBrowse = {
	list: (hostId: string | null, path: string) =>
		onMachine<DirEntry[]>(hostId, "fs_list_dir", { path }),
	home: (hostId: string | null) => onMachine<string>(hostId, "fs_home_dir", {}),
	roots: (hostId: string | null) => onMachine<string[]>(hostId, "fs_roots", {}),
	create: (hostId: string | null, path: string) =>
		onMachine<void>(hostId, "fs_create_folder", { path }),
};

/**
 * A host command on exactly one machine: `hostId`'s, or the Window's own
 * backend. Unlike `invoke` it never routes by path: a folder being browsed
 * may share its path with a Joined profile's Workspace on another machine.
 */
function onMachine<T>(hostId: string | null, ...call: HandlerCall): Promise<T> {
	if (hostId) return joinedApi.callOn<T>(hostId, ...call);
	const [command, args = {}] = call;
	if (isDemoMode()) return mockInvoke<T>(command, args);
	return realInvoke<T>("host_call", { command, args });
}

/**
 * Files and folders on the machine `machine` names: a Host's id, or
 * `LOCAL_MACHINE` for this computer, also in a Remote profile's Window (where
 * the Window's own backend is the Host). For a file the user chose on one
 * machine: the same path may exist on both, so it is never routed by path.
 */
export const machineFs = {
	list: (machine: string, path: string) =>
		onNamedMachine<DirEntry[]>(machine, "fs_list_dir", { path }),
	home: (machine: string) => onNamedMachine<string>(machine, "fs_home_dir", {}),
	roots: (machine: string) => onNamedMachine<string[]>(machine, "fs_roots", {}),
	create: (machine: string, path: string) =>
		onNamedMachine<void>(machine, "fs_create_folder", { path }),
	read: (machine: string, path: string) =>
		onNamedMachine<FileContent>(machine, "fs_read_file", { path }),
	kinds: (machine: string, paths: string[]) =>
		onNamedMachine<Array<"file" | "dir" | "missing">>(
			machine,
			"fs_path_kinds",
			{ paths },
		),
};

function onNamedMachine<T>(host: string, ...call: HandlerCall): Promise<T> {
	const [command, args = {}] = call;
	if (isDemoMode()) return mockInvoke<T>(command, args);
	return realInvoke<T>("host_call", { command, args, host });
}

/** Files on exactly one machine, for text whose Workspace is gone from the
 *  Window: with no Workspace, a path says nothing about where it is. */
export const machineFiles = {
	read: (hostId: string | null, path: string) =>
		onMachine<FileContent>(hostId, "fs_read_file", { path }),
	write: (hostId: string | null, path: string, content: string) =>
		onMachine<void>(hostId, "fs_write_file", { path, content }),
	kinds: (hostId: string | null, paths: string[]) =>
		onMachine<Array<"file" | "dir" | "missing">>(hostId, "fs_path_kinds", {
			paths,
		}),
};

export const fs = {
	listDir: (path: string) => invoke<DirEntry[]>("fs_list_dir", { path }),
	/** The home folder where the Window's backend runs (a Host's, remotely). */
	homeDir: () => invoke<string>("fs_home_dir"),
	/** The tops of the folder tree there: each drive on Windows, `/` else. */
	roots: () => invoke<string[]>("fs_roots"),

	listFiles: (rootPath: string, maxFiles?: number) =>
		invoke<FileEntry[]>("fs_list_files", { rootPath, maxFiles }),

	indexWorkspaceFiles: (rootPath: string) =>
		invoke<string[]>("fs_index_workspace_files", { rootPath }),

	readFile: (path: string) => invoke<FileContent>("fs_read_file", { path }),

	writeFile: (path: string, content: string) =>
		invoke<void>("fs_write_file", { path, content }),

	fileExists: (path: string) => invoke<boolean>("fs_file_exists", { path }),

	/** What each path is, in order (**File open drop**). */
	pathKinds: (paths: string[]) =>
		invoke<Array<"file" | "dir" | "missing">>("fs_path_kinds", { paths }),

	/** Watch one **Outside file** (ADR-0067); its changes arrive as
	 *  `fs-change` with the file's path as `root` (`onFsChange(path, …)`). */
	watchFileStart: (path: string) =>
		invoke<void>("fs_watch_file_start", { path }),

	watchFileStop: (path: string) => invoke<void>("fs_watch_file_stop", { path }),

	watchStart: (rootPath: string) =>
		invoke<void>("fs_watch_start", { rootPath }),

	watchStop: (rootPath: string) => invoke<void>("fs_watch_stop", { rootPath }),

	onFsChange: (
		rootPath: string,
		callback: (change: {
			paths: string[];
			changedFiles: string[];
			removedFiles: string[];
		}) => void,
	): Promise<UnlistenFn> =>
		listen<{
			root: string;
			paths: string[];
			changedFiles: string[];
			removedFiles: string[];
			fromHost?: string;
		}>("fs-change", (event) => {
			if (
				event.payload.root === rootPath &&
				sentByOwnerOfPath(event.payload.fromHost, rootPath)
			) {
				callback({
					paths: event.payload.paths,
					changedFiles: event.payload.changedFiles,
					removedFiles: event.payload.removedFiles,
				});
			}
		}),

	onGitChange: (rootPath: string, callback: () => void): Promise<UnlistenFn> =>
		listen<{ root: string; fromHost?: string }>("git-change", (event) => {
			if (
				event.payload.root === rootPath &&
				sentByOwnerOfPath(event.payload.fromHost, rootPath)
			) {
				callback();
			}
		}),

	search: (params: {
		rootPath: string;
		query: string;
		caseSensitive: boolean;
		isRegex: boolean;
		wholeWord: boolean;
		includePattern: string | null;
		excludePattern: string | null;
		maxResults?: number;
		searchId: string;
	}) => invoke<SearchResult>("fs_search", { params }),

	/** Subscribe to files streamed by an in-flight `fs_search`, as they're found. */
	onSearchProgress: (
		searchId: string,
		callback: (file: SearchFileResult) => void,
	): Promise<UnlistenFn> =>
		listen<SearchFileResult>(`search-progress-${searchId}`, (event) =>
			callback(event.payload),
		),

	searchCancel: (searchId: string) =>
		invoke<void>("fs_search_cancel", { searchId }),

	createFile: (path: string) => invoke<void>("fs_create_file", { path }),

	createFolder: (path: string) => invoke<void>("fs_create_folder", { path }),

	rename: (from: string, to: string) => invoke<void>("fs_rename", { from, to }),

	deletePath: (path: string) => invoke<void>("fs_delete", { path }),

	revealInFolder: (path: string) =>
		invoke<void>("fs_reveal_in_folder", { path }),
};

export const fonts = {
	listSystemFonts: () => invoke<string[]>("list_system_fonts"),
};

export const shells = {
	listAvailable: () => invoke<AvailableShell[]>("list_available_shells"),

	/** The shell a new PTY spawns with when no `shellPath` is set. Resolved in
	 *  Rust (Git Bash preferred on Windows). Used by file-drop to choose the
	 *  right path style for the "System Default" shell. */
	default: () => invoke<string>("default_shell"),
};

export const agentRegistry = {
	listInstalled: (commands: string[]) =>
		invoke<string[]>("list_installed_agent_commands", { commands }),
	/** Claim the one-time right to seed the per-Agent Watched toggles from what
	 *  is installed. `true` means this caller should seed, and must then call
	 *  `commitSeeding`. Nothing is written to disk yet, so a failure or a quit
	 *  before the seed lands leaves the claim for the next launch. Call it only
	 *  after a scan has actually found something. See ADR-0037. */
	claimSeeding: () => invoke<boolean>("agents_claim_seeding"),
	/** Spend the claim, once the seed has actually been applied. */
	commitSeeding: () => invoke<void>("agents_commit_seeding"),
	/** Whether scans use the real login-shell `$PATH` rather than the minimal
	 *  fallback taken when the shell timed out. A fallback scan can be
	 *  non-empty yet miss agents outside Homebrew (`~/.local/bin`). */
	pathIsResolved: () => invoke<boolean>("agents_path_is_resolved"),
};

/** On-disk registration state of one Agent's hooks (mirrors Rust `HookConfigState`). */
export type HookConfigState = "registered" | "notRegistered" | "configError";

/** Read-only per-Agent provisioning footprint (mirrors Rust `AgentHookStatus`). */
export interface AgentHookStatus {
	agentId: string;
	configPath: string;
	ownership: "merged" | "owned";
	events: string[];
	state: HookConfigState;
}

export const agentHooks = {
	/**
	 * Enable/disable Agent status hooks by (un)provisioning agent configs.
	 * `enabledAgents` are the agent ids whose per-agent toggle is on — only those
	 * get hooks; the rest are stripped. When `enabled` is false, all are stripped.
	 */
	provision: (enabled: boolean, enabledAgents: string[]) =>
		invoke<void>("agent_hooks_provision", { enabled, enabledAgents }),
	/**
	 * Provision hooks at startup. Every Window's settings rehydrate calls this;
	 * Rust runs it once per process (guard), so N Windows don't each rewrite the
	 * same global configs. See ADR-0003 (Revisited).
	 */
	provisionStartup: (enabled: boolean, enabledAgents: string[]) =>
		invoke<void>("agent_hooks_provision_startup", { enabled, enabledAgents }),
	/**
	 * Register hooks for one Agent on demand if missing (creating its config dir
	 * if needed). Called when an Agent is launched. Returns whether it
	 * provisioned. No-op when `enabled` is false or the Agent is unsupported.
	 */
	ensure: (agentId: string, enabled: boolean) =>
		invoke<boolean>("ensure_agent_hooks", { agentId, enabled }),
	/** Per-Agent provisioning footprint for the Settings UI. */
	status: () => invoke<AgentHookStatus[]>("agent_hook_status"),
};

export const metrics = {
	/**
	 * Subscribe to machine CPU + memory load, pushed from Rust
	 * (`app_metrics.rs`) roughly every 1.5s. Heard on this Window only: a local
	 * sample is unmarked, a Host's says `fromHost` (so a local Window never
	 * picks up a Remote Window's Host).
	 */
	onAppMetrics: (
		callback: (metrics: AppMetrics & { fromHost?: string }) => void,
	): Promise<UnlistenFn> =>
		listenToThisWindow<AppMetrics & { fromHost?: string }>(
			"app-metrics",
			(event) => callback(event.payload),
		),
};

/** Metadata for an available app update. Mirrors the Rust `UpdateInfo`. */
export interface UpdateInfo {
	version: string;
	currentVersion: string;
	body: string | null;
	date: string | null;
	/** A Beta (ADR-0092), also one that only GitHub's mark makes so. */
	beta: boolean;
}

/** A snapshot of the app-global updater state. Mirrors the Rust `UpdaterStatus`.
 *  Each Window has its own Zustand store but they all share one Rust
 *  `UpdaterState`, so a Window that didn't run the check/download itself needs
 *  this to learn an update is staged. Both can be set at once: an older
 *  release downloaded and a newer one found since (ADR-0014 addendum). */
export interface UpdaterStatus {
	/** Downloaded, installs on quit. */
	staged: UpdateInfo | null;
	/** Found, not downloaded. Always newer than `staged`. */
	available: UpdateInfo | null;
}

/** One published GitHub Release, reduced to what the app renders. Mirrors the
 *  Rust `ReleaseNote`. `version` has the tag's leading `v` stripped and `body`
 *  is raw Markdown — render it through `ReleaseNotesMarkdown`, never as HTML.
 *  See ADR-0036. */
export interface ReleaseNote {
	version: string;
	body: string;
	publishedAt: string | null;
	url: string;
	/** A Beta (ADR-0092). Hidden off the Beta channel by `visibleReleases`. */
	beta: boolean;
}

/** One page of release notes. `hasMore` is computed Rust-side **before**
 *  unreadable tags are filtered out, so a full page of 30 can arrive here as
 *  fewer entries and still report `true`. It is what lets
 *  `selectReleaseNotes` tell "your version fell off the page" apart from "your
 *  version was never published". See ADR-0036. */
export interface ReleaseNotesPage {
	releases: ReleaseNote[];
	hasMore: boolean;
}

/** Download progress for a staging update. `total` is null until known. */
export interface UpdateDownloadProgress {
	downloaded: number;
	total: number | null;
}

export const updates = {
	/** Manually check for an update. Resolves to null when up to date.
	 *  Stashes any found update Rust-side for a subsequent `download()`.
	 *  `refresh` makes the Beta channel read a fresh releases list, which
	 *  `releaseNotes()` then shares. */
	check: (refresh = false) =>
		invoke<UpdateInfo | null>("updater_check", { refresh }),

	/** Download the pending update and stage it for install (on quit, or via
	 *  `installNow`). Emits progress via `onDownloadProgress`. */
	download: () => invoke<void>("updater_download"),

	/** Install the staged update immediately and restart the app. The caller
	 *  must confirm first — this terminates all Windows, PTYs and Agents. */
	installNow: () => invoke<void>("updater_install_now"),

	/** Read the app-global updater state, for hydrating a freshly-mounted view. */
	status: () => invoke<UpdaterStatus>("updater_status"),

	/** Enable/disable background auto-checks (the app-wide Rust flag). */
	setAutoCheck: (enabled: boolean) =>
		invoke<void>("updater_set_auto_check", { enabled }),

	/** The user's *Get beta versions* choice, null when never made. Rust works
	 *  out the channel from it and the running version (ADR-0092). Only with
	 *  `toggled`, the user flipping the switch, does it replace a choice Rust
	 *  already knows: a new Window's stored copy can be empty or stale. Resolves
	 *  to the choice Rust follows. */
	setBeta: (choice: boolean | null, toggled = false) =>
		invoke<boolean | null>("updater_set_beta", { choice, toggled }),

	/** Published release notes, newest first — one page, betas marked.
	 *  Cached app-globally for an hour; `refresh` spends a request to bypass it.
	 *  Which entries are shown is decided by `visibleReleases` and
	 *  `selectReleaseNotes`. */
	releaseNotes: (refresh = false) =>
		invoke<ReleaseNotesPage>("updater_release_notes", { refresh }),

	/** The running app's version (`tauri.conf.json`). Same command as
	 *  `getVersion()` from `@tauri-apps/api/app`, routed through `invoke` so
	 *  the demo build can answer it. */
	appVersion: () => invoke<string>("plugin:app|version"),

	/** Marks the running version's notes as seen, so the What's new card does
	 *  not return on the next launch. App-global, not per-Window. */
	markVersionSeen: () => invoke<void>("updater_mark_version_seen"),

	/** Fires (focused Window only) when the app has started on a version newer
	 *  than the last one whose notes the user saw. See ADR-0036. */
	onWhatsNew: (callback: (note: ReleaseNote) => void): Promise<UnlistenFn> =>
		listenToThisWindow<ReleaseNote>("whats-new", (event) =>
			callback(event.payload),
		),

	/** Fires (focused Window only) when the Rust background loop finds an update. */
	onUpdateAvailable: (
		callback: (info: UpdateInfo) => void,
	): Promise<UnlistenFn> =>
		listenToThisWindow<UpdateInfo>("update-available", (event) =>
			callback(event.payload),
		),

	/** Fires (every Window) whenever what Rust holds — available or staged —
	 *  changes. Payload-free: re-read with `status()`. Only the Settings window
	 *  listens; the prompt is driven by `onUpdateAvailable`. */
	onStateChanged: (callback: () => void): Promise<UnlistenFn> =>
		listen("updater-state-changed", () => callback()),

	/** Streams download progress while `download()` runs. */
	onDownloadProgress: (
		callback: (progress: UpdateDownloadProgress) => void,
	): Promise<UnlistenFn> =>
		listen<UpdateDownloadProgress>("update-download-progress", (event) =>
			callback(event.payload),
		),
};

export const promptActions = {
	list: () => invoke<PromptActionRow[]>("prompt_actions_list"),

	create: (action: PromptActionCreate) =>
		invoke<PromptActionRow>("prompt_action_create", { action }),

	update: (id: string, updates: PromptActionUpdate) =>
		invoke<PromptActionRow>("prompt_action_update", { id, updates }),

	delete: (id: string) => invoke<void>("prompt_action_delete", { id }),

	reorder: (ids: string[]) => invoke<void>("prompt_actions_reorder", { ids }),

	/** Fires in every Window when the list changes. Deliberately payload-free —
	 *  the receiver re-reads. Shipping the list would reintroduce the whole-array
	 *  clobbering this storage choice exists to avoid (ADR-0039). */
	onChanged: (callback: () => void) =>
		listen<void>("prompt-actions-changed", () => callback()),
};

export const promptAttachments = {
	/** Path(s) for whatever is on the OS clipboard: copied files as they are, or
	 *  an image saved as a content-hashed PNG. Empty when there is nothing to
	 *  attach. Rust reads the clipboard itself, so no bytes cross IPC
	 *  (ADR-0038). */
	fromClipboard: () => invoke<string[]>("prompt_attachment_from_clipboard"),
};

export const clipboardImage = {
	/** Decode an image file and place it on the OS clipboard as PNG, so a running
	 *  agent ingests it via its Ctrl+V clipboard-image path. Backs the "Smart
	 *  image drop" behaviour — see useTerminalFileDrop. Rejects on an unreadable
	 *  or unsupported image (caller falls back to inserting the path). */
	setFromPath: (path: string) =>
		invoke<void>("set_clipboard_image_from_path", { path }),
	/** The clipboard's image, scaled for the **Paste tray** (base64 PNGs), when
	 *  it holds an image and neither text nor copied files; `null` otherwise.
	 *  Only reads the clipboard. */
	peek: () => invoke<PastedImage | null>("clipboard_image_peek"),
	/** Whether the clipboard holds an image and neither text nor copied files.
	 *  Cheap next to `peek`: nothing is encoded (**Smart image paste**). */
	isImagePaste: () => invoke<boolean>("clipboard_is_image_paste"),
};

/** What an image hand-off reads: the clipboard, or one dropped file. */
export type HandoffSource =
	| { source: "clipboard" }
	| { source: "path"; path: string };

/** A finished hand-off: the path the Agent sees, and the tray preview. */
export interface ImageHandoff {
	path: string;
	preview: PastedImage;
}

export const pastedImages = {
	/** **Remote and container image hand-off**: read and prepare an image on
	 *  this computer and save it on `workspaceId`'s Host (or in its container),
	 *  answering with the path the Agent sees there. `host` is how
	 *  `host_call` names a backend: none for the Window's own, a Joined
	 *  Host's id. The image bytes stay in Rust. Rejects with an
	 *  `E_PASTED_IMAGE_*` code (`pastedImageErrors.ts`). */
	handoff: (workspaceId: string, host: string | null, from: HandoffSource) =>
		invoke<ImageHandoff>("pasted_image_handoff", {
			workspaceId,
			...(host ? { host } : {}),
			...from,
		}),
};

/** A clipboard image as `clipboard_image_peek` returns it. */
export interface PastedImage {
	/** Base64 PNG, at most 160 px on its longest side. */
	thumb: string;
	/** Base64 PNG, at most 1600 px on its longest side. */
	full: string;
	/** The original's size. */
	width: number;
	height: number;
}

/** The background new windows show before their page paints (the theme's). */
export const windowBackground = {
	set: (color: string) => invoke<void>("window_background_set", { color }),
};

export const devEnvironments = {
	list: () => invoke<DetectedDevEnvironment[]>("list_dev_environments"),

	/** `hostId`: the folder is on that Host, opened over SSH (phase 10f). */
	launch: (
		id: string,
		workspaceFolder: string,
		file: LaunchFile | null,
		hostId: string | null = null,
	) =>
		invoke<void>("launch_dev_environment", {
			id,
			workspaceFolder,
			file,
			hostId,
		}),
};

// ── Per-Workspace environment variables ──

/** A named set of environment variables owned by a Workspace. Exactly one
 *  Bundle per Workspace is injected into every PTY; the rest are on-demand and
 *  read only through the `abundio-env` helper. */
export interface EnvBundleMeta {
	id: string;
	/** The owning Workspace. For an inherited Bundle this is the main worktree. */
	workspaceId: string;
	name: string;
	injected: boolean;
	position: number;
	varCount: number;
	/** True when this Bundle exists only on the main worktree. */
	inherited: boolean;
}

/** Metadata for one variable. Deliberately carries NO value — plaintext reaches
 *  the frontend only via `env.reveal`, one variable at a time. */
export interface EnvVarMeta {
	id: string;
	bundleId: string;
	name: string;
	/** Plaintext byte length, derived from the ciphertext without decrypting. */
	byteLen: number;
	position: number;
	/** True when the value comes from the main worktree. */
	inherited: boolean;
	/** True when the value cannot be decrypted with the current master key
	 *  (e.g. a database restored onto a machine without it). */
	undecryptable: boolean;
	/** The first four characters of the value, for the collapsed row — null
	 *  when they cannot be shown safely (no key, too short, or not starting
	 *  with four printable non-space characters). See ADR-0048. */
	prefix: string | null;
	updatedAt: number;
}

export interface EnvListResult {
	bundles: EnvBundleMeta[];
	selectedBundle: string;
	vars: EnvVarMeta[];
	/** Non-null when the OS credential store is unavailable, locked or denied.
	 *  The UI shows a banner with Retry and renders every row locked. */
	keyError: string | null;
	/** Resolved size of the injected Bundle, and the platform budget. */
	bytesUsed: number;
	bytesBudget: number;
}

/** Which Bundle new terminals in a Workspace receive. Names and counts only. */
export interface EnvInjectedSummary {
	bundle: string;
	/** Variables the bundle resolves to, inherited ones included. */
	varCount: number;
	/** True when the bundle comes from the main worktree. */
	inherited: boolean;
}

export const env = {
	list: (
		workspaceId: string,
		inheritFromWorkspaceId: string | null,
		bundle: string | null,
	) =>
		invoke<EnvListResult>("env_list", {
			workspaceId,
			inheritFromWorkspaceId,
			bundle,
		}),

	createBundle: (
		workspaceId: string,
		inheritFromWorkspaceId: string | null,
		name: string,
	) =>
		invoke<EnvBundleMeta>("env_bundle_create", {
			workspaceId,
			inheritFromWorkspaceId,
			name,
		}),

	renameBundle: (workspaceId: string, from: string, to: string) =>
		invoke<void>("env_bundle_rename", { workspaceId, from, to }),

	setInjected: (
		workspaceId: string,
		inheritFromWorkspaceId: string | null,
		name: string,
	) =>
		invoke<void>("env_bundle_set_injected", {
			workspaceId,
			inheritFromWorkspaceId,
			name,
		}),

	/** Turn injection off: no bundle is injected until one is chosen again.
	 *  Stored as a flag on the workspace, so a linked worktree stays opted out
	 *  even when its main worktree later injects a different bundle. */
	clearInjected: (workspaceId: string) =>
		invoke<void>("env_bundle_clear_injected", { workspaceId }),

	/** What a terminal spawned right now would receive. Null when injection is
	 *  off. Reads no values, so it never touches the OS credential store. */
	injectedSummary: (
		workspaceId: string,
		inheritFromWorkspaceId: string | null,
	) =>
		invoke<EnvInjectedSummary | null>("env_injected_summary", {
			workspaceId,
			inheritFromWorkspaceId,
		}),

	deleteBundle: (workspaceId: string, name: string) =>
		invoke<void>("env_bundle_delete", { workspaceId, name }),

	upsert: (
		workspaceId: string,
		inheritFromWorkspaceId: string | null,
		bundle: string,
		name: string,
		value: string,
	) =>
		invoke<EnvVarMeta>("env_vars_upsert", {
			workspaceId,
			inheritFromWorkspaceId,
			bundle,
			name,
			value,
		}),

	upsertMany: (
		workspaceId: string,
		inheritFromWorkspaceId: string | null,
		bundle: string,
		entries: { name: string; value: string }[],
	) =>
		invoke<EnvVarMeta[]>("env_vars_upsert_many", {
			workspaceId,
			inheritFromWorkspaceId,
			bundle,
			entries,
		}),

	remove: (workspaceId: string, bundle: string, name: string) =>
		invoke<void>("env_vars_delete", { workspaceId, bundle, name }),

	/** The ONLY call that brings a plaintext value into the JS heap. One
	 *  variable, on an explicit user expand. Keep it that way. */
	reveal: (
		workspaceId: string,
		inheritFromWorkspaceId: string | null,
		bundle: string,
		name: string,
	) =>
		invoke<string>("env_vars_reveal", {
			workspaceId,
			inheritFromWorkspaceId,
			bundle,
			name,
		}),

	reorder: (workspaceId: string, bundle: string, names: string[]) =>
		invoke<void>("env_vars_reorder", { workspaceId, bundle, names }),

	/** Write one Bundle to `path` as `.env` text. Rust resolves AND writes, so
	 *  the plaintext never crosses IPC — the save dialog only supplies the
	 *  path. Own variables only, and all-or-nothing: an unreadable row fails
	 *  the whole export rather than producing a file missing a secret. */
	exportToPath: (
		workspaceId: string,
		bundle: string,
		workspaceName: string,
		path: string,
	) =>
		invoke<string>("env_export_to_path", {
			workspaceId,
			bundle,
			workspaceName,
			path,
		}),

	/** Write one Bundle of a Workspace on the Host `hostId` to `path` on THIS
	 *  computer. Rust asks the Host for the text and writes it here; as with
	 *  `exportToPath`, the plaintext never enters the webview. */
	exportToLocalPath: (
		workspaceId: string,
		bundle: string,
		workspaceName: string,
		path: string,
		hostId: string,
	) =>
		invoke<string>("env_export_to_local_path", {
			workspaceId,
			bundle,
			workspaceName,
			path,
			hostId,
		}),

	/** Drop the cached master key and re-read the credential store. Returns
	 *  true when the key is available again. Process-global: affects every
	 *  window, which is the right semantics for "the keychain was unlocked". */
	retryKey: () => invoke<boolean>("env_retry_key"),
};

/** Which of its two views a markdown **File window** shows (ADR-0046). */
export type { MarkdownView };

/** What a **File window** shows (ADR-0049). */
export type FileWindowKind = "text" | "image" | "pdf" | "diff" | "commit-diff";

/** What to open in a File window. Text and image paths are absolute; diff
 *  paths are Workspace-relative, as git and diff panes spell them. */
export type FileWindowTarget =
	| {
			kind: "text";
			filePath: string;
			/** The view a markdown window opens in (ADR-0061); absent: the
			 *  one it was last in. A window already open keeps its own. */
			view?: MarkdownView;
	  }
	| { kind: "image"; filePath: string }
	| { kind: "pdf"; filePath: string }
	| { kind: "diff"; filePath: string; diffSection: string }
	| { kind: "commit-diff"; filePath: string; commitOid: string };

export interface FileWindowInfo {
	workspaceId: string;
	workspaceName: string;
	rootFolder: string;
	baseBranch: string | null;
	kind: FileWindowKind;
	filePath: string;
	commitOid: string | null;
	diffSection: string | null;
	view: MarkdownView;
	/** A PDF window's remembered page and zoom; `null`: none yet. */
	pdfPosition: PdfPosition | null;
}

/** One open File window, as the Navigator lists it. */
export interface OpenFileWindow {
	label: string;
	workspaceId: string;
	kind: FileWindowKind;
	filePath: string;
	commitOid: string | null;
}

export interface DirtyFileWindow {
	label: string;
	filePath: string;
}

/** A File window's unsaved text, handed to its Profile window. */
export interface FileWindowText {
	workspaceName: string;
	filePath: string;
	content: string;
	/** What was on disk when it was last read or saved. */
	base: string;
}

export const fileWindows = {
	/** Opens the target's File window, or focuses the one showing it. */
	open: (workspaceId: string, target: FileWindowTarget) =>
		invoke<void>("file_window_open", {
			workspaceId,
			kind: target.kind,
			filePath: target.filePath,
			commitOid: target.kind === "commit-diff" ? target.commitOid : null,
			diffSection: target.kind === "diff" ? target.diffSection : null,
			view: target.kind === "text" ? (target.view ?? null) : null,
		}),

	/** The calling File window's target, Workspace and last view. */
	info: () => invoke<FileWindowInfo>("file_window_info"),

	setView: (view: MarkdownView) =>
		invoke<void>("file_window_set_view", { view }),

	setPdfPosition: (position: PdfPosition) =>
		invoke<void>("file_window_set_pdf_position", { position }),

	setDirty: (dirty: boolean) =>
		invoke<void>("file_window_set_dirty", { dirty }),

	/** The user closed this window themselves: do not reopen it. */
	forget: () => invoke<void>("file_window_forget"),

	/** Open File windows of these Workspaces with unsaved edits. */
	dirty: (workspaceIds: string[]) =>
		invoke<DirtyFileWindow[]>("file_windows_dirty", { workspaceIds }),

	/** Asks these windows to save; each reports itself clean when done. */
	save: (labels: string[]) => invoke<void>("file_windows_save", { labels }),

	/** Closes these Workspaces' File windows and remembers them. */
	close: (workspaceIds: string[]) =>
		invoke<void>("file_windows_close", { workspaceIds }),

	/** Reopens a Workspace's remembered File windows. */
	restore: (workspaceId: string) =>
		invoke<void>("file_windows_restore", { workspaceId }),

	/** The open File windows of these Workspaces. */
	list: (workspaceIds: string[]) =>
		invoke<OpenFileWindow[]>("file_windows_list", { workspaceIds }),

	/** Brings one open File window to the front and focuses it. */
	focus: (label: string) => invoke<void>("file_window_focus", { label }),

	/** Raises a Workspace's open File windows without focusing them. */
	raise: (workspaceId: string) =>
		invoke<void>("file_windows_raise", { workspaceId }),

	/** Closes these Workspaces' File windows when no one could be asked about
	 *  their unsaved text (closed or removed elsewhere): each sends it to
	 *  this Window (`onUnsavedText`) and closes, still remembered. Works for
	 *  a Workspace whose rows are gone too. */
	handOver: (workspaceIds: string[], from: string) =>
		emit("file-window-hand-over", { workspaceIds, from }),
	onHandOver: (
		callback: (e: { workspaceIds: string[]; from: string }) => void,
	) =>
		listen<{ workspaceIds: string[]; from: string }>(
			"file-window-hand-over",
			(e) => callback(e.payload),
		),
	sendUnsavedText: (to: string, text: FileWindowText) =>
		emitToWindow(to, "file-window-unsaved-text", text),
	onUnsavedText: (callback: (text: FileWindowText) => void) =>
		listenToThisWindow<FileWindowText>("file-window-unsaved-text", (e) =>
			callback(e.payload),
		),

	/** Rust aims this at one File window, so it is heard on this webview. */
	onSaveRequested: (callback: () => void) =>
		listenToThisWindow<void>("file-window-save", () => callback()),

	/** Rust changed this window's row under it (a live diff opened again from
	 *  another section): re-read `info`. */
	onReloadRequested: (callback: () => void) =>
		listenToThisWindow<void>("file-window-reload", () => callback()),
};

// ── Agent control (ADR-0054) ──

/** One `abundio` call, as Rust forwards it to the Window that owns the
 *  caller's Workspace. `request` is typed in `lib/agentControl/types.ts`. */
export interface AgentControlRequestEvent {
	id: string;
	caller: { ptyId: string; paneId: string; workspaceId: string };
	/** The Workspace the call acts on (the caller's unless it named another
	 *  with `--workspace`), and whether this Window must open it first. */
	target?: { workspaceId: string; open: boolean };
	request: unknown;
	/** The Host that sent it; none: this Window's own backend. */
	fromHost?: string;
}

export type AgentControlReply =
	| { result: unknown }
	| { error: { code: string; message: string } };

export type AgentControlEffect =
	| {
			type: "begin";
			id: string;
			callerPaneId: string;
			targetPaneId: string;
			by: string;
			kind: "read" | "act";
	  }
	| { type: "end"; id: string }
	/** Bytes Rust typed into a pane (`agent prompt`): keep them as the
	 *  keystrokes they stand for. */
	| { type: "input"; paneId: string; data: string }
	/** `--focus` on a pane an Agent opened: show it. */
	| { type: "focus"; workspaceId: string; tabId: string; paneId: string };

/** What a hook Rust applied leaves for the Window (`hook_apply::HookNotice`). */
export interface HookNotice {
	ptyId: string;
	agent: string;
	/** An Agent runs in the pane: record which, and stamp it (and its
	 *  session id) on the pane. */
	adopted: boolean;
	/** A Session end: Turn telemetry closes the open Turn as one. */
	sessionEnd: boolean;
	sessionId: string | null;
	dropped: string | null;
}

/** What one pane's Agent shows the user (ADR-0056), as its Host keeps it:
 *  its **Attention flag** and its **Progress line**. */
export interface PaneSignals {
	paneId: string;
	workspaceId: string;
	flag: {
		id: string;
		message: string;
		/** Epoch milliseconds. */
		at: number;
		/** The Agent, as the user knows it. */
		by: string;
		/** Its server put it there after it restarted (ADR-0101): it stays
		 *  while the Agent starts or works, and pops no notification. */
		restart?: boolean;
	} | null;
	progress: string | null;
}

/** A Workspace of a Host whose Agents did not start after its restart. */
export interface RestartNotStarted {
	workspaceId: string;
	workspaceName: string;
	profileId: string;
	profileName: string;
	agents: number;
	why: string;
}

/** What the last restart of a Host's server did (`bring_back.rs`). */
export interface ServerRestart {
	id: string;
	/** When it started again, epoch milliseconds, by the Host's clock. */
	at: number;
	/** `retrying`: only Workspaces that are not ready yet are left. */
	phase: "starting" | "retrying" | "done";
	cameBack: number;
	continued: number;
	needsYou: {
		paneId: string;
		workspaceId: string;
		workspaceName: string;
		profileId: string;
		profileName: string;
		name: string;
		why: string;
	}[];
	notStarted: RestartNotStarted[];
	retrying: RestartNotStarted[];
	/** It crashed too often, and started nothing. */
	crashLimit: boolean;
	notified: boolean;
}

/** What a Host's last restart did, until one Client has shown it (ADR-0101).
 *  `hostId`: a Joined profile's Host, or `null` for the Window's own. */
export const serverRestart = {
	get: (hostId: string | null) =>
		onHost<ServerRestart | null>(hostId, "server_restart_get"),
	/** Take it to show it: `null` when another Client did. */
	claim: (hostId: string | null, id: string) =>
		onHost<ServerRestart | null>(hostId, "server_restart_claim", { id }),
	/** Whether this Client is the one to pop its desktop notification. */
	notify: (hostId: string | null, id: string) =>
		onHost<boolean>(hostId, "server_restart_notify", { id }),
	/** It changed on the Host `fromHost`. */
	onChanged: (cb: (fromHost: string | undefined) => void) =>
		listenToThisWindow<{ fromHost?: string }>("server-restart-changed", (e) =>
			cb(e.payload.fromHost),
		),
};

export const agentSignals = {
	/** Every flag and Progress line of a Profile's panes. `hostId`: a Joined
	 *  profile's Host, or `null` for the Window's own backend. */
	list: (hostId: string | null, profileId: string) =>
		hostId
			? joinedApi.callOn<PaneSignals[]>(hostId, "agent_signals_list", {
					profileId,
				})
			: invoke<PaneSignals[]>("agent_signals_list", { profileId }),
	/** The user has seen a flag, or (no `flagId`) the pane's Agent left: gone
	 *  in every app. */
	clear: (profileId: string, paneId: string, flagId: string | null) =>
		invoke<void>("agent_signal_clear", { profileId, paneId, flagId }),
	/** A pane's flag or Progress line changed on its Host. */
	onChanged: (cb: (now: PaneSignals) => void) =>
		listenToThisWindow<PaneSignals & { fromHost?: string }>(
			"agent-signals-changed",
			(e) => {
				if (
					sentByOwnerOf(e.payload.fromHost, "pane", e.payload.paneId, {
						unknownOk: true,
					})
				)
					cb(e.payload);
			},
		),
};

/** **Repeating tasks** (ADR-0103), kept by the Workspace's Host. */
export const repeatingApi = {
	/** Every task of a Profile's Workspaces. `hostId`: a Joined profile's
	 *  Host, or `null` for the Window's own backend. */
	list: (hostId: string | null, profileId: string) =>
		onHost<RepeatingTask[]>(hostId, "repeating_tasks_list", { profileId }),
	/** A task's Runs, newest first, with their final texts. */
	runs: (workspaceId: string, taskId: string) =>
		invoke<RepeatingRun[]>("repeating_task_runs", { workspaceId, taskId }),
	create: (workspaceId: string, task: RepeatingTaskInput) =>
		invoke<unknown>("repeating_task_create", { workspaceId, task }),
	/** From the next Run on. */
	update: (workspaceId: string, taskId: string, task: RepeatingTaskInput) =>
		invoke<void>("repeating_task_update", { workspaceId, taskId, task }),
	act: (workspaceId: string, taskId: string, action: RepeatingAction) =>
		invoke<void>("repeating_task_act", { workspaceId, taskId, action }),
	/** What the user must be told; each goes to the first app that asks. */
	claimNotices: (hostId: string | null, profileId: string) =>
		onHost<RepeatingNotice[]>(hostId, "repeating_notices_claim", {
			profileId,
		}),
	/** Something changed, on the Host given (none: this computer). */
	onChanged: (cb: (fromHost: string | undefined) => void) =>
		listenToThisWindow<{ fromHost?: string } | null>(
			"repeating-tasks-changed",
			(e) => cb(e.payload?.fromHost),
		),
};

export const agentControl = {
	reply: (id: string, reply: AgentControlReply) =>
		invoke<boolean>("agent_control_reply", { id, reply }),

	enabled: () => invoke<boolean>("agent_control_enabled"),

	setEnabled: (enabled: boolean) =>
		invoke<void>("agent_control_set_enabled", { enabled }),

	/** Whether `paneId` may take `handle`, checked against every layout of
	 *  the Profile (ADR-0055). */
	handleCheck: (workspaceId: string, paneId: string, handle: string) =>
		invoke<
			| { ok: true }
			| { ok: false; code: "invalid_handle" | "handle_taken"; message: string }
		>("agent_handle_check", { workspaceId, paneId, handle }),

	/** The lowest free **Default handle** for `prefix` (its **Handle
	 *  prefix**) in the Profile, reserved for `paneId` for a few seconds. */
	handleDefault: (workspaceId: string, paneId: string, prefix: string) =>
		invoke<string>("agent_handle_default", { workspaceId, paneId, prefix }),

	/** Rust aims requests at the owning Window, so they are heard here only. */
	onRequest: (cb: (e: AgentControlRequestEvent) => void) =>
		listenToThisWindow<AgentControlRequestEvent>("agent-control-request", (e) =>
			cb(e.payload),
		),

	/** Tell every Window a pane closed, so each frees what it owned there. */
	paneClosed: (paneId: string) =>
		invoke<void>("agent_control_pane_closed", { paneId }),

	/** A pane closed in some Window (a broadcast, heard by every Window). */
	onPaneClosed: (cb: (paneId: string) => void) =>
		listen<{ paneId: string; fromHost?: string }>(
			"agent-control-pane-closed",
			(e) => {
				if (
					sentByOwnerOf(e.payload.fromHost, "pane", e.payload.paneId, {
						unknownOk: true,
					})
				)
					cb(e.payload.paneId);
			},
		),

	/** What the user sees of a call Rust answers itself: the target's
	 *  Control badge and the Orchestrator graph's line, begun and ended. */
	onEffect: (cb: (e: AgentControlEffect) => void) =>
		listenToThisWindow<AgentControlEffect & { fromHost?: string }>(
			"agent-control-effect",
			(e) => {
				const p = e.payload;
				// An end only stops what a begin started; a begin or input
				// must name a pane of the sender's own (ADR-0065).
				const pane =
					p.type === "begin"
						? p.targetPaneId
						: p.type === "input" || p.type === "focus"
							? p.paneId
							: null;
				if (
					pane === null ||
					sentByOwnerOf(p.fromHost, "pane", pane, { unknownOk: true })
				)
					cb(p);
			},
		),
	/** Rust stopped waiting for this request (timeout, an interrupted CLI). */
	onCancel: (cb: (id: string) => void) =>
		listenToThisWindow<{ id: string }>("agent-control-cancel", (e) =>
			cb(e.payload.id),
		),
};

/** What is at one place the Abundio skill is installed (mirrors Rust
 *  `SkillEntryStatus`). `shared` is `~/.agents/skills/abundio`, read by every
 *  built-in Agent but two; `claude` and `lumo` are those Agents' own entries. */
export interface AgentSkillStatus {
	location: "shared" | "claude" | "lumo";
	path: string;
	state: "absent" | "installed" | "outdated" | "linked" | "conflict";
}

/** **Skill provisioning** (ADR-0054). */
export const agentSkill = {
	provision: (enabled: boolean, enabledAgents: string[]) =>
		invoke<void>("agent_skill_provision", { enabled, enabledAgents }),
	/** Once per process, however many Windows call it: rewrites the skill so
	 *  an upgraded app installs its new text. */
	provisionStartup: (enabled: boolean, enabledAgents: string[]) =>
		invoke<void>("agent_skill_provision_startup", { enabled, enabledAgents }),
	status: () => invoke<AgentSkillStatus[]>("agent_skill_status"),
};

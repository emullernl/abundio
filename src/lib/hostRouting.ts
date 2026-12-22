/**
 * Which backend a host command goes to (docs/plans/remote-hosts.md phase
 * 10). A Window shows its own Profile's Workspaces, on its own backend (this
 * computer, or the Host of a remote Window), and those of each **Joined
 * profile**, on that profile's Host. A call about a joined Workspace, or a
 * Tab, pane, PTY or file of one, goes to its Host; everything else goes
 * where it always did. With nothing joined, nothing changes.
 *
 * The Workspace store tells this module which Workspaces are joined and how
 * to find the Workspace of a Tab, pane, PTY or path (`setRoutingLookups`);
 * this module never imports a store, as `ipc.ts` imports it.
 *
 * Rust routes two things itself: a reply to an Agent control request goes
 * back to the Host that asked, and the settings every backend needs
 * (`TO_EVERY_BACKEND` in `host_commands.rs`) go to each joined Host too.
 *
 * Each command's route is in the command table (`commands.ts`, ADR-0089).
 */
import { commandEntry, type Route, type RouteBy } from "./commands";

/** Where the Workspace of a Tab, pane, PTY or path is. */
export interface RoutingLookups {
	workspaceOfTab: (tabId: string) => string | undefined;
	workspaceOfPane: (paneId: string) => string | undefined;
	workspaceOfPty: (ptyId: string) => string | undefined;
	/** The Workspace whose folder holds `path` (the deepest one). */
	workspaceOfPath: (path: string) => string | undefined;
}

let lookups: RoutingLookups | null = null;
/** Joined Workspace → its Host's id. */
const joinedWorkspaces = new Map<string, string>();
/** A search started on a Host → that Host, for its cancel. */
const searches = new Map<string, string>();

export function setRoutingLookups(l: RoutingLookups): void {
	lookups = l;
}

/** A Workspace of a Joined profile is on `hostId`; `null`: not joined. */
export function setJoinedWorkspace(
	workspaceId: string,
	hostId: string | null,
): void {
	if (hostId) joinedWorkspaces.set(workspaceId, hostId);
	else joinedWorkspaces.delete(workspaceId);
}

/** The Host a joined Workspace is on, if it is one. */
export function joinedHostOfWorkspace(workspaceId: string): string | null {
	return joinedWorkspaces.get(workspaceId) ?? null;
}

function at(args: Record<string, unknown>, dotted: string): unknown {
	let v: unknown = args;
	for (const k of dotted.split(".")) {
		if (v === null || typeof v !== "object") return undefined;
		v = (v as Record<string, unknown>)[k];
	}
	return v;
}

/** The Window's own backend: `null` for this computer, a Host's id for a
 *  remote Window (the profile store sets it). */
let ownHost: string | null = null;
export function setOwnHost(hostId: string | null): void {
	ownHost = hostId;
}

/**
 * Whether an event that names `id` came from the backend that owns it
 * (ADR-0065): a Host speaks only for its own Workspaces, never this
 * computer's. `fromHost` is what the desktop stamped on a Host's event;
 * none means this computer's own backend.
 */
export function sentByOwnerOf(
	fromHost: unknown,
	by: "workspace" | "tab" | "pane" | "pty",
	id: string | null | undefined,
	opts: { unknownOk?: boolean } = {},
): boolean {
	const from = typeof fromHost === "string" ? fromHost : null;
	if (!id) return from === ownHost;
	const ws =
		by === "workspace"
			? id
			: by === "tab"
				? lookups?.workspaceOfTab(id)
				: by === "pane"
					? lookups?.workspaceOfPane(id)
					: lookups?.workspaceOfPty(id);
	// Not known here yet (a pane or PTY just started on its backend): no
	// Workspace to speak for, so nothing of this computer's is reached.
	if (!ws) return opts.unknownOk === true || from === ownHost;
	return from === (joinedWorkspaces.get(ws) ?? ownHost);
}

/** `sentByOwnerOf` for an event naming a folder (a file watch's root, a
 *  repository's git folder): its owner is the Workspace holding the path,
 *  and a path no Workspace holds is the Window's own backend's. */
export function sentByOwnerOfPath(
	fromHost: unknown,
	path: string | null | undefined,
): boolean {
	const from = typeof fromHost === "string" ? fromHost : null;
	const ws = path ? lookups?.workspaceOfPath(path) : undefined;
	return from === ((ws ? joinedWorkspaces.get(ws) : null) ?? ownHost);
}

/** The Host of one thing, or `null` for the Window's own backend. */
function hostOf(by: RouteBy, id: string): string | null {
	// A Profile id names a Profile only within one backend (every database
	// seeds the same Default id), so it always means the Window's own; calls
	// about a Joined profile name its Host (`joinedApi.callOn`).
	if (by === "profile") return null;
	let ws: string | undefined;
	if (by === "workspace") ws = id;
	else if (by === "tab") ws = lookups?.workspaceOfTab(id);
	else if (by === "pane") ws = lookups?.workspaceOfPane(id);
	else if (by === "pty") ws = lookups?.workspaceOfPty(id);
	else ws = lookups?.workspaceOfPath(id);
	return ws ? (joinedWorkspaces.get(ws) ?? null) : null;
}

/** One call to make: `host` is a Host's id, or `null` for the Window's own
 *  backend. */
export interface RoutedCall {
	host: string | null;
	args: Record<string, unknown>;
}

/** Whether the argument `dotted` names was left out. An empty list on the
 *  way (`ids.0` of no ids) is not: there is nothing to route. */
function leftOut(args: Record<string, unknown>, dotted: string): boolean {
	const dot = dotted.lastIndexOf(".");
	const list = dot < 0 ? null : at(args, dotted.slice(0, dot));
	return (
		!(Array.isArray(list) && list.length === 0) && at(args, dotted) == null
	);
}

const warned = new Set<string>();

/** Say once per command that the argument deciding its backend was left
 *  out: it goes to the Window's own, which may be the wrong computer. Also
 *  while nothing is joined, or nobody would see it until it matters. */
function warnWhenUnrouted(
	command: string,
	route: Route,
	args: Record<string, unknown>,
): void {
	if (warned.has(command)) return;
	let needs: string;
	if ("split" in route) {
		if (Array.isArray(at(args, route.split))) return;
		needs = route.split;
	} else {
		if (!("arg" in route) || !leftOut(args, route.arg)) return;
		if (route.or && !leftOut(args, route.or.arg)) return;
		needs = route.arg;
	}
	warned.add(command);
	console.warn(
		`[host] ${command} has no ${needs} to route by; it goes to this Window's own backend`,
	);
}

/** The call(s) to make for one host command. Several only for a list
 *  argument whose items are on different backends; the Window's own
 *  backend always gets its part, even when empty, as before. */
export function routeCall(
	command: string,
	args: Record<string, unknown>,
): RoutedCall[] {
	const route: Route = commandEntry(command)?.route ?? { by: "own" };
	if (!("split" in route) && route.by === "local") {
		return [{ host: "local", args }];
	}
	warnWhenUnrouted(command, route, args);
	if (joinedWorkspaces.size === 0) {
		return [{ host: null, args }];
	}
	if (command === "fs_search_cancel") {
		const id = args.searchId;
		const host = typeof id === "string" ? (searches.get(id) ?? null) : null;
		if (typeof id === "string") searches.delete(id);
		return [{ host, args }];
	}
	if ("split" in route) {
		const list = at(args, route.split);
		if (!Array.isArray(list)) return [{ host: null, args }];
		const groups = new Map<string | null, unknown[]>([[null, []]]);
		for (const item of list) {
			const id =
				typeof item === "string" || !route.key
					? item
					: (item as Record<string, unknown> | null)?.[route.key];
			const host = typeof id === "string" ? hostOf(route.by, id) : null;
			const g = groups.get(host) ?? [];
			g.push(item);
			groups.set(host, g);
		}
		return [...groups].map(([host, items]) => ({
			host,
			args: { ...args, [route.split]: items },
		}));
	}
	if (!("arg" in route)) return [{ host: null, args }];
	let value = at(args, route.arg);
	let by = route.by;
	if (typeof value !== "string" && route.or) {
		by = route.or.by;
		value = at(args, route.or.arg);
	}
	const host = typeof value === "string" ? hostOf(by, value) : null;
	if (command === "fs_search" && host) {
		const id = at(args, "params.searchId");
		if (typeof id === "string") searches.set(id, host);
	}
	return [{ host, args }];
}

/** The answers of a split call, as one: lists joined, else the Window's
 *  own backend's answer. */
export function mergeAnswers(answers: unknown[]): unknown {
	if (answers.length === 1) return answers[0];
	if (answers.every(Array.isArray)) return (answers as unknown[][]).flat();
	return answers[0];
}

/** Join the answers of a split call whose backends each answer by themselves
 *  (`git_workspaces_summary`, ADR-0095): a rejected backend contributes
 *  nothing, so an offline Host never fails the others. */
export function joinSettledAnswers(
	results: PromiseSettledResult<unknown>[],
): unknown[] {
	const out: unknown[] = [];
	for (const r of results) {
		if (r.status === "fulfilled" && Array.isArray(r.value))
			out.push(...r.value);
	}
	return out;
}

/** As `joinSettledAnswers`, for a call that must still fail when no backend
 *  answered (`status_apply`: an answer lost to another Host being offline
 *  would leave a pane without its Agent). */
export function joinAnyAnswers(
	results: PromiseSettledResult<unknown>[],
): unknown[] {
	const failed = results.find((r) => r.status === "rejected");
	if (failed && results.every((r) => r.status === "rejected")) {
		throw failed.reason;
	}
	return joinSettledAnswers(results);
}

/** For tests: forget everything joined, and what was warned about. */
export function resetRouting(): void {
	warned.clear();
	joinedWorkspaces.clear();
	searches.clear();
	lookups = null;
}

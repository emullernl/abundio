// The Window side of **Agent control** (ADR-0054). The Host carries out every
// call itself, with or without a Window (ADR-0100). It asks a Window only to
// show a file (`file open`) and which files hold unsaved text, and tells it
// what to draw: the Control badge, the Orchestrator graph's line, `--focus`.

import { useControlBadgeStore } from "../../stores/controlBadgeStore";
import {
	subscribeStatusChange,
	usePtyActivityStore,
} from "../../stores/ptyActivityStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { dropClosedPane, releaseOwner } from "../closePane";
import { pulseControlActivity, startControlActivity } from "../controlActivity";
import { fleetConsoleShowing } from "../fleetFocus";
import { sentByOwnerOf } from "../hostRouting";
import {
	type AgentControlEffect,
	type AgentControlReply,
	type AgentControlRequestEvent,
	agentControl,
} from "../ipc";
import { findPaneLocation, revealPane } from "../paneLocation";
import { noteControlInput } from "../terminalManager";
import { unsavedFileNames } from "../unsavedText";
import { openFileFor } from "./fileOpen";
import { type ControlCaller, ControlError, type ControlRequest } from "./types";
import { startSignals } from "./userSignals";

/** Where a call acts (ADR-0055): the caller's own Workspace unless Rust
 *  resolved `--workspace` to another one of its Profile. */
export interface ControlTarget {
	workspaceId: string;
}

/** How long a Workspace or pane the Host just made may take to reach this
 *  Window: the Host tells of it first, but its list is read again. */
export const ARRIVAL_LIMIT_MS = 8_000;

/** Resolves once `there()` holds, checked on every change of the Workspaces;
 *  `false` when it does not in time, or `signal` aborts. */
function whenThere(
	there: () => boolean,
	signal?: AbortSignal,
): Promise<boolean> {
	if (there()) return Promise.resolve(true);
	return new Promise((resolve) => {
		const done = (ok: boolean) => {
			clearTimeout(timer);
			unsubscribe();
			signal?.removeEventListener("abort", onAbort);
			resolve(ok);
		};
		const onAbort = () => done(false);
		const timer = setTimeout(() => done(false), ARRIVAL_LIMIT_MS);
		const unsubscribe = useWorkspaceStore.subscribe(() => {
			if (there()) done(true);
		});
		signal?.addEventListener("abort", onAbort);
	});
}

const known = (workspaceId: string) =>
	useWorkspaceStore.getState().workspaces.some((w) => w.id === workspaceId);

/** Have a Workspace open here, in the background: the Host opened it, and
 *  its word may still be on the way. */
async function ensureOpened(workspaceId: string): Promise<void> {
	usePtyActivityStore.getState().markWorkspaceOpened(workspaceId);
	if (!usePtyActivityStore.getState().openedWorkspaceIds.has(workspaceId)) {
		// markWorkspaceOpened refuses a Missing folder (ADR-0053).
		throw new ControlError(
			"folder_missing",
			"that Workspace's folder is missing, so it cannot be opened",
		);
	}
}

/** Carry out one request. Throws `ControlError` for an answer the Agent
 *  should see as an error. Exported for tests. */
export async function runRequest(
	caller: ControlCaller,
	request: ControlRequest,
	signal: AbortSignal = new AbortController().signal,
	target?: ControlTarget,
): Promise<unknown> {
	switch (request.op) {
		case "file.open": {
			const workspaceId = target?.workspaceId ?? caller.workspaceId;
			await whenThere(() => known(workspaceId), signal);
			// The Host has already told the Agent it was not shown.
			if (signal.aborted) throw new ControlError("cancelled", "cancelled");
			const reply = await openFileFor(caller, request, workspaceId, () =>
				ensureOpened(workspaceId),
			);
			// The caller's node pulses in the Orchestrator graph.
			pulseControlActivity(caller.paneId);
			return reply;
		}
		case "unsaved.check":
			return {
				unsaved: await unsavedFileNames(request.workspaceIds).catch(() => {
					// Not knowing is no licence to go on: nobody could be asked.
					throw new ControlError(
						"state_unknown",
						"could not check that Workspace's File windows for unsaved edits",
					);
				}),
			};
		default:
			throw new ControlError(
				"unsupported",
				`\`${(request as { op: string }).op}\` is not available in this version of Abundio`,
			);
	}
}

/** Turn a handler's outcome into the reply Rust expects. */
export function toReply(
	outcome: PromiseSettledResult<unknown>,
): AgentControlReply {
	if (outcome.status === "fulfilled") return { result: outcome.value ?? null };
	const err = outcome.reason;
	if (err instanceof ControlError) {
		return { error: { code: err.code, message: err.message } };
	}
	return {
		error: {
			code: "internal",
			message: err instanceof Error ? err.message : String(err),
		},
	};
}

/** Requests still running, so Rust's cancel (its timeout) can stop them. */
const running = new Map<string, AbortController>();

/** Whether a request names only Workspaces of the backend that sent it: a
 *  Host acts only on its own, never this computer's (ADR-0065). */
function fromItsOwner(e: AgentControlRequestEvent): boolean {
	const request = e.request as Partial<
		Extract<ControlRequest, { op: "unsaved.check" }>
	>;
	const named = [
		e.caller.workspaceId,
		e.target?.workspaceId,
		...(request.workspaceIds ?? []),
	].filter((id): id is string => !!id);
	if (e.fromHost && named.length === 0) return false;
	return named.every((id) => sentByOwnerOf(e.fromHost, "workspace", id));
}

async function onRequest(e: AgentControlRequestEvent): Promise<void> {
	if (!fromItsOwner(e)) {
		console.warn("[control] refused a request for another backend's Workspace");
		await agentControl
			.reply(
				e.id,
				toReply({
					status: "rejected",
					reason: new ControlError(
						"out_of_reach",
						"that Workspace is not on the machine that asked",
					),
				}),
			)
			.catch(() => {});
		return;
	}
	const abort = new AbortController();
	running.set(e.id, abort);
	const [outcome] = await Promise.allSettled([
		runRequest(e.caller, e.request as ControlRequest, abort.signal, e.target),
	]);
	running.delete(e.id);
	// Rust has stopped listening; it already answered the Agent.
	if (abort.signal.aborted) return;
	await agentControl.reply(e.id, toReply(outcome)).catch(() => {});
}

/** The pane a PTY belongs to, among this Window's panes. */
function paneOfPty(ptyId: string): string | undefined {
	const map = usePtyActivityStore.getState().panePtyMap;
	return Object.keys(map).find((paneId) => map[paneId] === ptyId);
}

const effectEnds = new Map<string, () => void>();

/** `--focus` on a pane an Agent opened: show it once it is here. */
async function focusPane(paneId: string): Promise<void> {
	if (!(await whenThere(() => findPaneLocation(paneId) !== null))) return;
	const loc = findPaneLocation(paneId);
	if (!loc) return;
	revealPane(paneId, loc.workspaceId, loc.tabId);
	if (fleetConsoleShowing()) {
		useWindowUiStore.getState().setFocusedTile(paneId);
	}
}

/** Draw (or end) what the user sees of a call the Host carries out: the
 *  target's Control badge, the Orchestrator graph's line, the pane shown for
 *  `--focus`. Exported for tests. */
export function applyControlEffect(e: AgentControlEffect): void {
	if (e.type === "input") {
		noteControlInput(e.paneId, e.data);
		return;
	}
	if (e.type === "focus") {
		void focusPane(e.paneId);
		return;
	}
	if (e.type === "end") {
		effectEnds.get(e.id)?.();
		effectEnds.delete(e.id);
		return;
	}
	const endBadge = useControlBadgeStore.getState().begin(e.targetPaneId, e.by);
	const endLine = startControlActivity({
		callerPaneId: e.callerPaneId,
		targetPaneId: e.targetPaneId,
		kind: e.kind,
	});
	effectEnds.set(e.id, () => {
		endBadge();
		endLine();
	});
}

/**
 * Answer Agent control requests aimed at this Window, and draw its effects.
 * Profile windows only: File windows and Settings own no Workspace panes.
 * Returns the unlisten.
 */
export function startAgentControl(): () => void {
	const unlistens = [
		agentControl.onRequest((e) => {
			void onRequest(e);
		}),
		agentControl.onCancel((id) => {
			running.get(id)?.abort();
		}),
		agentControl.onEffect(applyControlEffect),
		// A pane closed, by an Agent or in some Window: what is left of it here
		// goes, and what it owned becomes ordinary (ADR-0055).
		agentControl.onPaneClosed((paneId) => {
			dropClosedPane(paneId);
			void releaseOwner(paneId);
		}),
	];
	// Every Agent has a handle (ADR-0055): a pane entering agent mode
	// without one gets the lowest free Default handle.
	const unsubscribe = subscribeStatusChange((c) => {
		if (c.next.detectionMode !== "agent" || c.prev.detectionMode === "agent") {
			return;
		}
		const paneId = paneOfPty(c.ptyId);
		if (paneId) void useWorkspaceStore.getState().ensureDefaultHandle(paneId);
	});
	// A typed Agent is often recognised a moment after it entered agent mode:
	// its "Agent 3" then takes the Agent's **Handle prefix**.
	const unsubscribeDetected = usePtyActivityStore.subscribe((s, prev) => {
		if (s.detectedAgentIds === prev.detectedAgentIds) return;
		for (const [ptyId, agentId] of Object.entries(s.detectedAgentIds)) {
			if (prev.detectedAgentIds[ptyId] === agentId) continue;
			const paneId = paneOfPty(ptyId);
			if (paneId) {
				useWorkspaceStore
					.getState()
					.ensureDefaultHandle(paneId)
					.catch(() => {});
			}
		}
	});
	const stopSignals = startSignals();
	return () => {
		unsubscribe();
		unsubscribeDetected();
		stopSignals();
		for (const u of unlistens) u.then((fn) => fn()).catch(() => {});
	};
}

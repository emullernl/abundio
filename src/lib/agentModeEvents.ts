// The two events that bracket the end of an Agent in a PTY — see
// **Agent-mode PTY** and **Session end** in GLOSSARY.md.
//
// applyAgentExit — the Agent PROCESS is gone. The only way out of agent mode.
// noteSessionEnd — the Agent's *session* ended. Never leaves agent mode.

import { usePtyActivityStore } from "../stores/ptyActivityStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { onSessionEnd as trackSessionEnd } from "./agentTurnTracker";
import type { PtyDetectionMode } from "./types";

/**
 * The Agent's launching command finished, so the Agent process has exited
 * while the shell survives (/exit, Ctrl+C, a crash). Two signals prove it, and
 * they are mutually exclusive by shell type: shell integration's `command_end`
 * (zsh, bash, PowerShell), and the backend's child-process poll
 * `commandFinished` (every other shell). Drops agent mode and forgets the
 * stamped Agent so it does NOT auto-relaunch next time. Returns whether the PTY
 * was in agent mode, since the caller's shell-mode bookkeeping must then skip.
 */
export function applyAgentExit(
	ptyId: string,
	paneId: string,
	statusFromHost = false,
): boolean {
	const store = usePtyActivityStore.getState();
	// Gate on what clearAgentPty itself gates on, so `true` always means the
	// PTY really left agent mode.
	if (!store.agentPtyIds.has(ptyId)) return false;
	// Where Rust read the end itself (shell integration), only the Window's
	// bookkeeping is left; the status arrives from Rust.
	if (statusFromHost) store.noteAgentExitFromHost(ptyId);
	else store.clearAgentPty(ptyId);
	useWorkspaceStore.getState().stampAgentOnPane(paneId, undefined);
	return true;
}

/** A **Session end** hook Rust applied (`hook_apply.rs`): closes the open Turn
 *  in telemetry, since applyAgentExit drops agent mode without doing so. Its
 *  status arrives from Rust. Not an exit: `/clear` fires it too. */
export function noteSessionEnd(ptyId: string): void {
	void trackSessionEnd(ptyId);
}

/** What a PTY's activity listener does with a child-process poll event (the
 *  backend's stand-in for shell integration, in shells without it).
 *  `commandFinished` in agent mode means the Agent process exited: that is an
 *  agent exit even while `suppressActivity` is set — as for command_end — since
 *  an unfocused pane may never clear the flag. Everything else is shell-mode
 *  bookkeeping, skipped while suppressed and in agent mode. */
export function activityAction(
	activity: "commandStarted" | "commandFinished",
	mode: PtyDetectionMode | undefined,
	suppressed: boolean,
): "agentExit" | "shell" | "ignore" {
	if (activity === "commandFinished" && mode === "agent") return "agentExit";
	if (suppressed || mode !== "shell") return "ignore";
	return "shell";
}

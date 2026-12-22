// The requests Rust forwards to this Window for **Agent control** (ADR-0054).
// Mirrors `Request` in `src-tauri/crates/abundio-core/src/control_protocol.rs`: tagged by `op`,
// fields in camelCase. Rust has already parsed and checked the arguments.

/** A pane addressed by an Agent: its **Pane number** or **Agent handle**. */
export type Target =
	| { kind: "pane"; value: number }
	| { kind: "handle"; value: string };

export type Direction = "right" | "down";
export type Until = "settled" | "ready" | "waiting" | "error";

/** The calls a Window carries out. Rust answers the reads itself
 *  and the calls that only type into a pane (`control_local.rs`: pane list /
 *  current / read / run, agent list / wait / prompt / send-keys) and the two
 *  renames (agent rename, tab rename);
 *  `workspace.open` is its ask to open a Workspace in the background first. */
export type ControlRequest =
	| { op: "workspace.open" }
	| { op: "pane.split"; direction: Direction | null; focus: boolean }
	| { op: "pane.close"; target: Target }
	| {
			op: "agent.start";
			handle: string | null;
			kind: string;
			prompt: string | null;
			direction: Direction | null;
			args: string[];
			focus: boolean;
			/** Open in a new Tab instead of a split. */
			tab: boolean;
			tabName: string | null;
	  }
	| { op: "tab.new"; name: string | null; focus: boolean }
	// Round four (ADR-0056). `notify`, `progress` and `worktree.new` are for
	// agent-mode callers only.
	| { op: "notify"; message: string }
	/** `text: null` clears the **Progress line**. */
	| { op: "progress"; text: string | null }
	| {
			op: "worktree.new";
			branch: string;
			agent: AgentSpec | null;
			focus: boolean;
	  }
	/** Delete a Workspace's Linked worktree. Rust found it and made the git
	 *  checks; `branch` is the one that stays. */
	| {
			op: "worktree.remove";
			name: string;
			force: boolean;
			workspaceId: string;
			primaryCwd: string;
			folder: string;
			branch: string | null;
	  }
	/** Another Workspace of the Profile; Rust routed it here as `target`. */
	| { op: "workspace.close"; name: string; force: boolean }
	/** Add a Workspace in the background (ADR-0079). Rust has made `folder`
	 *  absolute and checked it; `name: null` means the folder's name. */
	| {
			op: "workspace.add";
			folder: string;
			name: string | null;
			otherProfiles: string[];
	  }
	/** Remove Workspaces (ADR-0079): Rust found the set, the named one first,
	 *  and which of them are Container workspaces. */
	| {
			op: "workspace.remove";
			name: string;
			force: boolean;
			ids: string[];
			containerIds: string[];
	  }
	| {
			/** Show the user a file (ADR-0058). Rust has resolved `path`
			 *  (absolute) and `rel` (Workspace-relative) and checked both lie
			 *  inside the target Workspace. */
			op: "file.open";
			path: string;
			rel: string;
			window: boolean;
			focus: boolean;
			line: number | null;
			diff: boolean;
			preview: boolean;
			commit: string | null;
	  }
	| { op: "notes.read" }
	| { op: "notes.append"; text: string }
	| { op: "notes.write"; text: string }
	| { op: "notes.edit"; old: string; new: string }
	| {
			op: "pane.watch";
			target: Target;
			/** A JavaScript regex, compiled here. */
			pattern: string;
			ignoreCase: boolean;
			timeoutMs: number | null;
	  };

/** The Agent `worktree new --agent` starts in the new Workspace. */
export interface AgentSpec {
	kind: string;
	prompt: string | null;
	handle: string | null;
	args: string[];
}

export interface ControlCaller {
	ptyId: string;
	paneId: string;
	workspaceId: string;
	/** A caller that is not a pane of this backend (an Agent on another
	 *  computer, ADR-0065), named as it is there: `Agent One@laptop`. */
	label?: string;
}

/** The error codes an Agent sees (`docs/plans/agent-control.md`). */
export type ControlErrorCode =
	| "workspace_removing"
	| "connection_lost"
	| "remove_failed"
	| "not_found"
	| "out_of_reach"
	| "not_an_agent"
	| "handle_taken"
	| "invalid_handle"
	| "busy"
	| "state_unknown"
	| "stalled"
	| "not_owner"
	| "unsupported_shell"
	| "unsupported"
	| "empty_prompt"
	| "folder_missing"
	/** The caller's pane runs no Agent, and this command speaks for one. */
	| "agents_only"
	| "invalid_pattern"
	/** `notes edit`: the text to change appears more than once. */
	| "ambiguous"
	| "branch_in_use"
	| "exists"
	| "cancelled"
	| "exited"
	/** `workspace close` / `remove` named the caller's own Workspace. */
	| "own_workspace"
	/** `workspace close` / `remove` over unsaved edits; `--force` never
	 *  overrides it. */
	| "unsaved"
	/** `workspace add`: another Workspace of the Profile has the folder. */
	| "folder_taken"
	/** `workspace add`: another Workspace of the Profile has the name. */
	| "name_taken"
	/** `workspace add`: the Orchestrator's folder. */
	| "orchestrator_folder"
	/** `file open`: a folder, or a file no File window can show. */
	| "not_a_file"
	/** A close or remove while the Workspace's Host is not connected
	 *  (ADR-0097): nothing was closed. */
	| "host_offline"
	| "internal";

/** Thrown by a handler; becomes `{ error: { code, message } }`. */
export class ControlError extends Error {
	constructor(
		readonly code: ControlErrorCode,
		message: string,
	) {
		super(message);
		this.name = "ControlError";
	}
}

/** How an Agent sees a pane's status: the glossary's words, not the
 *  store's legacy `active`. */
export type ControlStatus =
	| "idle"
	| "working"
	| "waiting"
	| "ready"
	| "error"
	| "exited";

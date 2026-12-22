// What a Host asks a Window for **Agent control** (ADR-0054, ADR-0100). The
// Host carries out every call itself but `file open`, which only a Window can
// show; `unsaved.check` is its own question before it closes or removes a
// Workspace. Tagged by `op`, fields in camelCase, arguments already checked.

export type ControlRequest =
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
	/** Which files of these Workspaces hold unsaved text in this Window. */
	| { op: "unsaved.check"; workspaceIds: string[] };

export interface ControlCaller {
	ptyId: string;
	paneId: string;
	workspaceId: string;
	/** A caller that is not a pane of this backend (an Agent on another
	 *  computer, ADR-0065), named as it is there: `Agent One@laptop`. */
	label?: string;
}

/** The error codes a Window answers with (`docs/plans/agent-control.md`). */
export type ControlErrorCode =
	| "not_found"
	| "out_of_reach"
	| "state_unknown"
	| "unsupported"
	| "folder_missing"
	| "cancelled"
	/** `file open`: a folder, or a file no File window can show. */
	| "not_a_file"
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

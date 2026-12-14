// **Title status** — a status an Agent announces in its own terminal title
// (GLOSSARY.md, ADR-0047). Pure: which titles mean what, per Agent, and what a
// title change should do to the pane. terminalManager feeds it
// `term.onTitleChange` and dispatches the result to the Status machine.

/** The star Lumo Code draws before its title while it works, a new one twice
 *  a second. */
const LUMO_STAR = /^[^\p{L}\p{N}\s] (?=Lumo · )/u;

/** A terminal title as Abundio shows it: without Lumo Code's star, which
 *  would make every list of panes flicker. The status icon says it instead. */
export function shownTitle(title: string): string {
	return title.replace(LUMO_STAR, "");
}

/** What a title says about the Agent's Turn. "none" means the title carries no
 *  status: the Turn is over, or the Agent is not announcing one. */
export type TitleStatus = "working" | "waiting" | "none";

interface TitleRule {
	match: "prefix" | "suffix";
	text: string;
	status: Exclude<TitleStatus, "none">;
}

// Mistral Vibe (vibe/cli/textual_ui/notifications/adapters/
// textual_notification_adapter.py): `>> <title>` while a Turn runs, `? <title>`
// while an approval prompt or question waits, the bare title otherwise. A
// *blurred* terminal swaps the prefix for a suffix once Vibe has rung its bell —
// `<title> - Action Required` (waiting) or `<title> - Task Complete` (Turn over,
// so no rule). Abundio passes focus reports through, so every background Vibe
// pane sees the suffix form. The prefixes need Vibe's
// `experimental_enable_tab_status` (default on); with it off only the suffixes
// remain, and only in unfocused panes.
const TITLE_RULES: Record<string, readonly TitleRule[]> = {
	vibe: [
		{ match: "prefix", text: ">> ", status: "working" },
		{ match: "prefix", text: "? ", status: "waiting" },
		{ match: "suffix", text: " - Action Required", status: "waiting" },
	],
};

/** Whether this Agent announces a Title status at all. */
export function hasTitleStatus(agentId: string | undefined): boolean {
	return agentId !== undefined && agentId in TITLE_RULES;
}

/** One title, read: its Title status, and whether it proves the Agent's tab
 *  status is on. Only a prefix does — Vibe writes its suffixes even with
 *  `experimental_enable_tab_status` off, so a suffix alone must not switch a
 *  pane from the byte heuristic to the title. A bare title proves nothing. */
export interface TitleReading {
	status: TitleStatus;
	live: boolean;
}

/** Read `title` against the Agent's rules, or null when it has none. */
export function readTitle(
	agentId: string | undefined,
	title: string,
): TitleReading | null {
	if (!agentId) return null;
	const rules = TITLE_RULES[agentId];
	if (!rules) return null;
	for (const rule of rules) {
		const hit =
			rule.match === "prefix"
				? title.startsWith(rule.text)
				: title.endsWith(rule.text);
		if (hit) return { status: rule.status, live: rule.match === "prefix" };
	}
	return { status: "none", live: false };
}

/** The Title status in `title`, or null when the Agent has no title rules. */
export function readTitleStatus(
	agentId: string | undefined,
	title: string,
): TitleStatus | null {
	return readTitle(agentId, title)?.status ?? null;
}

/** What one title change asks of the pane.
 *  - `dispatch`: the Title status to hand the Status machine, if it changed.
 *    `startsTurn` marks a Turn boundary (ADR-0027) — Working reached from
 *    anything but Waiting; an answered prompt resumes the same Turn. A bare
 *    title still inside the grace window does not hide that Waiting:
 *    `resumeFrom` is the busy status the title held before it went bare, so
 *    `? t` → `t` → `>> t` resumes rather than opening a second Turn.
 *  - `awaitTurnEnd`: the title lost its status, so the Turn ended — but not
 *    *how*. Wait briefly for the Agent's turn-finished hook (Ready); without
 *    one, the Turn was cancelled or failed (Idle). */
export interface TitleStep {
	dispatch: { status: TitleStatus; startsTurn: boolean } | null;
	awaitTurnEnd: boolean;
}

export function titleStep(
	prev: TitleStatus | null,
	next: TitleStatus,
	resumeFrom: TitleStatus | null = null,
): TitleStep {
	if (prev === next) return { dispatch: null, awaitTurnEnd: false };
	if (next === "none") {
		// A first plain title (the Agent's startup title) ends nothing.
		const wasBusy = prev === "working" || prev === "waiting";
		return {
			dispatch: wasBusy ? { status: "none", startsTurn: false } : null,
			awaitTurnEnd: wasBusy,
		};
	}
	return {
		dispatch: {
			status: next,
			startsTurn:
				next === "working" && prev !== "waiting" && resumeFrom !== "waiting",
		},
		awaitTurnEnd: false,
	};
}

/** How long a Turn end announced by the title waits for the turn-finished hook
 *  before it is read as a cancel or failure. The hook travels over loopback
 *  HTTP and the title through the PTY stream, so either may land first. */
export const TITLE_TURN_END_GRACE_MS = 1500;

/** What one agent session's titles have said so far (per PTY): the last
 *  Title status, whether a prefix proved tab status is on, and — while the
 *  grace window runs — the busy status before the title went bare. */
export interface TitleTrack {
	status: TitleStatus | null;
	seen: boolean;
	busyBeforeBare: TitleStatus | null;
}

export const NO_TITLE_TRACK: TitleTrack = {
	status: null,
	seen: false,
	busyBeforeBare: null,
};

/** One title change in an agent-mode pane, read against its Agent's rules.
 *  - `dispatch`: the Title status for the Status machine, if any. Any
 *    dispatch cancels a grace window still running.
 *  - `awaitTurnEnd`: start a grace window (`TITLE_TURN_END_GRACE_MS`); when it
 *    runs out, `titleGraceEnded` and the Status machine's `titleTurnEnded`.
 *  The whole rule, so Rust's `title_status.rs` can hold to it
 *  (`fixtures/titleStatus.json`). */
export interface TitleChange {
	track: TitleTrack;
	dispatch: { status: TitleStatus; startsTurn: boolean } | null;
	awaitTurnEnd: boolean;
}

export function titleChange(
	track: TitleTrack,
	agentId: string | undefined,
	title: string,
): TitleChange {
	const reading = readTitle(agentId, title);
	if (reading === null) return { track, dispatch: null, awaitTurnEnd: false };
	// Until a prefix proves tab status is on, the pane stays on the byte
	// heuristic — a suffix alone would turn it hook-driven for good.
	const seen = track.seen || reading.live;
	if (!seen) {
		return { track, dispatch: null, awaitTurnEnd: false };
	}
	const step = titleStep(track.status, reading.status, track.busyBeforeBare);
	if (!step.dispatch) {
		return {
			track: { ...track, seen, status: reading.status },
			dispatch: null,
			awaitTurnEnd: false,
		};
	}
	return {
		track: {
			seen,
			status: reading.status,
			busyBeforeBare: step.awaitTurnEnd ? track.status : null,
		},
		dispatch: step.dispatch,
		awaitTurnEnd: step.awaitTurnEnd,
	};
}

/** The grace window ran out with no new Title status. */
export function titleGraceEnded(track: TitleTrack): TitleTrack {
	return { ...track, busyBeforeBare: null };
}

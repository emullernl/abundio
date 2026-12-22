// What becomes of a note typed here while its Host's copy moved on
// (ADR-0100). Pure.

import { parseNoteContent } from "./notesContent";
import {
	appendToDoc,
	type DocNode,
	editDoc,
	noteToText,
	textToDoc,
	textToNodes,
} from "./notesText";

/** What an Agent did to a note, as the Host carried it out. */
export type NoteChange =
	| { op: "append"; text: string; byline: string }
	| { op: "write"; text: string }
	| { op: "edit"; old: string; new: string };

/** The Agent's change made to a note with unsaved typing. `null` when it no
 *  longer fits (the text it edits was changed here). */
export function applyNoteChange(
	content: string,
	change: NoteChange,
): string | null {
	const doc = parseNoteContent(content);
	switch (change.op) {
		case "append":
			return JSON.stringify(
				appendToDoc(doc, textToNodes(change.text, change.byline)),
			);
		case "write":
			return JSON.stringify(textToDoc(change.text));
		case "edit": {
			const r = editDoc(doc, change.old, change.new);
			return r.ok ? JSON.stringify(r.doc) : null;
		}
		default:
			return null;
	}
}

/** Whether two notes say the same. */
export function sameNote(a: string, b: string): boolean {
	return (
		a === b ||
		noteToText(parseNoteContent(a)) === noteToText(parseNoteContent(b))
	);
}

/** The Host's note, and below it the unsaved one of this Window under a line
 *  that says so. `null` when both say the same: nothing to add. */
export function mergeUnsavedNote(
	host: string,
	mine: string,
	typedAt: Date,
): string | null {
	if (sameNote(host, mine)) return null;
	const own = (parseNoteContent(mine) as DocNode).content ?? [];
	if (noteToText(parseNoteContent(mine)).trim() === "") return null;
	const when = typedAt.toLocaleString(undefined, {
		dateStyle: "medium",
		timeStyle: "short",
	});
	const heading: DocNode = {
		type: "paragraph",
		content: [
			{
				type: "text",
				text: `Unsaved notes from ${when}`,
				marks: [{ type: "bold" }],
			},
		],
	};
	return JSON.stringify(appendToDoc(parseNoteContent(host), [heading, ...own]));
}

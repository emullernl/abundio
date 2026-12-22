import { describe, expect, it } from "vitest";
import {
	appendToDoc,
	type DocNode,
	editDoc,
	noteToText,
	textToDoc,
	textToNodes,
} from "../notesText";
import fixture from "./fixtures/notesText.json";

/**
 * The note text rules in both languages: the Host carries out an Agent's
 * `notes` calls (`notes_text.rs`), the Window makes the same change in an
 * editor with unsaved typing. After a change on purpose:
 * `UPDATE_NOTES_TEXT=1 npx vitest run src/lib/__tests__/notesTextParity.test.ts`
 */

const t = (text: string, ...marks: string[]): DocNode => ({
	type: "text",
	text,
	...(marks.length ? { marks: marks.map((type) => ({ type })) } : {}),
});
const p = (...content: DocNode[]): DocNode => ({ type: "paragraph", content });
const doc = (...content: DocNode[]): DocNode => ({ type: "doc", content });
const task = (checked: boolean, ...content: DocNode[]): DocNode => ({
	type: "taskItem",
	attrs: { checked },
	content,
});

const BLANK = doc({ type: "paragraph" });
const MIXED = doc(
	p(t("Plan "), t("now", "bold"), t(" or "), t("later", "italic")),
	p(t("old", "strike"), { type: "hardBreak" }, t("next line")),
	p(t("all", "bold", "italic", "strike")),
	{ type: "paragraph" },
	{ type: "paragraph" },
	{ type: "paragraph" },
	{
		type: "bulletList",
		content: [
			{ type: "listItem", content: [p(t("a bullet"))] },
			{ type: "listItem", content: [{ type: "paragraph" }] },
		],
	},
	{
		type: "taskList",
		attrs: { tight: true },
		content: [
			task(true, p(t("done")), {
				type: "taskList",
				content: [task(false, p(t("sub é ☃ 🎉")))],
			}),
			task(false, p(t("ship"))),
		],
	},
	{ type: "blockquote", content: [p(t("quoted"))] },
);

const TEXTS = [
	"",
	"  \n\n ",
	"one\n\ntwo",
	"Plan **now** or *later*\n- [ ] one\n  - [x] ~~two~~\n- a bullet\nEnd",
	"- [X] done\n      - [ ] too deep\n- next\n  under next\n    - deeper",
	"* star\n*not a bullet*\n-no space\n- ",
	"a **b** *c* ~~d~~ ***e*** 2*3 = 6 ** ~~",
	"**é☃** *🎉* ****",
	"- [ ]\n- [y] no box\n\ttabbed",
];

type Case = {
	op: "read" | "write" | "append" | "edit";
	doc?: DocNode;
	text?: string;
	byline?: string;
	old?: string;
	new?: string;
	expected?: unknown;
};

const EDITS: [string, string][] = [
	["- [ ] ship", "- [x] ship"],
	["ship", "ship **today**"],
	["now", "soon"],
	["**now** or *later*\n~~old~~", "only\nthis"],
	["a bullet", "Now:"],
	["- [x] done\n  - [ ] sub é ☃ 🎉", ""],
	["🎉", "- x"],
	["nope", "x"],
	["- [", "x"],
	["quoted", ""],
];

const CASES: Case[] = [
	...[BLANK, MIXED, doc(), { type: "doc" }].map(
		(d): Case => ({ op: "read", doc: d }),
	),
	...TEXTS.map((text): Case => ({ op: "write", text })),
	...TEXTS.flatMap((text): Case[] => [
		{ op: "append", doc: MIXED, text, byline: "Claude 1" },
		{ op: "append", doc: BLANK, text, byline: "p2" },
	]),
	...EDITS.map(
		([old, replacement]): Case => ({
			op: "edit",
			doc: MIXED,
			old,
			new: replacement,
		}),
	),
];

function run(c: Case): unknown {
	switch (c.op) {
		case "read":
			return noteToText(c.doc);
		case "write":
			return textToDoc(c.text ?? "");
		case "append":
			return appendToDoc(c.doc, textToNodes(c.text ?? "", c.byline ?? ""));
		case "edit": {
			const r = editDoc(c.doc, c.old ?? "", c.new ?? "");
			return r.ok ? r.doc : r.reason;
		}
	}
}

describe("the note text rules", () => {
	it("are the ones the Host's fixture holds", async () => {
		const now = CASES.map((c) => ({ ...c, expected: run(c) }));
		// `process` is not typed here (no node types in this project).
		const proc = (
			globalThis as { process?: { env?: Record<string, string | undefined> } }
		).process;
		if (proc?.env?.UPDATE_NOTES_TEXT) {
			const fs = "node:fs";
			const { writeFileSync } = await import(/* @vite-ignore */ fs);
			writeFileSync(
				"src/lib/__tests__/fixtures/notesText.json",
				`${JSON.stringify(now, null, "\t")}\n`,
			);
			return;
		}
		expect(now).toEqual(fixture);
	});
});

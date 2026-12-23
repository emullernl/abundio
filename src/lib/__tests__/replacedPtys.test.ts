import { describe, expect, it } from "vitest";
import { replacedPtys } from "../paneTree";

const pane = (id: string, ptyId: string) => ({ type: "terminal", id, ptyId });
const json = (first: object, second: object) =>
	JSON.stringify({
		type: "split",
		id: "s",
		direction: "horizontal",
		ratio: 0.5,
		first,
		second,
	});

describe("replacedPtys", () => {
	it("names only panes whose PTY became another one", () => {
		expect(
			replacedPtys(
				json(pane("a", "1"), pane("b", "2")),
				json(pane("a", "1"), pane("b", "3")),
			),
		).toEqual([{ paneId: "b", ptyId: "3", cwd: undefined }]);
	});
	it("leaves out a first PTY, a gone one and an unreadable layout", () => {
		expect(
			replacedPtys(
				json(pane("a", ""), pane("b", "2")),
				json(pane("a", "1"), pane("b", "")),
			),
		).toEqual([]);
		expect(replacedPtys("", json(pane("a", "1"), pane("b", "2")))).toEqual([]);
	});
});

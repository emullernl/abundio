import { describe, expect, it } from "vitest";
import { shownTitle } from "../shownTitle";

describe("shownTitle", () => {
	it("drops the star Lumo Code animates, and only that", () => {
		for (const star of ["✧", "✦", "✶", "✷", "✸", "✱", "✺"])
			expect(shownTitle(`${star} Lumo · waveform fix`)).toBe(
				"Lumo · waveform fix",
			);
		for (const title of [
			"Lumo · waveform fix",
			"✳ Claude Code",
			"✦ Lumo",
			">> Lumo · x",
			"a Lumo · x",
			"",
		])
			expect(shownTitle(title)).toBe(title);
	});
});

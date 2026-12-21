import { describe, expect, it } from "vitest";

/**
 * ADR-0087: a dialog's backdrop blur goes through `--dialog-backdrop-filter`,
 * so **Reduce transparency** can turn it off. A literal blur (copied from an
 * older dialog) would ignore the setting without any error.
 */
const sources = import.meta.glob<string>(
	["/src/**/*.{ts,tsx}", "!/src/**/__tests__/**"],
	{ query: "?raw", import: "default", eager: true },
);

const LITERAL_BLUR = /[Bb]ackdropFilter:\s*["'`]blur\(|backdrop-blur/;

describe("dialog backdrop blur", () => {
	it("sees the source tree", () => {
		expect(Object.keys(sources).length).toBeGreaterThan(100);
	});

	it("every backdrop blur uses --dialog-backdrop-filter", () => {
		const offenders = Object.entries(sources)
			.filter(([, text]) => LITERAL_BLUR.test(text))
			.map(([path]) => path);
		expect(offenders).toEqual([]);
	});
});

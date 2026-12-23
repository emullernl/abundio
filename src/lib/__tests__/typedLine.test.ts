import { describe, expect, it } from "vitest";
import { oneLine, typedLine, typedLines } from "../typedLine";

describe("typedLine", () => {
	// LF reaches PowerShell through ConPTY as Ctrl+Enter ("insert a line"),
	// so the command never ran. CR is what a real Enter key sends.
	it("presses Enter with CR, never LF", () => {
		expect(typedLine("claude")).toBe("claude\r");
		expect(typedLine("claude")).not.toContain("\n");
	});

	it("keeps the line's own spaces and arguments", () => {
		expect(typedLine("claude --resume abc-123")).toBe(
			"claude --resume abc-123\r",
		);
	});

	// A newline inside the line would run the first half as its own command.
	it("turns an embedded newline or CR into a space", () => {
		expect(typedLine("claude\nrm -rf x")).toBe("claude rm -rf x\r");
		expect(typedLine("claude\r--flag")).toBe("claude --flag\r");
	});

	it("strips escape sequences' control bytes", () => {
		expect(typedLine("a\x1b[201~b")).toBe("a [201~b\r");
	});
});

describe("typedLines", () => {
	it("presses Enter with CR after every line, in order", () => {
		expect(typedLines(["pnpm install", "cp ../a/.env .env", "claude"])).toBe(
			"pnpm install\rcp ../a/.env .env\rclaude\r",
		);
	});

	it("keeps control characters inside a line from ending it", () => {
		expect(typedLines(["a\nb\x1b[201~c", "d\re"])).toBe("a b [201~c\rd e\r");
	});

	it("leaves out lines with nothing in them", () => {
		expect(typedLines(["", "ls", " \r\n\t"])).toBe("ls\r");
		expect(typedLines([])).toBe("");
	});
});

describe("oneLine", () => {
	it("trims the ends", () => {
		expect(oneLine("  ls\n")).toBe("ls");
	});

	it("is empty for control characters only", () => {
		expect(oneLine("\r\n\t")).toBe("");
	});
});

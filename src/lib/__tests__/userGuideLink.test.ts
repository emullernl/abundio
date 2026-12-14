// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";

const { invoke } = vi.hoisted(() => ({
	invoke: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { commandScope } from "../commands";
import { userGuide } from "../ipc";

describe("User guide link", () => {
	it("asks Rust to open the docs, so the URL lives in one place", async () => {
		await userGuide.open();
		expect(invoke).toHaveBeenCalledWith("open_docs", undefined);
	});

	it("opens on this computer, whatever the Host", () => {
		expect(commandScope("open_docs")).toBe("desktop");
	});
});

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../lib/ipc", () => ({
	updates: {
		status: () => Promise.resolve({ staged: null, available: null }),
		setAutoCheck: () => Promise.resolve(),
		setBeta: () => Promise.resolve(),
	},
}));
vi.mock("../../lib/desktop", () => ({ openExternal: vi.fn() }));

import { useSettingsStore } from "../../stores/settingsStore";
import { useUpdateStore } from "../../stores/updateStore";
import { UpdatePrompt } from "../UpdatePrompt";

let container: HTMLDivElement;
let root: Root;

const offer = (version: string, status: "available" | "ready") =>
	useUpdateStore.setState({
		status,
		info: {
			version,
			currentVersion: "1.0.0",
			body: null,
			date: null,
			beta: version !== "1.1.0",
		},
		staged: null,
		dismissed: false,
		whatsNew: null,
	});

const shown = (
	version: string,
	status: "available" | "ready",
	betaUpdates: boolean | null,
) => {
	act(() => {
		useSettingsStore.setState({ betaUpdates });
		offer(version, status);
		root.render(<UpdatePrompt />);
	});
	return container.querySelector("[role='dialog']") !== null;
};

beforeEach(() => {
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
});
afterEach(() => {
	act(() => root.unmount());
	container.remove();
});

describe("UpdatePrompt and the Beta channel (ADR-0092)", () => {
	it("offers a beta, also in a Window that does not know the choice", () => {
		expect(shown("1.1.0-beta.1", "available", null)).toBe(true);
	});

	it("withdraws a beta on offer once betas are off", () => {
		expect(shown("1.1.0-beta.1", "available", false)).toBe(false);
		// Only GitHub's mark makes this one a beta.
		expect(shown("1.2.0", "available", false)).toBe(false);
	});

	it("still shows a downloaded beta and any normal release", () => {
		expect(shown("1.1.0-beta.1", "ready", false)).toBe(true);
		expect(shown("1.1.0", "available", false)).toBe(true);
	});
});

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const get = vi.fn();
vi.mock("../../lib/ipc", () => ({
	profileContainersApi: {
		get: (...a: unknown[]) => get(...a),
		onChanged: () => Promise.resolve(() => {}),
	},
}));

import type { ProfileContainerState } from "../../lib/types";
import { useProfileContainer } from "../useProfileContainer";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const state = (profileId: string): ProfileContainerState => ({
	profileId,
	profileName: profileId,
	enabled: profileId === "work",
	members: [],
	phase: null,
	dockerContext: null,
});

let seen: (ProfileContainerState | null)[] = [];
function Probe({ id }: { id: string }) {
	seen.push(useProfileContainer(id, null));
	return null;
}

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
	seen = [];
	container = document.createElement("div");
	root = createRoot(container);
});
afterEach(() => act(() => root.unmount()));

describe("useProfileContainer (ADR-0086)", () => {
	it("never shows the last Profile's switch while the next one loads", async () => {
		get.mockImplementation(async (id: string) => state(id));
		await act(async () => root.render(<Probe id="work" />));
		expect(seen[seen.length - 1]?.profileId).toBe("work");

		let answer: (s: ProfileContainerState) => void = () => {};
		get.mockImplementation(
			() =>
				new Promise<ProfileContainerState>((r) => {
					answer = r;
				}),
		);
		seen = [];
		await act(async () => root.render(<Probe id="home" />));
		expect(seen.every((s) => s === null)).toBe(true);
		await act(async () => answer(state("home")));
		expect(seen[seen.length - 1]?.profileId).toBe("home");
	});
});

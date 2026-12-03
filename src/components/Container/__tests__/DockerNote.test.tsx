import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { DockerNote, dockerNoteText } from "../DockerNote";

(
	globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
	host = document.createElement("div");
	document.body.appendChild(host);
	root = createRoot(host);
});

afterEach(() => {
	act(() => root.unmount());
	host.remove();
});

describe("DockerNote", () => {
	it("says nothing while Docker is ready or not known", () => {
		expect(dockerNoteText(null)).toBeNull();
		expect(
			dockerNoteText({ installed: true, running: true, message: null }),
		).toBeNull();
	});

	it("tells a missing Docker from a stopped one", () => {
		expect(
			dockerNoteText({ installed: false, running: false, message: "x" })?.title,
		).toBe("Docker isn't installed");
		expect(
			dockerNoteText({ installed: true, running: false, message: "x" })?.title,
		).toBe("Docker isn't running");
	});

	it("names the engines to install", () => {
		act(() =>
			root.render(
				<DockerNote
					check={{ installed: false, running: false, message: null }}
				/>,
			),
		);
		expect(host.querySelector('[role="note"]')?.textContent).toContain(
			"Install Docker Desktop, Colima or OrbStack",
		);
	});
});

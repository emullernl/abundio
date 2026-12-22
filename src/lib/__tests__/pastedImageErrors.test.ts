import { describe, expect, it } from "vitest";
import {
	attachmentHandoffMessage,
	COPIED_FILES_MESSAGE,
	NO_CLIPBOARD_CONTENT_MESSAGE,
	pastedImageErrorCode,
	terminalHandoffMessage,
} from "../pastedImageErrors";

describe("pastedImageErrorCode", () => {
	it("finds the code anywhere in the text", () => {
		expect(
			pastedImageErrorCode(
				"Invalid operation: Invalid operation: E_PASTED_IMAGE_TOO_LARGE: big",
			),
		).toBe("E_PASTED_IMAGE_TOO_LARGE");
		expect(pastedImageErrorCode(new Error("E_PASTED_IMAGE_HOST: gone"))).toBe(
			"E_PASTED_IMAGE_HOST",
		);
		expect(pastedImageErrorCode("something else")).toBeNull();
		expect(pastedImageErrorCode(undefined)).toBeNull();
	});
	it("never reads one code inside another", () => {
		expect(
			pastedImageErrorCode("E_PASTED_IMAGE_CONTAINER_NOT_READY: stopped"),
		).toBe("E_PASTED_IMAGE_CONTAINER_NOT_READY");
	});
});

describe("terminalHandoffMessage", () => {
	it.each([
		["E_PASTED_IMAGE_HOST: x", "the remote computer is not connected."],
		["E_PASTED_IMAGE_CONTAINER_NOT_READY: x", "the container is not running."],
		[
			"E_PASTED_IMAGE_TOO_LARGE: x",
			"it is still larger than 25 MB after shrinking.",
		],
		["E_PASTED_IMAGE_UNREADABLE: x", "the image could not be read."],
		[
			"E_PASTED_IMAGE_SAVE_FAILED: x",
			"it could not be saved where the agent runs.",
		],
		[
			"Database error: secret detail",
			"it could not be saved where the agent runs.",
		],
	])("%s", (err, reason) => {
		const msg = terminalHandoffMessage(err);
		expect(msg).toBe(`The image was not sent: ${reason}`);
		expect(msg).not.toContain("secret");
	});
});

describe("attachmentHandoffMessage", () => {
	it("uses the attachment wording", () => {
		expect(attachmentHandoffMessage("E_PASTED_IMAGE_HOST: x")).toBe(
			"The image could not be attached: the remote computer is not connected.",
		);
		expect(attachmentHandoffMessage("boom")).toBe(
			"The image could not be attached: it could not be saved where the agent runs.",
		);
	});
	it("refuses copied files and says when there is nothing", () => {
		expect(attachmentHandoffMessage("E_PASTED_IMAGE_FILES: x")).toBe(
			COPIED_FILES_MESSAGE,
		);
		expect(COPIED_FILES_MESSAGE).toBe(
			"Copied files cannot be attached to a remote or container Workspace. Paste an image instead.",
		);
		expect(attachmentHandoffMessage("E_PASTED_IMAGE_NO_IMAGE: x")).toBe(
			NO_CLIPBOARD_CONTENT_MESSAGE,
		);
	});
});

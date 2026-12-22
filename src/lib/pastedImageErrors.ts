/**
 * The plain messages for a failed **remote or container image hand-off**
 * (`pasted_image_handoff`). Rust keeps a stable `E_PASTED_IMAGE_*` code in
 * its error text, sometimes wrapped (`AbundioError` prefixes its kind, and a
 * remote Host's error is wrapped once more), so the code is looked for
 * anywhere in the text. Raw backend text is never shown. Pure.
 */

export type PastedImageErrorCode =
	| "E_PASTED_IMAGE_HOST"
	| "E_PASTED_IMAGE_CONTAINER_NOT_READY"
	| "E_PASTED_IMAGE_TOO_LARGE"
	| "E_PASTED_IMAGE_UNREADABLE"
	| "E_PASTED_IMAGE_SAVE_FAILED"
	/** The clipboard holds copied files (refused for a Prompt action). */
	| "E_PASTED_IMAGE_FILES"
	/** The clipboard holds no image (text, or nothing). */
	| "E_PASTED_IMAGE_NO_IMAGE";

// Longest first: CONTAINER_NOT_READY must not be read as a shorter code.
const CODES: readonly PastedImageErrorCode[] = [
	"E_PASTED_IMAGE_CONTAINER_NOT_READY",
	"E_PASTED_IMAGE_SAVE_FAILED",
	"E_PASTED_IMAGE_TOO_LARGE",
	"E_PASTED_IMAGE_UNREADABLE",
	"E_PASTED_IMAGE_NO_IMAGE",
	"E_PASTED_IMAGE_FILES",
	"E_PASTED_IMAGE_HOST",
];

/** The code in an error, wherever it sits in the text. */
export function pastedImageErrorCode(
	err: unknown,
): PastedImageErrorCode | null {
	const text =
		typeof err === "string"
			? err
			: err instanceof Error
				? err.message
				: String(err ?? "");
	for (const code of CODES) {
		// Followed by its colon, so one code never matches inside another.
		if (text.includes(`${code}:`)) return code;
	}
	return null;
}

function reason(code: PastedImageErrorCode | null): string {
	switch (code) {
		case "E_PASTED_IMAGE_HOST":
			return "the remote computer is not connected.";
		case "E_PASTED_IMAGE_CONTAINER_NOT_READY":
			return "the container is not running.";
		case "E_PASTED_IMAGE_TOO_LARGE":
			return "it is still larger than 25 MB after shrinking.";
		case "E_PASTED_IMAGE_UNREADABLE":
		case "E_PASTED_IMAGE_NO_IMAGE":
			return "the image could not be read.";
		default:
			return "it could not be saved where the agent runs.";
	}
}

/** The message a terminal paste or image drop shows in its pane. */
export function terminalHandoffMessage(err: unknown): string {
	return `The image was not sent: ${reason(pastedImageErrorCode(err))}`;
}

export const COPIED_FILES_MESSAGE =
	"Copied files cannot be attached to a remote or container Workspace. Paste an image instead.";
export const NOT_AN_IMAGE_MESSAGE =
	"Only images can be attached to a remote or container Workspace.";
export const NO_CLIPBOARD_CONTENT_MESSAGE =
	"There is no image or file on the clipboard";

/** The message a Prompt action's attachment field shows under its buttons. */
export function attachmentHandoffMessage(err: unknown): string {
	const code = pastedImageErrorCode(err);
	if (code === "E_PASTED_IMAGE_FILES") return COPIED_FILES_MESSAGE;
	if (code === "E_PASTED_IMAGE_NO_IMAGE") return NO_CLIPBOARD_CONTENT_MESSAGE;
	return `The image could not be attached: ${reason(code)}`;
}

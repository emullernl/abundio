import {
	type ClearFailure,
	useClearFailureStore,
} from "../stores/clearFailureStore";
import { ConfirmDialog } from "./ConfirmDialog";

const TITLES: Record<ClearFailure["left"], string> = {
	saved: "Saved text could not be removed",
	unknown: "The terminal may not be cleared",
	nothing: "The terminal was not cleared",
};

/** Says that **Clear Terminal** or **Reset Terminal** left text behind: the
 *  user must not take it for gone (ADR-0099). */
export function ClearFailureDialog() {
	const failure = useClearFailureStore((s) => s.failure);
	const close = useClearFailureStore((s) => s.close);
	if (!failure) return null;
	return (
		<ConfirmDialog
			title={TITLES[failure.left]}
			message={
				failure.left === "saved"
					? `The terminal is cleared, but its old text is still saved on disk and can come back when the pane is opened again. ${failure.reason}`
					: failure.reason
			}
			confirmLabel="OK"
			hideCancel
			onConfirm={close}
			onCancel={close}
		/>
	);
}

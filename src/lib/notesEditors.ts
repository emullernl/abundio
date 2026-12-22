import { closeHistory } from "@tiptap/pm/history";
import type { Content, Editor } from "@tiptap/react";

// The Notes editor open for each Workspace, so a change made elsewhere (an
// Agent's `notes append`, another Window's save) goes through it: the user's
// cursor stays near where it was, and they can undo it.

const editors = new Map<string, Editor>();

export function registerNotesEditor(workspaceId: string, editor: Editor) {
	editors.set(workspaceId, editor);
	return () => {
		if (editors.get(workspaceId) === editor) editors.delete(workspaceId);
	};
}

export function notesEditorFor(workspaceId: string): Editor | undefined {
	const e = editors.get(workspaceId);
	return e && !e.isDestroyed ? e : undefined;
}

/** Show `doc` in the Workspace's open editor, if it has one, as one step the
 *  user can undo. It saves nothing: the caller has the note already. */
export function showInNotesEditor(workspaceId: string, doc: unknown): void {
	const editor = notesEditorFor(workspaceId);
	if (!editor) return;
	const { from, to } = editor.state.selection;
	// Or an undo would take the typing just before it along.
	editor.view.dispatch(closeHistory(editor.state.tr));
	editor.commands.setContent(doc as Content, { emitUpdate: false });
	const size = editor.state.doc.content.size;
	editor.commands.setTextSelection({
		from: Math.min(from, size),
		to: Math.min(to, size),
	});
	editor.view.dispatch(closeHistory(editor.state.tr));
}

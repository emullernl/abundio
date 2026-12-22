import { create } from "zustand";

/**
 * Notices about a close (ADR-0097), shown with the Port forward notices:
 * a Workspace closed here whose terminals keep running because another
 * connected Abundio window has it open. Each goes by itself after a few
 * seconds, or when dismissed.
 */
export interface CloseNotice {
	id: number;
	workspaceId: string;
	text: string;
}

/** What the notice says. */
export function keptNoticeText(workspaceName: string): string {
	return `Terminals keep running: ${workspaceName} is also open in another Abundio window.`;
}

let next = 1;

export const useCloseNoticeStore = create<{
	notices: CloseNotice[];
	addKept: (workspaceId: string, workspaceName: string) => void;
	dismiss: (id: number) => void;
}>((set) => ({
	notices: [],
	addKept: (workspaceId, workspaceName) =>
		set((s) => ({
			notices: [
				...s.notices.filter((n) => n.workspaceId !== workspaceId),
				{ id: next++, workspaceId, text: keptNoticeText(workspaceName) },
			],
		})),
	dismiss: (id) =>
		set((s) => ({ notices: s.notices.filter((n) => n.id !== id) })),
}));

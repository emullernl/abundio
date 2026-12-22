/**
 * Workspaces this Window closed while another connected Window kept their
 * terminals running (ADR-0097). Their panes kept their ptyIds, so opening
 * one here again reattaches; but those terminals may have ended meanwhile
 * (the other Window closed it too), so the first open checks them
 * (`recoverKeptWorkspace`). No imports: `ptyActivityStore` reads it.
 */
const kept = new Set<string>();

/** `workspaceId` was closed here and kept running elsewhere. */
export function noteKept(workspaceId: string): void {
	kept.add(workspaceId);
}

/** Whether `workspaceId` was kept, forgetting it: the check runs once. */
export function takeKept(workspaceId: string): boolean {
	return kept.delete(workspaceId);
}

/** Whether `workspaceId` was closed here and kept elsewhere. */
export function isKept(workspaceId: string): boolean {
	return kept.has(workspaceId);
}

/** Forget every one (a Profile switch, tests). */
export function clearKept(): void {
	kept.clear();
}

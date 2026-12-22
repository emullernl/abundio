/** The File pane id an Orchestrator file tab's buffer lives under. Never a
 *  pane of any layout. */
export function tabPaneId(tabId: string): string {
	return `orch-tab:${tabId}`;
}

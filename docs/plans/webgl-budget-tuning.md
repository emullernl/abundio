# WebGL budget tuning

Follow-up to ADR-0080. The budget policy stays; this cuts repeated work around it, makes a freed context really free, stops a pane from thrashing on a GPU under pressure, and settles with a measurement whether an unfocused Window must give its **Warm Tabs** up.

## Decisions

- **Cap stays at 12** (`MAX_WEBGL_CONTEXTS`). WebKit allows 16 live contexts and drops the oldest past that. Other xterm.js apps cap at 8 (leapmux, agent-orchestrator, Aperant); none go to 16. The headroom covers the moment an old and a new context both exist.
- **One branch, ordered commits**, in the order below.
- **Checks**: unit tests for each pure rule, plus a budget recompute counter in the debug overlay (kept), checked in the real app during Tab switches and divider drags. After the atlas change, text must draw in every pane after a theme and a font change.

## Commits

1. **Pane ids per Tab, cached.** `computeWebglBudget` parses every Tab's layout on every call. Cache each Tab's pane ids by Tab id with the layout string they came from; parse again only when the string changes. Drop entries for Tabs that no longer exist.
2. **Recompute only when the budget can change.** The `workspaceStore` subscriber recomputes on any change (PTY statuses, focus, search). Recompute when `workspaces`, `activeWorkspaceId` or `activeTabByWorkspace` changed by reference. `syncFocusFlags` keeps its own trigger (`focusedPaneId` and the rest it reads). Add a trigger for `ptyActivityStore.openedWorkspaceIds`, which the budget reads but nothing watched. A new Workspace list alone is skipped when every Tab and its pane ids are unchanged (`sameBudgetTabs`; the cache returns the same array for a ratio-only edit), so a divider drag computes nothing.
3. **No atlas clear on theme or font-family change.** xterm already acquires a new atlas for both (colours: `onChangeColors → _refreshCharAtlas`; the font family is part of the atlas key). `clearGlyphCaches()` stays.
4. **Free a context when we let it go.** `@xterm/addon-webgl`'s `dispose()` removes the canvas but never loses the context, so WebKit and Chromium keep counting it until garbage collection, and our count can be lower than theirs. In `unloadWebgl`: get the pane's GL context, `dispose()` the addon (its own context-loss listener goes with it), then `WEBGL_lose_context.loseContext()`. Same order as Dash (`syv-ai/dash`, `WebglLifecycle.ts`); Orca does the same for Windows/ANGLE.
5. **Stop retrying after repeated losses.** A pane that loses its context 3 times within 60 s stays on the DOM renderer until the GPU setting is toggled, or until it is projected again a full minute after its last loss (`mayRetryWebgl`). Today every projection or reconcile starts a fresh retry chain, so a GPU under pressure from other apps can loop lose → load forever. Pure rule in `webglBudget.ts`.
6. **Budget recompute counter** beside the live context count in `DebugActivityMeter`.
7. **Measure whether Windows share one context limit (macOS).** A dev-only command creates WebGL contexts in one Profile window until the other Window's terminals report `contextlost`, or a set number is reached without any loss. Result and method go into ADR-0080; the command is removed afterwards.
   **Result (2026-12-09): not shared.** Window A held 13 contexts while Window B made 24; B lost its own oldest from the 17th, A lost none. The command ran itself at startup in the dev build (computer use cannot drive an app named Abundio from a session inside Abundio) and reported through a dev-server endpoint; both are removed.
8. **Warm-drop rule, from the measurement, on every platform** (done: the drop is removed):
   - **Not shared**: remove the drop. Every Window keeps its Warm Tabs while unfocused. Amend ADR-0080 and the Glossary's **Warm Tab** entry.
   - **Shared**: drop only when another **Profile window** gains focus (File windows and Settings hold no contexts and don't count). Rust tells each Window which Profile window has focus. Amend ADR-0080.

## Not changed

- The reconcile that loads background contexts one per step, and loads on-screen panes all at once.
- `allowTransparency` staying on under Reduce transparency (ADR-0087).
- Fleet tiles on the DOM renderer.

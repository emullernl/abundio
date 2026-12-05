---
status: accepted (partly supersedes ADR-0041)
---

# WebGL contexts go to recently viewed Tabs, and a pane is shown only once its renderer has drawn

xterm's WebGL and DOM renderers place glyphs slightly differently, so a pane whose renderer changes while on screen shows its text jump. ADR-0041 gave contexts to the visible Tab and the one Tab just left, so any other switch drew first with the DOM renderer and jumped when WebGL took over two frames later. Opening and closing the Fleet Console and moving the spotlight did the same.

Two changes:

1. **The budget fills the cap with recently viewed Tabs.** In order: the spotlighted tile (Fleet Console) or the Peek (Orchestrator view); the visible Tab; then every Tab in the order the user last viewed it (any Tab that becomes visible moves to the front, however briefly), layout order within a Tab, cut at `MAX_WEBGL_CONTEXTS` (12). Those Tabs are the **Warm Tabs**, kept only by a Window in use: the cap is counted per Window, but WebKit and Chromium may share one context limit between all Windows, so a Window that has stayed unfocused for five seconds keeps just what it shows (a quick trip to another app keeps them). While the Fleet Console is on screen the Workspace view behind it stays warm too, but a pane shown as a Fleet tile is left out: the grid stays on the DOM renderer as a whole. When projection needs a context and the cap is full, panes outside the new budget give theirs up right away, so the visible pane loads in its own projection instead of waiting for the deferred reconcile.
2. **A pane whose renderer changes is hidden until it has drawn again.** Loading or disposing a pane's WebGL addon keeps the terminal hidden (with opacity, so it keeps keyboard focus and no keystroke is lost) until its next render, or 200 ms at most, so a pane is never stuck blank. A pane already projected while its Workspace or Tab was hidden is shown again without a new projection, so every pane on screen that lacks a context is also hidden in the same store update that put it there, before the browser paints, and the reconcile's first step loads all such panes together (the rest of the budget still fills one per frame). That wait ends when the context loads, when the step cannot give one (the pane is shown on the DOM renderer), or after a one-second safety limit should the step never run. Each pane is revealed on its own. Keyboard focus is handed back on the actual reveal. A pane whose renderer does not change is shown as before, and nothing changes with GPU acceleration off.

## Considered options

- **Keep ADR-0041's one warm Tab and only hide until painted.** Every switch beyond the last Tab would blink blank. Rejected: most users move among three or four Tabs, and the cap has room for them.
- **Hold contexts on every pane, as ADR-0002 did.** The cap still binds, and the Console would overflow it. Rejected again.
- **Let warm Tabs keep WebGL inside the Console grid.** Closing the Console would be instant, but the grid would mix GPU and DOM tiles with slightly different text. Rejected.
- **Reveal a Tab's panes together.** No ripple at all, but one slow pane holds the others back. Rejected: visible panes load in their own projection and normally appear together anyway.
- **Count a Tab as viewed only after it was on screen for a while.** Protects warm Tabs from Workspace cycling, at the price of a timer in the policy. Rejected for simplicity.

## Consequences

- More contexts are held while nothing is switching: up to 12 in the Window in use instead of a handful. Other Windows hold only what they show, as under ADR-0041, so several Windows stay near the browser's limit no more often than before. Switching to another Window rebuilds its Warm Tabs in the background, one per frame, where nobody sees it.
- A switch to a Tab that is not warm shows a short blank (one render, under 200 ms) instead of a jump.
- The switch still paints first: only the visible panes load in projection; the rest of the budget fills one context per frame after it (ADR-0041's measurement holds).
- Moving a terminal into a new container drops its focus, so every reveal re-applies the projection focus rule (`projectionFocus.ts`).

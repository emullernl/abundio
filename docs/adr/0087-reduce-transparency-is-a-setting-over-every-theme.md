# Reduce transparency is a setting over every theme, follows the OS transparency option, and leaves animations alone

The see-through effects (the **Ambient glow**, see-through terminals, blurred dialog backdrops) are not part of any theme: they are drawn on top of whichever theme is active. So the wish for "solid themes" became one setting, **Reduce transparency**, that removes those effects from every theme, instead of a light and a dark "lite" theme that would force a user to give up the theme they like. It has three choices: **System** (the default) follows the computer's own option (macOS Reduce transparency, Windows Transparency effects off; Linux has none, so off), and **On** / **Off** override it in Abundio only.

## Considered Options

- **New lite themes.** Rejected: it couples two unrelated choices (colours and effects) and doubles the theme list if every theme needs a solid twin.
- **Following Reduce motion as well, or stopping animations.** Rejected: motion is a different system option with a different audience. Animations already honour `prefers-reduced-motion` where it matters, and this setting changes no animation.
- **The `prefers-reduced-transparency` media query.** Rejected as the source: the webviews Abundio runs in (WKWebView, WebView2, WebKitGTK) cannot be relied on to support it, so the system value is read natively in Rust (macOS `NSWorkspace` with its change notification, the Windows `EnableTransparency` registry value on start and on Window focus).

## Consequences

- Terminals switch to the theme's opaque background but keep `allowTransparency`, so no WebGL renderer is rebuilt on a toggle. Every built-in theme's terminal background equals its UI background, so the pane looks the same either way.
- Dialog blur is a CSS variable (`--dialog-backdrop-filter`) because inline styles beat classes; a new dialog must use it, not a literal `blur(...)`.

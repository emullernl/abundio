# Antigravity's approval wait is read from its screen

Antigravity CLI (`agy`) fires no hook while an approval prompt ("Run this command?", "Allow creation of this file?") waits: `PreToolUse` fires before the prompt and `PostToolUse` after the tool ran, so hooks cannot tell an approval wait from a long command. Abundio reads the prompt from the pane's Rust screen instead, a **Screen status**: while the pane is Working in agent mode, a prompt at the bottom of the screen (a line ending in `?`, a menu line `> 1. …` under it, and a last line starting `esc to cancel`) turns it Waiting. When the prompt is gone, the pane goes back to Working, but only if the screen set that Waiting. Every other status comes from hooks.

## Considered Options

- **Antigravity's title command** (`title` in `~/.gemini/antigravity-cli/settings.json`, whose JSON payload has `tool_confirmation_pending`). This is exact and documented. Rejected: Abundio would own a key in the user's settings file, could not use it when the user has a title script of their own, and the script receives the user's email, plan and quota on every state change.
- **Its status line**. Rejected for the same reasons, and replacing it hides Antigravity's own status line.
- **`--settings` for sessions Abundio starts**. Rejected: an `agy` the user types would behave differently.
- **Accept approval waits as Working**. Rejected: a pane blocked on "Run this command?" would look busy and never notify.

## Consequences

- Coupling: the prompt's shape is an Antigravity internal. If it changes, approval waits silently show as Working again. That fails safe: the hooks still drive Working, Ready, Error and questions.
- The prompt is matched by its shape, not by its question text, so prompt kinds that have not been seen yet (MCP tools, browser) are caught too. The `ask_question` menu has the same shape and is already Waiting from its hook.
- The rule is applied only during a Turn, and only in a pane whose hooks are live: a screen change is applied as a hook would be, which would take a pane off the output heuristic. A menu opened at the idle prompt (such as `/model`) changes nothing, and neither does the screen while a Cancel check runs. The screen is read when output settles (200 ms of quiet), or every 500 ms while output never pauses, so a Waiting can show a little late.
- A hook that moves the pane takes the Waiting away from the screen, so the screen can never lift a Waiting that the question's hook set.
- On Windows, Abundio does not register the question's tool hooks. A pre-tool hook's reply is a permission decision, and a failed one denies the tool; the reply has been tested only with `sh`. There the question is shown Waiting by the Screen status alone.
- The rule exists only in Rust, which is the status authority (ADR-0063). Tests and the browser demo have no Rust, so they never show an approval Waiting.

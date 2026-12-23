---
status: accepted
---

# The server brings Agents back, and tells busy ones to continue

After an Abundio server restarted, its Agents came back only when a Client attached (ADR-0096), and then waited for the user. One reboot at night stopped all unattended work, which is the main use of a Remote profile.

Now the server brings them back itself at every start: the Agents of the Opened workspaces, and the Orchestrator if it was running. An Agent that was Working is also told to check what is already done and continue. This is the only prompt Abundio sends without the user or another Agent asking for it.

These parts are deliberate:

- **The prompt goes with the start command, never typed.** A resumed Agent may show a trust or update prompt, and a typed Enter would confirm it. Agents and shells that cannot take a session and a prompt together get an Attention flag instead.
- **It is sent at most once per interruption.** The record that the Agent was Working is removed before the start. If the server stops again in between, the pane is flagged. A lost prompt is better than work done twice.
- **The flags clear like any other**, so also when another Agent, such as the Orchestrator, sends the pane a prompt (ADR-0056): from then on it works on something new. The notice still names the pane.
- **What was Working is saved as it changes, not at the stop.** A crash or power cut has no stop. An end that may be caused by the stop itself is not believed at once.
- **The server makes the start even when a Client attaches first.** Otherwise the Client's plain relaunch would win after every update and the prompt would be lost.
- **It gives up.** After three crashes in 10 minutes it starts nothing until a Client attaches. After a day away it does not tell anyone to continue.

## Considered Options

- **Bring Agents back but let them wait, with a flag.** Safest, but the work still stops until the user returns.
- **Type the prompt once the Agent looks ready.** It would cover every Agent, but not all of them say when they are ready, and a wrong guess can answer a prompt on screen.
- **Continue only after an unexpected stop.** Rejected: two rules to remember, and the user has already been warned that an update ends the terminals.
- **Start a fresh conversation with a note when the old one is gone.** Rejected: the Agent would have to guess what it was doing.

## Consequences

- An Agent may repeat a step that finished just before the stop. The prompt lowers that risk but cannot remove it.
- Agents use the user's AI plan after a restart nobody asked for. A Host setting switches it off.
- After a crash, containers still running are stopped first, because an old Agent may still work in one. Other programs in them end too.
- Local Profiles are unchanged: their terminals live as long as the app.

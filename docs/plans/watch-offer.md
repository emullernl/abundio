# Watch offer

An Agent installed after **Agent seeding** ran stays un-Watched, so Abundio ignores it: no hooks, no agent mode, not in the launch menus. The **Watch offer** (`GLOSSARY.md`) asks about it the moment the user types it into a pane. And an Agent that is Watched but was installed later gets its hooks the moment it is typed, as a launch from the menu already does.

## Decisions

- **Trigger**: a typed command (shell integration's `command_start`) that names a built-in Agent which is not Watched, not declined (*Never*) and not snoozed (*Not now*). Custom and retired Agents never trigger one.
- **Yes** turns the Agent's Watched toggle on: hooks (when the Status Hooks setting is on), the skill, menus, detection.
- **Restart**: the banner offers *Enable and restart (new session)* next to *Enable (next start)*. With no hooks yet there is no Agent session id, so a restart cannot resume.
- **Not now** (and closing the banner): no offer for that Agent until Abundio next starts, in any Window. Kept in memory by the Host.
- **Never**: per Agent, in the **Host settings** (`declinedAgents`). Settings' Watched toggle still works; *Match to installed* clears the list.
- **Status Hooks off**: the offer still shows, worded without status tracking.
- **Every pane** running the Agent shows the banner; one answer closes them all.
- **Watched but not provisioned, typed**: Rust writes its hooks then and there (`ensure_agent_hooks`). If it wrote anything, the pane offers only *Restart to start tracking (new session)*.

## Where it runs

Rust sees every typed command where the PTY runs (`shell_integration::listen`), so it decides and raises the offer:

1. `AgentCommands` (core) also holds the offer state: whether hooks are on, the declined Agents, the snoozed ones. A Window sets the first two for this computer with the Agent list (`agent_commands_set`); a server takes them from its Host settings (start and `host_settings_set`).
2. On `command_start`, `AgentCommands::offer_for(text)` answers:
   - an un-Watched built-in, not declined or snoozed → `watch-offer` `{ ptyId, agentId, kind: "watch" }` to the PTY's Windows;
   - a Watched built-in, hooks on → `ensure_agent_hooks` on its own thread; if it provisioned → `watch-offer` `{ kind: "restart" }`.
3. `watch_offer_close { agentId, paneId, snooze, watched, paneOnly }` (host command): snoozes the Agent when asked, and broadcasts `watch-offer-closed { agentId, paneId, watched, paneOnly }` so every Window drops its banners.

The Window:

4. `settingsStore.declinedWatchOffers` (this computer's Host settings, mirrored into the database like the Agent list); a joined or remote Host's are written with `host_settings_set`.
5. `watchOfferStore`: pane-keyed offers from `watch-offer`, cleared by `watch-offer-closed`, by the Agent becoming Watched, and by the pane closing.
6. `WatchOfferBanner` between the pane's title bar and terminal.
7. Enable: the Host's Watched toggle (`toggleAgent` here, `host_settings_set` + provisioning on a Host), then `watch_offer_close`. Restart: `restartPaneWithAgent` (fresh start of the Agent's command, in the pane's live folder).

## On a Host

The offer follows the typed command on the Host where the pane's PTY runs, so a Host needs nothing of its own (ABUNDIO-45):

- `watch-offer` and `watch-offer-closed` are on the list of events a Host may send (`HOST_EVENTS` in `host_router.rs`, ADR-0065) and arrive with `fromHost`.
- A Host may be less trusted, so the Window shows only an offer for a built-in Agent with a known kind (`isKnownOffer`).
- An answer is written to the pane's Host and closes only that Host's banners. *Not now* lasts until its server restarts.
- A Host's pane can show in several Windows, so `watch-offer-closed` names the pane that was answered: its banner goes in all of them, also a restart offer's, whose answer says `paneOnly` and touches no other pane. Panes of that Host running the Agent elsewhere get the restart offer, as here.
- **Match to installed** (Settings ▸ Agents) is there for each Host, by the same rule (`seedWatchedFromInstalled`). It changes nothing when the scan is empty or ran on the stand-in `$PATH`.

## Commits

1. Rust: offer state, `offer_for`, `watch-offer` / `watch-offer-closed`, `watch_offer_close`, the silent hook write, Host settings' `declinedAgents`. Tests.
2. Window: store, banner, actions, sync of the declined list, IPC, command scope, demo mock. Tests.
3. Docs: glossary, CLAUDE.md.

---
status: accepted
---

# The last connected Client to close a Workspace ends its terminals

> **Update: amended by ADR-0100.** These rules are for a close by the user. An Agent that closes a Workspace closes it in every Client. A Workspace an Agent opens while no Client is attached has no Client on its list, and its terminals run on.

On a Host, terminals outlive the app, and several Clients may have one Workspace open. Closing used to end only the terminals the closing Window had attached to: one in a Tab not shown since the Window opened ran on with nothing showing it, while one that was shown ended even under another Client still using it. Now the Host does the closing. It keeps which connected Clients have each Workspace open, and when the last of them closes it, the Host ends every terminal started in it. While another has it open, a close only stops showing it in the Window that asked, which says so.

Three parts are deliberate and may look surprising:

- **A Client that is not connected does not count.** A laptop asleep in a bag would otherwise keep terminals running long after the user closed the Workspace elsewhere. When it comes back, it shows the Workspace as closed and restarts nothing.
- **Going away is not closing.** A Client that quits or loses its connection is dropped from the list and ends nothing, even when it was the last one: keeping Agents running with no Client is what a Host is for (ADR-0062).
- **Closing is refused while the Host is not connected**, so the app never says something stopped when it did not.

## Considered Options

- **Closing always ends the terminals, for every Client.** Simpler, but it stops work under someone using the Workspace in another Window.
- **Count Clients that are away until they close it too.** Rejected: Close would often stop nothing, for as long as any forgotten app had it open.
- **Queue a close made while offline.** Rejected: if the app quit first, the terminals would run on after the user was told they stopped.
- **End terminals that no layout names, on a timer.** Rejected: a mistake there ends work the user still needs.

## Consequences

- A Workspace's container follows the same list: it stops when the last connected Client closes the Workspace, and never because a Client of a Host disconnected.
- The Workspace stays on its Profile's restore list (ADR-0052) until the last Client closes it, so it also reopens at the next start in a Window that closed it earlier.
- Whether a terminal is busy is asked of the Host before closing, since a Window has no status for panes it never showed.
- When that check says another Client has it open, the busy warning (or Agent control's refusal without `--force`) is skipped, and the close is sent `onlyIfKept`: if that Client went before the close arrived, the Host changes nothing and answers `wouldEnd`, decided under the same lock as the close, so the Window warns again and Agent control refuses. Terminals are never ended unwarned because of that gap.
- Closing a Tab or pane, or removing a Workspace, ends its terminals at once whoever else has it open: it disappears from every Client.

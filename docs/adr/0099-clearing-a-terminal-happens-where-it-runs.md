---
status: accepted
---

# Clearing a terminal happens where it runs

Clear Terminal used to empty only the terminal in one Window. The recording, the saved picture and the live screen that other Agents read all kept the old text, so it came back on a reattach. Now the backend that runs the PTY does the clearing. In one step, in order with the PTY's output, it clears its live screen, replaces the recording, deletes the saved picture and tells every Window, through the same output stream, to draw the cleared screen.

Three parts are deliberate and may look surprising:

- **The recording restarts from the cleared screen, not empty.** It also holds the modes a program set once, such as bracketed paste and mouse reporting. With an empty file, a reattached Window would not know them.
- **A full-screen program's current page stays.** It is asked to redraw, but one that ignores that would otherwise leave a blank pane. The main screen hidden behind it is emptied.
- **A redraw is a brief real resize**: one row less for about 150 ms. Claude Code and OpenCode ignore a resize signal when the size has not changed. On focus and when a slow Client catches up, the signal is sent first and the resize follows only if the program prints nothing, because a resize can make Claude Code print its conversation again.

## Considered Options

- **Each Window clears itself and asks the Host to delete the recording.** Smaller, but output that arrives in between is kept in one copy and lost in another, and other Windows keep the text.
- **Write "erase everything" into the recording.** A replay would look right, but the text would stay on disk.
- **Clear offline and apply it on reconnect.** Rejected: it could remove output printed while the user was away, and the app would call text gone that is not.
- **Keep an Agent's visible page.** Rejected: the user cleared that text, and other Agents could still read it.

## Consequences

- A clear cannot be undone, and it needs a connected Host.
- An Agent may print its own conversation again after a clear. Only the Agent's own command ends that conversation.
- "Erase the page" (Ctrl+L) no longer moves the page into the live screen's scrollback, so Agents read what the user sees.

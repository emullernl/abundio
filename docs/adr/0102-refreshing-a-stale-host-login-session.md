# Refreshing a stale Host login session needs a fresh per-user login, not a service restart

A Host's **Abundio server** and every terminal and Agent it starts inherit the groups, login shell, limits and login environment of the login session that started the server. After the user's login on the Host changes (added to a group such as `docker`, a new login shell, new PAM limits or a new login environment), a fresh SSH login has the new things, but the running server keeps the old **Host login session**. A plain restart of the systemd user service cannot fix it because the per-user systemd manager that starts the service still holds the old credentials; on macOS a LaunchAgent lives in the login session's launchd and has the same limit.

**Host Check** compares the running server's login session with a fresh SSH login and warns when they differ, naming every difference. Groups and login shell are compared on both platforms; PAM limits and the `/etc/environment` login environment only on Linux, because launchd does not read them. For a Linux Host whose server runs as a systemd user service, **Restart with new login** ends the running panes after one confirmation and refreshes the login without root: it stops the server, disables the unit without deleting it, turns linger off so the old user manager stops once the setup SSH session ends, and then a fresh SSH login starts a new user manager with the new login, turns linger back on and starts the service again. The confirmation says the restart stops the user's other systemd user services too. If another login session is open, or the Host does not let the user change linger, the attempt stops nothing and the checklist explains the manual step. On a Mac Host with a LaunchAgent the login is refreshed by logging out and back in on the Mac; the checklist says so and stops nothing. A detached server is simply stopped and started, still detached, from a fresh SSH login. A change of login shell alone does not need a login refresh: the server resolves the default shell from the account database at startup, so an ordinary server restart fixes it everywhere.

Three details keep the comparison honest, found on a Debian and an Ubuntu machine:

- **The unit carries the SSH login's limits** (`LimitNOFILE`, `LimitNPROC`). systemd gives a user service its own default soft limits whatever the user's login has, so without them a soft limit from `limits.conf` would warn for ever.
- **`PATH` is not compared**, nor a variable whose value in the fresh login is not the one `/etc/environment` gives. Ubuntu's snapd adds to `PATH` in systemd's user environment only, and `/etc/default/locale` or a startup file may set a variable again after `/etc/environment`: such a difference could never clear. The same goes for a value with `$` in it, which systemd expands, and a variable that `environment.d` sets.
- **Host setup's ssh calls never use a shared connection** (`ControlPath=none`): its login may be as old as the server's. The app's own connection may use one but starts none, since one left in the background would keep the old login alive; so does what startup files leave running after Host Check's own shell (`ssh-agent`), which Host Check ends on a Host with the service.

logind ends the old user manager 10 seconds after the user's last login, and every look whether it is gone is a login too, so the app stays away for longer than that between looks and pauses its own connection to the Host meanwhile.

## Considered Options

- **Restart the systemd user service.** Rejected: the user manager still has the old groups, limits and environment.
- **Ask for an administrator command such as `sudo systemctl restart user@<uid>`.** Rejected as the way to do it: Host setup never requires root, and Abundio has no way to ask for an administrator password. The checklist names it only where the Host does not let the user change linger.
- **Terminate the user's sessions or kill the user manager automatically.** Rejected: it would disrupt work outside Abundio, and another login session means the user is actively using the Host.
- **Set the groups on the service unit.** Rejected: an unprivileged user manager cannot add supplementary groups, and limits and environment belong to the user session too.
- **Compare shell startup files, SSH session variables or PAM files systemd does not read.** Rejected: every new shell reads its startup files fresh, SSH variables always differ, and the PAM-only differences could never clear.

## Consequences

- A Linux service refresh ends the user's other systemd user services for a moment; enabled ones start again under the new user manager. Every running pane of the server ends as with any server restart.
- While the refresh waits for logind the Host has no server. If the Host cannot be reached again after that, the server stays stopped until Check and Start. Quitting the app meanwhile does the same, so it asks first.
- A Mac LaunchAgent login session is never refreshed automatically; logging out ends the server's panes until the next login.
- macOS gives a process at most 16 of its groups, so groups are not compared for a Mac user who has that many.
- Host Check runs only when the user clicks Check; nothing checks in the background or shows a banner in Remote profile windows.
- Local Profiles are unaffected: the desktop app keeps taking its default shell from its own environment.

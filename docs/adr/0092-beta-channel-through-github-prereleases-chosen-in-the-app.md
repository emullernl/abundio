# Beta channel through GitHub pre-releases, chosen in the app

Every release went to every user at once. Now anyone can turn on **Get beta versions** in Settings ▸ Updates and is then offered the newest published release, **Beta** or normal. A Beta is tagged `vX.Y.Z-beta.N`. It is built and published like any release (a draft, then a click on *Publish*), and GitHub marks it as a pre-release.

`releases/latest` skips pre-releases, so nothing changes for users off the **Beta channel**: they keep the fixed address of ADR-0014. On the channel, Rust takes the highest version from the list of releases the release notes already use (ADR-0036) and points the updater at that release's own `latest.json`. If the list or that file cannot be read, the check falls back to the fixed address. That answer says nothing about Betas, so it can offer something newer, but it never takes away a Beta already on offer.

It is one app with one bundle id. Leaving the channel only changes what later checks look at. Nothing older is ever installed, because an older app may not be able to read data a newer one has written (ADR-0025).

A good Beta becomes a normal release by tagging the same code again as `X.Y.Z`. Removing the pre-release mark from the Beta would not work: the version is built into the app and into the server it installs on a Host.

## Considered Options

- **A separate Beta app beside the normal one**, with its own bundle id, settings and data. Rejected: two apps to build, sign and support, and testers would not be testing with their real work.
- **A fixed `beta.json` address** that CI overwrites for each release. Rejected: a second file to keep right by hand, also when a normal release overtakes a Beta, and it would change when CI finishes instead of at *Publish*.
- **Windows Betas as NSIS only**, because an MSI version may hold only numbers. Rejected: about half of the Windows downloads are the MSI. An MSI install offered an NSIS-only release gets the NSIS installer, which by default puts a second copy of Abundio beside the first. Instead CI gives the MSI its own version through Tauri's `bundle.windows.wix.version`: `2.3.0.1` for `2.3.0-beta.1`.

## Consequences

- Windows Installer compares only the first three numbers, so every Beta of `2.3.0` and `2.3.0` itself are the same version to it. The upgrade between them relies on Tauri's default `allowDowngrades: true`, which also replaces an equal version. Do not turn that off.
- A Beta counts as one when GitHub marks it as a pre-release **or** its version says `-beta.N`, so forgetting either does not push it to everyone's release notes. The fixed address follows only GitHub's mark, which CI sets from the tag, so the app also refuses a `-beta.N` version from it when the user is off the channel.
- A user who never touched the switch is on the channel only while running a Beta. Someone who installs one by hand keeps getting fixes for it, and leaves with the normal release.
- The `.deb` of `2.3.0-beta.1` sorts *after* `2.3.0` for Debian. The updater installs with `dpkg -i`, which allows it and prints a warning; installing the newer file by hand with `apt` may call it a downgrade.
- Every Window sends its stored choice to Rust when its settings load, and a new Window's storage can be empty or stale. So Rust keeps the choice in the database's `settings` table, only the switch itself changes it, and a Window with another copy takes Rust's.
- When the check had to fall back and found nothing, Settings says betas could not be checked, not "up to date".
- Turning the switch on reads a fresh list of releases. People turn it on because a Beta was just announced, and the cached list can be an hour old.

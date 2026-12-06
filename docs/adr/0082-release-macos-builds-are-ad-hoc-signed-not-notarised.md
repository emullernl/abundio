# Release macOS builds are ad-hoc signed, not notarised

An unsigned app gives macOS nothing to tie a Keychain "Always Allow" to, so every launch asked for the password again before Abundio could read the **Master key** (ADR-0024). Every release build of the macOS app is therefore ad-hoc signed (`bundle.macOS.signingIdentity: "-"`): a free signature with no Apple account and no CI secrets, made by `tauri build` itself, with hardened runtime on and the existing entitlements. The release workflow fails if the built app is not ad-hoc signed.

## Considered Options

- **Developer ID signing and notarisation.** Keeps "Always Allow" across updates and removes the first-open Gatekeeper warning, but needs a paid Apple Developer account. It is the planned next step; hardened runtime is already on because notarisation requires it.
- **Leaving the app unsigned.** The prompt on every launch trains people to type their password into prompts without reading them.

## Consequences

- An ad-hoc signature names only this exact build, so the Keychain asks once more after every update; "Always Allow" then holds until the next one. The first signed version also asks once, because the unsigned app's answer does not carry over.
- macOS's privacy permissions (TCC) are tied to the same exact build, so the microphone permission may not carry over an update either: expect a new prompt, or on some macOS versions a silent deny that only `tccutil reset Microphone com.abundio.desktop` clears. To be confirmed on the first update from one signed release to the next.
- Gatekeeper still blocks the first open of a downloaded copy (System Settings ▸ Privacy & Security ▸ Open Anyway).
- With hardened runtime, macOS removes `DYLD_*` variables from the environment Abundio itself starts with, so terminals no longer inherit them from how the app was launched. Shell rc files and Environment Bundles still set them.

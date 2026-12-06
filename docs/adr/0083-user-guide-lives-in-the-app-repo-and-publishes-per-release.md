# The User guide lives in the app repo and is published per release

The **User guide** is written as plain Markdown in `docs/guide/` of the app repo, in the same pull request as the change it describes, and the website (a separate repo) renders it with Astro Starlight under `/abundio/docs/`. The website is never built from `main`: a manual `publish-site` command in the website repo checks out the app repo's latest release tag in a temporary worktree, builds against that tag's `docs/guide/`, and replaces the app repo's `www/` with the output, which the existing Pages workflow deploys. So the site only ever describes what can be downloaded, and only the latest version.

The keyboard shortcut and supported Agents pages are generated from the code into committed Markdown, and a test fails when they no longer match, so they cannot drift.

## Considered Options

- **Docs in the website repo.** Easy to render, but they would fall behind: nobody edits a second repo when changing a feature, and agents working in the app repo never see them.
- **Publish from `main` on every push.** Always fresh, but tells people about features their version does not have.
- **Publish automatically from the release workflow.** Needs a cross-repo token into a private repo; one manual command after a release is cheap enough.
- **Versioned docs with a version picker.** More build and more pages to keep right, for an app that updates itself.
- **MDX with components from the website repo** for the generated pages. Prettier tables, but app-repo pages would depend on code in another repo and stop rendering on GitHub.

## Consequences

- A docs fix for a released feature only reaches the site at the next release, unless `publish-site --ref <tag>` is run with a newer tag. `--ref` is also how the first publish happens, before any release contains `docs/guide/`.
- The website build fails on a broken internal link, so a renamed page must update every link to it in the same change.
- The website's Astro version must stay one Starlight supports (Astro 7 at the time of writing).

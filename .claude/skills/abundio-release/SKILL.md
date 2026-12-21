---
name: abundio-release
description: Run a whole Abundio release from beginning to end - version bump and tag, push, release notes, waiting for the CI builds (rerunning jobs GitHub had no runner for), publishing the GitHub release and, for a normal release, the website. Started only by the user typing it, such as "/abundio-release" or "/abundio-release 4.6.0 beta". For the notes alone, use abundio-release-notes.
argument-hint: "[version] [beta | no-beta]"
disable-model-invocation: true
---

# Release Abundio

Starting this skill is the user's yes to every step below, publishing included. Once the version is settled, ask nothing more unless a step says to stop.

Do the steps in order. Publishing cannot be taken back: the app's updater offers the release to users and Discord announces it.

In a sandboxed shell, `gh` (TLS error), `git push` / `git fetch` (no SSH key) and the website build can fail because of the sandbox. Rerun that one command outside it.

## 1. Check the repo

```bash
git fetch origin --tags
git status -sb
git rev-list --left-right --count origin/main...HEAD   # behind, ahead
```

Stop and tell the user if the branch is not `main`, the working tree is not clean, or `main` is behind `origin/main`. `release.sh` does not check the last one, and a refused push would leave a tag on the wrong commit. If `main` is ahead, name the unpushed commits: they go out with the release.

## 2. Settle the version

The arguments can hold a version (`4.6.0`, `4.6.0-beta.1`, with or without `v`) and whether it is a beta (`beta` / `--beta`, `no-beta` / `--no-beta`, or the same in words). A version ending in `-beta.N` says it is a beta. If the two contradict each other, ask.

Look at what there is:

```bash
git -c versionsort.suffix=-beta. tag --list 'v*' --sort=-v:refname | head -8
LAST=$(git tag --list 'v*' --sort=-v:refname | grep -v -- '-beta\.' | head -1)
git log --no-merges --format='%h %s' "$LAST..HEAD"
```

If there is nothing new since the last tag that a user would notice, say so in the question. (Making the last beta into the normal release with no new commits is fine.)

Ask for whatever is missing with `AskUserQuestion`, both questions in one call when both are missing:

- **Version** (`X.Y.Z`), when none was given. Put your suggestion first, with the reason in a few words: while betas of an `X.Y.Z` are out with no normal release yet, that same `X.Y.Z`; otherwise the next minor version when there is a new feature, or the next patch version when there are only fixes. Suggest a major version only for a breaking change.
- **Beta or normal release**, when the arguments did not say. Always ask this, also when a plain `X.Y.Z` was given.

For a beta without its number, add `-beta.N`: one more than the highest existing `vX.Y.Z-beta.*` tag, or `-beta.1`. No other form of beta exists (ADR-0092).

The version must be higher than every normal release and have no tag yet. If not, ask. Then say in one line which version you are releasing.

## 3. Tag and push

```bash
pnpm run release <version>
```

If pnpm stops with `ERR_PNPM_ABORTED_REMOVE_MODULES_DIR_NO_TTY`, run `bash scripts/release.sh <version>`, which is all that script does. Never set `CI=true` or let pnpm remove `node_modules`.

If it fails halfway (usually `cargo check`), there is no commit or tag yet, only changed version files. Show the error and stop.

```bash
git push --follow-tags
git ls-remote origin refs/heads/main "refs/tags/v<version>"
```

Both must be on the remote. If the push is refused, stop: never force it, and never move or delete a tag that was pushed.

## 4. Start waiting for the builds

```bash
gh run list --workflow build.yml --branch "v<version>" --limit 1 --json databaseId --jq '.[0].databaseId'
```

It can take a few seconds to appear: until then this prints nothing, so repeat it until it prints a number. Then run this in the background (`run_in_background: true`), and go on with step 5 meanwhile:

```bash
bash .claude/skills/abundio-release/watch-run.sh <run-id>
```

It waits for the whole run, about 25 minutes, and reruns the jobs GitHub had no runner for, which happens often on macOS. Don't poll beside it. Its exit code:

- `0`: everything was built.
- `1`: a job really failed, or someone cancelled it. Show the user the error (`gh run view <run-id> --log-failed | tail -50`) and stop. If the log clearly shows a passing network problem, such as a download that timed out, rerun once with `gh run rerun <run-id> --failed` and start the script again.
- `2`: still no runner after 8 reruns. Tell the user, and ask whether to keep trying.
- `3`: GitHub could not be reached, or did not show the rerun. Look at the run with `gh run view <run-id>`, then start the script again.
- `4`: that was not a run id. Look it up again.

## 5. Write the release notes

Invoke the `abundio-release-notes` skill and follow it, with these changes:

- Its tag must be `v<version>`. If it picks another one, use this one.
- Show the notes, but don't wait for approval.
- In its step 4, wait for the background script of step 4 above instead of starting `gh run watch`. Where it says to stop on a failed run, follow the exit codes above.
- Skip its step 6, the question whether to publish. Publish as below.

## 6. Check and publish

Only when the script ended with `0` and the notes are on the draft:

```bash
gh release view "v<version>" --json isDraft,isPrerelease,body,assets --jq '{isDraft, isPrerelease, body, assets: [.assets[].name]}'
gh release download "v<version>" -p latest.json -O - | jq '.version, (.platforms | keys)'
```

- `isPrerelease` is `true` for a beta and `false` for a normal release. A beta without it would go to everyone.
- The body is the notes you wrote.
- The assets hold one each of `.dmg`, `.msi`, `.exe`, `.AppImage`, `.deb`, `.rpm` and `.app.tar.gz`, then three `abundio-server-*`, `SHA256SUMS` and `latest.json`.
- `latest.json` has this version, and at least `darwin-aarch64`, `darwin-x86_64`, `linux-x86_64` and `windows-x86_64`.

These lists are the minimum. A `.sig` file beside an installer and extra `latest.json` keys such as `linux-x86_64-deb` are normal.

If anything is off, leave the draft, tell the user and stop. Otherwise:

```bash
gh release edit "v<version>" --draft=false
gh release view "v<version>" --json isDraft,url
```

**A beta ends here.** Go to step 8.

## 7. Publish the website (normal release only)

This comes after publishing, because the site's download buttons need the public release. The website repo is `../abundio-website`, next to this one.

```bash
git -C ../abundio-website fetch origin
git -C ../abundio-website status -sb
```

It must be on `main` and clean, since the site is built from its working tree. If it is only behind, run `git -C ../abundio-website pull --ff-only`. If it is anything else, stop and tell the user: the app release is out, the website is not.

In this repo, `git status --porcelain` must be empty, because the next command replaces all of `www/`:

```bash
(cd ../abundio-website && npm run publish-site)
git status --short | grep -v ' www/'   # must print nothing
```

The output must say it used the guide of `v<version>`. If the build fails, report it and stop; don't commit a half-made `www/`.

```bash
git add www
git commit -m "updated website"
git pull --ff-only
git push
```

If `git pull --ff-only` refuses because `main` moved on, use `git pull --rebase`; only `www/` is in the commit.

The push starts the deployment. Look up the run of this commit, again until it prints a number, and wait for it in the background with the same script and exit codes:

```bash
gh run list --workflow deploy-to-github-pages.yml --commit "$(git rev-parse HEAD)" --limit 1 --json databaseId --jq '.[0].databaseId'
bash .claude/skills/abundio-release/watch-run.sh <run-id>
```

## 8. Report

Give the version, the release URL, how many reruns the builds needed and, for a normal release, that https://emullernl.github.io/abundio/ is updated. Name anything that did not finish.

## Picking up a release that stopped halfway

Don't start over. Find the first step that is not done and go on from there: is the tag on the remote (step 3), has its `build.yml` run succeeded (4), does the draft have the notes (5), is it public (6), does `www/llms.txt` on `origin/main` link this version (7)?

#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "Usage: pnpm run release <version>"
  echo "Example: pnpm run release 0.2.0"
  echo "A beta:  pnpm run release 0.3.0-beta.1"
  exit 1
fi

VERSION="$1"

# A beta counts from 1 (ADR-0092). The app reads exactly these two forms.
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-beta\.[1-9][0-9]*)?$ ]]; then
  echo "Error: Version must look like 1.2.3 or 1.2.3-beta.1"
  exit 1
fi

CURRENT_BRANCH="$(git rev-parse --abbrev-ref HEAD)"
if [[ "$CURRENT_BRANCH" != "main" ]]; then
  echo "Error: Must be on main branch to release (currently on '$CURRENT_BRANCH')."
  exit 1
fi

if [[ -n "$(git status --porcelain)" ]]; then
  echo "Error: Working tree is not clean. Commit or stash changes first."
  exit 1
fi

if git tag -l "v$VERSION" | grep -q .; then
  echo "Error: Tag v$VERSION already exists."
  exit 1
fi

ROOT="$(git rev-parse --show-toplevel)"

# 1. package.json
node -e "
  const fs = require('fs');
  const p = '$ROOT/package.json';
  const pkg = JSON.parse(fs.readFileSync(p, 'utf8'));
  pkg.version = '$VERSION';
  fs.writeFileSync(p, JSON.stringify(pkg, null, '\t') + '\n');
"

# 2. src-tauri/tauri.conf.json
node -e "
  const fs = require('fs');
  const p = '$ROOT/src-tauri/tauri.conf.json';
  const conf = JSON.parse(fs.readFileSync(p, 'utf8'));
  conf.version = '$VERSION';
  fs.writeFileSync(p, JSON.stringify(conf, null, '\t') + '\n');
"

# 3. The Cargo.toml of the app and of its crates (core, server): replace the
#    version only inside each [package] table. The server checks that it is the
#    app's own build (`host_protocol::VERSION`), so all three must agree.
CARGO_TOMLS="$ROOT/src-tauri/Cargo.toml $ROOT/src-tauri/crates/abundio-core/Cargo.toml $ROOT/src-tauri/crates/abundio-server/Cargo.toml"
for CARGO_TOML in $CARGO_TOMLS; do
  awk -v ver="$VERSION" '
    /^\[/ { in_pkg = ($0 == "[package]") }
    in_pkg && /^version = / { sub(/"[^"]*"/, "\"" ver "\"") }
    { print }
  ' "$CARGO_TOML" > "$CARGO_TOML.tmp" && mv "$CARGO_TOML.tmp" "$CARGO_TOML"

  if ! grep -q "^version = \"$VERSION\"$" "$CARGO_TOML"; then
    echo "Error: failed to update version in $CARGO_TOML"
    exit 1
  fi
done

# Update Cargo.lock without re-resolving transitive dependencies
(cd "$ROOT/src-tauri" && cargo check --quiet) || { echo "Error: cargo check failed — fix build errors before releasing."; exit 1; }

echo "Bumped version to $VERSION"
echo ""

git add "$ROOT/package.json" "$ROOT/src-tauri/tauri.conf.json" $CARGO_TOMLS "$ROOT/src-tauri/Cargo.lock"
git commit -m "release: v$VERSION"
git tag -a "v$VERSION" -m "Release v$VERSION"

echo ""
echo "Created commit and tag v$VERSION."
echo "Run 'git push --follow-tags' to trigger the release build."

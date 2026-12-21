#!/usr/bin/env bash
# Copyright (C) 2026 taylanot
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Cuts a release: bumps the version in Cargo.toml, checks, commits, tags vX.Y.Z and pushes.
# The tag starts .github/workflows/release.yml, which builds and publishes the binaries.
#
#   scripts/release.sh patch|minor|major|X.Y.Z[-pre]
#
# Then update any machine with install.sh (see the README).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

BRANCH="${RELEASE_BRANCH:-main}"
fail() { echo "release.sh: $*" >&2; exit 1; }

[ $# -eq 1 ] || fail "usage: scripts/release.sh patch|minor|major|X.Y.Z"
[ "$(git rev-parse --abbrev-ref HEAD)" = "$BRANCH" ] || fail "switch to $BRANCH first"
[ -z "$(git status --porcelain)" ] || fail "the working tree has uncommitted changes"

current=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
IFS=. read -r major minor patch <<<"${current%%-*}"
case "$1" in
    patch) next="$major.$minor.$((patch + 1))" ;;
    minor) next="$major.$((minor + 1)).0" ;;
    major) next="$((major + 1)).0.0" ;;
    [0-9]*.[0-9]*.[0-9]*) next="${1#v}" ;;
    v[0-9]*.[0-9]*.[0-9]*) next="${1#v}" ;;
    *) fail "unknown version '$1'" ;;
esac
tag="v$next"
git rev-parse -q --verify "refs/tags/$tag" >/dev/null && fail "tag $tag already exists"

echo "Releasing $current -> $next on $BRANCH"
# Only the [package] version line (the first one) changes.
sed -i.bak "0,/^version = \".*\"/s//version = \"$next\"/" Cargo.toml 2>/dev/null \
    || fail "could not edit Cargo.toml"
rm -f Cargo.toml.bak
grep -q "^version = \"$next\"" Cargo.toml || fail "Cargo.toml was not updated (GNU sed needed)"

# Same Rust version as CI, not whichever cargo is first on PATH.
source .githooks/toolchain.sh

cargo update --workspace --quiet   # refresh jtracker's own entry in Cargo.lock only
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked --quiet

git add Cargo.toml Cargo.lock
git commit -m "Release $tag"
git tag -a "$tag" -m "jtracker $tag"

read -r -p "Push $BRANCH and $tag to origin? [y/N] " answer
if [ "$answer" = y ] || [ "$answer" = Y ]; then
    git push origin "$BRANCH" "$tag"
    echo "Pushed. Follow the build at https://github.com/taylanot/jtracker/actions"
else
    echo "Not pushed. Later: git push origin $BRANCH $tag"
    echo "Undo: git tag -d $tag && git reset --hard HEAD~1"
fi

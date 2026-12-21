#!/bin/sh
# Copyright (C) 2026 taylanot
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Installs or updates jtracker from its GitHub Releases. Run it again to update.
#
#   curl -fsSL https://raw.githubusercontent.com/taylanot/jtracker/main/install.sh | sh
#
# Settings (environment variables):
#   JTRACKER_VERSION      a tag such as v0.2.0 (default: the latest release)
#   JTRACKER_INSTALL_DIR  where the binary goes (default: ~/.local/bin)
#
# The database is never touched. Back it up before updating (see the README).
set -eu

REPO="taylanot/jtracker"
INSTALL_DIR="${JTRACKER_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf '%s\n' "$*"; }
fail() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

command -v curl >/dev/null 2>&1 || fail "curl is needed"
command -v tar >/dev/null 2>&1 || fail "tar is needed"

os=$(uname -s)
arch=$(uname -m)
case "$arch" in
    x86_64 | amd64) arch=x86_64 ;;
    arm64 | aarch64) arch=aarch64 ;;
    *) fail "unsupported CPU: $arch" ;;
esac
case "$os" in
    Linux) target="$arch-unknown-linux-musl" ;;
    Darwin)
        [ "$arch" = aarch64 ] \
            || fail "there is no prebuilt binary for Intel Macs; build from source with: cargo install --path ."
        target="$arch-apple-darwin"
        ;;
    *) fail "unsupported system: $os" ;;
esac

version="${JTRACKER_VERSION:-}"
if [ -z "$version" ]; then
    # /releases/latest redirects to /releases/tag/<tag>; read the tag from the final URL.
    url=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest") \
        || fail "could not reach GitHub"
    version=${url##*/}
    case "$version" in
        v*) ;;
        *) fail "no release found at https://github.com/$REPO/releases" ;;
    esac
fi
case "$version" in v*) ;; *) version="v$version" ;; esac

old=""
if [ -x "$INSTALL_DIR/jtracker" ]; then
    old=$("$INSTALL_DIR/jtracker" --version 2>/dev/null || true)
fi
if [ "$old" = "jtracker ${version#v}" ]; then
    say "jtracker ${version#v} is already installed in $INSTALL_DIR"
    exit 0
fi

name="jtracker-$version-$target"
base="https://github.com/$REPO/releases/download/$version"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "Downloading $name.tar.gz"
curl -fsSL -o "$tmp/$name.tar.gz" "$base/$name.tar.gz" || fail "download failed: $base/$name.tar.gz"
curl -fsSL -o "$tmp/$name.tar.gz.sha256" "$base/$name.tar.gz.sha256" || fail "checksum download failed"

expected=$(cut -d ' ' -f 1 "$tmp/$name.tar.gz.sha256")
if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp/$name.tar.gz" | cut -d ' ' -f 1)
else
    actual=$(shasum -a 256 "$tmp/$name.tar.gz" | cut -d ' ' -f 1)
fi
[ "$expected" = "$actual" ] || fail "checksum mismatch for $name.tar.gz"

tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
mkdir -p "$INSTALL_DIR"
# Copy next to the target, then rename, so a running jtracker is never half-overwritten.
cp "$tmp/$name/jtracker" "$INSTALL_DIR/.jtracker.new"
chmod 755 "$INSTALL_DIR/.jtracker.new"
if [ "$os" = Darwin ]; then
    xattr -d com.apple.quarantine "$INSTALL_DIR/.jtracker.new" 2>/dev/null || true
fi
mv -f "$INSTALL_DIR/.jtracker.new" "$INSTALL_DIR/jtracker"

new=$("$INSTALL_DIR/jtracker" --version)
if [ -n "$old" ]; then
    say "Updated: $old -> $new ($INSTALL_DIR/jtracker)"
else
    say "Installed: $new ($INSTALL_DIR/jtracker)"
fi

case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *) say "Note: $INSTALL_DIR is not on your PATH. Add it, e.g.: export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac

if ! command -v claude >/dev/null 2>&1; then
    say "Note: the claude CLI was not found. jtracker needs it to sort postings (see the README)."
fi
if [ "$os" = Linux ] && ! command -v wl-copy >/dev/null 2>&1 \
    && ! command -v xclip >/dev/null 2>&1 && ! command -v xsel >/dev/null 2>&1; then
    say "Note: no clipboard tool found (wl-clipboard, xclip or xsel). See 'Clipboard setup' in the README."
fi

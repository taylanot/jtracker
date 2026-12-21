# Copyright (C) 2026 taylanot
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Sourced by .githooks/pre-commit and scripts/release.sh. Puts rustup's stable toolchain first on
# PATH, so cargo, clippy and rustfmt are the same versions CI uses (dtolnay/rust-toolchain@stable),
# even when another Rust (Homebrew, a distro package) comes first on PATH. Warns when that
# toolchain is behind the latest stable, because CI always uses the latest.

if command -v rustup >/dev/null 2>&1; then
    if sysroot=$(rustup run stable rustc --print sysroot 2>/dev/null); then
        PATH="$sysroot/bin:$PATH"
        export PATH
        if rustup check 2>/dev/null | grep -q '^stable.*update available'; then
            echo "warning: rustup's stable Rust is out of date; CI may find lints you don't." >&2
            echo "         Update with: rustup update stable" >&2
        fi
    else
        echo "warning: rustup has no stable toolchain (rustup toolchain install stable)." >&2
    fi
else
    echo "warning: rustup not found; checks use $(command -v cargo), which may differ from CI." >&2
fi
echo "Using $(cargo clippy --version 2>/dev/null || echo 'no clippy')" >&2

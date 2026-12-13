#!/usr/bin/env bash
# CI gates for every milestone (PLAN.md, cross-cutting standards):
#   1. source grep gate (no unsafe / unwrap / expect in first-party code)
#   2. clippy -D warnings (workspace lint table denies the listed lints)
#   3. host tests
#   4. wasm check
#   5. Trunk build (set SKIP_TRUNK=1 to skip the slowest step locally)
set -euo pipefail
cd "$(dirname "$0")/.."

# A stray RUSTUP_TOOLCHAIN shadows rust-toolchain.toml (M0 gotcha);
# unset it so the pinned stable toolchain always wins in CI.
unset RUSTUP_TOOLCHAIN

echo "==> source grep gate"
# Production + test sources alike: the lint table denies unwrap/expect
# everywhere, so the grep gate can be just as strict. The word-boundary
# match keeps forbid(unsafe_code) attributes from false-positiving.
if grep -rnE '\bunsafe\b|\.unwrap\(|\.expect\(|panic!\(|todo!\(|unimplemented!\(' \
        --include='*.rs' crates/ ; then
    echo "FAIL: forbidden construct found in first-party sources" >&2
    exit 1
fi
echo "    clean"

echo "==> cargo clippy"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> cargo clippy (wasm32)"
cargo clippy --workspace --target wasm32-unknown-unknown --all-targets -- -D warnings

echo "==> cargo test (host)"
cargo test --workspace

echo "==> cargo check --target wasm32-unknown-unknown"
cargo check --workspace --target wasm32-unknown-unknown

if [ "${SKIP_TRUNK:-0}" != "1" ]; then
    echo "==> trunk build --release"
    # Root Trunk.toml [build] target points at the crates/kbd/index.html
    # entry page, so a bare `trunk build` works from the repo root.
    trunk build --release
fi

echo "CI: all gates passed"

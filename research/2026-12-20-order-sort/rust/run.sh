#!/usr/bin/env bash
# Builds and runs the Order sort harness against a real library.
#
# The harness resolves dependencies offline. The workspace Cargo.lock names the
# exact versions already in the cargo cache, so copy it in first.
#
# Run it from a devenv shell so the Rust toolchain is on PATH:
#   devenv shell -- bash rust/run.sh <library root> [harness flags...]
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../../../.." && pwd)"

crate="$here/sortbench"
cp "$repo/Cargo.lock" "$crate/Cargo.lock"

# Share the workspace target directory so the harness reuses the crates the
# project already built instead of compiling a second copy of the world.
export CARGO_TARGET_DIR="$repo/target"

cd "$crate"
cargo run --release --offline -- "$@"

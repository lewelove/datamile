#!/usr/bin/env bash
# Builds and runs one harness against a real library.
#
# Both harnesses resolve dependencies offline. `serde 1.0.229` is yanked on
# crates.io, so a fresh resolve fails; the workspace lock already names it, and
# copying that lock lets cargo accept it. This script does the copy for you.
#
#   run.sh luamem  <library root>
#   run.sh hooktime <init.lua> <library root>
#
# Run it from a devenv shell so the Rust toolchain is on PATH:
#   devenv shell -- bash rust/run.sh luamem ~/library
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../../../.." && pwd)"

harness="${1:?usage: run.sh luamem <library root> | run.sh hooktime <init.lua> <library root>}"
shift

crate="$here/$harness"
cp "$repo/Cargo.lock" "$crate/Cargo.lock"

# Share the workspace target directory so the harness reuses the crates the
# project already built instead of compiling a second copy of the world.
export CARGO_TARGET_DIR="$repo/target"

cd "$crate"
cargo run --release --offline -- "$@"

#!/bin/bash
set -euo pipefail

if [[ "${1:-}" == "--upload" ]]; then
    echo "Upload is handled by the pinned Codecov workflow; run this script without --upload." >&2
    exit 2
fi

REPO_ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$REPO_ROOT"
coverage_target_dir="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
if [[ "$coverage_target_dir" != /* ]]; then
    coverage_target_dir="$REPO_ROOT/$coverage_target_dir"
fi
export CARGO_TARGET_DIR="$coverage_target_dir"
coverage_output="${GRIMOIRE_COVERAGE_OUTPUT:-$REPO_ROOT/lcov.info}"
llvm_tools_dir="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin"

# Absolute paths keep profiles from CLI/LSP/MCP children in fixture directories.
export CARGO_INCREMENTAL=0
export RUSTFLAGS="-Cinstrument-coverage"
export RUSTDOCFLAGS="-Cinstrument-coverage"
export LLVM_PROFILE_FILE="$coverage_target_dir/debug/%p-%m.profraw"

# Clean previous data and build
cargo clean
mkdir -p "$coverage_target_dir/debug"

# Run tests
cargo test --locked --features mcp,lsp

# Generate coverage report
grcov "$coverage_target_dir/debug" --binary-path "$coverage_target_dir/debug" \
    --llvm-path "$llvm_tools_dir" -s "$REPO_ROOT" -t lcov \
    --ignore-not-existing --ignore "/*" -o "$coverage_output"

# grcov can exit successfully after a failed LLVM merge and emit an empty report.
if ! grep -Eq '^SF:src/' "$coverage_output" || \
    ! grep -Eq '^DA:[0-9]+,[1-9][0-9]*' "$coverage_output"; then
    echo "Coverage report has no project source records or executed lines." >&2
    exit 1
fi

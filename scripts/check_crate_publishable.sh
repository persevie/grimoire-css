#!/bin/bash
# Check that crates.io can accept the version in Cargo.toml. Uploads nothing.

set -euo pipefail

INDEX_URL="https://index.crates.io/gr/im/grimoire_css"
MAX_CRATE_BYTES=$((10 * 1024 * 1024))

VERSION=$(grep '^version = ' Cargo.toml | head -n1 | awk -F\" '{print $2}')

if git rev-parse --verify --quiet "refs/tags/v$VERSION" >/dev/null; then
  echo "Version $VERSION is already released. There is nothing to publish."
  exit 0
fi

PUBLISHED=$(curl --fail --silent --show-error --retry 3 "$INDEX_URL" | jq -r '.vers')
if grep -Fxq -- "$VERSION" <<< "$PUBLISHED"; then
  echo "crates.io already has version $VERSION, but the tag v$VERSION does not exist." >&2
  exit 1
fi

cargo publish --dry-run --locked

# A dry run does not keep the .crate file at its documented path.
cargo package --locked --no-verify
CRATE="${CARGO_TARGET_DIR:-target}/package/grimoire_css-$VERSION.crate"
SIZE=$(wc -c < "$CRATE" | tr -d ' ')
if (( SIZE > MAX_CRATE_BYTES )); then
  echo "$CRATE has $SIZE bytes; crates.io accepts at most $MAX_CRATE_BYTES." >&2
  exit 1
fi

echo "crates.io has no version $VERSION, and the package builds ($SIZE bytes)."

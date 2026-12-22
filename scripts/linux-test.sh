#!/usr/bin/env bash
# Panoram's tests on Linux, on this Windows PC, in Docker (Docker Desktop running). Catches Linux
# build and test failures in minutes, before a push to GitHub's runners (platform-tests.yml).
#
#   scripts/linux-test.sh              every test
#   scripts/linux-test.sh clip::       only tests whose name has "clip::"
#   scripts/linux-test.sh --check      only compile, no tests
#
# The image is built once. Compiled libraries stay in Docker volumes (panoram-linux-target,
# panoram-linux-cargo), so after the first run only what changed is rebuilt. The source is
# copied in read-only from the folder this runs in.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
image=panoram-linux-test
docker build -q -t "$image" "$here/scripts/linux-test" >/dev/null
if [ "${1:-}" = "--check" ]; then
  cmd="cargo check --profile quick --locked --all-targets"
else
  cmd="cargo test --profile quick --locked ${1:-}"
fi
# MSYS_NO_PATHCONV: Git Bash would otherwise rewrite the container's paths as Windows ones.
MSYS_NO_PATHCONV=1 docker run --rm \
  -v "$(cygpath -w "$here" 2>/dev/null || echo "$here"):/repo:ro" \
  -v panoram-linux-target:/target \
  -v panoram-linux-cargo:/root/.cargo/registry \
  -e CARGO_TARGET_DIR=/target \
  "$image" bash -c "rsync_like() { mkdir -p /src && cd /repo && tar --exclude=./target --exclude=./.git --exclude=./.claude -cf - . | (cd /src && tar -xf -); }; rsync_like && cd /src && $cmd"

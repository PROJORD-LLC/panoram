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
# copied from the folder this runs in into a third volume (panoram-linux-src) by content: a file
# that differs from the last run's copy, from any checkout, gets the current time, so cargo
# always rebuilds what changed (copying each file's own date let a checkout with older dates
# than the last build reuse that build's output).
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
  -v panoram-linux-src:/src \
  -e CARGO_TARGET_DIR=/target \
  "$image" bash -c "rsync -rc --delete --exclude=/target --exclude=/.git --exclude=/.claude /repo/ /src/ && cd /src && $cmd"

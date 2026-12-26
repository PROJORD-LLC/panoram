#!/bin/sh
# projord.com's posts about Panoram stay true (projord repo, `npm run check:posts`). A push is refused
# when its own commits change a file a post is written from; a release tag is refused while any post
# written from Panoram is waiting to be reread. The check runs on fresh copies: projord's origin/main
# (fetched now) and Panoram at the commit being pushed, never on the folders on disk, which other
# sessions may have left behind. Skipped where the projord repo isn't beside this one.
# Usage: posts-check.sh --sha <commit pushed> [--release] < changed files, one per line
sha=HEAD
release=""
while [ $# -gt 0 ]; do
  case "$1" in --sha) sha=$2; shift ;; --release) release=1 ;; esac
  shift
done
site="$(cd "$(git rev-parse --git-common-dir)/../.." && pwd)/projord"
[ -f "$site/scripts/check-posts.mjs" ] && command -v node >/dev/null 2>&1 || exit 0
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/changed"
mkdir -p "$tmp/copies/projord" "$tmp/copies/panoram"
(unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX GIT_COMMON_DIR GIT_QUARANTINE_PATH \
    GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES
  git -C "$site" fetch -q origin main && git -C "$site" archive origin/main | tar -x -C "$tmp/copies/projord") || {
  echo "posts check: couldn't fetch projord's origin/main; push again when online." >&2; exit 1; }
git archive "$sha" | tar -x -C "$tmp/copies/panoram" || { echo "posts check: couldn't copy $sha." >&2; exit 1; }
# Posts written from other repos are left out here (their folders aren't in the copies).
if (cd "$tmp/copies/projord" && node scripts/check-posts.mjs) > "$tmp/out" 2>&1; then
  exit 0
fi
grep -o ' panoram:[^ ]\+' "$tmp/out" | sed 's/^ panoram://' | grep -v '^$' | sort -u > "$tmp/flagged"
[ -s "$tmp/flagged" ] || exit 0
if [ -n "$release" ]; then
  echo "projord.com has posts about Panoram waiting to be reread; a release waits for them:" >&2
  grep -A1 'panoram:' "$tmp/out" | head -30 >&2
  echo "Fix each post (projord's CLAUDE.md, \"Posts stay true to the products\"), then npm run posts:verify -- <slug>." >&2
  exit 1
fi
grep -v "^$" "$tmp/changed" | grep -Fx -f "$tmp/flagged" > "$tmp/hit"
[ -s "$tmp/hit" ] || exit 0
echo "This push changes files that projord.com's posts are written from:" >&2
sed 's/^/  /' "$tmp/hit" >&2
grep -F -f "$tmp/hit" "$tmp/out" | sed 's/^/  /' >&2
echo "Reread those posts against the change in a projord worktree at origin/main with Panoram's commit beside it, fix what it made untrue, run npm run posts:verify -- <slug> there and push it, then push this again." >&2
exit 1

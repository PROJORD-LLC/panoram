#!/bin/sh
# projord.com's posts about Panoram stay true (projord repo, `npm run check:posts`). A push is refused
# when its own commits change a file a post is written from; a release tag is refused while any post
# written from Panoram is waiting to be reread. Skipped where the projord repo isn't beside this one.
# Usage: posts-check.sh [--release] < changed files, one per line
site="$(cd "$(git rev-parse --git-common-dir)/../.." && pwd)/projord"
[ -f "$site/scripts/check-posts.mjs" ] && command -v node >/dev/null 2>&1 || exit 0
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/changed"
if (unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX GIT_COMMON_DIR GIT_QUARANTINE_PATH \
    GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES; cd "$site" && node scripts/check-posts.mjs) > "$tmp/out" 2>&1; then
  exit 0
fi
grep -o 'panoram:[^ ]*' "$tmp/out" | sed 's/^panoram://' | sort -u > "$tmp/flagged"
[ -s "$tmp/flagged" ] || exit 0
if [ "$1" = "--release" ]; then
  echo "projord.com has posts about Panoram waiting to be reread; a release waits for them:" >&2
  grep -A1 'panoram:' "$tmp/out" | head -30 >&2
  echo "Fix each post (projord's CLAUDE.md, \"Posts stay true to the products\"), then npm run posts:verify -- <slug>." >&2
  exit 1
fi
grep -Fx -f "$tmp/flagged" "$tmp/changed" > "$tmp/hit"
[ -s "$tmp/hit" ] || exit 0
echo "This push changes files that projord.com's posts are written from:" >&2
sed 's/^/  /' "$tmp/hit" >&2
grep -F -f "$tmp/hit" "$tmp/out" | sed 's/^/  /' >&2
echo "Reread those posts against the change in the projord repo (npm run check:posts), fix what it made untrue, then npm run posts:verify -- <slug>." >&2
exit 1

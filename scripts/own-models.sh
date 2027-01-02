#!/bin/sh
# Copies Projord's trained models into assets/ from a checkout of the private repo that keeps them
# (assets/README.md). PANORAM_MODELS_DIR names its models folder; by default, the checkout beside
# this one. Builds without them fall back, so run this before building a copy for yourself.
set -e
top=$(cd "$(dirname "$0")/.." && pwd)
from=${PANORAM_MODELS_DIR:-"$top/../panoram-server/models"}
if [ ! -f "$from/setup.bin" ]; then
  echo "No models in $from: clone the private repo beside this one, or set PANORAM_MODELS_DIR." >&2
  exit 1
fi
for f in setup.bin local-router.bin understand.bin turn-end.bin speaking.bin; do
  cp "$from/$f" "$top/assets/$f"
done
echo "Copied Projord's models from $from"

#!/bin/sh
# Installs Panoram for the current user: the program in ~/.local/bin and a menu entry.
set -e
cd "$(dirname "$0")"
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/256x256/apps" "$HOME/.local/share/icons/hicolor/scalable/apps"
install -m 755 Panoram "$HOME/.local/bin/Panoram"
install -m 644 panoram.png "$HOME/.local/share/icons/hicolor/256x256/apps/panoram.png"
install -m 644 panoram.svg "$HOME/.local/share/icons/hicolor/scalable/apps/panoram.svg"
# The full download carries the speech model and Pano's voice: into Panoram's data folder, so
# they're ready at first start without downloading.
if [ -d models ]; then
  data="${XDG_DATA_HOME:-$HOME/.local/share}/Panoram/models"
  mkdir -p "$data"
  (cd models && find . -type f ! -name index.json | while read -r f; do
    mkdir -p "$data/$(dirname "$f")"
    cp "$f" "$data/$f"
  done)
fi
# The licences of others' work in Panoram, in its data folder, where Panoram keeps it current.
notices="${XDG_DATA_HOME:-$HOME/.local/share}/Panoram"
mkdir -p "$notices"
install -m 644 THIRD-PARTY-NOTICES.txt "$notices/THIRD-PARTY-NOTICES.txt"
# The code a download made while signed in to Projord carries: Panoram uses it once.
if [ -f .download-code ]; then install -m 600 .download-code "$notices/.download-code"; fi
gtk-update-icon-cache -q "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
sed "s|^Exec=.*|Exec=$HOME/.local/bin/Panoram %u|" panoram.desktop > "$HOME/.local/share/applications/panoram.desktop"
# panoram:// links open Panoram.
update-desktop-database -q "$HOME/.local/share/applications" 2>/dev/null || true
xdg-mime default panoram.desktop x-scheme-handler/panoram 2>/dev/null || true
echo "Panoram is installed. Open it from your app menu, or run: $HOME/.local/bin/Panoram"

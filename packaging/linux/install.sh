#!/bin/sh
# Installs Panoram for the current user: the program in ~/.local/bin and a menu entry.
set -e
cd "$(dirname "$0")"
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/256x256/apps"
install -m 755 Panoram "$HOME/.local/bin/Panoram"
install -m 644 panoram.png "$HOME/.local/share/icons/hicolor/256x256/apps/panoram.png"
sed "s|^Exec=.*|Exec=$HOME/.local/bin/Panoram|" panoram.desktop > "$HOME/.local/share/applications/panoram.desktop"
echo "Panoram is installed. Open it from your app menu, or run: $HOME/.local/bin/Panoram"

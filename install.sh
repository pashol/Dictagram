#!/bin/sh
# Builds Dictagram and installs it for the current user.
set -eu
cd "$(dirname "$0")"
# a global cargo linker flag such as -fuse-ld=/usr/bin/ld.bfd breaks linking; this build needs none
RUSTFLAGS="" cargo build --release
install -Dm755 target/release/dictagram "$HOME/.local/bin/dictagram"
install -Dm755 target/release/dictagram-cli "$HOME/.local/bin/dictagram-cli"
install -Dm644 assets/Icon/Dictagram-256.png "$HOME/.local/share/icons/hicolor/256x256/apps/dictagram.png"
mkdir -p "$HOME/.local/share/applications"
cat > "$HOME/.local/share/applications/dictagram.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Dictagram
Comment=Offline voice typing
Exec="$HOME/.local/bin/dictagram"
Icon=dictagram
Categories=Utility;AudioVideo;
EOF
echo "Installed. Start it from the menu or with: $HOME/.local/bin/dictagram"

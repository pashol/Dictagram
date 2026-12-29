#!/bin/sh
# Installs Dictagram for the current user: the programs next to this script (release download),
# else built from source.
set -eu
cd "$(dirname "$0")"
if [ -x ./dictagram ]; then
    bin=.
else
    # a global cargo linker flag such as -fuse-ld=/usr/bin/ld.bfd breaks linking; this build needs none
    RUSTFLAGS="" cargo build --release
    bin=target/release
fi
install -Dm755 "$bin/dictagram" "$HOME/.local/bin/dictagram"
install -Dm755 "$bin/dictagram-cli" "$HOME/.local/bin/dictagram-cli"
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

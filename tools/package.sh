#!/bin/sh
# Builds the release archive in dist/. Local paths are kept out of the programs.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="dictagram-$version-linux-x86_64"
RUSTFLAGS="--remap-path-prefix=$PWD=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo --remap-path-prefix=$HOME=~" \
    cargo build --release
out="dist/$name"
rm -rf "$out"
mkdir -p "$out/assets/Icon"
cp target/release/dictagram target/release/dictagram-cli install.sh README.md LICENSE "$out/"
cp assets/Icon/Dictagram-256.png "$out/assets/Icon/"
tar -C dist -czf "dist/$name.tar.gz" "$name"
(cd dist && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "dist/$name.tar.gz"

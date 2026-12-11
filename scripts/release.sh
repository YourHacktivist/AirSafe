#!/usr/bin/env sh
# Builds the Linux packages (deb, rpm, AppImage) or a macOS dmg for the host architecture into ./release.
set -eu
cd "$(dirname "$0")/.."
version=$(node -p "require('./package.json').version")
npm ci
npx tauri build
target=${CARGO_TARGET_DIR:-src-tauri/target}
mkdir -p release
for f in "$target"/release/bundle/deb/*.deb "$target"/release/bundle/rpm/*.rpm \
         "$target"/release/bundle/appimage/*.AppImage "$target"/release/bundle/dmg/*.dmg; do
  [ -f "$f" ] || continue
  case "$f" in
    *.AppImage) cp "$f" "release/AirSafe-$version-Portable-x86_64.AppImage" ;;
    *) cp "$f" release/ ;;
  esac
done
ls -lh release

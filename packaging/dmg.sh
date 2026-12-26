#!/bin/bash
# dmg.sh FOLDER VERSION OUT.dmg: makes cr3pack.app from the programs in FOLDER, and a disk image of it
set -euo pipefail
top=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
c="$work/cr3pack.app/Contents"
mkdir -p "$c/MacOS" "$c/Resources"
cp "$1/cr3pack" "$1/cr3pack-app" "$c/MacOS/"
cp "$top/assets/icon.icns" "$top/LICENSE" "$c/Resources/"
cp -r "$top/licenses" "$c/Resources/"
sed "s/VERSION/$2/g" "$top/assets/Info.plist" > "$c/Info.plist"
codesign --force --sign - "$c/MacOS/cr3pack"
codesign --force --sign - "$work/cr3pack.app"
codesign --verify --deep --strict "$work/cr3pack.app"
ln -s /Applications "$work/Applications"
# hdiutil sometimes finds the disk busy on build machines
for try in 1 2 3 4 5; do
  hdiutil create -volname cr3pack -srcfolder "$work" -ov -format UDZO "$3" && exit 0
  sleep 5
done
exit 1

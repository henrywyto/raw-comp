#!/bin/bash
# Copies the app out of the disk image as a person would, opens it and takes a picture
set -euxo pipefail
at=$(mktemp -d)
hdiutil attach "$1" -nobrowse -mountpoint "$at"
test -L "$at/Applications"
cp -R "$at/cr3pack.app" /Applications/
hdiutil detach "$at"
/Applications/cr3pack.app/Contents/MacOS/cr3pack --help
open /Applications/cr3pack.app
sleep 20
pgrep -x cr3pack-app
screencapture -x screen.png || true
pkill -x cr3pack-app
rm -rf /Applications/cr3pack.app

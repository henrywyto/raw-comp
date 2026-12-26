#!/bin/bash
# Installs the package in a clean Fedora, opens the app on a virtual screen and takes a picture
set -euxo pipefail
docker run --rm -v "$PWD:/w" -w /w fedora:latest bash -euxc '
  cat /etc/fedora-release
  dnf install -y -q "/w/'"$1"'"
  rpm -qi cr3pack
  cr3pack --help
  dnf install -y -q xorg-x11-server-Xvfb ImageMagick mesa-dri-drivers desktop-file-utils procps-ng
  desktop-file-validate /usr/share/applications/cr3pack.desktop
  Xvfb :9 -screen 0 1280x860x24 & sleep 3
  export DISPLAY=:9
  cr3pack-app & sleep 15
  pgrep -x cr3pack-app
  import -window root screen.png
  pkill -x cr3pack-app; sleep 1
  dnf remove -y -q cr3pack
  ! command -v cr3pack-app
'

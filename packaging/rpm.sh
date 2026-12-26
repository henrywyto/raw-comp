#!/bin/bash
# rpm.sh FOLDER VERSION OUT.rpm: wraps the programs in FOLDER
set -euo pipefail
top=$(cd "$(dirname "$0")/.." && pwd)
src=$(cd "$1" && pwd)
work=$(mktemp -d)
rpmbuild -bb --quiet --define "_topdir $work" --define "src $src" --define "top $top" --define "ver $2" "$top/packaging/cr3pack.spec"
cp "$work"/RPMS/*/*.rpm "$3"

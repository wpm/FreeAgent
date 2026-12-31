#!/usr/bin/env bash
# Copies the desktop app's installers to names that stay the same from
# release to release, which the website and the release notes use.
#
#   stable-names.sh <directory> < artifact-paths.json
#
# Reads tauri-action's artifactPaths output, a JSON array of paths, and
# copies each installer into <directory>:
#
#   .dmg          Free-Agent.dmg
#   -setup.exe    Free-Agent-setup.exe
#   .AppImage     Free-Agent-x86_64.AppImage, Free-Agent-aarch64.AppImage
#   .deb          free-agent-amd64.deb, free-agent-arm64.deb
#   .rpm          free-agent-x86_64.rpm, free-agent-aarch64.rpm
#
# A Linux package's architecture comes from the end of its name, and its
# stable name spells it as its format does. Everything else, the .app and
# the signatures among them, is left out. Prints each copy, and fails when
# no path is an installer or an architecture is not one of these.
set -euo pipefail

out=${1:?usage: stable-names.sh <directory> < artifact-paths.json}
mkdir -p "$out"

arch() { # <path> <x86_64 spelling> <aarch64 spelling>
  case ${1%.*} in
    *[_.]amd64 | *[_.]x86_64) echo "$2" ;;
    *[_.]arm64 | *[_.]aarch64) echo "$3" ;;
    *) echo "no stable name for the architecture of $1" >&2; return 1 ;;
  esac
}

copied=0
while IFS= read -r path; do
  # jq on Windows ends its lines with a carriage return.
  path=${path%$'\r'}
  case $path in
    *.dmg) name=Free-Agent.dmg ;;
    *-setup.exe) name=Free-Agent-setup.exe ;;
    *.AppImage) name=Free-Agent-$(arch "$path" x86_64 aarch64).AppImage ;;
    *.deb) name=free-agent-$(arch "$path" amd64 arm64).deb ;;
    *.rpm) name=free-agent-$(arch "$path" x86_64 aarch64).rpm ;;
    *) continue ;;
  esac
  # Windows runners hand over Windows paths, which Git Bash wants as Unix ones.
  if command -v cygpath > /dev/null; then path=$(cygpath -u "$path"); fi
  cp "$path" "$out/$name"
  echo "$path -> $out/$name"
  copied=$((copied + 1))
done < <(jq -r '.[]')

[ "$copied" -gt 0 ] || { echo "no installer among the artifacts" >&2; exit 1; }

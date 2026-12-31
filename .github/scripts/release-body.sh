#!/usr/bin/env bash
# A release's body with how to install the desktop app on top.
#
#   gh release view <tag> --json body --jq .body | release-body.sh <version>
#
# Reads the body the release has, the notes GitHub generated, and prints it
# with the installation table above it, between the markers
# <!-- desktop-app --> and <!-- /desktop-app -->. What is already between
# those markers is replaced, so running the workflow again keeps one copy,
# the latest.
#
# Environment:
#   MACOS_SIGNED      "true" when the macOS build will be signed
#   MACOS_NOTARIZED   "true" when it will be notarized as well
set -euo pipefail

version=${1:?usage: release-body.sh <version>}
start='<!-- desktop-app -->'
end='<!-- /desktop-app -->'

install() {
  cat <<NOTES
## Desktop app

| Platform | Download | Then |
| --- | --- | --- |
| macOS (Apple silicon and Intel) | \`Free-Agent.dmg\` | Open it and drag Free Agent to Applications. |
| Windows (x64) | \`Free-Agent-setup.exe\` | Run it. SmartScreen may warn about a new installer: choose "More info", then "Run anyway". |
| Linux x86_64 | \`free-agent-amd64.deb\`, \`free-agent-x86_64.rpm\` or \`Free-Agent-x86_64.AppImage\` | Install the package, or make the AppImage executable and run it. |
| Linux arm64 | \`free-agent-arm64.deb\`, \`free-agent-aarch64.rpm\` or \`Free-Agent-aarch64.AppImage\` | The same. |

The app looks for updates when it starts, except from a \`.deb\` or \`.rpm\`.
NOTES
  if [ "${MACOS_NOTARIZED:-}" = true ]; then
    :
  elif [ "${MACOS_SIGNED:-}" = true ]; then
    printf '\nThe macOS app is signed but not notarized, so the first time it opens, macOS asks to confirm.\n'
  else
    cat <<'NOTES'

The macOS app is unsigned, so macOS says it is damaged. Clear the quarantine mark once and it opens normally:

```sh
xattr -d com.apple.quarantine "/Applications/Free Agent.app"
```
NOTES
  fi
  cat <<NOTES

## Library

\`\`\`toml
free-agent = "$version"
\`\`\`
NOTES
}

# The body without its marked part and the blank line after it.
rest=$(awk -v start="$start" -v end="$end" '
  { line = $0; sub(/\r$/, "", line) }
  line == start { inside = 1; next }
  inside { if (line == end) { inside = 0; after = 1 } next }
  after && line == "" { after = 0; next }
  { after = 0; print }
')

printf '%s\n%s\n%s\n' "$start" "$(install)" "$end"
[ -z "$rest" ] || printf '\n%s\n' "$rest"

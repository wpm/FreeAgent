#!/usr/bin/env bash
# Tests for the release scripts, run by ci.yml.
set -euo pipefail
cd "$(dirname "$0")"

failures=0
check() { # <description> <condition>...
  local what=$1; shift
  if "$@"; then echo "ok: $what"; else echo "FAIL: $what" >&2; failures=$((failures + 1)); fi
}
fails() { ! "$@" > /dev/null 2>&1; }
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

# release-body.sh
generated=$'## What\'s Changed\n\nThe notes GitHub generated.'
body=$(./release-body.sh 1.2.3 <<< "$generated")
check "the installation table comes first" test "$(head -n 1 <<< "$body")" = '<!-- desktop-app -->'
check "the generated notes come last, after a blank line" test "$(tail -n 4 <<< "$body")" = $'\n'"$generated"
check "a rerun changes nothing" test "$(./release-body.sh 1.2.3 <<< "$body")" = "$body"
signed=$(MACOS_SIGNED=true ./release-body.sh 1.2.3 <<< "$generated")
check "a rerun replaces the old notes" test "$(MACOS_SIGNED=true ./release-body.sh 1.2.3 <<< "$body")" = "$signed"
crlf=$(MACOS_SIGNED=true ./release-body.sh 1.2.3 <<< "${body//$'\n'/$'\r\n'}")
check "markers that end in a carriage return are found" test "$(grep -c '^## Desktop app' <<< "$crlf")" = 1
check "an empty body gets the notes alone" test "$(./release-body.sh 1.2.3 < /dev/null | tail -n 1)" = '<!-- /desktop-app -->'
check "an unsigned build says how to open it" grep -q 'xattr -d com.apple.quarantine' <<< "$body"
check "a signed build says it is not notarized" grep -q 'signed but not notarized' <<< "$signed"
check "a notarized build needs no word" fails grep -q 'macOS app is' \
  <<< "$(MACOS_SIGNED=true MACOS_NOTARIZED=true ./release-body.sh 1.2.3 <<< "$generated")"

# stable-names.sh: each installer the notes name is copied, and nothing
# else is.
built=$scratch/built
mkdir -p "$built/Free Agent.app"
files=("Free Agent_1.2.3_universal.dmg" "Free Agent_1.2.3_x64-setup.exe" "Free Agent.app.tar.gz" \
  "Free Agent_1.2.3_amd64.AppImage" "Free Agent_1.2.3_amd64.deb" "Free Agent-1.2.3-1.x86_64.rpm" \
  "Free Agent_1.2.3_aarch64.AppImage" "Free Agent_1.2.3_arm64.deb" "Free Agent-1.2.3-1.aarch64.rpm")
for file in "${files[@]}"; do echo "$file" > "$built/$file"; done
paths=$(jq -n --arg dir "$built" '[$dir + "/" + $ARGS.positional[]]' --args "Free Agent.app" "${files[@]}")
./stable-names.sh "$scratch/stable" <<< "$paths" > /dev/null
named=$(grep -oE '[A-Za-z0-9_-]+\.(dmg|exe|deb|rpm|AppImage)`' <<< "$body" | tr -d '`' | LC_ALL=C sort)
check "the installers are the ones the notes name" test \
  "$(find "$scratch/stable" -type f -exec basename {} \; | LC_ALL=C sort)" = "$named"
check "an arm64 package is the arm64 build" test "$(cat "$scratch/stable/free-agent-arm64.deb")" = "Free Agent_1.2.3_arm64.deb"
check "an x86_64 AppImage is the amd64 build" test "$(cat "$scratch/stable/Free-Agent-x86_64.AppImage")" = "Free Agent_1.2.3_amd64.AppImage"
check "no installer fails" fails ./stable-names.sh "$scratch/none" <<< "[\"$built/Free Agent.app\"]"
echo riscv > "$built/Free Agent_1.2.3_riscv64.deb"
check "an unknown architecture fails" fails ./stable-names.sh "$scratch/riscv" <<< "[\"$built/Free Agent_1.2.3_riscv64.deb\"]"

# stamp-version.sh, on a copy of the workspace.
git -C ../.. archive HEAD | (mkdir "$scratch/work" && tar x -C "$scratch/work")
stamp=$PWD/stamp-version.sh
versions() { cargo metadata --no-deps --format-version 1 | jq -r '.packages[] | "\(.name) \(.version)"'; }
(
  cd "$scratch/work"
  check "a tag that names no product fails" fails "$stamp" chess-v1.0.0
  check "a tag without a product fails" fails "$stamp" v1.0.0
  check "a model-discovery tag has to match its manifest" fails "$stamp" model-discovery-v99.0.0
  check "a failed stamp changes nothing" grep -q '^version = "0.0.0"' core/Cargo.toml
  GITHUB_OUTPUT=$scratch/output "$stamp" free-agent-v1.2.3-rc.1 2> /dev/null
  check "the version is an output" grep -qx 'version=1.2.3-rc.1' "$scratch/output"
  check "the library has the tag's version" grep -qx 'free-agent 1.2.3-rc.1' <<< "$(versions)"
  check "the app has the tag's version" grep -qx 'free-agent-gui 1.2.3-rc.1' <<< "$(versions)"
  check "model-discovery keeps its own" fails grep -qx 'model-discovery 1.2.3-rc.1' <<< "$(versions)"
  check "the library asks for exactly its types" grep -q 'version = "=1.2.3-rc.1"' core/Cargo.toml
  exit "$failures"
) || failures=$((failures + $?))

# starts.sh
check "an app that ends at once does not start" fails ./starts.sh false

[ "$failures" -eq 0 ] || { echo "$failures failed" >&2; exit 1; }

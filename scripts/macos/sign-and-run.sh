#!/bin/sh
# Cargo's runner on macOS: sign the binary cargo built, then run it.
#
# Every binary is signed with the "Free Agent Dev" certificate under one
# identifier, so the Keychain sees the same app however often it is
# rebuilt, and one "Always Allow" covers the CLIs, the desktop app and the
# model-discovery CLI. Without the certificate (run dev-signing-setup.sh
# once to make it), the binary runs unsigned, as cargo left it.
set -eu

identity="Free Agent Dev"
identifier="io.github.wpm.free-agent"

if security find-identity -v -p codesigning 2>/dev/null | grep -q "\"$identity\""; then
    codesign --force --sign "$identity" --identifier "$identifier" "$1" 2>/dev/null ||
        echo "sign-and-run: could not sign $1; running it unsigned" >&2
fi
exec "$@"

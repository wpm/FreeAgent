#!/usr/bin/env bash
# Whether the desktop app starts, and is still up a few seconds later.
#
#   starts.sh <command>...
set -euo pipefail

"$@" &
app=$!
sleep 10
if ! kill -0 "$app" 2> /dev/null; then
  status=0; wait "$app" || status=$?
  echo "$1 ended with status $status" >&2
  exit 1
fi
kill "$app"
echo "$1 starts"

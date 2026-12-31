#!/usr/bin/env bash
# Checks a release's tag and makes the workspace's versions agree with it.
#
#   stamp-version.sh <product>-v<version>
#
#   stamp-version.sh free-agent-v0.3.0
#   stamp-version.sh model-discovery-v0.1.0
#
# <version> is semver, prereleases included.
#
# free-agent is the library, its types, the desktop app and the apps in it.
# On main they are all at 0.0.0, so no version is ever committed. This sets
# them to <version>, along with what they ask of one another, and brings
# Cargo.lock along.
#
# model-discovery's version is the one in its manifest, which has to be
# <version>. Nothing is changed.
#
# Fails, changing nothing, when the tag doesn't parse or names no product.
#
# Environment:
#   GITHUB_OUTPUT   where the product and version outputs go (stdout without it)
set -euo pipefail

tag=${1-}
semver='(0|[1-9][0-9]*)[.](0|[1-9][0-9]*)[.](0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?'
if ! [[ $tag =~ ^([a-z0-9][a-z0-9-]*)-v($semver)$ ]]; then
  echo "the tag '$tag' is not <product>-v<version>, with a semver version" >&2
  exit 1
fi
product=${BASH_REMATCH[1]}
version=${BASH_REMATCH[2]}

# "<name> <version> <manifest>" for each crate. jq on Windows ends its
# lines with a carriage return.
crates() {
  cargo metadata --no-deps --format-version 1 \
    | jq -r '.packages[] | "\(.name) \(.version) \(.manifest_path)"' | tr -d '\r'
}
version_of() { crates | awk -v name="$1" '$1 == name { print $2 }'; }

case $product in
  free-agent)
    while read -r _ found manifest; do
      [ "$found" = 0.0.0 ] || continue
      VERSION=$version perl -pi -e \
        's/^version = "0\.0\.0"/version = "$ENV{VERSION}"/; s/version = "=0\.0\.0"/version = "=$ENV{VERSION}"/' \
        "$manifest"
    done < <(crates)
    cargo update --workspace --quiet
    ;;
  model-discovery) ;;
  *) echo "the tag '$tag' names no product: $product" >&2; exit 1 ;;
esac

found=$(version_of "$product")
if [ "$found" != "$version" ]; then
  echo "$product is at $found, not $version" >&2
  exit 1
fi
if [ "$product" = free-agent ] && crates | grep ' 0\.0\.0 ' >&2; then
  echo "these crates were not stamped" >&2
  exit 1
fi

echo "$product: $version" >&2
printf 'product=%s\nversion=%s\n' "$product" "$version" >> "${GITHUB_OUTPUT:-/dev/stdout}"

#!/bin/sh
# After sendoff succeeds, use the release host's gh access to the Scoop bucket.
set -eu
if [ "$#" -ne 1 ] || ! printf '%s' "$1" | tr '\n' _ | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$'; then
    echo "usage: packaging/scoop.sh vX.Y.Z" >&2
    exit 2
fi
version=${1#v}
base=https://github.com/sunfmin/hoist/releases/download/$1
zip=hoist-$version-windows-x86_64.zip
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl -fsSL -o "$work/hoist.json" "$base/hoist.json"
curl -fsSL -o "$work/$zip" "$base/$zip"
hash=$(shasum -a 256 "$work/$zip" | cut -d' ' -f1)
jq -e --arg version "$version" --arg url "$base/$zip" --arg hash "$hash" '
    .version == $version and .bin == "hoist.exe" and
    .architecture["64bit"] == {url: $url, hash: $hash}
' "$work/hoist.json" >/dev/null || {
    echo "scoop: hoist.json does not match the published $zip" >&2
    exit 1
}

path=repos/sunfmin/scoop-bucket/contents/bucket/hoist.json
current=$(gh api "$path")
sha=$(printf '%s' "$current" | jq -er .sha)
[ "$sha" != "$(git hash-object "$work/hoist.json")" ] || exit 0
printf '%s' "$current" | jq -e --arg version "$version" '
    def parts: split(".") | map(tonumber);
    (.content | gsub("\n"; "") | @base64d | fromjson | .version | parts) < ($version | parts)
' >/dev/null || {
    echo "scoop: refusing to replace an equal or newer version" >&2
    exit 1
}
gh api "$path" --method PUT --silent -f sha="$sha" -f message="hoist $version" \
    -f content="$(base64 <"$work/hoist.json" | tr -d '\n')"

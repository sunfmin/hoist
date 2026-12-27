#!/bin/sh
# sendoff calls this through release.sh after verifying and installing Hoist.
set -eu
if [ "$#" -ne 1 ] || ! printf '%s' "$1" | tr '\n' _ | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$'; then
    echo "usage: packaging/release.sh scoop vX.Y.Z" >&2
    exit 2
fi
version=${1#v}
zip=hoist-$version-windows-x86_64.zip
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
gh release download "$1" -R sunfmin/hoist -D "$work" -p hoist.json -p "$zip" -p SHA256SUMS
for asset in hoist.json "$zip"; do
    sum=$(cd "$work" && shasum -a 256 "$asset")
    grep -Fxq "$sum" "$work/SHA256SUMS" || {
        echo "scoop: $asset does not match SHA256SUMS for $1" >&2
        exit 1
    }
done

path=repos/sunfmin/scoop-bucket/contents/bucket/hoist.json
current=$(gh api "$path" --jq '[.sha, (.content | @base64d | fromjson | .version)] | join(" ")')
sha=${current% *}
old=${current#* }
[ "$sha" != "$(git hash-object "$work/hoist.json")" ] || exit 0
if [ "$(printf '%s\n' "$old" "$version" | sort -V | head -1)" = "$version" ]; then
    echo "scoop: refusing to replace an equal or newer version" >&2
    exit 1
fi
gh api "$path" --method PUT --silent -f sha="$sha" -f message="hoist $version" \
    -f content="$(base64 <"$work/hoist.json" | tr -d '\n')"

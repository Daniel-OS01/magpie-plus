#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

fail() {
  printf '%s\n' "$*" >&2
  exit 1
}

[[ $# == 4 ]] || fail 'usage: publish-windows-draft.sh <artifact-dir> <version> <build-sha> <tag>'
assets=$1 version=$2 build_sha=$3 tag=$4
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]] ||
  fail 'invalid build version'
[[ "$build_sha" =~ ^[0-9a-f]{40}$ && "$tag" == "v$version" ]] ||
  fail 'invalid build SHA or tag'

setup="magpie-plus_${version}_x64-setup.exe"
zip="magpie-plus_${version}_x64-portable.zip"
manifest=SHA256SUMS.txt
shopt -s dotglob nullglob
entries=("$assets"/*)
[[ ${#entries[@]} == 3 ]] || fail 'expected exactly three assets'
for name in "$setup" "$zip" "$manifest"; do
  [[ -f "$assets/$name" && ! -L "$assets/$name" ]] || fail "invalid asset: $name"
done

# Validate the complete manifest before allowing sha256sum to open any named file.
declare -A seen=()
while IFS= read -r line || [[ -n "$line" ]]; do
  [[ "$line" =~ ^[0-9a-fA-F]{64}\ \ (.+)$ ]] || fail 'invalid manifest entry'
  name=${BASH_REMATCH[1]}
  [[ "$name" == "$setup" || "$name" == "$zip" ]] || fail 'unexpected manifest path'
  [[ ! ${seen[$name]+present} ]] || fail 'duplicate manifest entry'
  seen[$name]=1
done < "$assets/$manifest"
[[ ${#seen[@]} == 2 ]] || fail 'expected two manifest entries'
(cd -- "$assets" && sha256sum --check --strict -- "$manifest") ||
  fail 'checksum verification failed'

repo=${GITHUB_REPOSITORY:?}
releases=$(gh api --paginate "repos/$repo/releases?per_page=100" --jq '.[].tag_name') ||
  fail 'could not list releases'
if grep -Fxq -- "$tag" <<< "$releases"; then
  fail 'release already exists for tag'
fi

# Peel annotated tags via the authenticated API, just before creating the draft.
object=$(gh api "repos/$repo/git/ref/tags/$tag" --jq '.object | "\(.type) \(.sha)"') ||
  fail 'could not resolve tag'
for ((depth=0; depth<16; depth++)); do
  [[ "$object" =~ ^(tag|commit)\ ([0-9a-f]{40})$ ]] || fail 'invalid tag target'
  kind=${BASH_REMATCH[1]} sha=${BASH_REMATCH[2]}
  if [[ "$kind" == commit ]]; then
    break
  fi
  object=$(gh api "repos/$repo/git/tags/$sha" --jq '.object | "\(.type) \(.sha)"') ||
    fail 'could not resolve annotated tag'
done
[[ "$kind" == commit && "$sha" == "$build_sha" ]] || fail 'tag does not point to build'

run_url="${GITHUB_SERVER_URL:?}/$repo/actions/runs/${GITHUB_RUN_ID:?}"
gh release create "$tag" --repo "$repo" --draft --verify-tag \
  --title "Magpie Plus $tag" \
  --notes "Windows x64 build of $tag at $build_sha. Build: $run_url. Verify downloads against SHA256SUMS.txt. The application is unsigned and Windows SmartScreen may warn." \
  "$assets/$setup" "$assets/$zip" "$assets/$manifest"

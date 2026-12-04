# Shared setup for tagged CLI and server releases.
set -euo pipefail
cd "${REACTORCIDE_CODE_DIR:-/job/src}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export PATH="$work:$PATH"
export GH_REPO=catalystcommunity/vcsstar
# VcsStar holds the true refs. GitHub is a mirror and can be minutes behind.
native_url="https://vcsstar.catalystsquad.com/$GH_REPO.git"

release_version() {
    local tag=$1
    if [[ $tag =~ ^vcsstar/v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
        echo "${tag#vcsstar/v}"
    else
        echo "Invalid release tag: $tag" >&2
        return 1
    fi
}

install_gh() {
    if ! command -v gh >/dev/null; then
        local archive=gh_2.63.2_linux_amd64
        curl -fsSL --retry 3 "https://github.com/cli/cli/releases/download/v2.63.2/$archive.tar.gz" |
            tar -xz -C "$work" --strip-components=2 "$archive/bin/gh"
    fi
}

release_is_draft() {
    gh release view "$tag" --json isDraft --jq .isDraft
}

# Wait until the GitHub mirror has the tag at the same commit as VcsStar.
wait_for_github_tag() {
    local ref=refs/tags/$1 native github deadline=$((SECONDS + 1800))
    native=$(git ls-remote --refs "$native_url" "$ref")
    if [[ -z $native ]]; then echo "VcsStar has no $ref" >&2; return 1; fi
    while :; do
        github=$(git ls-remote --refs "https://github.com/$GH_REPO.git" "$ref")
        if [[ $github == "$native" ]]; then return 0; fi
        if [[ -n $github ]]; then echo "GitHub has $ref at another commit" >&2; return 1; fi
        if ((SECONDS >= deadline)); then echo "GitHub did not get $ref in 30 minutes" >&2; return 1; fi
        sleep 20
    done
}

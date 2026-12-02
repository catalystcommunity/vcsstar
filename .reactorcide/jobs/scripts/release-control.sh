#!/usr/bin/env bash
. "$(dirname "$0")/release-common.sh"
native="https://vcsstar.catalystsquad.com/$GH_REPO.git"
[[ $(git remote get-url --all origin) == "$native" ]]
[[ $(git remote get-url --push --all origin) == "$native" ]]
[[ ${REACTORCIDE_CI_SOURCE_URL:?} == "$native" ]]

if [[ $RELEASE_STEP == tag ]]; then
    # Calculate the version from the complete history of the tested commit.
    fetch=(--tags)
    if [[ $(git rev-parse --is-shallow-repository) == true ]]; then fetch+=(--unshallow); fi
    git fetch "${fetch[@]}" origin refs/heads/main
    [[ $(git rev-parse HEAD) == "$REACTORCIDE_SHA" ]]
    if [[ $(git rev-parse FETCH_HEAD) != "$REACTORCIDE_SHA" ]]; then
        echo "A newer main commit has its own release check."
        exit 0
    fi
    curl -fsSL --retry 3 https://github.com/catalystcommunity/semver-tags/releases/download/v0.6.0/semver-tags.tar.gz |
        tar -xz -C "$work" semver-tags
    semver-tags run --dry_run --branch "" --output_json > "$work/plan"
    tag=$(python3 - "$work/plan" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    plan = json.load(f)
if plan["New_release_published"] == "true":
    print(plan["New_release_git_tag"])
PY
)
    if [[ -z $tag ]]; then echo "No release due."; exit 0; fi
    version=$(release_version "$tag")
    # A Git tag push sends the webhook that starts the release workflow.
    : "${VCSSTAR_GIT_TOKEN:?Missing the repository writer}"
    helper='!f() { if test "$1" = get; then printf "username=git\npassword=%s\n" "$VCSSTAR_GIT_TOKEN"; fi; }; f'
    git -c credential.helper= -c credential.useHttpPath=true -c http.followRedirects=false \
        -c "credential.$native.helper=$helper" push --atomic origin "$REACTORCIDE_SHA:refs/tags/$tag" \
            "$REACTORCIDE_SHA:refs/tags/clients/go/v$version"
    exit 0
fi

install_gh
tag=${REACTORCIDE_BRANCH:?}
version=$(release_version "$tag")
case "$RELEASE_STEP" in
    prepare)
        fetch=()
        if [[ $(git rev-parse --is-shallow-repository) == true ]]; then fetch+=(--unshallow); fi
        git fetch "${fetch[@]}" origin \
            "refs/heads/main:refs/remotes/origin/main" "refs/tags/$tag:refs/tags/$tag"
        [[ $(git rev-parse "refs/tags/$tag^{commit}") == "$REACTORCIDE_SHA" ]]
        [[ $(git rev-parse HEAD) == "$REACTORCIDE_SHA" ]]
        git merge-base --is-ancestor HEAD refs/remotes/origin/main
        ref="refs/tags/$tag"
        deadline=$((SECONDS + 45 * 60))
        while true; do
            readback=$(git ls-remote --refs "https://github.com/$GH_REPO.git" "$ref")
            if [[ $readback == "$REACTORCIDE_SHA"$'\t'"$ref" ]]; then break; fi
            if [[ -n $readback || $SECONDS -ge $deadline ]]; then
                echo "GitHub does not have the tested tag." >&2
                exit 1
            fi
            sleep 10
        done
        if ! gh release view "$tag" >/dev/null 2>&1; then
            gh release create "$tag" --verify-tag --draft --target "$REACTORCIDE_SHA" \
                --generate-notes --title "vcsstar $version"
        fi
        ;;
    publish)
        draft=$(release_is_draft)
        if [[ $draft == false ]]; then exit 0; fi
        gh release view "$tag" --json assets --jq '.assets[] | select(.state == "uploaded" and .size > 0) | .name' > "$work/assets"
        python3 - "$version" "$work/assets" <<'PY'
import sys, yaml
with open(".reactorcide/workflows/release.yaml") as f:
    targets = yaml.safe_load(f)["jobs"]["vcsstar-release-cli"]["for_each"]
with open(sys.argv[2]) as f:
    assets = set(f.read().splitlines())
missing = {f"vcsstar-{sys.argv[1]}-{target}.tar.gz" for target in targets} - assets
if missing:
    sys.exit(f"Missing release archives: {', '.join(sorted(missing))}")
PY
        # Pin the downloadable Compose file to the same image as the release.
        sed "s/VCSSTAR_TAG:-stable/VCSSTAR_TAG:-$version/" compose.yaml > "$work/compose.yaml"
        gh release upload "$tag" "$work/compose.yaml" --clobber
        gh release edit "$tag" --draft=false
        ;;
    *) echo "Unknown release step: $RELEASE_STEP" >&2; exit 1 ;;
esac

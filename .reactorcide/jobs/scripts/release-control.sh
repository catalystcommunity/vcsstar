#!/usr/bin/env bash
. "$(dirname "$0")/release-common.sh"

if [[ $RELEASE_STEP == tag ]]; then
    # The main workflow runs for a VcsStar push. Compare and tag on VcsStar, not
    # on the GitHub mirror: the mirror can be behind the tested commit.
    [[ ${REACTORCIDE_CI_SOURCE_URL:-} == "$native_url" ]]
    [[ $(git rev-parse HEAD) == "$REACTORCIDE_SHA" ]]
    : "${VCSSTAR_GIT_TOKEN:?The release writer token is missing}"
    git config --local credential.useHttpPath true
    git config --local http.followRedirects false
    git config --local --replace-all "credential.$native_url.helper" ''
    git config --local --add "credential.$native_url.helper" \
        '!f() { if test "$1" = get; then printf "username=git\npassword=%s\n" "$VCSSTAR_GIT_TOKEN"; fi; }; f'
    # Calculate the version from the complete history of the tested commit.
    fetch=(--tags)
    if [[ $(git rev-parse --is-shallow-repository) == true ]]; then fetch+=(--unshallow); fi
    git fetch "${fetch[@]}" "$native_url" refs/heads/main
    main=$(git rev-parse FETCH_HEAD)
    if [[ $main != "$REACTORCIDE_SHA" ]]; then
        if git merge-base --is-ancestor "$REACTORCIDE_SHA" "$main"; then
            echo "VcsStar main moved to $main. That commit has its own release check."
            exit 0
        fi
        echo "The tested commit $REACTORCIDE_SHA is not on VcsStar main ($main)." >&2
        exit 1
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
    # VcsStar sends the tag event that starts the release workflow. Its mirror
    # exports both tags to GitHub.
    git push --atomic "$native_url" "$REACTORCIDE_SHA:refs/tags/$tag" \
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
        git fetch "${fetch[@]}" "$native_url" \
            "refs/heads/main:refs/remotes/native/main" "refs/tags/$tag:refs/tags/$tag"
        [[ $(git rev-parse "refs/tags/$tag^{commit}") == "$REACTORCIDE_SHA" ]]
        [[ $(git rev-parse HEAD) == "$REACTORCIDE_SHA" ]]
        git merge-base --is-ancestor HEAD refs/remotes/native/main
        # The GitHub release needs the tag and its commit on GitHub.
        wait_for_github_tag "$tag"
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

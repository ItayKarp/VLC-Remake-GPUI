#!/usr/bin/env bash
# Adds the packages in dist/ to a GitHub release that release-please made (AGENTS.md).
#
# Usage: ci/release.sh pending <tag>   succeeds if the release is there and has no packages yet
#        ci/release.sh publish <tag>   uploads dist/* to it
# Needs GITHUB_REPO ("owner/name") and, to publish, GH_TOKEN (allowed to write the repository's
# contents). With RVLC_UPDATE_SIGNING_KEY (or RVLC_UPDATE_SIGNING_KEY_FILE) set, it also writes
# and signs the update manifest the app checks (S9.5, docs/adr/0005-updates.md); without it the
# release has none, and installed apps find no update in it.
set -euo pipefail

command="${1:-}"
tag="${2:?Usage: ci/release.sh pending|publish <tag>}"
repo="${GITHUB_REPO:?GITHUB_REPO is not set}"

# The .deb is uploaded last, so a release that has it has everything.
pending() {
    local release
    # Without a token, so that only publishing needs one: the repository is public.
    if ! release="$(curl -fsSL "https://api.github.com/repos/$repo/releases/tags/$tag")"; then
        echo "No release $tag to add packages to"
        return 1
    fi
    if grep -qE '"name": *"[^"]*\.deb"' <<< "$release"; then
        echo "Release $tag already has its packages"
        return 1
    fi
    echo "Release $tag has no packages yet"
}

publish() {
    if [[ -n "${RVLC_UPDATE_SIGNING_KEY:-}${RVLC_UPDATE_SIGNING_KEY_FILE:-}" ]]; then
        cargo run --quiet --example update_manifest -- sign dist
    else
        echo "No update signing key: the release has no update manifest" >&2
    fi

    local file others=()
    for file in dist/*; do
        [[ "$file" == *.deb ]] || others+=("$file")
    done
    # --clobber: an upload cut short is done again.
    gh release upload "$tag" "${others[@]}" --repo "$repo" --clobber
    gh release upload "$tag" dist/*.deb --repo "$repo" --clobber
    echo "Added the packages to https://github.com/$repo/releases/tag/$tag"
}

case "$command" in
    pending | publish) "$command" ;;
    *)
        echo "Usage: ci/release.sh pending|publish <tag>" >&2
        exit 2
        ;;
esac

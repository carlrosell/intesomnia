#!/usr/bin/env bash
# Publish a release on GitHub, which every installed Mac app then offers as an
# in-app update.
#
#   ./release.sh notes.md
#
# Run it on an Apple Silicon Mac, from a clean main that matches origin/main,
# after the version in Cargo.toml was bumped (commit "chore: release X.Y.Z").
# It builds the Mac app, signs it with your Developer ID, notarizes and staples
# it, tags vX.Y.Z and creates the release with the Mac zip and the notes.
# Publishing the release starts CI, which attaches the Linux packages.
#
# Needs a notarytool keychain profile, created once with:
#   xcrun notarytool store-credentials intesomnia --apple-id <email> --team-id 8JSX675783
# SIGN_IDENTITY and NOTARY_PROFILE override the certificate and profile.
set -euo pipefail
cd "$(dirname "$0")"

die() { echo "$*" >&2; exit 1; }

notes=${1:-}
[[ -n "$notes" && -s "$notes" ]] || die "Usage: ./release.sh <release-notes.md>"
[[ $(uname -s) == Darwin && $(uname -m) == arm64 ]] ||
    die "Run this on an Apple Silicon Mac: in-app updates look for the macos-arm64 zip."
command -v gh >/dev/null || die "Install the GitHub CLI (brew install gh)."

[[ $(git branch --show-current) == main ]] || die "Switch to main first."
git diff --quiet && git diff --cached --quiet || die "Commit or stash your changes first."
git fetch -q origin main --tags
[[ $(git rev-parse HEAD) == $(git rev-parse origin/main) ]] ||
    die "main is not the same as origin/main. Push or pull first."

version=$(cargo metadata --locked --format-version 1 --no-deps |
    jq -er '.packages[] | select(.name == "intesomnia") | .version')
tag="v$version"
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null || gh release view "$tag" >/dev/null 2>&1; then
    die "$tag already exists. Bump the version in Cargo.toml first."
fi

identity=${SIGN_IDENTITY:-$(security find-identity -v -p codesigning |
    sed -n 's/.*"\(Developer ID Application: .*\)"/\1/p' | head -n 1)}
[[ -n "$identity" ]] || die "No Developer ID Application certificate in your keychain."
profile=${NOTARY_PROFILE:-intesomnia}
xcrun notarytool history --keychain-profile "$profile" >/dev/null 2>&1 ||
    die "No notarytool profile '$profile'. Create it with:
  xcrun notarytool store-credentials $profile --apple-id <email> --team-id 8JSX675783"

echo "Releasing Intesomnia $version, signed by $identity"
SIGN_IDENTITY="$identity" NOTARIZE=1 NOTARY_PROFILE="$profile" ./package-macos.sh
zip="dist/Intesomnia-$version-macos-arm64.zip"
[[ -s "$zip" && -s "$zip.sha256" ]] || die "Missing $zip"

git tag -a "$tag" -m "Intesomnia $version"
git push -q origin "$tag"
gh release create "$tag" --verify-tag --title "Intesomnia $version" --notes-file "$notes" \
    "$zip" "$zip.sha256"
echo "Published $tag. CI attaches the Linux packages in a few minutes (gh run watch)."

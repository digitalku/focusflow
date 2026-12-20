#!/bin/sh
# Builds the Flatpak of a release into scratch/flatpak/repo, for publishing on
# the Digitalku remote (flatpak.digitalku.com). It installs nothing, and it
# refuses to build anything but a tagged release: a clean working tree whose
# HEAD is the tag v<version>, where <version> is Cargo.toml's.
#
# Publishing is the next step, from the digitalku-flatpak repository; its
# RELEASING.md has the whole sequence.
set -eu

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
out="$root/scratch/flatpak"
cd "$root"

die() { printf 'build-release.sh: %s\n' "$*" >&2; exit 1; }

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
tag="v$version"

[ -z "$(git status --porcelain)" ] ||
  die "the working tree has changes; a release is built from a commit"
git rev-parse -q --verify "refs/tags/$tag" >/dev/null ||
  die "there is no tag $tag for the version in Cargo.toml"
[ "$(git rev-parse HEAD)" = "$(git rev-parse "$tag^{commit}")" ] ||
  die "HEAD is not $tag; check the tag out, or tag this commit"
grep -q "<release version=\"$version\"" packaging/flatpak/com.digitalku.focusflow.metainfo.xml ||
  die "the metainfo has no <release version=\"$version\">"

packaging/flatpak/source.sh commit

flatpak run --no-documents-portal org.flatpak.Builder --user --force-clean --disable-rofiles-fuse \
  --state-dir="$out/state" --repo="$out/repo" \
  --subject="FocusFlow $version ($tag)" \
  "$out/build" "$root/packaging/flatpak/com.digitalku.focusflow.yml"

commit=$(flatpak run --no-documents-portal --command=ostree org.flatpak.Builder rev-parse \
  --repo="$out/repo" "app/com.digitalku.focusflow/$(flatpak --default-arch)/master")
printf '\nBuilt FocusFlow %s as %s in %s\n' "$version" "$commit" "$out/repo"
printf 'Next, in digitalku-flatpak:\n  scripts/publish.sh --subject "FocusFlow %s" com.digitalku.focusflow %s\n' \
  "$version" "$out/repo"

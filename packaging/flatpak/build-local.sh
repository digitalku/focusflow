#!/bin/sh
# Builds the Flatpak from this checkout's working tree, uncommitted edits
# included, and installs it for the user from the remote `focusflow-local`.
# A release is built by build-release.sh instead.
set -eu

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
out="$root/scratch/flatpak"

"$root/packaging/flatpak/source.sh" worktree

flatpak run --no-documents-portal org.flatpak.Builder --user --force-clean --disable-rofiles-fuse \
  --state-dir="$out/state" --repo="$out/repo" \
  "$out/build" "$root/packaging/flatpak/com.digitalku.focusflow.yml"

flatpak --user remote-add --if-not-exists --no-gpg-verify focusflow-local "$out/repo"
flatpak --user install -y --noninteractive --reinstall focusflow-local com.digitalku.focusflow

#!/bin/sh
# Copies the tree the Flatpak builds from to scratch/flatpak/src, with every
# crate vendored into it so the build needs no network.
#   source.sh commit     what HEAD holds (build-release.sh)
#   source.sh worktree   the working tree, uncommitted edits included
#                        (build-local.sh)
# No target/ and no scratch/ reach the build either way.
set -eu

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
src="$root/scratch/flatpak/src"
cd "$root"

rm -rf "$src"
mkdir -p "$src"
case "${1:-}" in
  commit) git archive --format=tar HEAD | tar -xf - -C "$src" ;;
  worktree)
    git ls-files -z --cached --others --exclude-standard |
      tar --null --files-from=- --ignore-failed-read -cf - | tar -xf - -C "$src" ;;
  *) echo "usage: source.sh commit|worktree" >&2; exit 2 ;;
esac


# Run from inside the copy, so the config names the vendor folder relatively
# and still holds inside the build sandbox.
mkdir -p "$src/.cargo"
(cd "$src" && cargo vendor --locked vendor 2>/dev/null > .cargo/config.toml)
grep -q 'directory = "vendor"' "$src/.cargo/config.toml" ||
  { echo "source.sh: cargo vendor wrote no source replacement" >&2; exit 1; }
echo "source.sh: $(ls "$src/vendor" | wc -l) crates vendored into $src"

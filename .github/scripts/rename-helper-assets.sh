#!/usr/bin/env bash
# Renames the merge-ast helper's release archives so their names carry no
# target triple (see src/core/release_assets.rs for why). Keep the platform
# names in sync with `helper_platform` there.
#
# Usage: rename-helper-assets.sh <artifacts-dir>
set -euo pipefail
cd "$1"

declare -A PLATFORM=(
  [x86_64-pc-windows-msvc]=windows-x64
  [x86_64-unknown-linux-gnu]=linux-x64
  [aarch64-apple-darwin]=macos-arm64
)

shopt -s nullglob
found=0
for f in gik-merge-ast-*; do
  new=""
  for target in "${!PLATFORM[@]}"; do
    if [[ "$f" == *"$target"* ]]; then
      new="${f/$target/${PLATFORM[$target]}}"
    fi
  done
  if [[ -z "$new" ]]; then
    case "$f" in
      gik-merge-ast-windows-x64*|gik-merge-ast-linux-x64*|gik-merge-ast-macos-arm64*) continue ;;
      *) echo "unknown helper artifact: $f" >&2; exit 1 ;;
    esac
  fi
  mv "$f" "$new"
  found=$((found + 1))
  echo "renamed $f -> $new"
done

# Checksum files name the archive they cover; point them at the new names.
for sum in gik-merge-ast-*.sha256; do
  archive="${sum%.sha256}"
  sed -i -E "s#( \*?)gik-merge-ast-[^ ]+\$#\1${archive}#" "$sum"
done

# Every helper archive must now be target-triple free.
for f in gik-merge-ast-*; do
  for target in "${!PLATFORM[@]}"; do
    if [[ "$f" == *"$target"* ]]; then
      echo "still contains a target triple: $f" >&2
      exit 1
    fi
  done
done
echo "renamed $found helper artifacts"

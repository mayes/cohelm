#!/usr/bin/env bash
# Builds Cohelm's browser for macOS on a build machine: checks out the pinned
# ungoogled-chromium-macos release, adds Cohelm's layer, and runs that repo's
# own build. Prints the path of the built Chromium.app on its last line.
#
#   build-macos.sh <new-work-dir> [arm64|x86_64]
#
# Takes hours and about 100 GB of disk. The machine needs what the
# ungoogled-chromium-macos README lists (Xcode, and Homebrew's coreutils,
# ninja, node, esbuild and python3). The architecture defaults to this Mac's.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
work="${1:?new work folder}"
arch="${2:-$(uname -m)}"
case "$arch" in
  arm64|x86_64) ;;
  *) echo "architecture must be arm64 or x86_64" >&2; exit 1 ;;
esac
test ! -e "$work" || { echo "$work already exists; give a new folder" >&2; exit 1; }

"$here/checkout-platform.sh" macos "$work" >&2
"$here/apply-cohelm.sh" "$work" flags.macos.gn >&2

# The platform repo signs ad hoc and skips Apple's notarization, as 0.1 is
# unsigned (ADR 0003). Cohelm's packaging signs the whole app again.
(cd "$work" && MACOS_AD_HOC_SIGNING=1 ./build.sh "$arch") >&2

app="$work/build/src/out/Default/Chromium.app"
test -d "$app/Contents/MacOS" || { echo "the build made no $app" >&2; exit 1; }
echo "$app"

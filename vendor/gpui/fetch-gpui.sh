#!/usr/bin/env bash
# Downloads the exact GPUI source Navia pins into vendor/gpui/zed and vendor/gpui/wgpu, without
# cloning Zed's full history (a `git` dependency needs a multi-gigabyte clone; tarballs of one
# revision are enough to build and pin), then applies Navia's patches. Re-run after changing a revision.
set -euo pipefail
cd "$(dirname "$0")"

ZED_REV=d2a4fb6ded7c470be25d1541281da3882495b65b
WGPU_REV=cddb2f5d80dc0009b2ef6767635140cacf90a007

fetch() { # owner/repo rev dest
    if [ ! -d "$3" ]; then
        mkdir -p "$3.part"
        curl -fsSL "https://codeload.github.com/$1/tar.gz/$2" | tar -xz --strip-components=1 -C "$3.part"
        mv "$3.part" "$3"
    fi
}

fresh=
[ -d zed ] || fresh=1
fetch zed-industries/zed "$ZED_REV" zed
fetch gfx-rs/wgpu "$WGPU_REV" wgpu

# Point Zed's git dependencies on wgpu at the vendored tree, so Cargo never clones it.
sed -i -E "s#wgpu = \{ git = \"https://github.com/gfx-rs/wgpu\", rev = \"$WGPU_REV\"#wgpu = { path = \"../wgpu/wgpu\"#" zed/Cargo.toml
sed -i -E "s#naga = \{ git = \"https://github.com/gfx-rs/wgpu\", rev = \"$WGPU_REV\"#naga = { path = \"../../../wgpu/naga\"#" zed/crates/gpui_wgpu/Cargo.toml
# local fixes to the vendored GPUI that can't be expressed in app code. safe to re-run: a patch that's already applied
# is skipped. on a fresh copy every one has to apply.
for p in patches/*.patch; do
    patch -d zed -p1 -N --forward --silent -r - < "$p" && continue
    [ -z "$fresh" ] || { rm -rf zed; echo "fetch-gpui: $p doesn't apply to zed" >&2; exit 1; }
done
# wgpu's patches don't stack, so one already applied reverses cleanly and any other failure stops the build.
for p in patches/wgpu/*.patch; do
    if patch -d wgpu -p1 -R --dry-run --silent -f < "$p" > /dev/null 2>&1; then
        continue
    fi
    patch -d wgpu -p1 -N --forward --silent -r - < "$p" || { echo "fetch-gpui: $p doesn't apply to wgpu" >&2; exit 1; }
done
echo "vendored zed $ZED_REV and wgpu $WGPU_REV"

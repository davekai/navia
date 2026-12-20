#!/usr/bin/env bash
# builds the Linux release packages in containers: .deb and .rpm through nFPM, an Arch package and
# an AppImage that updates itself through Velopack. output goes to packaging/dist/<arch>/. needs
# Docker, rsync and curl on the host, and the .NET SDK and vpk that packaging/windows/build-installer.sh
# uses, under $NAVIA_WINTC.
#
#   packaging/build-release.sh              build the binary, then package it
#   packaging/build-release.sh --binary     only build the binary
#   packaging/build-release.sh --package    only package the binary already built
#   --arch aarch64                          build for 64-bit ARM instead, cross-compiled
#
# Every container and image here is named navia-pkg-*, and packaging/clean.sh removes them.
set -euo pipefail

BASE_IMAGE=ubuntu:22.04@sha256:076e7bf82319619f28dd0aa9c02ab34b055ad37100395b4f49a2ffba04fb5e11
APT_SNAPSHOT=20261101T000000Z
RUST_VERSION=1.99.1
NFPM_IMAGE=goreleaser/nfpm:v2.48.0@sha256:d57a1452e7a019896b355f7b1ec67262278f6c503631f652d4fce7aef9ac8df7
ARCH_IMAGE=archlinux:base-devel
BUILDER=navia-pkg-builder:local
BUILDER_AARCH64=navia-pkg-builder-aarch64:local
APPIMAGETOOL_URL=https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
APPIMAGETOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
RUNTIME_URL=https://github.com/AppImage/type2-runtime/releases/download/20251108
RUNTIME_X86_64_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
RUNTIME_AARCH64_SHA256=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
PATCHELF_URL=https://github.com/NixOS/patchelf/releases/download/0.19.3/patchelf-0.19.3-x86_64.tar.gz
PATCHELF_SHA256=38861b171079e440b25ac86483284f690d0ee7921dba98b0c8fe04a9b0a11667
RELEASES_OWNER=davekai
RELEASES_REPO=navia
UPDATE_FEED="${NAVIA_UPDATE_FEED-https://github.com/$RELEASES_OWNER/$RELEASES_REPO/releases/latest/download}"
WINTC="${NAVIA_WINTC:-$HOME/.local/share/navia-wintc}"
VPK_VERSION=1.2.161

ARCH=x86_64
STEP=all
while [ $# -gt 0 ]; do
    case "$1" in
        --binary|--package) STEP="$1" ;;
        --arch) ARCH="${2:-}"; shift ;;
        *) echo "usage: $0 [--arch x86_64|aarch64] [--binary|--package]" >&2; exit 2 ;;
    esac
    shift
done
# nFPM takes Go's architecture names.
case "$ARCH" in
    x86_64) NFPM_ARCH=amd64 ;;
    aarch64) NFPM_ARCH=arm64 ;;
    *) echo "unknown arch '$ARCH', expected x86_64 or aarch64" >&2; exit 2 ;;
esac

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PKG="$ROOT/packaging"
WORK="$ROOT/target/package"
STAGE="$WORK/stage"
DIST="$PKG/dist/$ARCH"
CARGO_TARGET="$WORK/cargo-target"
[ "$ARCH" = x86_64 ] || CARGO_TARGET="$WORK/cargo-target-$ARCH"
OWNER="$(id -u):$(id -g)"

# shellcheck source=app.env
source "$PKG/app.env"
VERSION="$("$ROOT/tools/version.sh")"
export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git -C "$ROOT" log -1 --format=%ct)}"

# The window's app ID must match the desktop file's name, or desktops show a generic icon.
CODE_APP_ID="$(sed -n 's/^pub const APP_ID: &str = "\([^"]*\)";/\1/p' "$ROOT/crates/navia-core/src/client/mod.rs" | head -1)"
if [ "$CODE_APP_ID" != "$APP_ID" ]; then
    echo "APP_ID in crates/navia-core/src/client/mod.rs is '$CODE_APP_ID' but packaging/app.env says '$APP_ID'" >&2
    exit 1
fi

build_binary() {
    if ! docker image inspect "$BUILDER" >/dev/null 2>&1; then
        docker rm -f navia-pkg-setup >/dev/null 2>&1 || true
        docker run --name navia-pkg-setup -v "$PKG/linux/builder-setup.sh:/setup.sh:ro" \
            "$BASE_IMAGE" sh /setup.sh "$APT_SNAPSHOT" "$RUST_VERSION"
        docker commit -c 'ENV RUSTUP_HOME=/opt/rustup' -c 'ENV CARGO_HOME=/opt/cargo' \
            -c 'ENV PATH=/opt/cargo/bin:/usr/bin:/bin' navia-pkg-setup "$BUILDER" >/dev/null
        docker rm navia-pkg-setup >/dev/null
    fi
    # The ARM builder adds a cross toolchain and arm64 libraries to the one above.
    local image="$BUILDER" cross=()
    if [ "$ARCH" = aarch64 ]; then
        if ! docker image inspect "$BUILDER_AARCH64" >/dev/null 2>&1; then
            docker rm -f navia-pkg-setup >/dev/null 2>&1 || true
            docker run --name navia-pkg-setup -v "$PKG/linux/builder-setup-aarch64.sh:/setup.sh:ro" \
                "$BUILDER" sh /setup.sh
            docker commit navia-pkg-setup "$BUILDER_AARCH64" >/dev/null
            docker rm navia-pkg-setup >/dev/null
        fi
        image="$BUILDER_AARCH64"
        cross=(-e CARGO_BUILD_TARGET=aarch64-unknown-linux-gnu
            -e CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
            -e CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
            -e CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++
            -e AR_aarch64_unknown_linux_gnu=aarch64-linux-gnu-ar
            -e PKG_CONFIG_ALLOW_CROSS=1
            -e PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu=/usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig)
    fi

    # Build from a private copy, so edits during a long build can't produce a mixed binary.
    mkdir -p "$WORK/src" "$WORK/cargo-home" "$CARGO_TARGET"
    rsync -a --delete --exclude target --exclude node_modules --exclude .git --exclude '.env*' \
        --exclude apps/navia-apple --exclude packaging/dist "$ROOT/" "$WORK/src/"

    mkdir -p "$WORK/ffmpeg/$ARCH"
    docker run --rm --name navia-pkg-ffmpeg --user "$OWNER" -e HOME=/tmp -e NAVIA_PKG_JOBS="${NAVIA_PKG_JOBS:-8}" \
        -v "$WORK/src/packaging/ffmpeg:/ffmpeg:ro" -v "$WORK/ffmpeg/$ARCH:/out" "$image" \
        nice -n 15 /ffmpeg/build.sh --target "$ARCH-linux" /out
    # cargo links FFmpeg again only when its folder has another name.
    local ffmpeg
    ffmpeg="/build/ffmpeg-$(sha256sum < "$WORK/ffmpeg/$ARCH/built" | cut -c1-12)"

    # Reuse what this machine already downloaded. It's copied, never shared with the container.
    for d in registry git; do
        if [ ! -e "$WORK/cargo-home/$d" ] && [ -d "$HOME/.cargo/$d" ]; then
            cp -a "$HOME/.cargo/$d" "$WORK/cargo-home/$d"
        fi
    done

    # Fixed paths and remapped prefixes keep the build machine out of the binary. Runs as the
    # calling user, so nothing in the tree ends up owned by root.
    docker run --rm --name navia-pkg-build --user "$OWNER" \
        --memory "${NAVIA_PKG_MEMORY:-14g}" --memory-swap "${NAVIA_PKG_MEMORY:-14g}" \
        -v "$WORK/src:/build/navia:ro" \
        -v "$WORK/cargo-home:/build/cargo-home" \
        -v "$CARGO_TARGET:/build/target" \
        -v "$WORK/ffmpeg/$ARCH:$ffmpeg:ro" \
        -e HOME=/tmp \
        -e CARGO_HOME=/build/cargo-home \
        -e CARGO_TARGET_DIR=/build/target \
        -e FFMPEG_DIR="$ffmpeg" \
        -e CARGO_PROFILE_RELEASE_STRIP=symbols \
        -e CARGO_PROFILE_RELEASE_DEBUG=0 \
        -e CARGO_INCREMENTAL=0 \
        -e SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" \
        -e NAVIA_PACKAGE_NAME="$APP_NAME" \
        -e NAVIA_UPDATE_FEED="$UPDATE_FEED" \
        -e RUSTFLAGS="--remap-path-prefix=/opt/rustup=/rustup --remap-path-prefix=/build/cargo-home=/cargo --remap-path-prefix=/build/navia=/navia" \
        -e CFLAGS="-ffile-prefix-map=/build/cargo-home=/cargo -ffile-prefix-map=/build/navia=/navia" \
        "${cross[@]}" \
        -w /build/navia "$image" \
        nice -n 15 cargo build --release --locked -j "${NAVIA_PKG_JOBS:-8}" -p navia-gpui \
        --features video,navia-video/static
}

render() { # template, output
    sed -e "s|@APP_NAME@|$APP_NAME|g" \
        -e "s|@APP_ID@|$APP_ID|g" \
        -e "s|@APP_DISPLAY_NAME@|$APP_DISPLAY_NAME|g" \
        -e "s|@APP_SUMMARY@|$APP_SUMMARY|g" \
        -e "s|@APP_MAINTAINER@|$APP_MAINTAINER|g" \
        -e "s|@VERSION@|$VERSION|g" \
        -e "s|@ARCH@|$ARCH|g" \
        -e "s|@NFPM_ARCH@|$NFPM_ARCH|g" \
        -e "s|@SHA256@|${TARBALL_SHA256:-}|g" \
        "$1" > "$2"
}

package() {
    local binary="$CARGO_TARGET/release/navia-gpui"
    [ "$ARCH" = x86_64 ] || binary="$CARGO_TARGET/$ARCH-unknown-linux-gnu/release/navia-gpui"
    [ -x "$binary" ] || { echo "no binary at $binary" >&2; exit 1; }
    video_check "$binary"

    rm -rf "$STAGE" "$DIST"
    mkdir -p "$STAGE" "$DIST"
    install -m 755 "$binary" "$STAGE/$APP_NAME"
    # The hicolor tree as it lands in /usr/share/icons.
    install -Dm 644 "$PKG/linux/icons/app.svg" "$STAGE/icons/hicolor/scalable/apps/$APP_ID.svg"
    local png size
    for png in "$PKG"/linux/icons/app-*.png; do
        size="${png##*/app-}"; size="${size%.png}"
        install -Dm 644 "$png" "$STAGE/icons/hicolor/${size}x${size}/apps/$APP_ID.png"
    done
    install -m 644 "$ROOT/LICENSE" "$STAGE/LICENSE"
    install -m 644 "$PKG/linux/$APP_ID.metainfo.xml" "$STAGE/$APP_ID.metainfo.xml"
    render "$PKG/linux/app.desktop.in" "$STAGE/$APP_ID.desktop"
    chmod 644 "$STAGE/$APP_ID.desktop"
    desktop_check "$STAGE/$APP_ID.desktop"

    # Paths in the nFPM config are relative to the stage directory.
    render "$PKG/linux/nfpm.yaml.in" "$STAGE/nfpm.yaml"
    icons_check "$STAGE/nfpm.yaml"
    for packager in deb rpm; do
        docker run --rm --name "navia-pkg-nfpm-$packager" --user "$OWNER" \
            -e SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" \
            -v "$STAGE:/stage:ro" -v "$DIST:/dist" -w /stage \
            "$NFPM_IMAGE" package --config nfpm.yaml --packager "$packager" --target /dist/
    done

    # The Arch package uses the same binary the other distros were tested with.
    local tarball="$APP_NAME-$VERSION-$ARCH.tar.gz"
    (cd "$STAGE" && tar --sort=name --owner=0 --group=0 --numeric-owner \
        --mtime="@$SOURCE_DATE_EPOCH" -cf - \
        "$APP_NAME" icons "$APP_ID.desktop" "$APP_ID.metainfo.xml" LICENSE) \
        | gzip -n > "$DIST/$tarball"
    TARBALL_SHA256="$(sha256sum "$DIST/$tarball" | cut -d' ' -f1)"
    render "$PKG/linux/PKGBUILD.in" "$DIST/PKGBUILD"

    # makepkg refuses to run as root. -d because nothing here needs the runtime libraries.
    # CARCH names the package's architecture; nothing is compiled, so x86_64 Arch can pack ARM.
    docker run --rm --name navia-pkg-makepkg \
        -e SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" -e OWNER="$OWNER" -e CARCH="$ARCH" \
        -v "$DIST:/dist" "$ARCH_IMAGE" bash -euc '
            sed -i "s/^CARCH=.*/CARCH=\"$CARCH\"/" /etc/makepkg.conf
            useradd -m packager
            cp -r /dist /home/packager/build
            chown -R packager /home/packager/build
            su packager -c "cd ~/build && PKGEXT=.pkg.tar.zst makepkg -d -f --noconfirm"
            cp /home/packager/build/*.pkg.tar.zst /dist/
            chown "$OWNER" /dist/*.pkg.tar.zst
        '

    appimage

    (cd "$DIST" && sha256sum ./*.deb ./*.rpm ./*.pkg.tar.zst ./*.tar.gz ./*.AppImage ./*.AppImage.zsync \
        ./*.nupkg ./releases.*.json PKGBUILD > SHA256SUMS)
    ls -l "$DIST"
}

# the AppImage takes glibc, libgcc_s, ALSA and the graphics and Wayland stack (Vulkan, EGL,
# libwayland-*) from the host, as the AppImage exclude list does, since those must match the
# host's drivers and sound server. libxkbcommon comes from the host too: every Wayland desktop has
# it, with keymap and compose data where it expects them. only libopus may be missing, so it is
# bundled, found through the binary's rpath rather than LD_LIBRARY_PATH, which child processes
# such as the browser would inherit.
#
# vpk adds its updater and version file to the AppDir and packs it with the runtime it finds in its
# vendor folder. that is swapped for the pinned runtime with the update information written in, so
# AppImageUpdate and AppImage managers can update it too. vpk then writes the full package and
# releases.<channel>.json, the feed the app reads, and the channel keeps them apart from Windows'.
appimage() {
    local tools="$WORK/appimage-tools" appdir="$WORK/$APP_DISPLAY_NAME-$ARCH.AppDir" out="$WORK/vpk-$ARCH"
    local image="$BUILDER" triple=x86_64-linux-gnu runtime_sha="$RUNTIME_X86_64_SHA256" channel=linux-x64
    if [ "$ARCH" = aarch64 ]; then
        image="$BUILDER_AARCH64" triple=aarch64-linux-gnu runtime_sha="$RUNTIME_AARCH64_SHA256" channel=linux-arm64
    fi
    local vpk_vendor="/opt/vpk/.store/vpk/$VPK_VERSION/vpk/$VPK_VERSION/vendor"
    [ -x "$WINTC/vpk/vpk" ] && [ -d "$WINTC/vpk/.store/vpk/$VPK_VERSION" ] && [ -d "$WINTC/dotnet" ] \
        || { echo "vpk $VPK_VERSION and dotnet are expected under $WINTC" >&2; exit 1; }
    mkdir -p "$tools"
    fetch "$APPIMAGETOOL_URL" "$APPIMAGETOOL_SHA256" "$tools/appimagetool"
    fetch "$RUNTIME_URL/runtime-$ARCH" "$runtime_sha" "$tools/runtime-$ARCH"
    fetch "$PATCHELF_URL" "$PATCHELF_SHA256" "$tools/patchelf.tar.gz"
    chmod 755 "$tools/appimagetool"

    rm -rf "$appdir" "$out"
    mkdir -p "$out"
    install -Dm 755 "$STAGE/$APP_NAME" "$appdir/usr/bin/$APP_NAME"
    mkdir -p "$appdir/usr/lib" "$appdir/usr/share"
    cp -r "$STAGE/icons" "$appdir/usr/share/icons"
    install -Dm 644 "$STAGE/$APP_ID.desktop" "$appdir/usr/share/applications/$APP_ID.desktop"
    install -Dm 644 "$STAGE/$APP_ID.metainfo.xml" "$appdir/usr/share/metainfo/$APP_ID.metainfo.xml"
    install -Dm 644 "$STAGE/LICENSE" "$appdir/usr/share/doc/$APP_NAME/LICENSE"
    ln -s "usr/share/applications/$APP_ID.desktop" "$appdir/$APP_ID.desktop"
    ln -s "usr/share/icons/hicolor/256x256/apps/$APP_ID.png" "$appdir/$APP_ID.png"
    ln -s "$APP_ID.png" "$appdir/.DirIcon"
    ln -s "usr/bin/$APP_NAME" "$appdir/AppRun"

    docker run --rm --name navia-pkg-appimage --user "$OWNER" -v "$appdir:/AppDir" "$image" \
        cp -L "/usr/lib/$triple/libopus.so.0" /AppDir/usr/lib/

    mkdir -p "$tools/squash"
    cat > "$tools/squash/mksquashfs" <<'SQUASH'
#!/bin/sh
prev=
for arg; do
    shift
    [ "$prev" = -comp ] && arg=zstd
    set -- "$@" "$arg"
    prev=$arg
done
exec /tools/appimagetool-root/usr/bin/mksquashfs "$@"
SQUASH
    chmod 755 "$tools/squash/mksquashfs"
    local file="$APP_DISPLAY_NAME-$VERSION-$ARCH.AppImage"
    docker run --rm --name navia-pkg-appimage --user "$OWNER" \
        -e HOME=/tmp -e ARCH="$ARCH" -e BIN="usr/bin/$APP_NAME" \
        -e UPDATE="gh-releases-zsync|$RELEASES_OWNER|$RELEASES_REPO|latest|$APP_DISPLAY_NAME-*-$ARCH.AppImage.zsync" \
        -v "$tools:/tools" -v "$appdir:/AppDir" "$ARCH_IMAGE" bash -euc '
            tar -xzf /tools/patchelf.tar.gz -C /tmp ./bin/patchelf
            /tmp/bin/patchelf --set-rpath "\$ORIGIN/../lib" "/AppDir/$BIN"
            rm -rf /tools/appimagetool-root
            (cd /tmp && /tools/appimagetool --appimage-extract >/dev/null && mv squashfs-root /tools/appimagetool-root)
            cp "/tools/runtime-$ARCH" "/tools/runtime-$ARCH-update"
            read -r offset size < <(readelf -SW "/tools/runtime-$ARCH-update" \
                | sed -n "s/.*\.upd_info *PROGBITS *[0-9a-f]* *\([0-9a-f]*\) *\([0-9a-f]*\).*/\1 \2/p")
            [ -n "$offset" ] && [ "${#UPDATE}" -lt "$((16#$size))" ]
            printf "%s" "$UPDATE" | dd of="/tools/runtime-$ARCH-update" bs=1 seek="$((16#$offset))" conv=notrunc status=none
        '

    # dotnet runs without ICU in this image. vpk keeps the AppDir as it is (symlinks included) and adds
    # usr/bin/UpdateNix and usr/bin/sq.version.
    docker run --rm --name navia-pkg-vpk --user "$OWNER" \
        -e HOME=/tmp -e SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" \
        -e DOTNET_ROOT=/opt/dotnet -e DOTNET_CLI_HOME=/tmp -e DOTNET_CLI_TELEMETRY_OPTOUT=1 -e DOTNET_NOLOGO=1 \
        -e DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1 \
        -e PATH=/tools/squash:/usr/bin:/bin \
        -v "$WINTC/dotnet:/opt/dotnet:ro" -v "$WINTC/vpk:/opt/vpk:ro" \
        -v "$tools/runtime-$ARCH-update:$vpk_vendor/appimagekit-runtime-$ARCH:ro" \
        -v "$tools:/tools:ro" -v "$appdir:/pack/${appdir##*/}:ro" -v "$out:/out" "$ARCH_IMAGE" \
        /opt/vpk/vpk "[linux]" pack \
            --packId "$APP_DISPLAY_NAME" --packTitle "$APP_DISPLAY_NAME" --packAuthors "$APP_DISPLAY_NAME" \
            --packVersion "$VERSION" --packDir "/pack/${appdir##*/}" --mainExe "$APP_NAME" \
            --runtime "$channel" --channel "$channel" --delta None --compression gzip \
            --outputDir /out
    mv "$out/$APP_DISPLAY_NAME-$channel.AppImage" "$DIST/$file"
    mv "$out/"*-"$channel"-full.nupkg "$out/releases.$channel.json" "$DIST/"

    docker run --rm --name navia-pkg-appimage --user "$OWNER" \
        -v "$tools:/tools:ro" -v "$DIST:/dist" -w /dist "$ARCH_IMAGE" \
        /tools/appimagetool-root/usr/bin/zsyncmake -u "$file" "$file"
    appimage_check "$DIST/$file"
}

fetch() { # url, sha256, file
    if [ -f "$3" ] && echo "$2  $3" | sha256sum -c --status; then return; fi
    curl -fsSL --retry 3 -o "$3.part" "$1"
    if ! echo "$2  $3.part" | sha256sum -c --status; then
        echo "checksum mismatch for $1" >&2
        rm -f "$3.part"
        exit 1
    fi
    mv "$3.part" "$3"
}

appimage_check() {
    [ -s "$1.zsync" ] || { echo "no zsync file next to $1" >&2; exit 1; }
    grep -aq "gh-releases-zsync|$RELEASES_OWNER|$RELEASES_REPO|latest|" "$1" \
        || { echo "$1 has no update information" >&2; exit 1; }
}

# the binary carries FFmpeg, and starts on machines without the driver libraries.
video_check() {
    grep -aq "libva-drm.so.2" "$1" || { echo "$1 was built without video" >&2; exit 1; }
    if readelf -dW "$1" | grep -E "NEEDED.*lib(av|sw|va|vulkan|cuda|nvcuvid)"; then
        echo "$1 needs a library that has to be opened at run time" >&2
        exit 1
    fi
}

# Catches a broken desktop entry at build time.
desktop_check() {
    grep -q "^Icon=$APP_ID$" "$1"
    grep -q "^StartupWMClass=$APP_ID$" "$1"
    grep -q "^Exec=$APP_NAME" "$1"
}

# nfpm.yaml lists each icon, so a new icon size must be listed there too.
icons_check() {
    local f
    for f in $(cd "$STAGE" && find icons -type f | sort); do
        grep -q "src: ./$f$" "$1" || { echo "$f is staged but not in nfpm.yaml.in" >&2; exit 1; }
    done
}

case "$STEP" in
    --binary) build_binary ;;
    --package) package ;;
    all) build_binary; package ;;
esac

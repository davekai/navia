#!/usr/bin/env bash
# builds the small static FFmpeg inside Navia's packages: what crates/navia-video uses and nothing else. the mp4 and
# mpeg-ts readers, the h.264 and hevc decoders, and each platform's hardware decoding. no programs, network, encoders
# or gpl parts. driver libraries are opened at run time (libva through va.c), so none of them has to be installed.
#
#   packaging/ffmpeg/build.sh [--target x86_64-linux|aarch64-linux|x86_64-windows|aarch64-windows] DIR
#   FFMPEG_DIR=DIR cargo build --release -p navia-gpui --features video,navia-video/static
#
# the default target is this machine. a finished DIR is kept until this folder changes. needs curl, tar with xz and
# bzip2, make, pkg-config and a C compiler, and nasm on x86_64 (built from source here when it's missing). an ARM
# build on x86_64 needs aarch64-linux-gnu-gcc, a Windows build clang, lld, llvm and cargo-xwin's copy of the SDK.
set -euo pipefail

FFMPEG=ffmpeg-9.1
FFMPEG_URL=https://ffmpeg.org/releases/$FFMPEG.tar.xz
FFMPEG_SHA256=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
NV_CODEC=nv-codec-headers-n13.1.15.0
NV_CODEC_URL=https://github.com/FFmpeg/nv-codec-headers/archive/refs/tags/n13.1.15.0.tar.gz
NV_CODEC_SHA256=2255bc74d038b95aa4be30f5f66322c2176acbdb90ada1851db6993536fbeaf7
VULKAN=Vulkan-Headers-vulkan-sdk-1.4.363.0
VULKAN_URL=https://github.com/KhronosGroup/Vulkan-Headers/archive/refs/tags/vulkan-sdk-1.4.363.0.tar.gz
VULKAN_SHA256=4a078be12bef21cfebc09d878b77a63cff9d68f899254a0b00d0e37ef73e7f7e
LIBVA=libva-2.24.1
LIBVA_URL=https://github.com/intel/libva/releases/download/2.24.1/$LIBVA.tar.bz2
LIBVA_SHA256=eec6050b52876f229bd35e9df17cd31a06785e18e6f7990c445b584628483d67
NASM=nasm-2.16.03
NASM_URL=https://www.nasm.us/pub/nasm/releasebuilds/2.16.03/$NASM.tar.xz
NASM_SHA256=1412a1c760bbd05db026b6c0d1657affd6631cd0a63cddb6f73cc6d4aa616148
XWIN="${NAVIA_XWIN:-${XDG_CACHE_HOME:-$HOME/.cache}/cargo-xwin/xwin}"
JOBS="${NAVIA_PKG_JOBS:-8}"

HERE="$(cd "$(dirname "$0")" && pwd)"
TARGET="$(uname -m)-linux"
DIR=
while [ $# -gt 0 ]; do
    case "$1" in
        --target) TARGET="${2:-}"; shift ;;
        -*) DIR=; break ;;
        *) DIR="$1" ;;
    esac
    shift
done
case "$TARGET" in
    x86_64-linux|aarch64-linux|x86_64-windows|aarch64-windows) ;;
    *) echo "unknown target '$TARGET'" >&2; exit 2 ;;
esac
[ -n "$DIR" ] || { echo "usage: $0 [--target <arch>-linux|<arch>-windows] DIR" >&2; exit 2; }
ARCH="${TARGET%-*}"

mkdir -p "$DIR"
DIR="$(cd "$DIR" && pwd)"
STAMP="$TARGET $(cat "$HERE/build.sh" "$HERE/va.c" | sha256sum | cut -d' ' -f1)"
if [ "$(cat "$DIR/built" 2>/dev/null)" = "$STAMP" ]; then exit 0; fi

# a packager's own flags are for the app, not for this.
unset CFLAGS CXXFLAGS CPPFLAGS LDFLAGS ASFLAGS
WORK="$DIR/work"
rm -rf "$WORK" "$DIR/include" "$DIR/lib" "$DIR/built"
mkdir -p "$DIR/sources" "$WORK/pc" "$WORK/deps"

unpack() { # name, url, sha256
    local file="$DIR/sources/${2##*/}"
    if ! { [ -f "$file" ] && echo "$3  $file" | sha256sum -c --status; }; then
        curl -fsSL --retry 3 -o "$file.part" "$2"
        echo "$3  $file.part" | sha256sum -c --status || { echo "checksum mismatch for $2" >&2; rm -f "$file.part"; exit 1; }
        mv "$file.part" "$file"
    fi
    tar -xf "$file" -C "$WORK"
    [ -d "$WORK/$1" ]
}

pc() { # name, version, include folder, libs
    printf 'includedir=%s\nName: %s\nDescription: %s\nVersion: %s\nCflags: -I${includedir}\nLibs: %s\n' \
        "$3" "$1" "$1" "$2" "${4:-}" > "$WORK/pc/$1.pc"
}

unpack "$FFMPEG" "$FFMPEG_URL" "$FFMPEG_SHA256"

if [ "$ARCH" = x86_64 ] && ! command -v nasm >/dev/null; then
    unpack "$NASM" "$NASM_URL" "$NASM_SHA256"
    (cd "$WORK/$NASM" && CFLAGS="-O2 -std=gnu17" ./configure >/dev/null && make -s -j "$JOBS" nasm >/dev/null)
    export PATH="$WORK/$NASM:$PATH"
fi

# assertions name their source file relative to the build, and nothing else may name a folder of this machine.
CFLAGS_EXTRA="-ffile-prefix-map=$WORK=/ffmpeg"
LDFLAGS_EXTRA=
OPTIONS=()
case "$TARGET" in
    *-linux)
        unpack "$NV_CODEC" "$NV_CODEC_URL" "$NV_CODEC_SHA256"
        unpack "$VULKAN" "$VULKAN_URL" "$VULKAN_SHA256"
        unpack "$LIBVA" "$LIBVA_URL" "$LIBVA_SHA256"
        CROSS=
        if [ "$ARCH" != "$(uname -m)" ]; then
            CROSS=$ARCH-linux-gnu-
            OPTIONS+=(--enable-cross-compile --cross-prefix="$CROSS" --target-os=linux)
        fi
        CC="${CROSS}gcc"
        mkdir -p "$WORK/deps/va"
        cp "$WORK/$LIBVA"/va/*.h "$WORK/$LIBVA/va/drm/va_drm.h" "$WORK/deps/va/"
        "$CC" -O2 -fPIC -Wall -Werror -ffile-prefix-map="$HERE=/ffmpeg" -I"$WORK/deps" -c "$HERE/va.c" -o "$WORK/va.o"
        "${CROSS}ar" rcs "$WORK/deps/libva.a" "$WORK/va.o"
        pc libva 1.24.1 "$WORK/deps" "-L$WORK/deps -lva -ldl -lpthread"
        pc libva-drm 1.24.1 "$WORK/deps" "-L$WORK/deps -lva -ldl -lpthread"
        pc vulkan 1.4.363 "$WORK/$VULKAN/include"
        pc ffnvcodec 13.1.15.0 "$WORK/$NV_CODEC/include"
        OPTIONS+=(--enable-pthreads --enable-ffnvcodec --enable-nvdec --enable-vaapi --enable-vulkan
            --enable-hwaccel=h264_nvdec,hevc_nvdec,h264_vaapi,hevc_vaapi,h264_vulkan,hevc_vulkan)
        WANTED="H264_NVDEC HEVC_NVDEC H264_VAAPI HEVC_VAAPI H264_VULKAN HEVC_VULKAN"
        ;;
    *-windows)
        [ -d "$XWIN/sdk/include" ] || { echo "no Windows SDK in $XWIN, run: cargo xwin cache xwin" >&2; exit 1; }
        CC="clang --target=$ARCH-pc-windows-msvc"
        # the C runtime is linked statically, as in the app.
        CFLAGS_EXTRA="$CFLAGS_EXTRA -fms-runtime-lib=static"
        # clang's own headers first: Microsoft's only declare the vector intrinsics.
        CFLAGS_EXTRA="$CFLAGS_EXTRA -isystem $(clang -print-resource-dir)/include"
        for include in crt/include sdk/include/ucrt sdk/include/um sdk/include/shared; do
            CFLAGS_EXTRA="$CFLAGS_EXTRA -isystem $XWIN/$include"
        done
        LDFLAGS_EXTRA="-fuse-ld=lld"
        for lib in crt/lib sdk/lib/ucrt sdk/lib/um; do
            LDFLAGS_EXTRA="$LDFLAGS_EXTRA -L$XWIN/$lib/$ARCH"
        done
        OPTIONS+=(--enable-cross-compile --target-os=win64 --cc="$CC" --ar=llvm-ar --nm="llvm-nm -g"
            --ranlib=llvm-ranlib --strip=llvm-strip --enable-w32threads --enable-d3d11va --enable-d3d12va
            --enable-hwaccel=h264_d3d11va,h264_d3d11va2,hevc_d3d11va,hevc_d3d11va2,h264_d3d12va,hevc_d3d12va)
        WANTED="H264_D3D11VA H264_D3D11VA2 HEVC_D3D11VA HEVC_D3D11VA2 H264_D3D12VA HEVC_D3D12VA"
        ;;
esac

mkdir "$WORK/build"
cd "$WORK/build"
# --disable-everything leaves the codecs out, --disable-autodetect the libraries this machine happens to have.
PKG_CONFIG_LIBDIR="$WORK/pc" "../$FFMPEG/configure" --prefix=/ --arch="$ARCH" --pkg-config=pkg-config \
    --disable-everything --disable-autodetect --disable-programs --disable-doc --disable-debug --disable-network \
    --disable-avdevice --disable-avfilter --disable-swscale --disable-swresample \
    --enable-static --disable-shared --enable-pic \
    --enable-demuxer=mov,mpegts --enable-decoder=h264,hevc --enable-parser=h264,hevc --enable-protocol=file \
    --extra-cflags="$CFLAGS_EXTRA" --extra-ldflags="$LDFLAGS_EXTRA" "${OPTIONS[@]}" > configure.log \
    || { tail -n 40 configure.log ffbuild/config.log >&2; exit 1; }

# configure drops what it can't build without an error.
for name in $WANTED; do
    grep -q "^#define CONFIG_${name}_HWACCEL 1" config_components.h || { echo "FFmpeg was configured without $name" >&2; exit 1; }
done
# without it VA-API is built but never finds a display.
case "$TARGET" in
    *-linux) grep -q "^#define HAVE_VAAPI_DRM 1" config.h || { echo "FFmpeg was configured without libva-drm" >&2; exit 1; } ;;
esac
if grep -q "^#define CONFIG_\(GPL\|NONFREE\|NETWORK\) 1" config.h; then echo "FFmpeg was configured with parts Navia leaves out" >&2; exit 1; fi
[ "$ARCH" != x86_64 ] || grep -q "^#define HAVE_X86ASM 1" config.h || { echo "FFmpeg was configured without nasm" >&2; exit 1; }
# the libraries keep configure's command line, which names this machine's folders.
sed -i 's/^#define FFMPEG_CONFIGURATION .*/#define FFMPEG_CONFIGURATION ""/' config.h

make -s -j "$JOBS" > make.log 2>&1 || { tail -n 40 make.log >&2; exit 1; }
make -s install DESTDIR="$DIR" > install.log
if [ -f "$WORK/va.o" ]; then "${CROSS}ar" rs "$DIR/lib/libavutil.a" "$WORK/va.o"; fi

# everything links with nothing but the system's own libraries.
cat > link.c <<'C'
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/hwcontext.h>
int main(void) {
    AVFormatContext *format = 0;
    AVBufferRef *device = 0;
    return avformat_open_input(&format, "", 0, 0) + avformat_find_stream_info(format, 0) + avcodec_open2(0, 0, 0)
        + av_hwdevice_ctx_create(&device, AV_HWDEVICE_TYPE_NONE, 0, 0, 0);
}
C
SYSTEM=-lm
case "$TARGET" in *-windows) SYSTEM=-lbcrypt ;; esac
# the compiler and its flags are lists of words.
# shellcheck disable=SC2086
$CC $CFLAGS_EXTRA -I"$DIR/include" link.c -o link.out $LDFLAGS_EXTRA -L"$DIR/lib" -lavformat -lavcodec -lavutil $SYSTEM

cd "$DIR"
cp "$WORK/$FFMPEG/COPYING.LGPLv2.1" "$DIR/"
rm -rf "$WORK" "$DIR/share" "$DIR/lib/pkgconfig"
echo "$STAMP" > "$DIR/built"

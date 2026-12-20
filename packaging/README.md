# Packaging

Builds `.rpm` and `.deb` packages with nFPM, an Arch package from a PKGBUILD, and an AppImage. The Windows
installer is built by `windows/build-installer.sh`, whose top lists what it needs.

The AppImage (`Navia-<version>-<arch>.AppImage`, with its `.zsync`) is made from the same binary by
appimagetool, pinned with the type2 runtime and patchelf by version and sha256 in `build-release.sh`
and cached in `target/package/appimage-tools/`. It bundles only libopus, found through the binary's
rpath. glibc, libgcc_s, ALSA, libxkbcommon and the graphics and Wayland libraries come from the host,
as the AppImage exclude list says. Its update information points at the GitHub releases
(`gh-releases-zsync|davekai|navia|latest|Navia-*-<arch>.AppImage.zsync`), so upload both files to each
release.

Navia runs on Wayland only. Outside a Wayland session it says so and exits.

## FFmpeg

Loop videos are decoded by a small FFmpeg 9.1 that `ffmpeg/build.sh` builds from the pinned source, checked by
sha256. It's linked into the binary, so no package ships or needs FFmpeg's libraries and a distro's own FFmpeg is
never touched. It has the mp4 and mpeg-ts readers, the H.264 and HEVC decoders and hardware decoding: NVDEC, VA-API
and Vulkan on Linux, D3D11VA and D3D12VA on Windows. The driver libraries are opened at run time, libva through
`ffmpeg/va.c`. Without them Navia starts as usual and plays the H.264 videos in software. `build-release.sh`, `build-installer.sh` and the COPR spec run the
script themselves and build with `--features video,navia-video/static`.

## Scripts

- `build-release.sh` builds in an Ubuntu 22.04 container, for glibc 2.35 and newer, and writes to
  `packaging/dist/<arch>/`. `--binary` or `--package` runs only one half. `--arch aarch64` cross-compiles
  for 64-bit ARM in the same container.
- `test-install.sh [x86_64|aarch64]` installs each package in clean Fedora, Arch, Debian and Ubuntu
  containers. aarch64 needs QEMU in binfmt_misc and skips Arch.
- `clean.sh` removes these containers, images and output by name. It never runs `docker prune`.
- `copr/` has the spec for the Fedora COPR repository, built from the release tag. See its README.

The app's name and ID are in `app.env`. The package and command are `navia`, and the app ID is
`com.davekai.Navia`. The desktop file, icons and metainfo are named after the app ID. The build stops if
`APP_ID` in `crates/navia-core/src/client/mod.rs` doesn't match. Desktops match the window's `app_id` to
`$APP_ID.desktop` to find its icon. The version comes from `apps/navia-gpui/Cargo.toml`.

`linux/icons/` has the app icon as SVG and PNGs for the hicolor theme, generated from `assets/brand/`.
`app-light.svg` isn't installed yet. If you add an icon size, add it to `linux/nfpm.yaml.in` too, or the build
fails.

# GPUI

The Linux and Windows app uses GPUI from a pinned [Zed](https://github.com/zed-industries/zed) revision, with a
matching [wgpu](https://github.com/gfx-rs/wgpu). `fetch-gpui.sh` downloads both into `zed/` and `wgpu/`, points
Zed at the local wgpu, and applies the patches in `patches/`. The revisions are at the top of the script.

| Patch | Adds |
| --- | --- |
| `01-backdrop-blur.patch` | Backdrop blur on Linux (wgpu) |
| `04-rounded-clips.patch` | Clipping children to rounded corners |
| `02-kwin-blur-region-origin.patch` | Correct KWin blur placement for windows with client-side shadows |
| `05-text-fontconfig.patch` | The system's fontconfig hinting and subpixel settings on Linux |
| `03-mini-player-layer-shell.patch` | Layer-shell margins, to place the mini player on Wayland |
| `08-windows-directx.patch` | DirectX shaders compiled at runtime, for cross builds, and rounded clips on DirectX |
| `09-windows-dx-backdrop-blur.patch` | Backdrop blur on DirectX |
| `10-windows-dx-hit-test.patch`, `11-windows-dx-nc-hover.patch`, `12-windows-dx-popup-frame.patch` | Window frame, hit testing and popup fixes on Windows |
| `13-windows-max-size.patch` | A maximum window size on Windows |
| `06-transform-scope.patch` | Drawing a subtree scaled and moved, without changing layout or hit testing |
| `07-wayland-appmenu.patch` | The KDE Plasma global menu address on Wayland |
| `15-clip-fade.patch` | Clips whose right edge fades out |
| `16-filter-groups.patch` | Content painted offscreen, then blurred, faded and moved as one image |
| `17-exact-paint.patch` | Quads and shadows that keep fractional bounds instead of snapping to pixels |
| `18-drop-shadow-cut.patch` | Drop shadows cut out under their element |
| `19-anonymous-hover.patch` | Hover for elements without an id |
| `20-wrap-no-leading-space.patch` | Spaces at a wrap hang past the edge instead of starting the next line |
| `21-isolate.patch` | `isolate()`, which paints an element and its children as one image |
| `22-desktop-integration.patch` | Window icons and desktop integration on Wayland |
| `23-atlas-gutter.patch` | A gutter around atlas tiles, so scaled sprites don't pick up their neighbors |
| `24-backdrop-reach.patch` | Backdrop blurs that read past their bounds |
| `25-wayland-image-copy.patch` | Copying images to the clipboard on Wayland |
| `26-continuous-corners.patch` | Continuous corners on every rounded shape |
| `27-backdrop-keep-alpha.patch` | Backdrop blurs that keep each pixel's alpha, and a vivid composite |
| `28-wayland-resize-commits.patch` | No stretched frames while resizing on Wayland |
| `29-resize-no-device-wait.patch` | Resizing without waiting for the GPU to go idle |
| `30-shader-field.patch` | Full-surface shader fields drawn behind content |
| `31-windows-caption-rects.patch` | Telling Windows where the drawn caption buttons are, so its tooltips and Snap layouts open below them |
| `32-windows-clear-transparent.patch` | Clearing each Windows frame to transparent in every mode, as the wgpu renderer does, so a blur by the window's rounded corners doesn't pick up the opaque mode's white |
| `14-windows-set-appearance.patch` | Forcing a window's light or dark appearance on Windows |
| `wgpu/swapchain-handover.patch` | Applied to wgpu: hands the old swapchain to the new one on resize |

The patches apply in name order, and those in `patches/wgpu/` apply to wgpu. The `z` ones are diffs against the tree with all the earlier patches applied.

GPUI is Apache-2.0. The backdrop blur and rounded clips patches are based on
[Finityno/zed](https://github.com/Finityno/zed) pull requests #62, #74 and #84, also Apache-2.0. The license is
in `patches/LICENSE-APACHE.txt`.

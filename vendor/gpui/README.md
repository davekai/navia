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
| `33-windows-caption-press.patch` | Caption button presses that hold the mouse capture until release, like the system's own buttons, so releasing outside the window cancels cleanly (upstream Zed PR #67921) |
| `34-cached-window-controls.patch` | Window control areas kept when a cached view's paint is reused, so the Windows caption buttons and title bar keep working while another part of the window animates (upstream Zed issue #67903) |
| `35-windows-right-to-left-text.patch` | Right-to-left text (Arabic, Hebrew, Persian) laid out in reading order on Windows, so its letters join |
| `36-window-controls-while-drawing.patch` | Window control hit tests that arrive while a frame is being drawn answer from the last frame's control areas, so a caption button press isn't taken as a client press |
| `37-backdrop-replay.patch` | A backdrop capture taken before content paints and replayed over it later in the frame, fading out, for the soft edge under the top bar |
| `38-glass-edge.patch` | A glass edge for rounded rectangles: a light rim, bevel line and inner glow that follow which way the edge faces, and a shade outside it, with exact coverage for lines thinner than a pixel |
| `39-backdrop-corner-fade.patch` | Backdrop blur fades that follow a rounded corner where both of its edges fade, instead of stopping hard at it |
| `40-video-surface.patch` | Video pictures (NV12 or 16-bit 4:2:0 planes in memory) drawn as surfaces on Linux (wgpu) and Windows (DirectX): a shared `VideoSource` the renderer reads as it draws, `Window::request_present` to show a new picture without rendering any view, BT.709/BT.601 and limited/full range, a vertical fade, rounded clips, and one uniform buffer for all video draws on wgpu |
| `41-partial-presents.patch` | Presents that repaint only what changed since the last one: what differs from the scene shown last, primitive by primitive, and video surfaces with a new picture, grown so every backdrop blur that reads or draws there runs on fresh pixels. Scissored passes into the flip-sequential back buffers with `Present1` dirty rects on DirectX, into a kept frame copied to the surface on wgpu. `GPUI_FULL_PRESENT=1` turns it off, `GPUI_VERIFY_FRAMES=1` checks each partial repaint against a whole one, `GPUI_PRESENT_STATS=1` prints what the presents repainted |
| `42-shared-video-device.patch` | The DirectX device made with video support and multithread protection, `Window::d3d11_device` for decoders to share it, and video pictures sampled in place from a decoder's NV12 or P010 texture array (`VideoPicture::d3d11_texture`), with no copy. `GPUI_SHARED_VIDEO_DEVICE=0` keeps decoders off it |
| `43-windows-compositor-clock.patch` | Windows frames paced by the compositor clock (`DCompositionWaitForCompositorClock`, Windows 11) where it exists: `DwmFlush` returns only when the desktop presents, so a window drawing alone (video) got frames 2-4 refreshes apart. `GPUI_VSYNC=dwmflush` keeps `DwmFlush` |
| `44-touch-input.patch` | Touchscreens on Windows (`WM_POINTER` touch messages) and Wayland (`wl_touch`) sent to GPUI's gesture recognizer, so a one-finger drag scrolls with momentum, a tap clicks and a long press opens the context menu. Momentum decays like Windows' and GTK's own scrolling |
| `45-damage-sweep.patch` | Partial-present planning that stays fast when thousands of primitives change: top-to-bottom sweeps merge neighbors before the pairwise merge, which took up to seconds a frame while the side player's queue scrolled |
| `46-turned-images.patch` | Images drawn turned and moved by a transformation (`Window::paint_image_transformed`), with rounded corners and smooth edges in the image's own frame, on wgpu and DirectX, and damage that follows where they land |
| `47-video-opacity.patch` | Video surfaces drawn at the element opacity they're painted under, so a video fades with its view |
| `48-glass-edge-light.patch` | The glass edge's light can fade linearly with the edge's angle from up or down to a given spread, with its own spread for the glow, and the facing bent toward the shape's middle, on wgpu and DirectX |
| `49-path-textures-on-demand.patch` | The window-sized path textures (one multisampled 4 times) made for the first frame with paths and let go after 120 frames without any, on DirectX, instead of held for the window's life. `46-turned-images.patch` has the same for wgpu |
| `50-group-active-hitbox.patch` | An element whose only mouse style is `group_active` gets a hitbox, so a press on its group reaches it |
| `51-left-clip-fade.patch` | Clips whose left edge fades out, as patch 15's right edge does, on wgpu and DirectX |
| `52-release-render-targets.patch` | `Window::release_render_targets`, which gives back the window's own images and the window-sized, blur and video textures of a window that can't be seen, made again for its next frame, filter group targets let go on their own after 120 frames without one, and GPU memory reserved in 8 MB blocks, so an empty one goes back instead of staying reserved by one small texture |
| `53-large-images-own-texture.patch` | An image over a quarter of an atlas texture gets a texture to itself, just its size, so dropping it frees all of it. In a shared one, small images fill the space beside it and keep the whole texture |
| `54-mask-images.patch` | `RenderImage::mask`, an image that is white with one opacity a pixel, kept and drawn at a quarter of a color image's memory, on wgpu and DirectX |
| `55-video-mirror.patch` | `Window::paint_video_mirrored`, a video surface flipped left to right in place, on wgpu and DirectX |
| `56-scroll-glide.patch` | Scrolling that glides on Linux and Windows. A wheel notch travels to its place in 200 ms, notches on top of each other add up, and it ends on the pixel a jump would. On Wayland, what the fingers on a trackpad scrolled runs on after they lift, and stops when they rest on it again. `div` and `list` do it themselves, and `Window::scroll_place` is for views that draw their own scrolling. `ScrollEvent` says how many notches a wheel turned and when the device moved. Follows `App::reduce_motion` |
| `57-cover-rounding.patch` | Clips and layers rounded out to whole device pixels leave out a pixel they reach only through a rounding error, so strips side by side never paint a pixel twice, at any scale |
| `14-windows-set-appearance.patch` | Forcing a window's light or dark appearance on Windows |
| `wgpu/swapchain-handover.patch` | Applied to wgpu: hands the old swapchain to the new one on resize |

The patches apply in name order, and those in `patches/wgpu/` apply to wgpu. The `z` ones are diffs against the tree with all the earlier patches applied.

GPUI is Apache-2.0. The backdrop blur and rounded clips patches are based on
[Finityno/zed](https://github.com/Finityno/zed) pull requests #62, #74 and #84, also Apache-2.0. The license is
in `patches/LICENSE-APACHE.txt`. The damage planning in the partial presents patch is based on
[gpui-ce](https://github.com/artisanstreet/gpui-ce) pull request #6, whose changes are BSD-3-Clause (Copyright (c)
2026, Artisan Street). In the scroll glide patch, timing the fingers by the device's clock and stopping when they
rest or move the pointer follow [Zed](https://github.com/zed-industries/zed) pull request #55857, and the wheel notch
count follows Finityno/zed pull request #81, both Apache-2.0.

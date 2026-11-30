# ADR 0001 — Playback backend and video presentation in GPUI

- **Status:** Proposed. macOS (Apple silicon) is measured; Windows and Linux are not yet, so
  D2 is decided for macOS only. Accept this record once the Windows and Linux rows of the
  measurement table are filled in.
- **Story:** S1.1 (decides D1 and D2 in PRD Appendix B)
- **Date:** 2026-11-21
- **Prototype:** [`examples/video_spike`](../../examples/video_spike/main.rs)

## Context

GPUI has no video element. The only zero-copy path, `gpui::surface()`, takes a macOS
`CVPixelBuffer`. Windows and Linux have nothing comparable. The designs draw controls,
popovers and auto-hiding overlays **on top of** the video, so a native child window that
covers part of the GPUI window (the "airspace" problem) does not work on its own.

## Decision

1. **Backend (D1): libVLC 3.0.x** (3.0.23 today), loaded at run time and wrapped behind
   the engine's backend trait (S1.2.7). Move to libVLC 4 when it ships a stable release.
   Its GPU output callbacks remove the copies and limits listed below.
2. **Presentation (D2), macOS:** path (b). libVLC's `vmem` callbacks write NV12 straight into
   IOSurface-backed `CVPixelBuffer`s from a `CVPixelBufferPool`, and GPUI draws them with
   `surface()`.
3. **Presentation (D2), Windows and Linux:** path (a), BGRA frames as GPUI `RenderImage`s,
   is the **working fallback** while we measure there. libVLC hands it NV12 and we convert to
   BGRA ourselves, with the right YCbCr matrix. On this Mac it passes the 4K60 acceptance
   criterion (0.45% dropped), but at twice path (b)'s CPU, and it cannot sustain 8K. If it
   fails 4K60 on Windows or Linux, we need path (d) there: an NV12/P010 texture primitive in
   GPUI's wgpu and DirectX renderers, upstreamed or carried as a patch. Decide after the
   Windows and Linux numbers are in.
4. Path (c), a native child window, is **rejected**. GPUI cannot draw over a foreign child
   view, and the designs need overlays on top of the video.

## S1.1.1 — Backend comparison

| Criterion | libVLC 3.0.x | libVLC 4 | libmpv (render API) | FFmpeg + own pipeline |
|---|---|---|---|---|
| Release status | Stable, maintained | Not released: nightlies and iOS alphas only; libvlcpp still lists its libvlc 4 branch as "in development" (July 2026) | Stable | Stable |
| Codecs and containers | Everything VLC plays | Same | FFmpeg-based, very broad | Broad, but we write demux, A/V sync and clock |
| Network (HTTP, HLS, DASH, RTSP, SMB, UPnP) | All, as modules (SMB and UPnP included) | Same | HTTP, HLS, DASH, RTSP through FFmpeg; no SMB browsing or UPnP discovery | Same as libmpv, minus the player logic |
| DVD, Blu-ray, audio CD | Yes (dvdnav, libbluray, cdda) | Yes | DVD and Blu-ray through libdvdnav/libbluray builds; menus are limited | Write it ourselves |
| SSA/ASS subtitles (libass) | Yes | Yes | Yes, best in class | Integrate libass ourselves |
| Designed filters (EQ, compressor, spatializer, stereo widener, video adjust, crop, deinterlace) | Every panel maps to an existing module | Same | Most, through FFmpeg filters | Through libavfilter, wired ourselves |
| HDR tone-mapping | Only in VLC's own OpenGL/libplacebo outputs, **not** through `vmem` (see limits) | libplacebo in its GPU outputs | libplacebo (excellent), but only through the OpenGL render API | Ours to write |
| Recording, snapshots, chapters, thumbnails | Yes | Yes | Yes (thumbnails are slower) | Ours to write |
| Getting frames to the host | `vmem` CPU callbacks (always one CPU copy) | D3D11/OpenGL/Metal output callbacks, no copy | Render API offers OpenGL and software only | Full control |
| License | LGPL-2.1+, fine with dynamic linking | Same | LGPL build possible (`-Dgpl=false`), GPL by default | LGPL build possible |
| Redistributable size | 82 MB on disk, 32 MB compressed (macOS arm64, 340 plugins) | Similar | About 30–60 MB with FFmpeg | About 20–40 MB |
| Rust bindings | Old (`vlc-rs`); we keep our own small run-time-loaded FFI (`libvlc.rs`, about 20 calls) | None | `libmpv2` is maintained | `ffmpeg-next`, `rsmpeg` |

**Why libVLC.** It is the only option where every designed panel (EQ, effects, SMB and UPnP
browsing, discs, recording, streaming, casting) maps to code that already exists. libmpv is
the strongest alternative: it has better HDR and subtitles, but no SMB or UPnP, and its
render API does not reach Metal or Direct3D. FFmpeg alone means writing a player.

## S1.1.2 — Presentation paths, measured

**Machine:** Apple M1 (8 CPU and 7 GPU cores, 16 GB), built-in 2560×1600 Retina display
at 60 Hz, macOS 27.0.1. **Setup:** libVLC 3.0.23 (official arm64 build), release build, a
1280×720 window with a translucent GPUI control bar drawn over the video. The spike moves the
mouse over a hover button every 100 ms through GPUI's event dispatch.

**Definitions**
- **Dropped:** frames libVLC dropped as late, plus frames we received but replaced before
  GPUI drew them, as a share of the frames libVLC offered.
- **CPU:** the whole process, decoder threads included; 100% = one core.
- **Paint:** main-thread time spent painting the video element, which includes the atlas
  upload on path (a).
- **Input→paint:** time from a synthetic mouse move to the next paint. It does not include
  the OS input queue.

| File (60 s) | Path | Shown fps | Dropped | CPU | Peak RSS | Paint p50/p95 | Input→paint p50/p95/max |
|---|---|---|---|---|---|---|---|
| 1080p60 H.264 | (a) CPU | 59.9 | 0.16% | 45% | 166 MB | 2.8/3.6 ms | 10.8/17.0/18.0 ms |
| 1080p60 H.264 | (b) surface | 59.9 | 0.16% | 24% | 132 MB | 0.0/0.0 ms | 8.7/16.3/16.6 ms |
| 2160p30 H.264 | (a) CPU | 30.0 | 0.05% | 41% | 402 MB | 6.1/6.8 ms | 11.2/22.6/24.0 ms |
| 2160p30 H.264 | (b) surface | 30.0 | 0.05% | 17% | 265 MB | 0.0/0.0 ms | 8.8/16.5/17.1 ms |
| **2160p60 HEVC 10-bit** | (a) CPU | 59.7 | **0.45%** ✓ | 105% | 930 MB | 5.7/6.2 ms | 11.8/16.7/23.9 ms |
| **2160p60 HEVC 10-bit** | (b) surface | 60.0 | **0.00%** ✓ | 48% | 788 MB | 0.0/0.0 ms | 8.4/16.2/16.6 ms |

**Acceptance (macOS):** path (b) plays the 4K60 sample for 60 s with 0.00% dropped frames.
The overlay's input→paint stays under 16.6 ms at p95 (one 60 Hz frame). This **passes**.
Path (a) passes too, at 0.45% dropped, but uses twice the CPU and has a 1-frame-longer
input→paint p95 at 4K30. Its rows were re-measured after it started converting NV12 to BGRA
itself (see the colour check). Before that, libVLC did the conversion, and path (a) dropped
4.16% at 4K60 with 128% CPU, and once stalled input for 892 ms at 4K30. The conversion
takes about 2.7 ms per 4K frame on one core (`yuvutils-rs`, NEON). One 1080p60 run, not in
the table, dropped 28%: nothing was painted for 14 s, which is what happens when the window
is covered. The two repeats dropped 0.19% and 0.16%.

**Paths (c) and (d)** were not prototyped. Path (c) is ruled out by the airspace problem
(decision 4). Path (d) needs GPUI changes, estimated below.

**Windows and Linux:** not measured yet; nothing in this checkout can run there. The spike
builds on both. Path (a) is the only path available there. Its macOS numbers pass 4K60
with little headroom, so slower CPUs may not.

### Path (d) cost estimate (GPUI change)

The surface pipeline already exists in GPUI's Metal renderer: two plane textures, one
YCbCr→RGB shader. `gpui_wgpu` (Linux, and Windows if it moves to wgpu) has the bind-group
plumbing for surfaces but deliberately skips them as macOS-only. Adding an NV12/P010 surface
source backed by a wgpu texture we upload into (or import as a D3D11 or dmabuf texture
later) is roughly 400–800 lines across `gpui` (the `SurfaceSource` variant),
`gpui_wgpu` (pipeline and shader) and `gpui_windows`. Upstream is active but breaks API often
(S0.8.2), so carrying it as a patch costs a rebase on every GPUI bump. Try to upstream it.

## S1.1.3 — Test corpus results (10 s each)

`examples/video_spike/make_test_media.sh` generates every file from FFmpeg test sources
(nothing copyrighted). `examples/video_spike/measure.sh` reruns the whole matrix, and
`examples/video_spike/screenshot.sh` captures the spike's window, converted to sRGB, for
the pixel checks below.

| File | (a) CPU | (b) surface | Notes |
|---|---|---|---|
| 8K HEVC (7680×4320, 30 fps) | **25% dropped**, 173% CPU, 2.1 GB RSS | 0.36%, 27% CPU | Path (a) cannot sustain 8K: painting (the atlas upload) takes 36 ms per frame. Under the 8192 px limit, so no downscale. |
| HDR10 (PQ, BT.2020, 10-bit) | 0% | 0% | Plays, but **not tone-mapped** (see limits). |
| HLG (BT.2020, 10-bit) | 0% | 0% | Same. |
| Dolby Vision profile 5 | — | — | Not generated: FFmpeg cannot encode it. Needs a real sample (S9.8.1). |
| VFR phone video, 90° rotation | **no video** | **no video** | libVLC 3 cannot rotate hardware frames (see limits). With software decoding: 1.5% / 0.37%. |
| Anamorphic DVD (720×480, SAR 32:27) | 0% | 0% | Shape is found only after playback starts (MPEG-PS), then shown at 16:9. |
| Interlaced 1080i H.264 (TS) | 0% | 0% | VideoToolbox refused it, so libVLC decoded in software. Deinterlaced on both paths (see screenshot checks). |
| Odd size (1919×1079, 4:2:0) | 0.71% | 0.35% | Plays. Edges are clean on both paths (see screenshot checks). |
| 240 fps (720p) | 75% "dropped" | 75% "dropped" | Expected: a 60 Hz display shows 60 of 240. Count these as display-limited, not dropped. |
| Audio only (FLAC) | OK | OK | No video output is created. |
| Single frame (PNG) | OK | OK | libVLC plays an image as a 10 s still. |

### Screenshot checks (macOS)

Each check plays a still or synthetic picture whose correct pixels are known, captures the
window, and compares 10×10-pixel patch averages. The references are computed from the
decoded YCbCr values with the standard formulas, not from another player.

**Colour** (`bars-709.mp4`: SMPTE HD bars, BT.709 limited range). Each path's capture was
fitted against three conversions; the number is the worst patch's error in 8-bit levels.

| Path | BT.709 limited (correct) | BT.601 limited | BT.601 full |
|---|---|---|---|
| (a) CPU, VideoToolbox decode | 32 | **2** | 20 |
| (a) CPU, software decode | 32 | **2** | 20 |
| (b) surface | 26 | 20 | **2** |
| (a) CPU, **converting NV12 ourselves** | **3** | 31 | 28 |
| (b) surface, **after the GPUI fix** | **2** | 32 | 26 |

- **Path (b)** showed black at 16–18 instead of 0, and 100% white at 235 instead of 255.
  Saturated colours were off by up to 26 levels (75% green showed (40, 241, 23) instead of
  (14, 223, 5)). GPUI's surface shader read video-range BT.709 as full-range BT.601.
  **Fixed** in our Zed fork (see limit 4). After the fix, HD bars are within 2 levels of
  BT.709, and SD bars (`bars-601-sd.mp4`, 720×480) are within 2 levels of BT.601 (30 off
  if read as BT.709).
- **Path (a)** had the range right (black 0, white 255, greys exact), but libVLC 3's
  conversion to BGRA uses **BT.601 for HD video**, ignoring the BT.709 tag. Saturated colours
  were off by up to 32 levels; neutral tones were exact. **Fixed** in the spike: path (a) now
  asks libVLC for NV12 and converts it to BGRA itself with `yuvutils-rs`, choosing the matrix
  like path (b). HD bars are within 3 levels of BT.709, and SD bars within 2 of BT.601.

**Odd-size edges** (`edges-1919x1079.mkv`: a 1-pixel red frame on grey, FFV1 4:2:0). On
both paths, the red frame reaches the outermost pixel on all four sides. There are no green
or black lines and no missing row or column. The centre is neutral: 128 on path (a), and
126 on path (b) (the range error). Path (a) had a 2–3 pixel cyan halo inside the red line,
from libVLC's bicubic chroma upsampling (swscale), normal for 4:2:0. Since path (a) converts
NV12 itself, the halo is gone: the red line fades straight into the grey (centre 129).

**Deinterlacing** (`1080i-motion.ts`: 59.94p motion woven into 29.97i fields). libVLC's
automatic mode detects the interlaced stream and inserts its `x` deinterlacer on both paths.
Combing score: adjacent-row difference minus the difference two rows apart, over a moving
band (0 means no combing). It is 5.11 on the raw frame, −0.37 after FFmpeg's yadif,
−0.15 on path (b) and −0.04 on path (a). Choosing a better method (yadif2x, bob) is a
quality setting for later.

**Not checked:** HDR. The corpus's HDR10 and HLG files are SDR test cards *tagged* as PQ
and HLG, so they have no correct appearance to compare with. That check needs real HDR
samples (S9.8.1).

## S1.1.4 — Shipping the runtime

- **macOS:** ship `libvlc.dylib`, `libvlccore.dylib` and `plugins/` from the official arm64
  and x86_64 builds inside `Contents/Frameworks` (or `Contents/MacOS/lib`). That is 82 MB
  for one architecture, about 160 MB universal (`lipo` the dylibs). Set `VLC_PLUGIN_PATH`
  before `libvlc_new`, and sign every dylib for notarization.
- **Windows:** ship `libvlc.dll`, `libvlccore.dll` and `plugins/` next to the executable,
  from the official 64-bit ZIP. Expect a similar size.
- **Linux:** depend on the distribution's `libvlc5` / `vlc-plugin-base` for `.deb`/`.rpm`.
  Flatpak and AppImage bundle the VideoLAN runtime.
- **Copy plugins with their modification times** (`ditto`, `cp -p`), or regenerate
  `plugins.dat` with `vlc-cache-gen`. libVLC rejects a plugin cache whose file times
  changed, then scans all 340 plugins at every start and prints one error per plugin.
- **Strip unneeded plugins.** The VLC.app build includes `macosx`, `osx_notifications`
  (wants Growl.framework), Sparkle-linked UI, `lua` and others that only fail to load in
  our process. Removing them saves size and log noise; the exact list is S9.4.4.
- **Load libVLC at run time** (`libloading`), as the spike does. CI and contributors then
  build without it, and a missing runtime becomes a clear error instead of a launch crash.

## libVLC 4 spike on Windows (2026-11-30)

**Why:** on Windows the app (libVLC 3.0.24, path (a)) holds 1.75 GB while playing a 4K HDR10
film and 3 GB once the seek preview has opened, where the official VLC 3 holds 431 MB. A scan
of the process found 45–48 decoded 4K 10-bit pictures of 24 MB each: with `vmem`, libVLC 3
keeps its decoder's picture pool in CPU memory even when the GPU decodes. Path (d) would not
remove that pool; only a GPU output does. The spike checks whether libVLC 4's does, inside GPUI.

**Prototype:** [`examples/libvlc4_spike`](../../examples/libvlc4_spike/main.rs). libVLC 4
renders through `libvlc_video_set_output_callbacks` (Direct3D 11) with a device the spike
creates, into a texture shared by NT handle; GPUI opens the handle on its own device and
draws it under its own elements. It needs one GPUI change, `Window::paint_shared_texture`
(137 lines in `gpui/src/scene.rs`, `gpui/src/window.rs` and
`gpui_windows/src/directx_renderer.rs`; it reuses the polychrome sprite pipeline, so no new
shader). That change is commit `acc5918b` on the fork's `gpui-windows-shared-texture` branch,
which `Cargo.toml` now pins.

**Machine:** Intel Core i7-12700K (20 threads), 32 GB, GeForce RTX 3060 Ti (driver
32.0.16.1714), 2560×1440 display at 59.94 Hz and 100% scale, Windows 11 Pro 26200. libVLC
`4.0.0-dev` nightly `a75e766d` (`nightly-win64-llvm`, 2026-11-29). Release builds.
**Memory** is private bytes; **CPU** is cores kept busy by the whole process.

| File | Player | Shown fps | Late / lost | CPU | Memory |
|---|---|---|---|---|---|
| 4K HDR10 film (HEVC 10-bit, 24 fps, 60 Mbit/s) | App, libVLC 3, tone mapping on | — | — | 7.8 | 1,780 MB; 3,050 MB with the seek preview open |
| Same | App, libVLC 3, HDR off (GPU decoding) | — | — | 2.2 | 1,740 MB |
| Same | Official VLC 3.0.24 | — | — | 0.3 | 431 MB |
| Same, 60 s | **Spike, libVLC 4**, 2560×1380 | 23.8 | 0 / 0 | 0.32 | **705 MB** |
| 2160p60 HEVC 10-bit (synthetic, 36 s) | **Spike, libVLC 4**, 2560×1380 | 60.0 | 3.5–5.9% / 0 | 0.22 | **429 MB** |

**What works**
- **No picture reaches CPU memory.** The GPU decodes (`d3d11va`) and libVLC draws into our
  texture. The 24 MB picture pool and the 31 MB BGRA copies are gone; what remains is about
  forty 11–15 MB buffers of libVLC's own.
- **HDR is tone-mapped by libVLC**, on the GPU: the spike answers `update_output` with sRGB
  BT.709 and libVLC converts PQ BT.2020 to it. The film looks right (not washed out); it was
  not compared with a reference. `engine/hdr/` and its software decoding are not needed here.
- **GPUI draws over the video and gets its input.** A translucent bar blends over the picture
  and its button counts clicks. No child window, so no airspace problem (decision 4 stands).
- **Subtitles over hardware frames** are drawn by libVLC (limit 10 goes away).
- libVLC letterboxes and scales to the size the window reports, in device pixels.

**What it takes**
- **The two devices' work is not ordered.** Rendering straight into one shared texture showed
  a block of garbage (the texture's memory tile at x ≥ 2048) in 11 of 24 captures at
  2560×1380: GPUI sampled the texture while libVLC was drawing the next picture. The spike
  renders into three textures in turn and shows one only after an event query says the GPU
  finished it; 0 of 40 captures then show the defect. The wait costs libVLC's video thread
  0.8 ms per picture on average, 4.9 ms at most.
- **The API is not the one we call.** In this nightly events are a callback struct given to
  `libvlc_media_player_new` (there is no `libvlc_events.h`), media are created without an
  instance, tracks come as track lists, stopping is asynchronous and times are microseconds.
  Most of `src/engine/libvlc/` is touched, and a later nightly may change it again: pin one
  build and check its headers on every update.

**Not answered yet**
- Sound: libVLC logged `too low audio sample frequency (0)` once at the start of the film
  (Dolby TrueHD), and nobody listened to the run.
- 3.5–5.9% of the 2160p60 pictures were shown late (none lost) on the 59.94 Hz display; the
  cause was not looked for.
- Tone-mapping quality against the app's own, HDR passed through to an HDR display, and
  Dolby Vision.
- What the engine does with CPU pictures today: snapshots (S8.4), the seek preview and
  thumbnails, video filters, rotation, and the visualizers.
- Device loss, a second GPU (the devices must share an adapter), and what libVLC renders
  while the window is hidden.
- macOS and Linux: libVLC 4's OpenGL and Metal outputs, and GPUI's side of them.

**Proposed change to decision 1** (not decided): move to a pinned libVLC 4 nightly on Windows
first, behind the backend trait, instead of waiting for the stable release.

## Decoding threads on Windows with libVLC 3 (2026-11-30)

Until then, what the app holds on Windows is libVLC 3's software decoder. Two facts set it:

- **The GPU never decodes there.** `libvlc_video_set_callbacks` sets `avcodec-hw` to `none` on
  the player, which turns the Windows decoders (`d3d11va`, `dxva2`) off; the log shows libVLC
  finding `d3d11va` and then refusing it. The hardware decoding setting changes nothing on
  Windows. (macOS is not affected: VideoToolbox is a decoder module of its own.)
- **Each decoding thread keeps about two decoded pictures**, in CPU memory with `vmem`: 55 MB a
  thread at 4K. Left alone, libVLC uses the cores plus one, up to 6, and up to 10 for HEVC.

`video_spike` (path (a)), 20 s per run, same machine; memory is the peak working set:

| Threads | 4K HDR10 film, 24 fps, 60 Mbit/s | 2160p60 HEVC 10-bit, 30 Mbit/s |
|---|---|---|
| 1 | 20.8% dropped, 546 MB | 63.2% dropped, 534 MB |
| 2 | 0%, 909 MB | 0%, 903 MB |
| 4 | 0%, 1,071 MB | 0%, 1,047 MB |
| 6 | 0%, 1,172 MB | 0%, 1,164 MB |
| 8 | 0%, 1,258 MB | 0.08%, 1,300 MB |
| 10 (libVLC's choice for HEVC) | 0%, 1,284 MB | 0.08%, 1,412 MB |
| 16 | 0%, 1,393 MB | 0.25%, 1,810 MB |

**Done:** left to the app ("Decoding threads" at 0), video decodes on the cores plus one, up to
**6** for every codec, HEVC included (`engine/libvlc/system_options.rs`). The seek preview's
and the thumbnailer's decoders get **2**: they decode single pictures, not in real time. In
the app, the 4K film went from 1,780 MB to 1,475 MB playing, and from 3,050 MB to 2,278 MB
with the seek preview open. A slow computer with many cores may want more threads for 4K HEVC;
this computer plays both files on 2, which holds 1,248 MB.

**Also done: the seek preview decodes nothing at hover.** The second decoder that answered
each hover stayed open for as long as the media played, paused but holding its decoded
pictures: the 800 MB between 1,475 MB and 2,278 MB above. Streaming services and IINA don't
decode at hover; they show pictures made ahead of time. The app now does the same
(`engine/preview/strip.rs`): when a local video loads, a job makes up to 240 pictures of it in
the background with the thumbnailer's grabber, the seek bar shows the nearest one, and the
finished strip is cached. The preview decoder and its code are gone. With the 4K film in a
1280×800 window:

| | Committed (private) | In use (working set) |
|---|---|---|
| While the strip is made, the first 116 s of a file never played before | 2,321–2,340 MB | 1,466–1,508 MB |
| After that, hovering or not | 1,490–1,560 MB | 1,170–1,260 MB |
| A file whose strip is cached, hovering | 1,488–1,515 MB | 1,170–1,205 MB |

The grabber commits a 4K decoder's whole picture pool but touches little of it, as each grab
stops at its first picture: 800 MB committed, about 250 MB in use. The strip is 2.5 MB on
disk. A 70-second 1080p60 file's strip (140 exact pictures) took 29 s. One keyframe picture of
the 4K film costs libVLC about 0.47 s, an exact one about 0.8 s. A first version made the
strip on the first hover and kept the decoder for the gaps; with both running it committed
3,100 MB, so the decoder went and the strip starts at once.

**Not done**
- **The GPU decoder through a media option.** `:avcodec-hw=d3d11va` on the media wins over the
  player's `none`, and libVLC then decodes on the GPU and copies each picture back: 612 MB
  for the 2160p60 file instead of 1,412 MB. But that copy and the conversion after it run on
  one thread, at about 41 pictures a second for 4K 10-bit, so the file dropped 31%. It would
  suit 4K at 30 fps and below, and it would bring Windows the subtitle and rotation limits
  macOS has (10 and 3). libVLC 4 removes the question.

**What still plays:** [`docs/format-support-windows.md`](../format-support-windows.md) plays 146
synthetic files (containers, codecs, sizes up to 8K, audio formats, subtitles, stills) in the
app, in libVLC 3 on 6 threads and in the libVLC 4 spike: 143, 143 and 145 pass. The three
the app misses (JPEG XL, WebP stills, H.266/VVC) are missing from libVLC 3.0.24 itself.

## Known limits and what each later story must do

1. **`vmem` proposes the coded size, not the visible one.** For example, 1920×**1088** for
   1080p H.264, and 1920×1090 for the 1080i sample. Answering with the visible size makes
   libVLC crop for free: its `cvpx` converter copies only the visible rows, with no
   swscale. So the engine must know the visible size **before** playback (parse the track
   first). If it learns the size only later (MPEG-TS and MPEG-PS report it once decoding
   starts), it must restart the video output or crop in the presenter. Otherwise the
   padding rows show. → S1.2, S1.4.1.
2. **Anamorphic pixels:** answer `vmem` with square-pixel display sizes (libVLC scales), or
   stretch the element to the display aspect when the shape arrives late. The spike does
   both. → S1.4.1.
3. **Rotation:** libVLC 3's `transform` filter rotates only planar YUV in software. With
   VideoToolbox (CVPN) or NV12 output, video output creation fails and no picture appears.
   GPUI's `img` and `surface` cannot rotate either. Until a GPU path exists: when the track
   says 90° or 270°, open with software decoding (`--codec=avcodec --avcodec-hw=none`),
   which costs CPU (41–52% at 1080p30 here). → S1.4.1. libVLC 4 or path (d) removes this.
4. **Colour.** Path (b) is **fixed**. GPUI hard-coded a full-range BT.601 surface shader
   and accepted only '420f' buffers. Our fork (`github.com/ItayKarp/zed`, branch
   `gpui-surface-colour`, one commit on upstream 2f808b3c) accepts '420v' too and converts
   with each buffer's `kCVImageBufferYCbCrMatrixKey` (BT.601, BT.709 or BT.2020). All GPUI
   dependencies point at that commit. The spike now writes '420v' buffers tagged BT.709 for
   pictures larger than 1024×576 and BT.601 otherwise, because libVLC 3 does not report a
   track's matrix; S1.4 should read the real tag where the container has one. The same patch,
   rebased on Zed's main, is on the fork's `gpui-surface-ycbcr` branch, ready to propose
   upstream so the fork can go. Path (a) is **fixed** too: libVLC 3 converts to BGRA with
   BT.601 only, so path (a) now asks for NV12 and converts with the same matrix choice
   (`yuvutils-rs`, SIMD on every target). → S1.4.
5. **HDR:** through `vmem`, libVLC converts 10-bit PQ or HLG to 8-bit NV12 or BGRA **without
   tone-mapping**, so HDR looks washed out on SDR displays. Real HDR needs a GPU path
   (libVLC 4 with libplacebo, or our own tone-mapping shader in a path (d) primitive).
   → S7 HDR story.
   **Handled in S7.5** on the CPU: the sink asks for planar 10-bit (`I0AL`, software decoding
   only) and tone-maps each picture to SDR itself (`engine/hdr/`). Passing HDR through to an
   HDR display still needs a GPU path.
6. **Copies:** VideoToolbox decodes into a `CVPixelBuffer`, libVLC's `cvpx` converter copies
   it to NV12, and `vmem` copies it again into our buffer. That is two CPU copies per frame
   (unified memory keeps them cheap on Apple silicon). libVLC 4's output callbacks could
   hand the decoder's buffer straight to `surface()`.
7. **Path (a) memory:** each frame becomes a new `RenderImage` and atlas texture, and must be
   freed with `Window::drop_image`, or the atlas grows without bound. Peak RSS still
   reached 933 MB at 4K60 and 2.1 GB at 8K.
8. **Threading:** the `vmem` callbacks run serialized on libVLC's video-output thread (lock,
   copy, unlock, display). Frames reach GPUI through a one-frame mailbox that wakes the
   window. The spike calls the blocking `libvlc_media_parse` on the UI thread; the engine
   must use `libvlc_media_parse_with_options` asynchronously. → S1.2.4.
9. **Display-limited frame rates:** on a 60 Hz display, sources above 60 fps lose frames by
   design. Counting those as drops would hide real problems, so report them apart. → S1.2.

10. **Subtitles over hardware frames:** libVLC 3 blends subtitles onto the decoded picture
    and has no routine for hardware frames (`YUVA -> CVPN`), so with VideoToolbox no subtitle
    appears on either path, and filters don't help (the blend comes first). Software decoding
    draws them. → S1.6: media opens in hardware; once a subtitle shows, the worker reopens it
    in software at the same position (`engine/libvlc/decoding.rs`). Rotated media, already in
    software, now keeps its subtitle decoder (`--codec=avcodec,any`, not `avcodec,none`).
    libVLC 4 or path (d) removes this.

**Status after S1.4:** limits 1–3 are handled. The engine parses local files before playing
and answers `vmem` with the display size. MPEG-PS/TS shapes are re-read once decoding reveals
them. Rotated tracks are decoded in software. Limit 7 is handled by `Frame::release`. Limit 4
(colour) is still open.

## Remaining work before accepting

- [ ] Run `measure.sh` on Windows (path a) and Linux X11 and Wayland (path a), and fill in
      the table. Needs a libVLC there: `--libvlc DIR` pointing at an unpacked VLC. Step-by-step
      for Windows: `examples/video_spike/WINDOWS.md`; for Linux:
      `examples/video_spike/LINUX.md`.
- [ ] Prototype path (d) on wgpu if path (a) fails 4K60 there. On macOS it passes with
      little headroom.
- [x] Screenshot check of colours, odd-size edges and deinterlacing on macOS (see the
      screenshot checks). HDR still needs real samples.
- [ ] The edge cases not exercised: remote desktop and GPU-less VMs, dual-GPU laptops, GPU
      device loss, and textures above 8192 px (the downscale logic is unit-tested only).

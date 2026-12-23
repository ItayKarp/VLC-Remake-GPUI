# Format support on Windows: the app on libVLC 3 and on libVLC 4, and the two spikes

- **Date:** 2026-11-30
- **Branch:** `libvlc4-spike` (ADR 0001 has the memory and CPU measurements); the app on libVLC 4
  was added the same day on `libvlc4-backend` (`docs/libvlc4-migration.md`, stage 2)
- **Question:** after the decoding-threads change, does the app still play the widest variety
  of files, and does the libVLC 4 path play as many?

## Result

146 synthetic files, each played for 3 seconds in three players.

| Player | Passed | Failed |
|---|---|---|
| The app (libVLC 3.0.24, 6 decoding threads) | **143 of 146** | JPEG XL still, WebP still, H.266/VVC video |
| libVLC 3 alone (`video_spike`, 6 threads) | **143 of 146** | The same three |
| libVLC 4 nightly (`libvlc4_spike`) | **145 of 146** | JPEG XL still |
| The app on libVLC 4 (the `engine/libvlc4` backend) | **146 of 147** | JPEG XL still |

- **Nothing was lost to the threads change.** Every file that fails in the app also fails in
  libVLC 3 on its own, and for a reason that has nothing to do with threads: libVLC 3.0.24 has
  no decoder for JPEG XL, WebP stills or H.266/VVC. The VVC file plays its sound without a
  picture.
- **libVLC 4 plays everything libVLC 3 does, plus WebP stills and H.266/VVC.**
- **The app on libVLC 4 plays what the libVLC 4 spike plays**, and its sound is counted now:
  every file with an audio track played audio buffers. Its run had 147 files: the folder also
  holds `hdr-hdr10-2160p.mkv`, which the first three players were not run on. Of 12,274
  pictures in the whole pass, libVLC counted 18 late and 15 lost, most of them one at the start
  of a file.
- **8K HEVC is too much for libVLC 3 on Windows whatever the threads.** `size-4320p-hevc.mkv`
  drops a third of its pictures on 6, 10 and 16 threads alike (32.3%, 33.2%, 32.5% over 7 s),
  while holding 2,673 MB, 3,256 MB and 3,452 MB. libVLC 4 shows it without trouble.

## What was tested

- **Machine:** Intel Core i7-12700K, 32 GB, GeForce RTX 3060 Ti, Windows 11 Pro 26200, the
  primary display 2560×1440 at 59.94 Hz. Release builds of this branch.
- **Files:** `examples/libvlc4_spike/formats/make_corpus.sh` makes them with ffmpeg 9.0.2 from
  a moving test card and a 440 Hz tone, 8 seconds each (stills: one picture). They cover 20
  containers, 42 video codec and pixel format combinations, sizes from 64×36 to 7680×4320,
  frame rates from 23.976 to 240 fps, interlaced, portrait, rotated, anamorphic and odd-sized
  pictures, HDR10 and HLG, 34 audio-only files, 11 audio codecs inside video, 4 subtitle
  formats and 6 still image formats.
- **Players:** `run_corpus.ps1` plays each file in
  - the app, with a fresh settings folder per file, so "Decoding threads" is at its default;
  - `video_spike`, libVLC 3.0.24 through the same `vmem` path with `--avcodec-threads=6`,
    which is what the app's default now passes;
  - `libvlc4_spike`, libVLC `4.0.0-dev` nightly `a75e766d`, rendering on the GPU;
  - the app again, on the same nightly through its `engine/libvlc4` backend
    (`RVLC_LIBVLC4_DIR`), with a fresh settings folder per file.
- **Passing:**
  - In the two spikes, libVLC's own counters decide: pictures shown above 0 for anything with
    video, audio buffers played above 0 for anything with sound.
  - The app on libVLC 3 has no such counters. It passes when it was still playing when its
    window was closed (`session.toml`), logged no playback failure and, for video and stills,
    opened a video output (its `vmem:` log line, whose picture format and size are in the
    table).
  - The app on libVLC 4 logs libVLC's counters when the media stops, so it is judged like the
    spikes, and must also have been playing when its window was closed without a logged
    failure.

## What this does not show

- **Nobody listened or looked.** A count of audio buffers says sound was sent to the output,
  not that it was right. A count of pictures says they were shown, not that the colours, the
  shape or the subtitles were right. For the app on libVLC 3, sound is not counted at all.
  (For the app on libVLC 4, the peak meter of its Windows audio session was read for four
  files: ADR 0001. A few of its files were looked at in screenshots: a 1080p file, the
  rotated one and the end of a file.)
- **Three seconds of each file.** No seeking, no end of file, no long playback.
- **Synthetic files only.** Real files are messier: damaged or truncated ones, odd muxers,
  camera and phone files, broadcast recordings.
- **Not in the corpus:** bitmap subtitles (PGS, DVD: ffmpeg cannot write them from text),
  Dolby Vision, DTS-HD and Atmos, VC-1, RealVideo and other codecs ffmpeg cannot encode,
  network streams, discs, protected media and playlists.
- **Windows only**, on one fast computer with one GPU.

## Things noticed on the way

- **The first pass was spoiled by my own doing.** I ran the unit tests while it ran, and seven
  files timed out in all three players at once. Run again on an idle machine, all seven
  played. The tables below are from a second full pass with nothing else running.
- **Dropped pictures in libVLC 3 that are not failures.** `rate-240.mp4` (41%) and
  `rate-120.mp4` (5%) are more pictures than a 59.94 Hz display can show.
  `video-theora.ogv` and `container-ogv.ogv` (5–7%) had pictures replaced before the window
  drew them, the same on 6, 10 and 16 threads. Values of 1–2.5% on a few files are the start
  of a 3-second run.
- **The app's video output is taller than the picture for some files:** 1280×738 for the
  1280×720 MPEG-TS files, 1920×1090 for the 1080i file, 640×368 for Theora and 640×384 for
  MPEG-1 and MPEG-2. Those are sizes with the codec's padding rows in them (ADR 0001, limit 1).
  I did not look at these on screen, so whether padding shows is not known. It is not from
  this branch: libVLC proposes those sizes.
- **libVLC 4 printed `too low audio sample frequency (0)`** at the start of the 4K film (Dolby
  TrueHD) in the spike's own runs. The corpus's TrueHD files counted audio buffers in both
  libVLC versions; the runner does not keep libVLC's messages, so whether it printed that
  for them too is not known.

- **The app on libVLC 4 froze on its first pass**, at `container-asf.asf`, the first file of the
  list that is decoded in software: a deadlock in the new backend between the window's thread
  and libVLC's video thread (`docs/libvlc4-migration.md`). It was fixed and the pass started
  again; the tables are from the pass after the fix.
- **Seven rows of that pass were disturbed and are from a second run.** Another copy of the app
  (another task's test, from the shared build folder) ran on the machine while six consecutive
  files were tested (`video-av1-10bit.mkv` to `video-flv1.flv`); their logs had no line saying
  libVLC 4 was in use, and the next file, `video-gif.gif`, did not close in 15 seconds. Why the
  other copy had that effect was not looked into. Each of the six passed when run again alone,
  and the GIF passed eight times out of eight. Those rows say "second run".
- **libVLC 4 describes the synthetic HDR files as BT.709.** The backend logs what libVLC says
  it renders from: 10-bit, transfer 5 (BT.709) and primaries 3 (BT.709) for all three HDR
  files, though ffmpeg tagged them PQ or HLG with BT.2020. Whether libVLC misses the tags or
  the files lack what it reads was not looked into.

## Run it again

```text
bash examples/libvlc4_spike/formats/make_corpus.sh target/format-corpus
cargo build --release --example video_spike --example libvlc4_spike
cargo build --release
powershell -ExecutionPolicy Bypass -File examples\libvlc4_spike\formats\run_corpus.ps1 `
    -Corpus target\format-corpus -Out results.tsv -App target\release\RedesignedVLC.exe `
    -LibVlc3 vendor\libvlc\windows-x64 -LibVlc4 vendor\libvlc4\windows-x64 `
    -Spike target\release\examples\libvlc4_spike.exe `
    -Spike3 target\release\examples\video_spike.exe
```

A player runs when its parameters are given: the app once per libVLC folder (`-LibVlc3`,
`-LibVlc4`), each spike with its executable. The app on libVLC 4 alone takes about ten minutes
and opens a window per file. Don't read the results file while the script runs: it appends to
it after every file, and a reader makes that fail.

## Every file

In the "App on libVLC 3" column, the brackets hold the picture format and size of its video
output. In the libVLC columns the numbers are libVLC's counters after 3 seconds. In the "App on
libVLC 4" column, the brackets hold the size libVLC first rendered at (the video's display
size, turned upright), and the numbers are libVLC's counters when the window was closed, 3 to
4 seconds in.

### Containers (20 files)

H.264 with AAC where the container takes them; otherwise the codecs it is used with. Passed: app on libVLC 3 20, libVLC 3 20, libVLC 4 20, app on libVLC 4 20.

| File | App on libVLC 3 | libVLC 3: pictures, dropped, audio buffers | libVLC 4: pictures, audio buffers | App on libVLC 4: pictures, late, lost, audio buffers |
|---|---|---|---|---|
| `container-3gp.3gp` | ok (BGRA 640x360) | ok: 87, 0%, 189 | ok: 98, 188 | ok (640x360): 108, 0, 0, 202 |
| `container-asf.asf` | ok (BGRA 1280x720) | ok: 88, 0%, 95 | ok: 103, 92 | ok (1280x720): 114, 1, 0, 102 |
| `container-avi.avi` | ok (BGRA 1280x720) | ok: 85, 0%, 165 | ok: 99, 165 | ok (1280x720): 110, 0, 0, 178 |
| `container-f4v.f4v` | ok (BGRA 1280x720) | ok: 82, 0%, 181 | ok: 100, 182 | ok (1280x720): 110, 0, 0, 195 |
| `container-flv.flv` | ok (BGRA 1280x720) | ok: 83, 0%, 182 | ok: 98, 182 | ok (1280x720): 115, 0, 0, 207 |
| `container-m2ts.m2ts` | ok (BGRA 1280x738) | ok: 66, 0%, 118 | ok: 87, 111 | ok (1280x720): 103, 0, 0, 132 |
| `container-m4v.m4v` | ok (BGRA 1280x720) | ok: 79, 0%, 177 | ok: 98, 192 | ok (1280x720): 112, 0, 0, 206 |
| `container-mkv.mkv` | ok (BGRA 1280x720) | ok: 81, 0%, 181 | ok: 99, 183 | ok (1280x720): 117, 0, 0, 207 |
| `container-mov.mov` | ok (BGRA 1280x720) | ok: 87, 0%, 189 | ok: 99, 193 | ok (1280x720): 115, 0, 0, 208 |
| `container-mp4.mp4` | ok (BGRA 1280x720) | ok: 87, 0%, 189 | ok: 99, 192 | ok (1280x720): 113, 0, 0, 210 |
| `container-mp4-faststart.mp4` | ok (BGRA 1280x720) | ok: 79, 0%, 176 | ok: 99, 193 | ok (1280x720): 113, 0, 0, 210 |
| `container-mp4-fragmented.mp4` | ok (BGRA 1280x720) | ok: 86, 0%, 188 | ok: 98, 188 | ok (1280x720): 106, 0, 0, 188 |
| `container-mpg.mpg` | ok (BGRA 720x480) | ok: 69, 0%, 145 | ok: 81, 144 | ok (720x480): 94, 0, 0, 167 |
| `container-mxf.mxf` | ok (BGRA 1280x720) | ok: 67, 0%, 96 | ok: 75, 103 | ok (1280x720): 87, 0, 0, 112 |
| `container-nut.nut` | ok (BGRA 1280x720) | ok: 81, 0%, 180 | ok: 97, 183 | ok (1280x720): 115, 0, 0, 206 |
| `container-ogv.ogv` | ok (BGRA 640x368) | ok: 86, 7.0%, 186 | ok: 90, 46 | ok (640x360): 77, 0, 0, 46 |
| `container-ts.ts` | ok (BGRA 1280x738) | ok: 66, 0%, 184 | ok: 87, 184 | ok (1280x720): 103, 0, 0, 200 |
| `container-vob.vob` | ok (BGRA 720x480) | ok: 69, 0%, 115 | ok: 83, 115 | ok (720x480): 88, 0, 0, 125 |
| `container-webm.webm` | ok (BGRA 1280x720) | ok: 83, 0%, 196 | ok: 94, 196 | ok (1280x720): 110, 1, 1, 224 |
| `container-wmv.wmv` | ok (BGRA 1280x720) | ok: 79, 0%, 88 | ok: 103, 92 | ok (1280x720): 112, 1, 0, 102 |

### Video codecs (42 files)

640×360 unless the codec fixes the size. Passed: app on libVLC 3 41, libVLC 3 41, libVLC 4 42, app on libVLC 4 42.

| File | App on libVLC 3 | libVLC 3: pictures, dropped, audio buffers | libVLC 4: pictures, audio buffers | App on libVLC 4: pictures, late, lost, audio buffers |
|---|---|---|---|---|
| `video-av1.mp4` | ok (BGRA 640x360) | ok: 79, 0%, 177 | ok: 91, 187 | ok (640x360): 98, 0, 0, 201 |
| `video-av1.webm` | ok (BGRA 640x360) | ok: 84, 0%, 198 | ok: 90, 198 | ok (640x360): 95, 0, 0, 212 |
| `video-av1-10bit.mkv` | ok (BGRA 640x360) | ok: 84, 0%, 198 | ok: 91, 196 | ok (640x360): 103, 0, 0, 225, second run |
| `video-cinepak.avi` | ok (BGRA 320x180) | ok: 43, 0%, 342 | ok: 45, 346 | ok (320x180): 51, 0, 0, 390, second run |
| `video-dnxhr-hq.mov` | ok (BGRA 1280x720) | ok: 87, 0%, 198 | ok: 90, 188 | ok (1280x720): 97, 0, 0, 211, second run |
| `video-dv.dv` | ok (BGRA 720x480) | ok: 87, 0%, 122 | ok: 90, 122 | ok (720x540): 94, 0, 0, 129, second run |
| `video-ffv1.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 184 | ok: 91, 184 | ok (640x360): 102, 0, 0, 209, second run |
| `video-flv1.flv` | ok (BGRA 640x360) | ok: 84, 0%, 152 | ok: 95, 151 | ok (640x360): 104, 0, 0, 172, second run |
| `video-gif.gif` | ok (BGRA 320x180) | ok: 57, 0%, 0 | ok: 46, 0 | ok (320x180): 48, 0, 0, 0, second run |
| `video-h263.3gp` | ok (BGRA 352x288) | ok: 87, 0%, 189 | ok: 90, 188 | ok (352x288): 93, 0, 0, 200 |
| `video-h264-422.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 183 | ok: 90, 183 | ok (640x360): 99, 0, 0, 208 |
| `video-h264-444.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 184 | ok: 89, 183 | ok (640x360): 100, 0, 0, 208 |
| `video-h264-baseline.mp4` | ok (BGRA 640x360) | ok: 79, 0%, 177 | ok: 99, 189 | ok (640x360): 110, 0, 0, 202 |
| `video-h264-high.mp4` | ok (BGRA 640x360) | ok: 87, 0%, 188 | ok: 97, 187 | ok (640x360): 99, 1, 0, 195 |
| `video-h264-high10.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 184 | ok: 89, 183 | ok (640x360): 99, 0, 0, 209 |
| `video-h264-lossless.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 183 | ok: 91, 184 | ok (640x360): 98, 0, 0, 208 |
| `video-h264-main.mp4` | ok (BGRA 640x360) | ok: 79, 0%, 177 | ok: 98, 187 | ok (640x360): 110, 0, 0, 201 |
| `video-hevc-422-10.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 183 | ok: 91, 184 | ok (640x360): 101, 0, 0, 209 |
| `video-hevc-444.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 183 | ok: 96, 185 | ok (640x360): 109, 0, 0, 208 |
| `video-hevc-main.mp4` | ok (BGRA 640x360) | ok: 87, 0%, 189 | ok: 96, 187 | ok (640x360): 103, 1, 0, 201 |
| `video-hevc-main10.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 183 | ok: 96, 183 | ok (640x360): 108, 0, 0, 209 |
| `video-hevc-main12.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 183 | ok: 91, 185 | ok (640x360): 100, 0, 0, 208 |
| `video-huffyuv.avi` | ok (BGRA 320x180) | ok: 88, 0%, 348 | ok: 90, 339 | ok (320x180): 94, 0, 0, 370 |
| `video-jpeg2000.mov` | ok (BGRA 320x180) | ok: 87, 0%, 191 | ok: 96, 200 | ok (320x180): 101, 0, 0, 211 |
| `video-mjpeg.avi` | ok (BGRA 640x360) | ok: 84, 0%, 341 | ok: 97, 341 | ok (640x360): 101, 0, 0, 370 |
| `video-mjpeg.mov` | ok (BGRA 640x360) | ok: 87, 0%, 191 | ok: 98, 200 | ok (640x360): 108, 0, 0, 223 |
| `video-mpeg1.mpg` | ok (BGRA 640x384) | ok: 69, 0%, 145 | ok: 83, 144 | ok (640x360): 97, 0, 0, 168 |
| `video-mpeg2.mpg` | ok (BGRA 640x384) | ok: 69, 0%, 145 | ok: 83, 144 | ok (640x360): 96, 0, 0, 168 |
| `video-mpeg2-422.mxf` | ok (BGRA 1280x720) | ok: 68, 0%, 97 | ok: 83, 102 | ok (1280x720): 87, 0, 0, 106 |
| `video-mpeg4-asp.mp4` | ok (BGRA 640x360) | ok: 79, 0%, 177 | ok: 88, 190 | ok (640x360): 94, 0, 0, 203 |
| `video-msmpeg4v3.avi` | ok (BGRA 640x360) | ok: 85, 0%, 165 | ok: 91, 167 | ok (640x360): 104, 0, 0, 188 |
| `video-prores-422.mov` | ok (BGRA 640x360) | ok: 79, 0%, 180 | ok: 90, 199 | ok (640x360): 94, 0, 0, 211 |
| `video-prores-4444.mov` | ok (BGRA 640x360) | ok: 87, 0%, 194 | ok: 89, 200 | ok (640x360): 94, 0, 0, 211 |
| `video-rawvideo.avi` | ok (BGRA 320x180) | ok: 85, 0%, 341 | ok: 89, 344 | ok (320x180): 101, 0, 0, 392 |
| `video-theora.ogv` | ok (BGRA 640x368) | ok: 86, 4.7%, 187 | ok: 90, 46 | ok (640x360): 77, 0, 0, 46 |
| `video-vp8.webm` | ok (BGRA 640x360) | ok: 84, 0%, 185 | ok: 88, 184 | ok (640x360): 99, 0, 0, 210 |
| `video-vp9.webm` | ok (BGRA 640x360) | ok: 84, 0%, 198 | ok: 93, 198 | ok (640x360): 106, 1, 1, 224 |
| `video-vp9-10bit.webm` | ok (BGRA 640x360) | ok: 84, 0%, 197 | ok: 93, 197 | ok (640x360): 108, 1, 1, 224 |
| `video-vp9-444.webm` | ok (BGRA 640x360) | ok: 84, 0%, 198 | ok: 94, 198 | ok (640x360): 106, 1, 1, 225 |
| `video-vvc.mkv` | **no picture** | **no picture**: 0, 0%, 182 | ok: 89, 231 | ok (640x360): 98, 0, 0, 256 |
| `video-wmv2.wmv` | ok (BGRA 640x360) | ok: 88, 0%, 95 | ok: 97, 92 | ok (640x360): 107, 1, 0, 102 |
| `video-xvid.avi` | ok (BGRA 640x360) | ok: 84, 0%, 165 | ok: 89, 163 | ok (640x360): 101, 0, 0, 186 |

### Picture sizes, frame rates and shapes (27 files)

From 64×36 to 8K, 23.976 to 240 fps, interlaced, portrait, rotated, anamorphic and odd sizes. Passed: app on libVLC 3 27, libVLC 3 27, libVLC 4 27, app on libVLC 4 27.

| File | App on libVLC 3 | libVLC 3: pictures, dropped, audio buffers | libVLC 4: pictures, audio buffers | App on libVLC 4: pictures, late, lost, audio buffers |
|---|---|---|---|---|
| `rate-120.mp4` | ok (BGRA 1280x720) | ok: 319, 4.7%, 182 | ok: 354, 199 | ok (1280x720): 391, 1, 1, 210 |
| `rate-23.976.mp4` | ok (BGRA 1280x720) | ok: 70, 0%, 189 | ok: 82, 191 | ok (1280x720): 89, 0, 0, 198 |
| `rate-240.mp4` | ok (BGRA 640x360) | ok: 685, 40.9%, 194 | ok: 444, 197 | ok (640x360): 758, 1, 4, 210 |
| `rate-25.mp4` | ok (BGRA 1280x720) | ok: 73, 0%, 190 | ok: 84, 193 | ok (1280x720): 98, 0, 0, 205 |
| `rate-50.mp4` | ok (BGRA 1280x720) | ok: 133, 0%, 178 | ok: 158, 197 | ok (1280x720): 162, 0, 0, 197 |
| `rate-59.94.mp4` | ok (BGRA 1280x720) | ok: 174, 0%, 190 | ok: 187, 194 | ok (1280x720): 191, 1, 0, 196 |
| `scan-1080i-h264.ts` | ok (BGRA 1920x1090) | ok: 66, 0%, 184 | ok: 149, 184 | ok (1920x1080): 168, 0, 2, 192 |
| `scan-480i-mpeg2.mpg` | ok (BGRA 720x480) | ok: 69, 0%, 145 | ok: 149, 144 | ok (720x480): 178, 1, 0, 167 |
| `size-1080p-h264.mp4` | ok (BGRA 1920x1080) | ok: 87, 0%, 189 | ok: 99, 193 | ok (1920x1080): 115, 0, 0, 204 |
| `size-1080p-h264-50mbit.mkv` | ok (BGRA 1920x1080) | ok: 81, 0%, 181 | ok: 102, 182 | ok (1920x1080): 120, 0, 0, 208 |
| `size-1080p-hevc.mp4` | ok (BGRA 1920x1080) | ok: 87, 2.3%, 189 | ok: 97, 192 | ok (1920x1080): 108, 0, 0, 206 |
| `size-1440p-h264.mp4` | ok (BGRA 2560x1440) | ok: 87, 1.1%, 190 | ok: 98, 194 | ok (2560x1440): 110, 0, 0, 207 |
| `size-2160p60-hevc10.mkv` | ok (BGRA 3840x2160) | ok: 162, 0%, 179 | ok: 183, 181 | ok (3840x2160): 209, 0, 0, 205 |
| `size-2160p-av1.mkv` | ok (BGRA 3840x2160) | ok: 84, 0%, 197 | ok: 90, 198 | ok (3840x2160): 97, 0, 0, 212 |
| `size-2160p-h264.mp4` | ok (BGRA 3840x2160) | ok: 87, 1.1%, 193 | ok: 96, 194 | ok (3840x2160): 110, 1, 0, 208 |
| `size-2160p-hevc10.mkv` | ok (BGRA 3840x2160) | ok: 81, 0%, 179 | ok: 97, 182 | ok (3840x2160): 115, 0, 0, 205 |
| `size-2160p-vp9.webm` | ok (BGRA 3840x2160) | ok: 82, 0%, 194 | ok: 93, 195 | ok (3840x2160): 110, 0, 0, 223 |
| `size-240p-h264.mp4` | ok (BGRA 426x240) | ok: 87, 0%, 189 | ok: 100, 189 | ok (426x240): 108, 0, 0, 201 |
| `size-4320p-hevc.mkv` | ok (BGRA 7680x4320) | ok: 52, 32.5%, 174 | ok: 82, 177 | ok (7680x4320): 92, 1, 1, 199 |
| `size-480p-h264.mp4` | ok (BGRA 854x480) | ok: 87, 0%, 189 | ok: 99, 189 | ok (854x480): 108, 0, 0, 202 |
| `size-720p-h264.mp4` | ok (BGRA 1280x720) | ok: 87, 0%, 189 | ok: 99, 194 | ok (1280x720): 113, 0, 0, 210 |
| `size-anamorphic-720x480.mkv` | ok (BGRA 853x480) | ok: 83, 0%, 183 | ok: 98, 184 | ok (853x480): 115, 0, 0, 209 |
| `size-odd-1919x1079.mkv` | ok (BGRA 1918x1078) | ok: 83, 0%, 183 | ok: 96, 183 | ok (1918x1078): 106, 0, 0, 207 |
| `size-portrait-1080x1920.mp4` | ok (BGRA 1080x1920) | ok: 87, 0%, 189 | ok: 100, 192 | ok (1080x1920): 116, 0, 0, 210 |
| `size-rotated-90.mp4` | ok (BGRA 720x1280) | ok: 87, 0%, 189 | ok: 97, 192 | ok (720x1280): 105, 0, 0, 197 |
| `size-tiny-64x36.mp4` | ok (BGRA 64x36) | ok: 79, 0%, 176 | ok: 98, 187 | ok (64x36): 108, 0, 0, 199 |
| `size-ultrawide-3440x1440.mp4` | ok (BGRA 3440x1440) | ok: 79, 2.5%, 176 | ok: 98, 194 | ok (3440x1440): 111, 0, 0, 208 |

### HDR (2 files)

HDR10 (PQ) and HLG, 10-bit HEVC with BT.2020 tags. Passed: app on libVLC 3 2, libVLC 3 2, libVLC 4 2, app on libVLC 4 3 (of 3: the folder also holds `hdr-hdr10-2160p.mkv`).

| File | App on libVLC 3 | libVLC 3: pictures, dropped, audio buffers | libVLC 4: pictures, audio buffers | App on libVLC 4: pictures, late, lost, audio buffers |
|---|---|---|---|---|
| `hdr-hdr10-1080p.mkv` | ok (I0AL 1920x1080) | ok: 83, 0%, 184 | ok: 98, 184 | ok (1920x1080): 115, 0, 0, 208 |
| `hdr-hlg-1080p.mkv` | ok (I0AL 1920x1080) | ok: 83, 0%, 183 | ok: 98, 184 | ok (1920x1080): 114, 0, 0, 208 |
| `hdr-hdr10-2160p.mkv` | not run | not run | not run | ok (3840x2160): 114, 0, 0, 204 |

### Audio codecs inside a video file (11 files)

H.264 video with each audio codec. Passed: app on libVLC 3 11, libVLC 3 11, libVLC 4 11, app on libVLC 4 11.

| File | App on libVLC 3 | libVLC 3: pictures, dropped, audio buffers | libVLC 4: pictures, audio buffers | App on libVLC 4: pictures, late, lost, audio buffers |
|---|---|---|---|---|
| `av-h264-ac3-51.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 122 | ok: 98, 122 | ok (640x360): 112, 1, 1, 139 |
| `av-h264-dts.mkv` | ok (BGRA 640x360) | ok: 85, 0%, 372 | ok: 98, 372 | ok (640x360): 109, 0, 0, 400 |
| `av-h264-eac3-51.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 122 | ok: 99, 123 | ok (640x360): 111, 1, 1, 138 |
| `av-h264-flac.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 184 | ok: 98, 187 | ok (640x360): 112, 0, 0, 210 |
| `av-h264-mp3.mkv` | ok (BGRA 640x360) | ok: 84, 0%, 164 | ok: 100, 164 | ok (640x360): 115, 0, 0, 186 |
| `av-h264-opus.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 196 | ok: 100, 198 | ok (640x360): 115, 1, 1, 224 |
| `av-h264-pcm.mov` | ok (BGRA 640x360) | ok: 87, 0%, 121 | ok: 99, 187 | ok (640x360): 110, 0, 0, 211 |
| `av-h264-truehd.mkv` | ok (BGRA 640x360) | ok: 86, 0%, 4757 | ok: 98, 4800 | ok (640x360): 110, 0, 0, 5120 |
| `av-h264-two-audio-tracks.mkv` | ok (BGRA 640x360) | ok: 81, 0%, 181 | ok: 98, 183 | ok (640x360): 115, 0, 0, 206 |
| `av-h264-vorbis.mkv` | ok (BGRA 640x360) | ok: 84, 0%, 185 | ok: 98, 186 | ok (640x360): 114, 0, 0, 210 |
| `av-video-only.mp4` | ok (BGRA 640x360) | ok: 87, 0%, 0 | ok: 99, 0 | ok (640x360): 102, 0, 0, 0 |

### Audio only (34 files)

Each codec in its usual file type, from 8 kHz mono to 192 kHz and 7.1. Passed: app on libVLC 3 34, libVLC 3 34, libVLC 4 34, app on libVLC 4 34.

| File | App on libVLC 3 | libVLC 3: pictures, dropped, audio buffers | libVLC 4: pictures, audio buffers | App on libVLC 4: pictures, late, lost, audio buffers |
|---|---|---|---|---|
| `audio-aac.aac` | ok | ok: 0, 0%, 176 | ok: 0, 176 | ok: 0, 0, 0, 187 |
| `audio-aac.m4a` | ok | ok: 0, 0%, 173 | ok: 0, 172 | ok: 0, 0, 0, 183 |
| `audio-aac-51.m4a` | ok | ok: 0, 0%, 175 | ok: 0, 187 | ok: 0, 0, 0, 199 |
| `audio-ac3.ac3` | ok | ok: 0, 0%, 123 | ok: 0, 124 | ok: 0, 0, 0, 139 |
| `audio-aiff.aiff` | ok | ok: 0, 0%, 42 | ok: 0, 42 | ok: 0, 0, 0, 45 |
| `audio-alac.m4a` | ok | ok: 0, 0%, 44 | ok: 0, 44 | ok: 0, 0, 0, 49 |
| `audio-amr.amr` | ok | ok: 0, 0%, 197 | ok: 0, 188 | ok: 0, 0, 0, 213 |
| `audio-au.au` | ok | ok: 0, 0%, 82 | ok: 0, 83 | ok: 0, 0, 0, 89 |
| `audio-caf.caf` | ok | ok: 0, 0%, 81 | ok: 0, 78 | ok: 0, 0, 0, 91 |
| `audio-dts.dts` | ok | ok: 0, 0%, 366 | ok: 0, 365 | ok: 0, 0, 0, 417 |
| `audio-eac3.eac3` | ok | ok: 0, 0%, 123 | ok: 0, 124 | ok: 0, 0, 0, 139 |
| `audio-flac-16-44.flac` | ok | ok: 0, 0%, 167 | ok: 0, 170 | ok: 0, 0, 0, 190 |
| `audio-flac-24-192.flac` | ok | ok: 0, 0%, 767 | ok: 0, 218 | ok: 0, 0, 0, 244 |
| `audio-flac-24-96.flac` | ok | ok: 0, 0%, 363 | ok: 0, 215 | ok: 0, 0, 0, 245 |
| `audio-flac-71.flac` | ok | ok: 0, 0%, 182 | ok: 0, 188 | ok: 0, 0, 0, 207 |
| `audio-mka.mka` | ok | ok: 0, 0%, 184 | ok: 0, 188 | ok: 0, 0, 0, 209 |
| `audio-mlp.mlp` | ok | ok: 0, 0%, 4868 | ok: 0, 4908 | ok: 0, 0, 0, 5200 |
| `audio-mp2.mp2` | ok | ok: 0, 0%, 166 | ok: 0, 167 | ok: 0, 0, 0, 190 |
| `audio-mp3.mp3` | ok | ok: 0, 0%, 154 | ok: 0, 155 | ok: 0, 0, 0, 166 |
| `audio-mp3-mono-22k.mp3` | ok | ok: 0, 0%, 145 | ok: 0, 155 | ok: 0, 0, 0, 165 |
| `audio-mp3-vbr.mp3` | ok | ok: 0, 0%, 154 | ok: 0, 156 | ok: 0, 0, 0, 156 |
| `audio-oga.oga` | ok | ok: 0, 0%, 140 | ok: 0, 307 | ok: 0, 0, 0, 307 |
| `audio-opus.opus` | ok | ok: 0, 0%, 192 | ok: 0, 200 | ok: 0, 0, 0, 200 |
| `audio-opus-51.opus` | ok | ok: 0, 0%, 193 | ok: 0, 200 | ok: 0, 0, 0, 200 |
| `audio-speex.spx` | ok | ok: 0, 0%, 195 | ok: 0, 199 | ok: 0, 0, 0, 199 |
| `audio-truehd.thd` | ok | ok: 0, 0%, 4878 | ok: 0, 4905 | ok: 0, 0, 0, 5322 |
| `audio-tta.tta` | ok | ok: 0, 0%, 3 | ok: 0, 4 | ok: 0, 0, 0, 5 |
| `audio-vorbis.ogg` | ok | ok: 0, 0%, 172 | ok: 0, 175 | ok: 0, 0, 0, 175 |
| `audio-wav-f32.wav` | ok | ok: 0, 0%, 82 | ok: 0, 83 | ok: 0, 0, 0, 90 |
| `audio-wavpack.wv` | ok | ok: 0, 0%, 168 | ok: 0, 169 | ok: 0, 0, 0, 191 |
| `audio-wav-s16.wav` | ok | ok: 0, 0%, 81 | ok: 0, 83 | ok: 0, 0, 0, 90 |
| `audio-wav-s24.wav` | ok | ok: 0, 0%, 78 | ok: 0, 82 | ok: 0, 0, 0, 90 |
| `audio-wav-u8-8k.wav` | ok | ok: 0, 0%, 80 | ok: 0, 82 | ok: 0, 0, 0, 90 |
| `audio-wma.wma` | ok | ok: 0, 0%, 87 | ok: 0, 87 | ok: 0, 0, 0, 93 |

### Subtitle tracks (4 files)

The file plays with the track present; whether the text is drawn was not checked here. Passed: app on libVLC 3 4, libVLC 3 4, libVLC 4 4, app on libVLC 4 4.

| File | App on libVLC 3 | libVLC 3: pictures, dropped, audio buffers | libVLC 4: pictures, audio buffers | App on libVLC 4: pictures, late, lost, audio buffers |
|---|---|---|---|---|
| `subs-ass.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 183 | ok: 98, 184 | ok (640x360): 112, 0, 0, 208 |
| `subs-mov-text.mp4` | ok (BGRA 640x360) | ok: 79, 0%, 177 | ok: 99, 188 | ok (640x360): 107, 0, 0, 201 |
| `subs-srt.mkv` | ok (BGRA 640x360) | ok: 83, 0%, 183 | ok: 98, 184 | ok (640x360): 114, 0, 0, 208 |
| `subs-webvtt.mkv` | ok (BGRA 640x360) | ok: 82, 0%, 182 | ok: 98, 183 | ok (640x360): 112, 0, 0, 207 |

### Still images (6 files)

Shown as a still picture. Passed: app on libVLC 3 4, libVLC 3 4, libVLC 4 5, app on libVLC 4 5.

| File | App on libVLC 3 | libVLC 3: pictures, dropped, audio buffers | libVLC 4: pictures, audio buffers | App on libVLC 4: pictures, late, lost, audio buffers |
|---|---|---|---|---|
| `image-bmp.bmp` | ok (BGRA 1280x720) | ok: 57, 0%, 0 | ok: 53, 0 | ok (1280x720): 64, 0, 0, 0 |
| `image-jpeg.jpg` | ok (BGRA 1280x720) | ok: 57, 0%, 0 | ok: 50, 0 | ok (1280x720): 65, 0, 0, 0 |
| `image-jxl.jxl` | **not playing** | **no picture**: 0, 0%, 0 | **no picture**: 0, 0 | FAIL (not playing) |
| `image-png.png` | ok (BGRA 1280x720) | ok: 58, 0%, 0 | ok: 54, 0 | ok (1280x720): 65, 0, 0, 0 |
| `image-tiff.tiff` | ok (BGRA 1280x720) | ok: 57, 0%, 0 | ok: 53, 0 | ok (1280x720): 67, 0, 0, 0 |
| `image-webp.webp` | **not playing** | **no picture**: 0, 0%, 0 | ok: 48, 0 | ok (1280x720): 67, 0, 0, 0 |

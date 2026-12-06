# Moving the Windows engine to libVLC 4

- **Started:** 2026-11-30
- **Why:** ADR 0001, "libVLC 4 spike on Windows". Through libVLC 3's `vmem` callbacks the app
  decodes in software and keeps the decoder's pictures in CPU memory. libVLC 4 decodes on the
  GPU and renders with Direct3D 11 into textures GPUI draws.
- **How:** a second backend, `src/engine/libvlc4/`, behind the same `Backend` trait as the
  libVLC 3 one. macOS and Linux stay on libVLC 3.
- **Runtime:** nightly `a75e766d` of 2026-11-29 (`vlc-4.0.0-dev-win64`, from
  `artifacts.videolan.org/vlc/nightly-win64-llvm`), unpacked in `vendor/libvlc4/windows-x64`
  (git-ignored). Its headers are `include/vlc/` of that commit on `code.videolan.org`.

## Status

| Stage | What | State |
|---|---|---|
| 1 | API map and this plan | done |
| 2 | Playback core in the app: video and audio play in the window | done |
| 3 | Transport parity | not started |
| 4 | Audio | not started |
| 5 | Pictures the app read from CPU memory | seek preview and thumbnails done |
| 6 | Video filters, rotation, HDR settings | not started |
| 7 | Visualizers | not started |
| 8 | Hardening and shipping | not started |

## Running it

A process holds one libVLC: both versions ship `libvlc.dll` and `libvlccore.dll`, Windows binds
a library's imports to a loaded module of the same name, and both read `VLC_PLUGIN_PATH`. So
the choice is made once, first thing in `main` (`engine::prepare_environment`,
`engine/libvlc4/runtime.rs`):

- libVLC 4 is used when its runtime is found and loads: `RVLC_LIBVLC4_DIR`, else a `libvlc4`
  folder beside the executable, else (debug builds) `vendor/libvlc4/windows-x64`.
- Found but unusable (a file missing, a symbol this build lacks): it is unloaded, the reason
  is logged, and the process plays through libVLC 3.
- `RVLC_LIBVLC=3` keeps libVLC 3 even where a libVLC 4 runtime is found.
- `RVLC_LIBVLC4_ARGS` adds libVLC arguments to the instance (`--verbose=2`), for measuring and
  debugging until stage 3 brings the settings' options over.
- The nightly's ZIP has no plugin cache (`plugins/plugins.dat`). Without one, libVLC loads all
  410 plugin libraries when the first instance of a process starts: 0.1 s with the files in
  memory, 8 s after a restart. With one it takes 20 ms. So the first instance in a runtime
  without a cache starts with `--reset-plugins-cache`, and libVLC writes it
  (`engine/libvlc4/start.rs`). A runtime in a folder the app can't write to stays without one:
  a packaged runtime must ship its cache (stage 8).
- The backend's worker thread starts libVLC and the Direct3D 11 device, so the window never
  waits for them; an open made meanwhile is carried out once they are up. When they can't
  start, every open fails with "VLC's playback engine couldn't be loaded".

**In a libVLC 4 process, everything that still needs libVLC 3 is unavailable**, through the
fallbacks those parts already have for a missing libVLC: tags and covers, queue lengths, the
waveform seek bar and the test tone. (The seek preview and library thumbnails have a libVLC 4
grabber, below.) And the commands
stages 3 to 7 cover are accepted and not carried out: delays, added subtitle and audio files,
audio devices and effects, the equalizer, filters, HDR modes and visualizers. Snapshots say
the picture can't be read back.

```text
cargo run --release                              # libVLC 4 when vendor/libvlc4 holds it (debug) or RVLC_LIBVLC4_DIR is set
cargo test engine::libvlc4                       # unit tests; no libVLC needed
cargo test engine::libvlc4 -- --ignored --test-threads 1   # with the runtime and target/spike-media
```

## What stage 2 built

- `api.rs`, `types.rs`: the symbols and structs, each resolved at load, with layout tests.
- `events.rs`: the callback table given to `libvlc_media_player_new`. Callbacks run with the
  player's lock held; they translate and send, and never call libVLC.
- `worker.rs`, `control.rs`, `query.rs`: the worker thread that owns the handles.
- `output.rs`, `d3d.rs`, `ring.rs`, `presenter.rs`, `render_size.rs`: the Direct3D 11 output.
- `fine_timer.rs`: 1 ms Windows timers while media plays.
- `recover.rs`: a lost Direct3D device is answered with a new media player on a new device.
- `src/video/texture.rs`, `Frame::Texture`: the picture is painted with
  `Window::paint_shared_texture`; the view's framing, drawn subtitles, docked card, video
  window and Picture in Picture are unchanged.

What libVLC 4 does differently from libVLC 3, as found:

- **Stopping is asynchronous, and events of the media before can arrive late.** An open stops
  the player, waits for `Stopped` (5 s at most), and only then publishes its generation. Ends
  and failures carry the generation they happened in.
- **The video output stays open when the player stops** and from one media to the next, at
  the size last reported. So the backend takes the picture off the screen itself on a stop,
  and keeps pictures off the screen that still have the shape of the video before
  (`RenderSize::fits`).
- **Without a size report libVLC renders at the video's own display size**, turned upright.
  The backend then reports the size the picture is shown at when that is smaller, in the
  video's shape, 150 ms after it stops changing.
- **Reporting a size waits for libVLC's video thread** to finish the picture it is rendering
  (`vout_ChangeDisplaySize` takes the display lock), and libVLC may answer by calling
  `update_output` on the reporting thread. So only the worker thread reports, never the
  window's, and under a lock no output callback takes. The first version reported from the
  window's thread under the lock `swap` also took, and froze the app on the first
  software-decoded file of the corpus.
- **The video output, and with it the Direct3D device, lives as long as the media player.**
  A new device needs a new player (`recover.rs`).
- **A picture counts as late when rendering it ends after its time, by any amount.** libVLC
  asks Windows for 5 ms timers and leaves itself 4 ms of margin; with 1 ms timers no picture
  was late (ADR 0001).
- The track list empties one track at a time while a media stops; the backend stops reading
  it once the media begins to stop.
- libVLC's counters (`libvlc_media_get_stats`) stay readable after the media ended. The
  backend logs them when a media stops (`libvlc4: shown=… late=… lost=… audio_played=…`);
  `examples/libvlc4_spike/formats/run_corpus.ps1 -LibVlc4` reads that line.

## API map

All 78 symbols `src/engine/libvlc/api.rs` resolves, against the nightly's headers.

| libVLC 3 (what the app calls) | libVLC 4 nightly `a75e766d` |
|---|---|
| `libvlc_event_attach/detach`, `*_event_manager` | Gone. `struct libvlc_media_player_cbs` (`version` 0 and 28 optional callbacks) given to `libvlc_media_player_new(instance, cbs, opaque)`; it must outlive the player |
| Events Opening, Playing, Paused, Stopped, EndReached, EncounteredError | `on_state_changed(libvlc_state_t)` and `on_media_stopping(media, reason)` with reason error, end of stream or user |
| Buffering (0–100), TimeChanged (ms), LengthChanged (ms) | `on_buffering_changed` (0–1), `on_position_changed(time µs, position)`, `on_length_changed(µs)` |
| SeekableChanged, PausableChanged | `on_capabilities_changed(old, new)`: bit flags |
| ESAdded, ESDeleted, ESSelected, Vout | `on_track_list_changed`, `on_track_selection_changed` (string ids), `on_vout_changed` |
| Corked, Uncorked, AudioDevice, MediaMetaChanged, TitleChanged | `on_cork_changed`, `on_audio_device_changed`, `on_media_meta_changed`, `on_titles_changed` |
| `libvlc_media_new_path/location(instance, …)` | The same without the instance |
| `libvlc_media_parse_with_options`, `libvlc_media_get_parsed_status` | `libvlc_parser_new`, `libvlc_parser_task_new_parse`, `libvlc_parser_submit`; the result arrives in `on_parsed` |
| `libvlc_media_tracks_get/release` | `libvlc_media_get_tracklist(media, type)`, `libvlc_media_tracklist_count/at/delete`; the track struct gains `psz_id`, `id_stable`, `psz_name`, `selected` |
| `libvlc_audio/video_get/set_track`, `libvlc_video_get/set_spu`, `*_track_description` | `libvlc_media_player_get_tracklist(mp, type, selected)`, `libvlc_media_player_select_track`, `libvlc_media_player_unselect_track_type` |
| `libvlc_media_player_stop` (blocks) | `libvlc_media_player_stop_async`; done when the state callback says Stopped |
| `set_time(ms)`, `set_position(float)`, `get_time` in ms | `set_time(µs, fast)`, `set_position(double, fast)`, `get_time` in µs |
| `libvlc_media_player_get_fps` and a seek back one frame | `libvlc_media_player_previous_frame`; `on_next_frame_status`, `on_prev_frame_status`; the frame rate is in the video track |
| `libvlc_audio_output_device_set(mp, module, id)` | `(mp, id)` |
| `libvlc_audio_set/get_channel` | `libvlc_audio_set_stereomode`, `libvlc_audio_set_mixmode` |
| `libvlc_dialog_set_callbacks` | The struct starts with `version`; errors moved to `libvlc_dialog_set_error_callback` |
| `libvlc_video_set_callbacks`, `libvlc_video_set_format_callbacks` (`vmem`) | Still there; not used. `libvlc_video_set_output_callbacks` with `libvlc_video_engine_d3d11` instead |
| libvlccore `vlc_list_children`, `vlc_list_release`, `input_GetItem`, `input_item_GetInfo` | Gone. `var_Create`, `var_SetChecked`, `var_GetChecked` remain. The video's colours come in `libvlc_video_render_cfg_t` |
| Unchanged | `libvlc_new/release/errmsg/get_version/free`, `libvlc_media_release/add_option/get_meta/slaves_add`, `libvlc_media_player_release/set_media/play/set_pause/next_frame/set_rate/add_slave`, the chapter descriptions (times now µs), volume, mute, both delays, `libvlc_audio_output_device_enum`, the whole equalizer, `libvlc_video_set_adjust_*`, `libvlc_dialog_post_action/dismiss` |

New and useful: `libvlc_parser_task_new_thumbnail` (one picture, no second player),
`libvlc_media_get_stats`, `libvlc_media_player_watch_time`.

## The stages to come

**Stage 3: transport parity.**
- Subtitle and audio files (`libvlc_media_player_add_slave`, `libvlc_media_slaves_add`), both
  delays, default-track marks, frame steps (`on_next_frame_status` reports `-EAGAIN` for the
  first step of playing media: check what the player then needs).
- Resume and start-paused: does a paused open show its first picture? `hold.rs` plays muted
  until `vmem` shows one; libVLC 4 may not need it.
- Media options (`:preferred-resolution`, `:menu-language`, subtitle encoding; fast seeking is
  already the `fast` argument of the seek calls).
- The instance arguments of `system_options.rs`, `subtitle_style.rs`, `audio.rs` and the
  user's startup options, each checked against this nightly: an unknown option fails
  `libvlc_new`. The retry by groups in `libvlc.rs` (`start_instance`) should be shared.
- The certificate dialog (`certificates.rs`: the callback struct gained `version`).
- The hardware-crash marker (`hardware.rs`) and a way to turn GPU decoding off.
- The output device list (the backend reports none yet: an empty list reads as "no audio
  device") moves to stage 4 with the rest of audio.

**Stage 4: audio.** Output devices and hot-plug (`libvlc_audio_output_device_enum`,
`on_audio_device_changed`), speaker setup (`libvlc_audio_set_mixmode` replaces the channel
workaround), stereo mode (`libvlc_audio_set_stereomode`), the equalizer (same API), the effect
chain (`audio-filter` and each filter's variables; every plugin is in the nightly, but how a
running output takes a new chain without `vlc_list_children` must be found), replay gain, the
normalizer, the test tone (a second player on the same instance, as today), cork.

**Stage 5: pictures the app read from CPU memory.**
- *Snapshots (S8.4):* copy the texture on screen to a staging texture on the backend's device,
  map it, and hand the BGRA bytes to `video/still.rs`. It stays the frame on screen, with
  libVLC's subtitles and tone mapping in it.
- *Seek preview and thumbnails:* **done** (`engine/libvlc4/thumbnail.rs`, a `FrameGrabber`
  that `engine::thumbnail::grabber` picks in a libVLC 4 process).
  - Single pictures come from `libvlc_parser_task_new_thumbnail` (size, seek time, fast or
    precise, RGBA out). It decodes on the CPU and opens the file for every picture: 0.1 s a
    picture at 1080p, 0.5 s on 2.5 cores for a 4K film. Its `hw_dec` flag changed neither.
  - What was found about it in the pinned nightly: requests made at once don't run faster
    (1.4 to 2 pictures a second whether 1, 4 or 8 are in flight, with any
    `max_thumbnailer_threads`), and a media option on the request (`:avcodec-threads=1` was
    tried) makes the thumbnailer ignore the seek and answer with the file's first picture.
  - So the many pictures of a preview strip come from a second, muted player that stays open
    on the file and decodes on the GPU (`scrub.rs`), read back from its shared texture
    (`readback.rs`). A fast seek takes 0.08 s but lands on a keyframe after the time, up to
    more than a keyframe distance late, so only strips with 10 s of slack use it (a film's);
    the rest use precise seeks, 0.2 to 0.3 s. A playing player drops the frame when decoding
    up to it runs late (4K at 60 frames a second beside the main player): the parser then
    makes that picture, and all of them after two misses in a row. A paused player with no
    audio often showed nothing after a seek, and smaller `file-caching` made jumps slower or
    pictureless.
  - Measured in the app with the main player on the same file: a 4K HDR10 film's 240
    pictures in 20 s on 0.5 cores (the parser alone: 124 s on 2.5), holding 970 MB of RAM and
    1,880 MB of video memory meanwhile, 460 MB and 1,095 MB after; a 70 s 1080p60 clip's 140
    exact pictures in 13 s (parser); a 40 s 4K60 clip's 81 in 45 s (the player missed, the
    parser made them).
- *Tags, covers and queue lengths:* `libvlc_parser_task_new_parse` behind `tags` and `lengths`;
  covers from `on_attachments_added`.
- *Waveform:* the nightly still has `sout` and `smem`; port the option string, or decode
  through `libvlc_audio_set_callbacks`.

**Stage 6: video filters, rotation, HDR settings.**
- A rotation stored in the file is already turned by libVLC on the GPU.
- The user's flip and rotate (S7.2): try answering `update_output` with another
  `orientation`; else libVLC's `transform` filter.
- Picture adjustments: `libvlc_video_set_adjust_*`.
- Sharpen, deband, grain and the colour filters run on CPU pictures; libVLC 4 downloads and
  uploads around them. Measure the cost.
- Deinterlacing: the Direct3D 11 deinterlacer.
- HDR: `engine/hdr/` (CPU tone mapping) is not used here; libVLC tone-maps to the sRGB the
  backend asks for. `HdrStatus` comes from `libvlc_video_render_cfg_t` and the HDR10 metadata
  callback; the forced modes and "off" map to what `update_output` answers. Passing HDR
  through needs GPUI to present an HDR swap chain.
- Not ported, because libVLC 4 has no need of them: the switch to software decoding for
  subtitles (`decoding.rs`), the reopen for filters (`reopen.rs`), holding for the first
  picture (`hold.rs`), the stream description poll (`stream_colour.rs`).

**Stage 7: visualizers.** The `visual` plugin opens a video output of its own. Check that it
arrives through the Direct3D 11 callbacks, then port `visualizer.rs`'s variables.

**Stage 8: hardening and shipping.**
- Device loss: stage 2 detects it and replaces the media player and the device. That was
  tested with a pretended loss only. A real graphics driver restart (Win+Ctrl+Shift+B) does
  not remove the device: playback stalls for a second or a few and goes on by itself. A
  removal proper needs `dxcap -forcetdr` and administrator rights (ADR 0001). The equalizer,
  devices and other settings of later stages must be told to the new player too
  (`recover.rs`, `PlayerSettings`).
- The adapter: GPUI should say which adapter it draws on, instead of both sides following the
  same rule.
- Machines without a Direct3D 11 GPU (remote desktop, virtual machines): the backend then
  fails to start, and nothing falls back to libVLC 3 within the process.
- Packaging the pinned nightly (size, licence texts, the `libvlc4` folder), CI smoke tests.
  The package must hold the plugin cache: run the nightly's `vlc-cache-gen plugins` on the
  files as they are installed, since the cache names each plugin's size and time (ADR 0001,
  S1.1.4).
- Removing libVLC 3 from the Windows build once stages 3 to 7 are done.

**Later.** macOS and Linux: libVLC 4's Metal and OpenGL outputs and GPUI's side of them.

## Moving to another nightly

libVLC 4 has no stable API. `LibVlc::load` refuses a build that lacks a symbol, but a changed
signature or struct goes unnoticed and corrupts memory. For every new nightly:

1. Diff `include/vlc/*.h` between the two commits.
2. Update `api.rs`, `types.rs` and the layout tests for what changed.
3. Run the ignored smoke tests and the format corpus.
4. Change the commit named at the top of this file and in `api.rs`.

Unpack the nightly into an empty folder, or delete the old `plugins/plugins.dat`. libVLC
loads every plugin whose size or time differs from the cache's (as slow as having no cache,
with one "stale plugins cache" error a plugin), and a new cache is written only when there is
none. A slow start shows in the log: "libvlc4: libVLC started in … ms".

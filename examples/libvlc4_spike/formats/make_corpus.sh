#!/usr/bin/env bash
# Generates the format corpus: short synthetic files across containers, video codecs,
# picture qualities, audio codecs, subtitles and still images, to check what a player build
# still plays (`run_corpus.ps1`). Needs a full ffmpeg build (libx264, libx265, libvpx,
# libsvtav1, libtheora, libmp3lame, libopus, libvorbis, ...). Synthetic sources only, so the
# files can be shared. A file whose encoder is missing is reported and skipped.
#
#   examples/libvlc4_spike/formats/make_corpus.sh [OUT_DIR]
set -u

out="${1:-target/format-corpus}"
mkdir -p "$out"
seconds=8
made=0
skipped=0

card() { echo "testsrc2=size=$1:rate=$2:duration=$seconds"; }
tone() { echo "sine=frequency=440:sample_rate=${1:-48000}:duration=$seconds"; }
video() { echo -f lavfi -i "$(card "$1" "$2")"; }
audio() { echo -f lavfi -i "$(tone "${1:-48000}")"; }

# make NAME ffmpeg-arguments...: encodes NAME unless it exists; a failure is not fatal.
make() {
  local name="$1"
  shift
  if [ -s "$out/$name" ]; then return; fi
  if ffmpeg -hide_banner -loglevel error -y "$@" "$out/$name" 2>"$out/.error"; then
    made=$((made + 1))
  else
    skipped=$((skipped + 1))
    rm -f "$out/$name"
    echo "skipped $name: $(head -c 160 "$out/.error" | tr '\n' ' ')"
  fi
}

av() { echo $(video "${1:-1280x720}" "${2:-30}") $(audio); }
x264="-c:v libx264 -preset ultrafast -pix_fmt yuv420p"
aac="-c:a aac -b:a 128k"

# --- Containers (H.264 + AAC where the container takes them) ---
make container-mp4.mp4 $(av) $x264 $aac
make container-m4v.m4v $(av) $x264 $aac
make container-mov.mov $(av) $x264 $aac
make container-mkv.mkv $(av) $x264 $aac
make container-flv.flv $(av) $x264 $aac
make container-f4v.f4v $(av) $x264 $aac -f f4v
make container-ts.ts $(av) $x264 $aac
make container-m2ts.m2ts $(av) $x264 -c:a ac3 -f mpegts -mpegts_m2ts_mode 1
make container-3gp.3gp $(av 640x360) $x264 $aac
make container-avi.avi $(av) $x264 -c:a libmp3lame
make container-nut.nut $(av) $x264 $aac
make container-asf.asf $(av) -c:v wmv2 -b:v 2M -c:a wmav2
make container-wmv.wmv $(av) -c:v wmv2 -b:v 2M -c:a wmav2
make container-webm.webm $(av) -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -c:a libopus
make container-ogv.ogv $(av 640x360) -c:v libtheora -q:v 6 -c:a libvorbis
make container-mpg.mpg $(av 720x480) -c:v mpeg2video -b:v 4M -c:a mp2
make container-vob.vob $(av 720x480) -c:v mpeg2video -b:v 4M -c:a ac3 -f vob
make container-mxf.mxf $(av 1280x720 25) -c:v mpeg2video -b:v 8M -c:a pcm_s16le
make container-mp4-fragmented.mp4 $(av) $x264 $aac -movflags frag_keyframe+empty_moov
make container-mp4-faststart.mp4 $(av) $x264 $aac -movflags +faststart

# --- Video codecs (640x360 unless the codec fixes the size) ---
small="$(av 640x360)"
make video-h264-baseline.mp4 $small -c:v libx264 -preset ultrafast -profile:v baseline -pix_fmt yuv420p $aac
make video-h264-main.mp4 $small -c:v libx264 -preset ultrafast -profile:v main -pix_fmt yuv420p $aac
make video-h264-high.mp4 $small -c:v libx264 -preset veryfast -profile:v high -pix_fmt yuv420p $aac
make video-h264-high10.mkv $small -c:v libx264 -preset ultrafast -pix_fmt yuv420p10le $aac
make video-h264-422.mkv $small -c:v libx264 -preset ultrafast -pix_fmt yuv422p $aac
make video-h264-444.mkv $small -c:v libx264 -preset ultrafast -pix_fmt yuv444p $aac
make video-h264-lossless.mkv $small -c:v libx264 -preset ultrafast -qp 0 -pix_fmt yuv420p $aac
make video-hevc-main.mp4 $small -c:v libx265 -preset ultrafast -pix_fmt yuv420p -tag:v hvc1 $aac
make video-hevc-main10.mkv $small -c:v libx265 -preset ultrafast -pix_fmt yuv420p10le $aac
make video-hevc-main12.mkv $small -c:v libx265 -preset ultrafast -pix_fmt yuv420p12le $aac
make video-hevc-422-10.mkv $small -c:v libx265 -preset ultrafast -pix_fmt yuv422p10le $aac
make video-hevc-444.mkv $small -c:v libx265 -preset ultrafast -pix_fmt yuv444p $aac
make video-vvc.mkv $small -c:v libvvenc -preset faster -pix_fmt yuv420p10le $aac
make video-vp8.webm $small -c:v libvpx -deadline realtime -cpu-used 8 -b:v 1M -c:a libvorbis
make video-vp9.webm $small -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -c:a libopus
make video-vp9-10bit.webm $small -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -pix_fmt yuv420p10le -c:a libopus
make video-vp9-444.webm $small -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -pix_fmt yuv444p -c:a libopus
make video-av1.mp4 $small -c:v libsvtav1 -preset 12 -pix_fmt yuv420p $aac
make video-av1-10bit.mkv $small -c:v libsvtav1 -preset 12 -pix_fmt yuv420p10le -c:a libopus
make video-av1.webm $small -c:v libsvtav1 -preset 12 -pix_fmt yuv420p -c:a libopus
make video-mpeg1.mpg $small -c:v mpeg1video -b:v 2M -c:a mp2
make video-mpeg2.mpg $small -c:v mpeg2video -b:v 3M -c:a mp2
make video-mpeg2-422.mxf $(av 1280x720 25) -c:v mpeg2video -pix_fmt yuv422p -b:v 20M -c:a pcm_s16le
make video-mpeg4-asp.mp4 $small -c:v mpeg4 -q:v 4 $aac
make video-xvid.avi $small -c:v libxvid -q:v 4 -c:a libmp3lame
make video-msmpeg4v3.avi $small -c:v msmpeg4 -q:v 4 -c:a libmp3lame
make video-wmv2.wmv $small -c:v wmv2 -b:v 2M -c:a wmav2
make video-theora.ogv $small -c:v libtheora -q:v 6 -c:a libvorbis
make video-mjpeg.avi $small -c:v mjpeg -q:v 4 -c:a pcm_s16le
make video-mjpeg.mov $small -c:v mjpeg -q:v 4 -c:a pcm_s16le
make video-prores-422.mov $small -c:v prores_ks -profile:v 2 -c:a pcm_s16le
make video-prores-4444.mov $small -c:v prores_ks -profile:v 4 -pix_fmt yuva444p10le -c:a pcm_s16le
make video-dnxhr-hq.mov $(av 1280x720) -c:v dnxhd -profile:v dnxhr_hq -pix_fmt yuv422p -c:a pcm_s16le
make video-ffv1.mkv $small -c:v ffv1 -c:a flac
make video-huffyuv.avi $(av 320x180) -c:v huffyuv -c:a pcm_s16le
make video-rawvideo.avi $(av 320x180) -c:v rawvideo -pix_fmt yuv420p -c:a pcm_s16le
make video-dv.dv $(av 720x480 30000/1001) -c:v dvvideo -pix_fmt yuv411p -c:a pcm_s16le -ar 48000 -ac 2
make video-h263.3gp $(av 352x288) -c:v h263 -b:v 500k $aac
make video-flv1.flv $small -c:v flv -b:v 1M -c:a libmp3lame -ar 44100
make video-cinepak.avi $(av 320x180 15) -c:v cinepak -c:a pcm_s16le
make video-jpeg2000.mov $(av 320x180) -c:v jpeg2000 -c:a pcm_s16le
make video-gif.gif $(video 320x180 15)

# --- Picture sizes, frame rates and special shapes ---
nvh264="-c:v h264_nvenc -pix_fmt yuv420p"
nvhevc="-c:v hevc_nvenc -pix_fmt yuv420p"
nvhevc10="-c:v hevc_nvenc -profile:v main10 -pix_fmt p010le"
make size-240p-h264.mp4 $(av 426x240) $x264 $aac
make size-480p-h264.mp4 $(av 854x480) $x264 $aac
make size-720p-h264.mp4 $(av 1280x720) $x264 $aac
make size-1080p-h264.mp4 $(av 1920x1080) $x264 $aac
make size-1440p-h264.mp4 $(av 2560x1440) $nvh264 -b:v 16M $aac
make size-2160p-h264.mp4 $(av 3840x2160) $nvh264 -b:v 30M $aac
make size-1080p-hevc.mp4 $(av 1920x1080) $nvhevc -b:v 8M -tag:v hvc1 $aac
make size-2160p-hevc10.mkv $(av 3840x2160) $nvhevc10 -b:v 30M $aac
make size-2160p60-hevc10.mkv $(av 3840x2160 60) $nvhevc10 -b:v 40M $aac
make size-4320p-hevc.mkv $(av 7680x4320) $nvhevc -b:v 60M $aac
make size-2160p-vp9.webm $(av 3840x2160) -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -b:v 12M -c:a libopus
make size-2160p-av1.mkv $(av 3840x2160) -c:v libsvtav1 -preset 12 -pix_fmt yuv420p10le -c:a libopus
make size-1080p-h264-50mbit.mkv $(av 1920x1080) -c:v libx264 -preset ultrafast -b:v 50M -pix_fmt yuv420p $aac
make size-portrait-1080x1920.mp4 $(av 1080x1920) $x264 $aac
make size-odd-1919x1079.mkv $(av 1919x1079) -c:v libx264 -preset ultrafast -pix_fmt yuv444p $aac
make size-tiny-64x36.mp4 $(av 64x36) $x264 $aac
make size-ultrawide-3440x1440.mp4 $(av 3440x1440) $nvh264 -b:v 16M $aac
make size-anamorphic-720x480.mkv $(av 720x480) $x264 -vf setsar=32/27 $aac
make size-rotated-90.mp4 -display_rotation 90 -i "$out/container-mp4.mp4" -c copy
make rate-23.976.mp4 $(av 1280x720 24000/1001) $x264 $aac
make rate-25.mp4 $(av 1280x720 25) $x264 $aac
make rate-50.mp4 $(av 1280x720 50) $x264 $aac
make rate-59.94.mp4 $(av 1280x720 60000/1001) $x264 $aac
make rate-120.mp4 $(av 1280x720 120) $x264 $aac
make rate-240.mp4 $(av 640x360 240) $x264 $aac
make scan-1080i-h264.ts $(av 1920x1080 60000/1001) -vf interlace=scan=tff -c:v libx264 -preset ultrafast -flags +ilme+ildct -pix_fmt yuv420p $aac
make scan-480i-mpeg2.mpg $(av 720x480 60000/1001) -vf interlace=scan=tff -c:v mpeg2video -flags +ilme+ildct -b:v 4M -c:a mp2
hdr10="colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:hdr10=1:repeat-headers=1:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll=1000,400"
make hdr-hdr10-1080p.mkv $(av 1920x1080) -c:v libx265 -preset ultrafast -pix_fmt yuv420p10le -x265-params "$hdr10" $aac
make hdr-hlg-1080p.mkv $(av 1920x1080) -c:v libx265 -preset ultrafast -pix_fmt yuv420p10le \
  -x265-params "colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc:repeat-headers=1" $aac

# --- Audio codecs in a video file ---
make av-h264-mp3.mkv $small $x264 -c:a libmp3lame
make av-h264-ac3-51.mkv $small $x264 -c:a ac3 -ac 6
make av-h264-eac3-51.mkv $small $x264 -c:a eac3 -ac 6
make av-h264-dts.mkv $small $x264 -c:a dca -strict -2 -ac 6
make av-h264-truehd.mkv $small $x264 -c:a truehd -strict -2 -ac 6
make av-h264-flac.mkv $small $x264 -c:a flac
make av-h264-opus.mkv $small $x264 -c:a libopus
make av-h264-vorbis.mkv $small $x264 -c:a libvorbis
make av-h264-pcm.mov $small $x264 -c:a pcm_s24le
make av-h264-two-audio-tracks.mkv $small $(audio) -map 0:v -map 1:a -map 2:a $x264 $aac
make av-video-only.mp4 $(video 640x360 30) $x264

# --- Audio only ---
make audio-mp3.mp3 $(audio 44100) -c:a libmp3lame -b:a 192k
make audio-mp3-mono-22k.mp3 $(audio 22050) -c:a libmp3lame -ac 1
make audio-mp3-vbr.mp3 $(audio 44100) -c:a libmp3lame -q:a 2
make audio-mp2.mp2 $(audio) -c:a mp2
make audio-aac.m4a $(audio 44100) $aac
make audio-aac.aac $(audio 44100) $aac -f adts
make audio-aac-51.m4a $(audio) -c:a aac -ac 6
make audio-alac.m4a $(audio 44100) -c:a alac
make audio-flac-16-44.flac $(audio 44100) -c:a flac -sample_fmt s16
make audio-flac-24-96.flac $(audio 96000) -c:a flac -sample_fmt s32 -bits_per_raw_sample 24
make audio-flac-24-192.flac $(audio 192000) -c:a flac -sample_fmt s32 -bits_per_raw_sample 24
make audio-flac-71.flac $(audio) -c:a flac -ac 8
make audio-wav-s16.wav $(audio 44100) -c:a pcm_s16le
make audio-wav-s24.wav $(audio) -c:a pcm_s24le
make audio-wav-f32.wav $(audio) -c:a pcm_f32le
make audio-wav-u8-8k.wav $(audio 8000) -c:a pcm_u8 -ac 1
make audio-aiff.aiff $(audio 44100) -c:a pcm_s16be
make audio-au.au $(audio 44100) -c:a pcm_s16be
make audio-caf.caf $(audio 44100) -c:a pcm_s16le
make audio-vorbis.ogg $(audio 44100) -c:a libvorbis
make audio-opus.opus $(audio) -c:a libopus
make audio-opus-51.opus $(audio) -c:a libopus -ac 6
make audio-speex.spx $(audio 16000) -c:a libspeex -ac 1
make audio-ac3.ac3 $(audio) -c:a ac3 -ac 6
make audio-eac3.eac3 $(audio) -c:a eac3 -ac 6
make audio-dts.dts $(audio) -c:a dca -strict -2 -ac 6
make audio-truehd.thd $(audio) -c:a truehd -strict -2 -ac 6 -f truehd
make audio-mlp.mlp $(audio) -c:a mlp -strict -2 -f mlp
make audio-wma.wma $(audio 44100) -c:a wmav2
make audio-wavpack.wv $(audio 44100) -c:a wavpack
make audio-tta.tta $(audio 44100) -c:a tta
make audio-amr.amr $(audio 8000) -c:a libopencore_amrnb -ac 1 -ar 8000 -b:a 12.2k
make audio-mka.mka $(audio) -c:a flac
make audio-oga.oga $(audio 44100) -c:a flac -f ogg

# --- Subtitles ---
subs="$out/.subs.srt"
: >"$subs"
for i in $(seq 0 $((seconds - 1))); do
  printf '%d\n00:00:%02d,000 --> 00:00:%02d,900\nCORPUS SUBTITLE %02d\n\n' "$((i + 1))" "$i" "$i" "$i" >>"$subs"
done
make subs-srt.mkv $small -i "$subs" -map 0:v -map 1:a -map 2:s $x264 $aac -c:s srt
make subs-ass.mkv $small -i "$subs" -map 0:v -map 1:a -map 2:s $x264 $aac -c:s ass
make subs-webvtt.mkv $small -i "$subs" -map 0:v -map 1:a -map 2:s $x264 $aac -c:s webvtt
make subs-mov-text.mp4 $small -i "$subs" -map 0:v -map 1:a -map 2:s $x264 $aac -c:s mov_text

# --- Still images ---
still="-f lavfi -i testsrc2=size=1280x720:rate=1:duration=1 -frames:v 1"
make image-png.png $still
make image-jpeg.jpg $still
make image-bmp.bmp $still
make image-webp.webp $still -c:v libwebp
make image-tiff.tiff $still
make image-jxl.jxl $still -c:v libjxl

rm -f "$out/.error"
echo "made $made, skipped $skipped; $(find "$out" -maxdepth 1 -type f ! -name '.*' | wc -l) files in $out"

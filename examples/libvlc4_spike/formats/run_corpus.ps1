<#
.SYNOPSIS
    Plays every file of the format corpus (make_corpus.sh) in up to four players and writes
    what each managed as a tab-separated table: the app on libVLC 3, the app on libVLC 4, the
    libVLC 3 spike (video_spike, on the app's decoding threads) and the libVLC 4 spike. A
    player runs when its parameters are given.

.DESCRIPTION
    The app runs with a fresh scratch settings folder per file (RVLC_CONFIG_DIR) and is closed
    through its window after -Seconds. It is judged by what it leaves behind: "playing" in
    session.toml (it was still playing, not failed), "playback failed" lines in its log, and

    - on libVLC 3 (-LibVlc3; RVLC_LIBVLC=3 keeps a libVLC 4 runtime out), its "vmem:" log line:
      a video output opened. It has no counter for sound there.
    - on libVLC 4 (-LibVlc4, passed as RVLC_LIBVLC4_DIR), the two lines its backend logs: the
      size it renders at, and libVLC's own counters when the media stops (pictures shown, shown
      late, lost, and audio buffers played). So the app's sound is counted too.

    The spikes print libVLC's own counters: pictures shown and audio buffers played.

    A file passes when what it holds played: pictures for video and stills, sound for audio.
    In the app on libVLC 3 it passes when it was playing and, for video and stills, a video
    output opened.

.EXAMPLE
    .\run_corpus.ps1 -Corpus target\format-corpus -Out results.tsv `
        -App target\release\RedesignedVLC.exe -LibVlc4 vendor\libvlc4\windows-x64

.EXAMPLE
    .\run_corpus.ps1 -Corpus target\format-corpus -Out results.tsv `
        -App target\release\RedesignedVLC.exe -LibVlc3 vendor\libvlc\windows-x64 `
        -LibVlc4 vendor\libvlc4\windows-x64 -Spike target\release\examples\libvlc4_spike.exe `
        -Spike3 target\release\examples\video_spike.exe
#>
param(
    [Parameter(Mandatory)][string]$Corpus,
    [Parameter(Mandatory)][string]$Out,
    # The app; it runs once per libVLC given with -LibVlc3 and -LibVlc4.
    [string]$App,
    # An unpacked VLC 3: the app's libVLC 3 run and the libVLC 3 spike use it.
    [string]$LibVlc3,
    # An unpacked VLC 4 nightly: the app's libVLC 4 run and the libVLC 4 spike use it.
    [string]$LibVlc4,
    [string]$Spike,
    [string]$Spike3,
    # The decoding threads the libVLC 3 spike gets: the app's automatic count.
    [int]$Threads = 6,
    [int]$Seconds = 4,
    [string]$Only = '*'
)

$ErrorActionPreference = 'Stop'
$scratch = Join-Path $env:TEMP 'rvlc-format-corpus'
Remove-Item $scratch -Recurse -Force -ErrorAction SilentlyContinue
$runs = 0
$appOn3 = $App -and $LibVlc3
$appOn4 = $App -and $LibVlc4
$spikeOn3 = $Spike3 -and $LibVlc3
$spikeOn4 = [bool]$Spike

# What a file should produce, from its name.
function Get-Expectation([string]$name) {
    $video = $name -notlike 'audio-*'
    $audio = $name -notlike 'image-*' -and $name -ne 'av-video-only.mp4' -and $name -ne 'video-gif.gif'
    [pscustomobject]@{ Video = $video; Audio = $audio }
}

function Wait-OrKill($process, [int]$milliseconds) {
    if ($process.WaitForExit($milliseconds)) { return $true }
    Stop-Process $process -Force -ErrorAction SilentlyContinue
    return $false
}

# The last RESULT line a spike printed, and one of its key=value numbers.
function Get-Result([string]$path) {
    Get-Content $path -ErrorAction SilentlyContinue | Select-String '^RESULT' | Select-Object -Last 1
}

function Get-Number($result, [string]$key) {
    if ("$result" -match "\b$key=([\d.]+)") { [double]$Matches[1] } else { 0 }
}

# Runs the app on $file with the libVLC $environment names, and answers its log and why it
# failed ('' when it was still playing when its window was closed).
function Start-App([string]$file, [hashtable]$environment) {
    # A run that had to be killed may still hold files of its folder, so each run gets its own.
    $script:runs += 1
    $config = Join-Path $scratch "run-$script:runs"
    New-Item -ItemType Directory $config -Force | Out-Null
    $env:RVLC_CONFIG_DIR = $config
    foreach ($name in 'RVLC_LIBVLC', 'RVLC_LIBVLC_DIR', 'RVLC_LIBVLC4_DIR') {
        Remove-Item "Env:$name" -ErrorAction SilentlyContinue
    }
    foreach ($name in $environment.Keys) { Set-Item "Env:$name" $environment[$name] }
    $process = Start-Process $App -ArgumentList "`"$file`"" -PassThru
    Start-Sleep -Seconds ($Seconds + 1)
    $exited = $process.HasExited
    if (-not $exited) { $null = $process.CloseMainWindow() }
    $closed = Wait-OrKill $process 15000
    $log = Get-Content (Join-Path $config 'logs\vlc.log') -ErrorAction SilentlyContinue
    $session = Get-Content (Join-Path $config 'session.toml') -Raw -ErrorAction SilentlyContinue
    Remove-Item $config -Recurse -Force -ErrorAction SilentlyContinue
    $failed = @($log | Select-String 'playback failed \((\w+)\)')
    $failure = if ($failed) { $failed[0].Matches[0].Groups[1].Value }
    elseif ($exited) { 'exited' }
    elseif (-not $closed) { 'hung on close' }
    elseif ($session -notmatch 'playing = true') { 'not playing' }
    else { '' }
    [pscustomobject]@{ Log = $log; Error = $failure }
}

# The app on libVLC 3: its video output's picture format and size.
function Test-App3([string]$file) {
    $run = Start-App $file @{ RVLC_LIBVLC = '3'; RVLC_LIBVLC_DIR = (Resolve-Path $LibVlc3).Path }
    $shown = @($run.Log | Select-String 'vmem: libVLC proposed .* showing (\S+) (\d+x\d+)')
    [pscustomobject]@{
        Video = if ($shown) { $m = $shown[-1].Matches[0].Groups; "$($m[1].Value) $($m[2].Value)" } else { '' }
        Error = $run.Error
    }
}

# The app on libVLC 4: the size its backend first rendered at (the video's own) and libVLC's
# counters from the line the backend logs when the media stops.
function Test-App4([string]$file) {
    $run = Start-App $file @{ RVLC_LIBVLC4_DIR = (Resolve-Path $LibVlc4).Path }
    $chosen = @($run.Log | Select-String 'libvlc4: playing through')
    $rendering = @($run.Log | Select-String 'libvlc4: rendering (\d+x\d+)')
    $counters = @($run.Log | Select-String 'libvlc4: shown=\d+') | Select-Object -Last 1
    [pscustomobject]@{
        Video   = if ($rendering) { $rendering[0].Matches[0].Groups[1].Value } else { '' }
        Frames  = Get-Number $counters 'shown'
        Late    = Get-Number $counters 'late'
        Lost    = Get-Number $counters 'lost'
        Audio   = Get-Number $counters 'audio_played'
        Error   = if (-not $chosen) { 'libVLC 4 not used' } else { $run.Error }
    }
}

# Runs a spike with $arguments and reads its counters: $frames and $audio name its keys.
function Test-Spike([string]$exe, [object[]]$arguments, [string]$frames, [string]$audio) {
    $stdout = Join-Path $scratch 'spike.out'
    $stderr = Join-Path $scratch 'spike.err'
    New-Item -ItemType Directory $scratch -Force | Out-Null
    Remove-Item $stdout -ErrorAction SilentlyContinue
    $process = Start-Process $exe -ArgumentList $arguments -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    $finished = Wait-OrKill $process (($Seconds + 20) * 1000)
    $result = Get-Result $stdout
    [pscustomobject]@{
        Frames  = Get-Number $result $frames
        Late    = Get-Number $result 'late'
        Dropped = Get-Number $result 'dropped'
        Audio   = Get-Number $result $audio
        Bits    = Get-Number $result 'source_bits'
        Error   = if (-not $finished) { 'hung' } elseif (-not $result) { "exit $($process.ExitCode)" } else { '' }
    }
}

function Get-Verdict($expect, [bool]$video, [bool]$audio, [string]$failure) {
    if ($failure) { return "FAIL ($failure)" }
    $missing = @()
    if ($expect.Video -and -not $video) { $missing += 'no picture' }
    if ($expect.Audio -and -not $audio) { $missing += 'no sound' }
    if ($missing) { return "FAIL ($($missing -join ', '))" }
    'ok'
}

$files = Get-ChildItem $Corpus -File | Where-Object { $_.Name -notlike '.*' -and $_.Name -like $Only } | Sort-Object Name
$header = @('file')
if ($appOn3) { $header += 'app_libvlc3', 'app_libvlc3_video' }
if ($appOn4) { $header += 'app_libvlc4', 'app_libvlc4_video', 'app_libvlc4_pictures', 'app_libvlc4_late', 'app_libvlc4_lost', 'app_libvlc4_audio_buffers' }
if ($spikeOn3) { $header += 'libvlc3', 'libvlc3_frames', 'libvlc3_dropped_percent', 'libvlc3_audio_buffers' }
if ($spikeOn4) { $header += 'libvlc4', 'libvlc4_frames', 'libvlc4_audio_buffers', 'libvlc4_source_bits' }
$header -join "`t" | Set-Content $Out -Encoding utf8
foreach ($file in $files) {
    $expect = Get-Expectation $file.Name
    $quoted = "`"$($file.FullName)`""
    $row = @($file.Name)
    if ($appOn3) {
        # The app has no counter for sound on libVLC 3, so only its picture is checked beyond
        # "it was playing".
        $run = Test-App3 $file.FullName
        $row += (Get-Verdict $expect ([bool]$run.Video) $true $run.Error), $run.Video
    }
    if ($appOn4) {
        $run = Test-App4 $file.FullName
        $row += (Get-Verdict $expect ($run.Frames -gt 0) ($run.Audio -gt 0) $run.Error), $run.Video, $run.Frames, $run.Late, $run.Lost, $run.Audio
    }
    if ($spikeOn3) {
        $run = Test-Spike $Spike3 @('--libvlc', "`"$LibVlc3`"", '--seconds', $Seconds, '--vlc-arg', "--avcodec-threads=$Threads", $quoted) 'offered' 'audio_buffers'
        $row += (Get-Verdict $expect (($run.Frames - $run.Late) -gt 0) ($run.Audio -gt 0) $run.Error), ($run.Frames - $run.Late), $run.Dropped, $run.Audio
    }
    if ($spikeOn4) {
        $arguments = @('--seconds', $Seconds, '--window', '640x360')
        if ($LibVlc4) { $arguments += '--libvlc', "`"$LibVlc4`"" }
        $run = Test-Spike $Spike ($arguments + $quoted) 'frames' 'audio_played'
        $row += (Get-Verdict $expect ($run.Frames -gt 0) ($run.Audio -gt 0) $run.Error), $run.Frames, $run.Audio, $run.Bits
    }
    $line = $row -join "`t"
    Add-Content $Out $line -Encoding utf8
    Write-Host $line
}
foreach ($name in 'RVLC_CONFIG_DIR', 'RVLC_LIBVLC', 'RVLC_LIBVLC_DIR', 'RVLC_LIBVLC4_DIR') {
    Remove-Item "Env:$name" -ErrorAction SilentlyContinue
}

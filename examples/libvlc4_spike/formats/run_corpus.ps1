<#
.SYNOPSIS
    Plays every file of the format corpus (make_corpus.sh) in the app (libVLC 3), in the
    libVLC 3 spike (video_spike, on the app's decoding threads) and in the libVLC 4 spike, and
    writes what each managed as a tab-separated table.

.DESCRIPTION
    The app runs with a fresh scratch settings folder per file (RVLC_CONFIG_DIR), is closed
    through its window after -Seconds, and is judged by what it leaves behind: "playing" in
    session.toml (it was still playing, not failed), "vmem:" lines in its log (a video output
    opened) and "playback failed" lines. It has no counter for sound. The spikes print
    libVLC's own counters: pictures shown and audio buffers played.

    A file passes in a spike when what it holds played: pictures for video and stills, sound
    for audio. It passes in the app when it was playing and, for video and stills, a video
    output opened.

.EXAMPLE
    .\run_corpus.ps1 -Corpus target\format-corpus -Out results.tsv `
        -App target\release\RedesignedVLC.exe -Spike target\release\examples\libvlc4_spike.exe `
        -Spike3 target\release\examples\video_spike.exe -LibVlc3 vendor\libvlc\windows-x64
#>
param(
    [Parameter(Mandatory)][string]$Corpus,
    [Parameter(Mandatory)][string]$Out,
    [Parameter(Mandatory)][string]$App,
    [Parameter(Mandatory)][string]$Spike,
    [Parameter(Mandatory)][string]$Spike3,
    [Parameter(Mandatory)][string]$LibVlc3,
    # The decoding threads the libVLC 3 spike gets: the app's automatic count.
    [int]$Threads = 6,
    [int]$Seconds = 4,
    [string]$Only = '*'
)

$ErrorActionPreference = 'Stop'
$scratch = Join-Path $env:TEMP 'rvlc-format-corpus'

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
    if ("$result" -match " $key=([\d.]+)") { [double]$Matches[1] } else { 0 }
}

# Runs the app on $file and reads what it left in its scratch folder.
function Test-App([string]$file) {
    Remove-Item $scratch -Recurse -Force -ErrorAction SilentlyContinue
    New-Item -ItemType Directory $scratch | Out-Null
    $env:RVLC_CONFIG_DIR = $scratch
    $process = Start-Process $App -ArgumentList "`"$file`"" -PassThru
    Start-Sleep -Seconds ($Seconds + 1)
    $exited = $process.HasExited
    if (-not $exited) { $null = $process.CloseMainWindow() }
    $closed = Wait-OrKill $process 15000
    $log = Get-Content (Join-Path $scratch 'logs\vlc.log') -ErrorAction SilentlyContinue
    $session = Get-Content (Join-Path $scratch 'session.toml') -Raw -ErrorAction SilentlyContinue
    $shown = @($log | Select-String 'vmem: libVLC proposed .* showing (\S+) (\d+x\d+)')
    $failed = @($log | Select-String 'playback failed \((\w+)\)')
    $failure = if ($failed) { $failed[0].Matches[0].Groups[1].Value }
    elseif ($exited) { 'exited' }
    elseif (-not $closed) { 'hung on close' }
    elseif ($session -notmatch 'playing = true') { 'not playing' }
    else { '' }
    [pscustomobject]@{
        Video = if ($shown) { $m = $shown[-1].Matches[0].Groups; "$($m[1].Value) $($m[2].Value)" } else { '' }
        Error = $failure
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
$header = 'file', 'app', 'app_video', 'libvlc3', 'libvlc3_frames', 'libvlc3_dropped_percent', 'libvlc3_audio_buffers',
    'libvlc4', 'libvlc4_frames', 'libvlc4_audio_buffers', 'libvlc4_source_bits'
$header -join "`t" | Set-Content $Out -Encoding utf8
foreach ($file in $files) {
    $expect = Get-Expectation $file.Name
    $quoted = "`"$($file.FullName)`""
    # PowerShell names ignore case: these must not be called $app and $spike, the parameters.
    $inApp = Test-App $file.FullName
    $in3 = Test-Spike $Spike3 @('--libvlc', "`"$LibVlc3`"", '--seconds', $Seconds, '--vlc-arg', "--avcodec-threads=$Threads", $quoted) 'offered' 'audio_buffers'
    $in4 = Test-Spike $Spike @('--seconds', $Seconds, '--window', '640x360', $quoted) 'frames' 'audio_played'
    # The app has no counter for sound, so only its picture is checked beyond "it was playing".
    $appVerdict = Get-Verdict $expect ([bool]$inApp.Video) $true $inApp.Error
    $verdict3 = Get-Verdict $expect (($in3.Frames - $in3.Late) -gt 0) ($in3.Audio -gt 0) $in3.Error
    $verdict4 = Get-Verdict $expect ($in4.Frames -gt 0) ($in4.Audio -gt 0) $in4.Error
    $row = @($file.Name, $appVerdict, $inApp.Video, $verdict3, ($in3.Frames - $in3.Late), $in3.Dropped, $in3.Audio,
        $verdict4, $in4.Frames, $in4.Audio, $in4.Bits) -join "`t"
    Add-Content $Out $row -Encoding utf8
    Write-Host $row
}
Remove-Item Env:RVLC_CONFIG_DIR -ErrorAction SilentlyContinue

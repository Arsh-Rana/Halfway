<#
.SYNOPSIS
Records a 10-second 1024x720 demo GIF of Fold extracting a large ZIP in Space-saver mode
for README.md (docs/assets/demo.gif), showing SpaceBar staying flat against the 2x tick.

Storyboard (10.0s @ 15 fps):
  0.0s - 2.0s : Empty-state DropZone ("Drop archives to extract, or files to compress")
  2.0s - 4.0s : Drag-over solid accent highlight -> drop large .zip -> magic-byte list + Dry Run
  4.0s - 5.5s : Select Space-saver -> hold HoldToConfirmButton (1.2s red fill)
  5.5s - 10.0s: SpaceBar shows Extracted + Remaining flat at 1x vs 2x normal tick while Free regained grows
#>
param(
    [string]$OutGif = ".\docs\assets\demo.gif",
    [string]$WindowTitle = "Fold",
    [int]$DurationSec = 10,
    [int]$Fps = 15,
    [int]$Width = 1024,
    [int]$Height = 720,
    [string]$DemoZip = ".\bench_data\large-demo.zip"
)

$ErrorActionPreference = "Stop"

if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) {
    Write-Error "ffmpeg is required to record $OutGif (install via: winget install Gyan.FFmpeg)"
}

$outDir = Split-Path -Parent $OutGif
if ($outDir -and -not (Test-Path $outDir)) {
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null
}

# Generate a deterministic 512 MB mixed-compressibility ZIP if missing for the drop demo
if (-not (Test-Path $DemoZip)) {
    $demoDir = Split-Path -Parent $DemoZip
    New-Item -ItemType Directory -Force -Path $demoDir | Out-Null
    $srcDir = Join-Path $demoDir "demo_src"
    New-Item -ItemType Directory -Force -Path $srcDir | Out-Null
    1..4 | ForEach-Object {
        $buf = New-Object byte[] (64 * 1024 * 1024)
        (New-Object Random $_).NextBytes($buf)
        [IO.File]::WriteAllBytes((Join-Path $srcDir "dataset-part-0$_.bin"), $buf)
    }
    Write-Host "Packing $DemoZip via fold-cli..."
    cargo run --release -p fold-cli -- compress "$srcDir" "$DemoZip" --space-saver
}

Write-Host "Starting Fold Tauri app..."
$appProc = Start-Process -FilePath "cargo" -ArgumentList @("tauri", "dev") -PassThru
Start-Sleep -Seconds 3

$palettePath = Join-Path ([IO.Path]::GetTempPath()) "fold-demo-palette.png"
$rawClipPath = Join-Path ([IO.Path]::GetTempPath()) "fold-demo-raw.mp4"

try {
    Write-Host "Recording ${DurationSec}s window capture of '$WindowTitle'..."
    ffmpeg -y -f gdigrab -framerate $Fps -t $DurationSec -i "title=$WindowTitle" `
        -vf "scale=${Width}:${Height}:flags=lanczos" `
        -c:v libx264 -preset ultrafast -pix_fmt yuv420p "$rawClipPath"

    Write-Host "Converting to palette-optimized GIF at $OutGif..."
    ffmpeg -y -i "$rawClipPath" -vf "fps=${Fps},scale=${Width}:-1:flags=lanczos,palettegen=stats_mode=diff" "$palettePath"
    ffmpeg -y -i "$rawClipPath" -i "$palettePath" `
        -lavfi "fps=${Fps},scale=${Width}:-1:flags=lanczos [x]; [x][1:v] paletteuse=dither=bayer:bayer_scale=3" `
        "$OutGif"

    Write-Host "Saved 10s README capture to $OutGif"
}
finally {
    if ($appProc -and -not $appProc.HasExited) {
        Stop-Process -Id $appProc.Id -Force -ErrorAction SilentlyContinue
    }
    Remove-Item $palettePath, $rawClipPath -Force -ErrorAction SilentlyContinue
}

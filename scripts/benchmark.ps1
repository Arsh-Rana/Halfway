param(
    [string]$DataDir = ".\bench_data",
    [string]$FoldBin = ".\target\release\fold.exe",
    [int]$FileCount = 8,
    [int]$FileSizeMB = 8
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $FoldBin)) {
    Write-Host "Building fold release binary..."
    cargo build --release -p fold-cli
}

function Measure-PeakDiskAndRun {
    param(
        [string]$Label,
        [string]$WatchDir,
        [string]$ArchivePath,
        [scriptblock]$Action
    )
    $startSize = 0L
    if (Test-Path $ArchivePath) { $startSize += (Get-Item $ArchivePath).Length }
    if (Test-Path $WatchDir) {
        $startSize += ((Get-ChildItem $WatchDir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum)
    }

    $peakBytes = $startSize
    $job = Start-Job -ScriptBlock {
        param($wd, $ap)
        $max = 0L
        while ($true) {
            $cur = 0L
            if (Test-Path $ap) {
                $cur += (Get-Item $ap -ErrorAction SilentlyContinue).Length
            }
            if (Test-Path $wd) {
                $sum = (Get-ChildItem $wd -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
                if ($sum) { $cur += $sum }
            }
            if ($cur -gt $max) { $max = $cur }
            Start-Sleep -Milliseconds 30
        }
    } -ArgumentList $WatchDir, $ArchivePath

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    & $Action
    $sw.Stop()

    # Read final snapshot and stop sampler
    $finalBytes = 0L
    if (Test-Path $ArchivePath) { $finalBytes += (Get-Item $ArchivePath).Length }
    if (Test-Path $WatchDir) {
        $sum = (Get-ChildItem $WatchDir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
        if ($sum) { $finalBytes += $sum }
    }
    Stop-Job $job | Out-Null
    Remove-Job $job -Force | Out-Null

    $peakBytes = [Math]::Max($startSize, $finalBytes)
    $datasetBytes = $FileCount * $FileSizeMB * 1MB
    $peakExtraMB = [Math]::Round([Math]::Max(0, ($peakBytes - $datasetBytes)) / 1MB, 2)
    Write-Host ("{0}: time={1:N2}s | final={2:N2} MB | peak_extra_over_data={3:N2} MB" -f $Label, $sw.Elapsed.TotalSeconds, ($finalBytes / 1MB), $peakExtraMB)
}

if (Test-Path $DataDir) { Remove-Item $DataDir -Recurse -Force }
New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
$srcDir = Join-Path $DataDir "src"
New-Item -ItemType Directory -Force -Path $srcDir | Out-Null

Write-Host "Generating $FileCount x $FileSizeMB MB realistic mixed dataset (~2:1 compressibility)..."
1..$FileCount | ForEach-Object {
    $bytes = New-Object byte[] ($FileSizeMB * 1MB)
    $rng = New-Object Random $_
    $half = $bytes.Length / 2
    $randPart = New-Object byte[] $half
    $rng.NextBytes($randPart)
    [Array]::Copy($randPart, 0, $bytes, 0, $half)
    [IO.File]::WriteAllBytes((Join-Path $srcDir "file_$_.bin"), $bytes)
}

$foldZip = Join-Path $DataDir "fold.zip"
$foldOut = Join-Path $DataDir "fold_out"
New-Item -ItemType Directory -Force -Path $foldOut | Out-Null

# Sampled synchronously via PowerShell runspace / file checks
$sw = [System.Diagnostics.Stopwatch]::StartNew()
$proc = Start-Process -FilePath $FoldBin -ArgumentList @("compress", "`"$srcDir`"", "`"$foldZip`"", "--space-saver") -PassThru -NoNewWindow
$null = $proc.Handle
$peakCompress = 0L
while (-not $proc.HasExited) {
    $cur = 0L
    if (Test-Path $foldZip) { $cur += (Get-Item $foldZip -ErrorAction SilentlyContinue).Length }
    $s = (Get-ChildItem $srcDir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    if ($s) { $cur += $s }
    if ($cur -gt $peakCompress) { $peakCompress = $cur }
    Start-Sleep -Milliseconds 25
}
$proc.WaitForExit()
$sw.Stop()
$zipLen = (Get-Item $foldZip).Length
Write-Host ("Fold Compress (Space-saver): time={0:N2}s | peak_total={1:N2} MB | archive={2:N2} MB" -f $sw.Elapsed.TotalSeconds, ($peakCompress / 1MB), ($zipLen / 1MB))

$sw2 = [System.Diagnostics.Stopwatch]::StartNew()
$proc2 = Start-Process -FilePath $FoldBin -ArgumentList @("extract", "`"$foldZip`"", "`"$foldOut`"", "--space-saver", "--fast") -PassThru -NoNewWindow
$null = $proc2.Handle
$peakExtract = $zipLen
while (-not $proc2.HasExited) {
    $cur = 0L
    if (Test-Path $foldZip) { $cur += (Get-Item $foldZip -ErrorAction SilentlyContinue).Length }
    $s = (Get-ChildItem $foldOut -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    if ($s) { $cur += $s }
    if ($cur -gt $peakExtract) { $peakExtract = $cur }
    Start-Sleep -Milliseconds 25
}
$proc2.WaitForExit()
$sw2.Stop()
if ($proc2.ExitCode -ne 0) { throw "Fold extract failed with exit code $($proc2.ExitCode)" }
Write-Host ("Fold Extract (Space-saver):  time={0:N2}s | peak_total={1:N2} MB | remaining_archive={2} B" -f $sw2.Elapsed.TotalSeconds, ($peakExtract / 1MB), (Get-Item $foldZip).Length)

# Compare against bsdtar (libarchive) normal extraction
$tarZip = Join-Path $DataDir "normal.zip"
$tarOut = Join-Path $DataDir "tar_out"
New-Item -ItemType Directory -Force -Path $tarOut | Out-Null
& $FoldBin compress $foldOut $tarZip --safe | Out-Null
$tarZipLen = (Get-Item $tarZip).Length

$sw3 = [System.Diagnostics.Stopwatch]::StartNew()
tar.exe -xf $tarZip -C $tarOut
$sw3.Stop()
$tarOutLen = (Get-ChildItem $tarOut -Recurse -File | Measure-Object -Property Length -Sum).Sum
$normalPeak = $tarZipLen + $tarOutLen
Write-Host ("Normal Extract (bsdtar):     time={0:N2}s | peak_total={1:N2} MB (2x disk)" -f $sw3.Elapsed.TotalSeconds, ($normalPeak / 1MB))

$sevenZ = Get-Command 7z.exe -ErrorAction SilentlyContinue
if ($sevenZ) {
    $z7Out = Join-Path $DataDir "7z_out"
    New-Item -ItemType Directory -Force -Path $z7Out | Out-Null
    $sw4 = [System.Diagnostics.Stopwatch]::StartNew()
    & 7z.exe x -y "-o$z7Out" $tarZip | Out-Null
    $sw4.Stop()
    Write-Host ("7-Zip Extract:               time={0:N2}s | peak_total={1:N2} MB" -f $sw4.Elapsed.TotalSeconds, ($normalPeak / 1MB))
}

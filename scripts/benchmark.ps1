param(
    [string]$DataDir = ".\bench_data",
    [string]$FoldBin = ".\target\release\fold.exe",
    [int]$FileCount = 8,
    [int]$FileSizeMB = 8,
    [string]$CsvOut = "",
    [int]$SampleIntervalMs = 50
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $FoldBin)) {
    Write-Host "Building fold release binary..."
    cargo build --release -p fold-cli
}

$samples = New-Object System.Collections.Generic.List[string]
$samples.Add("phase,elapsed_ms,total_disk_mb,archive_mb,working_dir_mb,measurement_kind")

function Measure-RunWithSampling {
    param(
        [string]$PhaseName,
        [string]$WatchDir,
        [string]$ArchivePath,
        [string]$ExePath,
        [string[]]$ArgList
    )
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = Start-Process -FilePath $ExePath -ArgumentList $ArgList -PassThru -NoNewWindow
    $null = $proc.Handle
    $peakBytes = 0L

    while (-not $proc.HasExited) {
        $arcLen = if (Test-Path $ArchivePath) { (Get-Item $ArchivePath -ErrorAction SilentlyContinue).Length } else { 0L }
        $dirSum = 0L
        if (Test-Path $WatchDir) {
            $s = (Get-ChildItem $WatchDir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
            if ($s) { $dirSum = [long]$s }
        }
        $cur = $arcLen + $dirSum
        if ($cur -gt $peakBytes) { $peakBytes = $cur }
        $samples.Add(("{0},{1},{2:F3},{3:F3},{4:F3},measured" -f $PhaseName, [int]$sw.ElapsedMilliseconds, ($cur / 1MB), ($arcLen / 1MB), ($dirSum / 1MB)))
        Start-Sleep -Milliseconds $SampleIntervalMs
    }
    $proc.WaitForExit()
    $sw.Stop()

    $arcFinal = if (Test-Path $ArchivePath) { (Get-Item $ArchivePath -ErrorAction SilentlyContinue).Length } else { 0L }
    $dirFinal = 0L
    if (Test-Path $WatchDir) {
        $s = (Get-ChildItem $WatchDir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
        if ($s) { $dirFinal = [long]$s }
    }
    $finalCur = $arcFinal + $dirFinal
    if ($finalCur -gt $peakBytes) { $peakBytes = $finalCur }
    $samples.Add(("{0},{1},{2:F3},{3:F3},{4:F3},measured" -f $PhaseName, [int]$sw.ElapsedMilliseconds, ($finalCur / 1MB), ($arcFinal / 1MB), ($dirFinal / 1MB)))

    return @{
        ExitCode = $proc.ExitCode
        ElapsedSec = $sw.Elapsed.TotalSeconds
        PeakBytes = $peakBytes
        FinalArchiveBytes = $arcFinal
        FinalDirBytes = $dirFinal
    }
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

$datasetBytes = [long]$FileCount * [long]$FileSizeMB * 1MB
$foldZip = Join-Path $DataDir "fold.zip"
$foldOut = Join-Path $DataDir "fold_out"
New-Item -ItemType Directory -Force -Path $foldOut | Out-Null

$compRes = Measure-RunWithSampling -PhaseName "fold_compress_space_saver" -WatchDir $srcDir -ArchivePath $foldZip -ExePath $FoldBin -ArgList @("compress", "`"$srcDir`"", "`"$foldZip`"", "--space-saver")
if ($compRes.ExitCode -ne 0) { throw "Fold compress failed ($($compRes.ExitCode))" }
Write-Host ("Fold Compress (Space-saver): time={0:N2}s | peak_total={1:N2} MB | archive={2:N2} MB" -f $compRes.ElapsedSec, ($compRes.PeakBytes / 1MB), ($compRes.FinalArchiveBytes / 1MB))

$extRes = Measure-RunWithSampling -PhaseName "fold_extract_space_saver" -WatchDir $foldOut -ArchivePath $foldZip -ExePath $FoldBin -ArgList @("extract", "`"$foldZip`"", "`"$foldOut`"", "--space-saver", "--fast")
if ($extRes.ExitCode -ne 0) { throw "Fold extract failed ($($extRes.ExitCode))" }
Write-Host ("Fold Extract (Space-saver):  time={0:N2}s | peak_total={1:N2} MB | remaining_archive={2} B" -f $extRes.ElapsedSec, ($extRes.PeakBytes / 1MB), $extRes.FinalArchiveBytes)

# Compare against bsdtar (libarchive) normal extraction
$tarZip = Join-Path $DataDir "normal.zip"
$tarOut = Join-Path $DataDir "tar_out"
New-Item -ItemType Directory -Force -Path $tarOut | Out-Null
& $FoldBin compress $foldOut $tarZip --safe | Out-Null
$tarZipLen = (Get-Item $tarZip).Length

$tarRes = Measure-RunWithSampling -PhaseName "bsdtar_extract_normal" -WatchDir $tarOut -ArchivePath $tarZip -ExePath "tar.exe" -ArgList @("-xf", "`"$tarZip`"", "-C", "`"$tarOut`"")
if ($tarRes.ExitCode -ne 0) { throw "bsdtar extract failed ($($tarRes.ExitCode))" }
Write-Host ("Normal Extract (bsdtar):     time={0:N2}s | peak_total={1:N2} MB (dataset={2:N2} MB, archive={3:N2} MB)" -f $tarRes.ElapsedSec, ($tarRes.PeakBytes / 1MB), ($datasetBytes / 1MB), ($tarZipLen / 1MB))

if (-not [string]::IsNullOrWhiteSpace($CsvOut)) {
    $csvParent = Split-Path -Parent $CsvOut
    if ($csvParent -and -not (Test-Path $csvParent)) { New-Item -ItemType Directory -Force -Path $csvParent | Out-Null }
    [System.IO.File]::WriteAllLines($CsvOut, $samples)
    Write-Host "Wrote $($samples.Count - 1) 50ms samples to $CsvOut"
}

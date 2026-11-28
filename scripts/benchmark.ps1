param(
    [string]$DataDir = ".\bench_data",
    [string]$FoldBin = ".\target\release\fold-cli.exe"
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $FoldBin)) {
    Write-Host "Building fold-cli release binary..."
    cargo build --release -p fold-cli
}

New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
$srcDir = Join-Path $DataDir "src"
New-Item -ItemType Directory -Force -Path $srcDir | Out-Null

# Generate 10 x 5 MB test files (50 MB total) if empty
if ((Get-ChildItem $srcDir | Measure-Object).Count -eq 0) {
    Write-Host "Generating 50 MB sample dataset..."
    1..10 | ForEach-Object {
        $bytes = New-Object byte[] (5 * 1024 * 1024)
        (New-Object Random $_).NextBytes($bytes)
        [IO.File]::WriteAllBytes((Join-Path $srcDir "file_$_.bin"), $bytes)
    }
}

$foldZip = Join-Path $DataDir "fold_test.zip"
$foldOut = Join-Path $DataDir "fold_out"

Write-Host "`n--- Fold Compress (Space-saver) ---"
$t1 = Measure-Command {
    & $FoldBin compress $srcDir $foldZip --space-saver
}
Write-Host ("Fold Compress Time: {0:N2}s | Archive Size: {1:N2} MB" -f $t1.TotalSeconds, ((Get-Item $foldZip).Length / 1MB))

Write-Host "`n--- Fold Extract (Space-saver) ---"
$t2 = Measure-Command {
    & $FoldBin extract $foldZip $foldOut --space-saver
}
Write-Host ("Fold Extract Time: {0:N2}s | Remaining Archive Size: {1} bytes" -f $t2.TotalSeconds, (Get-Item $foldZip).Length)

# Optional 7-Zip comparison if 7z.exe is installed
$sevenZ = Get-Command 7z.exe -ErrorAction SilentlyContinue
if ($sevenZ) {
    $z7Out = Join-Path $DataDir "7z_test.zip"
    $t3 = Measure-Command { & 7z.exe a $z7Out $foldOut | Out-Null }
    Write-Host ("`n7-Zip Compress Time: {0:N2}s (Peak disk usage: ~2x source size)" -f $t3.TotalSeconds)
} else {
    Write-Host "`n7z.exe not found on PATH; skipping 7-Zip comparison."
}

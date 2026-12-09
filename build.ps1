# Build the release app and the pack exporter, then copy them to .\bin.
# Run from anywhere: .\build.ps1
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
Push-Location $root
try {
    cargo build --release -p fh6-app -p fh6-core --bin fh6-app --bin export_mod_pack
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $bin = Join-Path $root 'bin'
    New-Item -ItemType Directory -Force $bin | Out-Null
    try {
        Copy-Item (Join-Path $root 'target\release\fh6-app.exe') (Join-Path $bin 'FH6-Car-Extractor.exe') -Force
        Copy-Item (Join-Path $root 'target\release\export_mod_pack.exe') (Join-Path $bin 'export_mod_pack.exe') -Force
    } catch {
        Write-Host "Could not update $bin. Close FH6 Car Extractor if it is running, then run .\build.ps1 again." -ForegroundColor Red
        exit 1
    }
    Write-Host "Built $bin\FH6-Car-Extractor.exe"
} finally {
    Pop-Location
}

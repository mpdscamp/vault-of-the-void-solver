param(
    [switch]$Launch,
    [switch]$Autoplay,
    [double]$Speed = 1.0,
    [switch]$NoOverlay,
    [switch]$Bench,
    [switch]$Verify,
    [switch]$Dump
)

$ErrorActionPreference = "Stop"
$SolverDir = Join-Path $PSScriptRoot "solver"
$Exe = Join-Path $SolverDir "target\release\votv_solver.exe"

if (-not (Test-Path $Exe)) {
    Write-Host "[VotV] Building release solver..." -ForegroundColor Cyan
    Push-Location $SolverDir
    cargo build --release
    if ($LASTEXITCODE -ne 0) { Pop-Location; exit $LASTEXITCODE }
    Pop-Location
}

$cliArgs = @()
if ($Launch)    { $cliArgs += "--launch" }
if ($Autoplay)  { $cliArgs += "--autoplay" }
if ($Speed -ne 1.0) { $cliArgs += "--speed"; $cliArgs += "$Speed" }
if ($NoOverlay) { $cliArgs += "--no-overlay" }
if ($Bench)     { $cliArgs += "--bench" }
if ($Verify)    { $cliArgs += "--verify" }
if ($Dump)      { $cliArgs += "--dump" }

& $Exe @cliArgs
exit $LASTEXITCODE

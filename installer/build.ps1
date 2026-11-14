# Builds Panes.exe and target\installer\Panes-Setup.exe.
#   powershell -ExecutionPolicy Bypass -File installer\build.ps1 [-SkipBuild]
# Needs Inno Setup 6 (winget install JRSoftware.InnoSetup). The Parsec driver
# is not bundled: Setup downloads it from Parsec when it is missing.
param(
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

if (-not $SkipBuild) {
    # The static C runtime comes from .cargo\config.toml.
    cargo build --release --manifest-path "$root\Cargo.toml"
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
}

$iscc = @(
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 not found (winget install JRSoftware.InnoSetup)' }
& $iscc /Q "$PSScriptRoot\panes.iss"
if ($LASTEXITCODE -ne 0) { throw 'ISCC failed' }
Get-Item "$root\target\installer\Panes-Setup.exe"

<#
.SYNOPSIS
    Safely inspects and cleans regeneratable Rust dev build artifacts for OUTPOST Launcher.

.DESCRIPTION
    Preserves target\release, dist\, source code, Cargo.lock, user data, and .git history.
    Uses Cargo-aware cleanup (`cargo clean --profile dev`).
    Supports -DryRun to preview space that would be reclaimed.
#>
[CmdletBinding()]
param(
    [switch]$DryRun,
    [switch]$IncludeDebugIncrementalOnly
)

$ErrorActionPreference = "Stop"
$Root = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Push-Location $Root
try {
    # 1. Safety check: abort if Cargo/rustc/OUTPOST is currently running
    $active = Get-Process -Name cargo, rustc, rust-analyzer, outpost-launcher -ErrorAction SilentlyContinue
    if ($active) {
        Write-Error "Aborting: active build or launcher process detected ($($active.Name -join ', ')). Close them first."
        exit 1
    }

    function Get-DirBytes([string]$Path) {
        if (-not (Test-Path $Path)) { return [long]0 }
        $sum = (Get-ChildItem -LiteralPath $Path -Force -Recurse -File -ErrorAction SilentlyContinue |
            Measure-Object Length -Sum).Sum
        return [long]$sum
    }

    $debugDir = Join-Path $Root "target\debug"
    $incDir = Join-Path $debugDir "incremental"
    $releaseDir = Join-Path $Root "target\release"
    $distDir = Join-Path $Root "dist"

    $beforeDebug = Get-DirBytes $debugDir
    $beforeInc = Get-DirBytes $incDir
    $beforeRelease = Get-DirBytes $releaseDir
    $beforeDist = Get-DirBytes $distDir

    Write-Host "OUTPOST Launcher Build Artifact Cleanup"
    Write-Host "======================================="
    Write-Host ("target\debug            : {0:N2} GB" -f ($beforeDebug / 1GB))
    Write-Host ("target\debug\incremental: {0:N2} GB" -f ($beforeInc / 1GB))
    Write-Host ("target\release (KEEP)   : {0:N2} GB" -f ($beforeRelease / 1GB))
    Write-Host ("dist\ (KEEP)            : {0:N2} MB" -f ($beforeDist / 1MB))
    Write-Host ""

    if ($IncludeDebugIncrementalOnly) {
        $targetLabel = "target\debug\incremental"
        $planBytes = $beforeInc
    } else {
        $targetLabel = "target\debug (via 'cargo clean --profile dev')"
        $planBytes = $beforeDebug
    }

    if ($planBytes -eq 0) {
        Write-Host "Nothing to clean in $targetLabel."
        exit 0
    }

    Write-Host ("Planned cleanup: {0} (~{1:N2} GB)" -f $targetLabel, ($planBytes / 1GB))

    if ($DryRun) {
        Write-Host "[DRY RUN] No files were deleted."
        exit 0
    }

    $answer = Read-Host "Proceed with cleanup? (yes/no)"
    if ($answer -notin @('y', 'yes', 'Y', 'YES')) {
        Write-Host "Cancelled. No files were deleted."
        exit 0
    }

    if ($IncludeDebugIncrementalOnly) {
        if (Test-Path $incDir) {
            Remove-Item -LiteralPath $incDir -Recurse -Force
        }
    } else {
        cargo clean --profile dev
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    $afterDebug = Get-DirBytes $debugDir
    $reclaimed = [math]::Max([long]0, $beforeDebug - $afterDebug)
    Write-Host ""
    Write-Host ("Cleanup complete. Reclaimed: {0:N2} GB ({1:N2} MB)" -f ($reclaimed / 1GB), ($reclaimed / 1MB))
    Write-Host ("target\release preserved: {0:N2} GB" -f ((Get-DirBytes $releaseDir) / 1GB))
    Write-Host ("dist\ preserved         : {0:N2} MB" -f ((Get-DirBytes $distDir) / 1MB))
}
finally {
    Pop-Location
}

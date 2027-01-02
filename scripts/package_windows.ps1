# OUTPOST Launcher Windows x64 Release Packaging Script
$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root
try {
    if (-not $env:OUTPOST_MS_CLIENT_ID) {
        Write-Error "OUTPOST_MS_CLIENT_ID is required for official release packaging. Set it to your registered Microsoft Entra Public Client ID GUID (not a secret) and re-run."
        exit 1
    }
    $cidTrim = $env:OUTPOST_MS_CLIENT_ID.Trim()
    $cidUpper = $cidTrim.ToUpperInvariant()
    $parsedGuid = [Guid]::Empty
    if ($cidUpper -match "YOUR_|PLACEHOLDER|REPLACE_ME|CHANGEME|TODO|<|>" -or -not [Guid]::TryParse($cidTrim, [ref]$parsedGuid) -or $parsedGuid -eq [Guid]::Empty) {
        Write-Error "OUTPOST_MS_CLIENT_ID is invalid or a placeholder value. Refusing to build an official release package with an unverified Client ID."
        exit 1
    }
    Write-Host "Embedding validated build-time public OUTPOST_MS_CLIENT_ID into release binary (value redacted)."
    Write-Host "Building OUTPOST Launcher release binary (default features only; dev-offline-profiles forbidden)..."
    cargo build --release -p outpost-launcher --bin outpost-launcher --no-default-features
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
    $targetDir = $meta.target_directory
    $releaseExe = Join-Path $targetDir "release\outpost-launcher.exe"
    if (-not (Test-Path -LiteralPath $releaseExe)) {
        Write-Error "Expected release executable not found at: $releaseExe"
        exit 1
    }

    $Dist = Join-Path $Root "dist\outpost-launcher-windows-x64"
    $Assets = Join-Path $Dist "assets"
    New-Item -ItemType Directory -Force -Path $Dist | Out-Null
    New-Item -ItemType Directory -Force -Path $Assets | Out-Null

    Copy-Item -Force $releaseExe $Dist
    $distExe = Join-Path $Dist "outpost-launcher.exe"
    $srcHash = (Get-FileHash -LiteralPath $releaseExe -Algorithm SHA256).Hash
    $dstHash = (Get-FileHash -LiteralPath $distExe -Algorithm SHA256).Hash
    if ($srcHash -ne $dstHash) {
        Write-Error "SHA-256 verification failed after copying release executable to dist."
        exit 1
    }
    Write-Host "Verified SHA-256 match: $dstHash"
    Copy-Item -Force (Join-Path $Root "assets\outpost\outpost.ico") $Assets
    Copy-Item -Force (Join-Path $Root "assets\outpost\outpost_logo.png") $Assets
    Copy-Item -Force (Join-Path $Root "assets\outpost\outpost_splash.png") $Assets

    @"
$WshShell = New-Object -ComObject WScript.Shell
$Desktop = [Environment]::GetFolderPath("Desktop")
$Shortcut = $WshShell.CreateShortcut((Join-Path $Desktop "OUTPOST Launcher.lnk"))
$Shortcut.TargetPath = Join-Path $PSScriptRoot "outpost-launcher.exe"
$Shortcut.WorkingDirectory = $PSScriptRoot
$Shortcut.IconLocation = Join-Path $PSScriptRoot "assets\outpost.ico"
$Shortcut.Description = "OUTPOST Launcher - Official Minecraft: Java Edition"
$Shortcut.Save()
Write-Host "Created Desktop shortcut: OUTPOST Launcher.lnk"
"@ | Set-Content -Encoding UTF8 (Join-Path $Dist "Create-Desktop-Shortcut.ps1")

    @"
OUTPOST Launcher — Windows x64 Standalone Package
=================================================
OUTPOST Launcher is an independent third-party launcher for official
Minecraft: Java Edition and is not affiliated with Mojang Studios or
Microsoft Corporation.

1. Run outpost-launcher.exe to open OUTPOST Launcher.
2. Optional: Run Create-Desktop-Shortcut.ps1 to create a Desktop shortcut
   using the official OUTPOST icon.
3. Microsoft OAuth Setup:
   - This official release build includes OUTPOST's embedded public Microsoft Entra
     Application (Client) ID (no client secret is used or required).
   - No environment variable or manual Client ID configuration is needed to sign in.
4. Java Runtime Setup:
   - OUTPOST automatically detects system Java runtimes and can download official
     Eclipse Temurin Java 8 / 17 / 21 runtimes directly in Settings or on the Play screen.
5. Sign in with your Microsoft account via your default web browser (requires Minecraft: Java Edition ownership).
6. Select a Minecraft: Java Edition version and click PLAY MINECRAFT.
7. Launcher configuration is stored in %APPDATA%\.outpost\config\outpost_config.json.
8. Official Minecraft files are stored in %APPDATA%\.minecraft (or your chosen directory).
"@ | Set-Content -Encoding UTF8 (Join-Path $Dist "README.txt")

    Write-Host "Packaged OUTPOST Launcher at: $Dist"
}
finally {
    Pop-Location
}

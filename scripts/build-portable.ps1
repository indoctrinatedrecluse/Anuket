<#
.SYNOPSIS
    Builds the Anuket Windows packages (portable folder + zip + Inno Setup installer).

.DESCRIPTION
    Produces a self-contained, no-installer folder and zip under dist/, plus a
    Windows installer compiled from installer/anuket.iss with Inno Setup 6:

      dist/anuket-v<version>-windows-x64-portable/
        anuket.exe                  release binary (icon + version info embedded)
        assets/icons/anuket.ico     multi-size application icon
        assets/icons/anuket.png     1024px master mark
        examples/demo-workspace/    scripted demo project for `--provider demo`
        signing/                    public roots for the self-signed code-signing cert
        docs/SIGNING.md             how to verify/trust the self-signed signature
        docs/TROUBLESHOOTING.md     logs, crash reports, updater and install help
        README.md, CHANGELOG.md, LICENSE, LICENSE.GPL-3.0
        SHA256SUMS.txt              checksums of every packaged file
      dist/anuket-v<version>-windows-x64-portable.zip
      dist/anuket-v<version>-windows-x64-setup.exe     Windows installer
      dist/SHA256SUMS.txt           checksums of the zip and setup (for the release page)
      packaging/scoop/anuket.json   Scoop manifest for the emitted zip
      packaging/winget/<version>/   winget manifests for the emitted zip

    The script compiles `anuket-app` with the `gpui-shell` feature, verifies
    that the Anuket icon resource is embedded in the executable, then stages
    and archives the package, compiles the installer with ISCC.exe, and finally
    regenerates the Scoop/winget manifests (scripts/update-package-manifests.ps1).
    It is used by .github/workflows/release.yml on tag pushes and can be run
    locally (install Inno Setup 6, or pass -SkipInstaller to skip the setup).

.PARAMETER Version
    Override the package version. Defaults to `[workspace.package] version`
    from Cargo.toml. When running in GitHub Actions for a `v*` tag the tag
    must match the Cargo version.

.PARAMETER Offline
    Pass `--offline` to cargo (useful on machines without crates.io access).

.PARAMETER SkipBuild
    Reuse an existing release executable instead of running cargo.

.PARAMETER SkipInstaller
    Skip compiling and signing the Inno Setup installer (setup.exe).

.PARAMETER Sign
    Self-sign the packaged executable and the installer. Creates (or reuses)
    the indoctrinatedrecluse root CA and code-signing certificate via
    scripts/new-signing-cert.ps1, signs both files with scripts/sign.ps1, and
    ships the public certificate chain under signing/.

.PARAMETER NoSign
    Never sign, even when a matching code-signing certificate is already in
    the current user's certificate store.

.PARAMETER SigningCertThumbprint
    Sign with this specific certificate thumbprint instead of looking up the
    default indoctrinatedrecluse code-signing certificate.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/build-portable.ps1 -Offline

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/build-portable.ps1 -Offline -Sign
#>
param(
    [string]$Version = "",
    [string]$OutDir = "dist",
    [string]$Target = "",
    [switch]$Offline,
    [switch]$SkipBuild,
    [switch]$SkipInstaller,
    [switch]$Sign,
    [switch]$NoSign,
    [string]$SigningCertThumbprint = ""
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

# ---------------------------------------------------------------------------
# Version
# ---------------------------------------------------------------------------

if (-not $Version)
{
    $cargoToml = Get-Content (Join-Path $repoRoot "Cargo.toml") -Raw
    if ($cargoToml -match '(?ms)\[workspace\.package\].*?^\s*version\s*=\s*"([^"]+)"')
    {
        $Version = $Matches[1]
    }
    else
    {
        throw "could not read [workspace.package] version from Cargo.toml"
    }
}
$Version = $Version.TrimStart("v")

if ($env:GITHUB_REF_NAME -and $env:GITHUB_REF_NAME -match '^v(.+)$')
{
    $tagVersion = $Matches[1]
    if ($tagVersion -ne $Version)
    {
        throw "tag $env:GITHUB_REF_NAME does not match Cargo.toml version $Version"
    }
}

$arch = if ($Target -match 'aarch64') { "arm64" } else { "x64" }
$stageName = "anuket-v$Version-windows-$arch-portable"

function Find-Iscc
{
    if ($env:ISCC_PATH -and (Test-Path -LiteralPath $env:ISCC_PATH)) { return $env:ISCC_PATH }
    $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    foreach ($candidate in @(
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe"))
    {
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    if ($env:LOCALAPPDATA)
    {
        $local = Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"
        if (Test-Path -LiteralPath $local) { return $local }
    }
    return $null
}

# ---------------------------------------------------------------------------
# Build
# ---------------------------------------------------------------------------

$exeRel = if ($Target) { "target\$Target\release\anuket.exe" } else { "target\release\anuket.exe" }
$exePath = Join-Path $repoRoot $exeRel

if (-not $SkipBuild)
{
    Write-Host "==> cargo build --release -p anuket-app --features gpui-shell"
    $cargoArgs = @("build", "--release", "-p", "anuket-app", "--features", "gpui-shell", "--locked")
    if ($Target) { $cargoArgs += @("--target", $Target) }
    if ($Offline) { $cargoArgs += "--offline" }
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
}

if (-not (Test-Path $exePath))
{
    throw "release executable not found: $exePath"
}

# The .ico is compiled into an RC resource (ID 1) so Explorer, the taskbar and
# the GPUI window all pick it up from the binary itself. Verify it is there.
Add-Type -AssemblyName System.Drawing
$icon = [System.Drawing.Icon]::ExtractAssociatedIcon($exePath)
if ($null -eq $icon)
{
    throw "no icon resource embedded in $exePath"
}
$iconSize = "{0}x{1}" -f $icon.Width, $icon.Height
$icon.Dispose()
Write-Host "   executable: $exeRel (embedded icon $iconSize)"

# ---------------------------------------------------------------------------
# Stage
# ---------------------------------------------------------------------------

$distDir = Join-Path $repoRoot $OutDir
New-Item -ItemType Directory -Force -Path $distDir | Out-Null
$stageDir = Join-Path $distDir $stageName
if (Test-Path $stageDir) { Remove-Item -Recurse -Force $stageDir }
New-Item -ItemType Directory -Force -Path $stageDir | Out-Null

function Copy-Packaged([string]$Relative)
{
    $src = Join-Path $repoRoot $Relative
    if (-not (Test-Path $src)) { throw "missing packaged file: $Relative" }
    $dst = Join-Path $stageDir $Relative
    $parent = Split-Path -Parent $dst
    if (-not (Test-Path $parent)) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
    Copy-Item -Path $src -Destination $dst -Force
}

Write-Host "==> staging $stageName"
# Executable
$exeDst = Join-Path $stageDir "anuket.exe"
Copy-Item -Path $exePath -Destination $exeDst -Force

# ---------------------------------------------------------------------------
# Code signing (self-signed indoctrinatedrecluse CA -> code-signing cert)
# ---------------------------------------------------------------------------

$signingDir = Join-Path $repoRoot "assets\signing"
$signedExe = $false
$setupSignParams = $null
$signedSetup = $false
if ($NoSign)
{
    Write-Host "   code signing: skipped (-NoSign)"
}
else
{
    $certScript = Join-Path $PSScriptRoot "new-signing-cert.ps1"
    $signScript = Join-Path $PSScriptRoot "sign.ps1"
    if ($Sign -and -not $SigningCertThumbprint)
    {
        Write-Host "==> preparing self-signed code-signing certificate (indoctrinatedrecluse)"
        $LASTEXITCODE = 0
        & $certScript -OutDir $signingDir
        if ($LASTEXITCODE -ne 0) { throw "self-signed certificate generation failed" }
    }

    $haveCert = [bool]$SigningCertThumbprint
    if (-not $haveCert)
    {
        $leafSubject = "CN=indoctrinatedrecluse, O=indoctrinatedrecluse"
        foreach ($candidate in @(Get-ChildItem -Path Cert:\CurrentUser\My -CodeSigningCert -ErrorAction SilentlyContinue))
        {
            if ($candidate.HasPrivateKey -and $candidate.Subject -eq $leafSubject -and $candidate.NotAfter -gt (Get-Date).AddDays(1))
            {
                $haveCert = $true
                break
            }
        }
    }

    if ($haveCert)
    {
        Write-Host "==> signing anuket.exe with the self-signed indoctrinatedrecluse certificate"
        $signParams = @{ Path = $exeDst }
        if ($SigningCertThumbprint) { $signParams.Thumbprint = $SigningCertThumbprint }
        $LASTEXITCODE = 0
        & $signScript @signParams
        if ($LASTEXITCODE -ne 0) { throw "code signing failed" }
        $signedExe = $true
        $setupSignParams = $signParams
    }
    else
    {
        Write-Host "   code signing: skipped (no indoctrinatedrecluse code-signing certificate; pass -Sign to create one)"
    }
}

# Icon assets (also embedded in the exe; shipped alongside for shortcuts,
# Explorer associations and documentation).
Copy-Packaged "assets\icons\anuket.ico"
Copy-Packaged "assets\icons\anuket.png"

# Legal + docs
Copy-Packaged "LICENSE"
Copy-Packaged "LICENSE.GPL-3.0"
Copy-Packaged "README.md"
if (Test-Path (Join-Path $repoRoot "CHANGELOG.md")) { Copy-Packaged "CHANGELOG.md" }
if (Test-Path (Join-Path $repoRoot "docs\SIGNING.md")) { Copy-Packaged "docs\SIGNING.md" }
if (Test-Path (Join-Path $repoRoot "docs\TROUBLESHOOTING.md")) { Copy-Packaged "docs\TROUBLESHOOTING.md" }

# Public certificates for the self-signed code-signing chain (never private keys).
if ($signedExe -and (Test-Path $signingDir))
{
    $stageSigning = Join-Path $stageDir "signing"
    New-Item -ItemType Directory -Force -Path $stageSigning | Out-Null
    foreach ($certFile in @(Get-ChildItem -Path $signingDir -File | Where-Object { $_.Extension -in @(".cer", ".pem") }))
    {
        Copy-Item -Path $certFile.FullName -Destination (Join-Path $stageSigning $certFile.Name) -Force
    }
}

# Demo workspace so the portable build can be tried without any setup:
#   anuket.exe examples\demo-workspace --provider demo --prompt "..." --ui
$demoSrc = Join-Path $repoRoot "examples\demo-workspace"
if (Test-Path $demoSrc)
{
    $demoDst = Join-Path $stageDir "examples\demo-workspace"
    New-Item -ItemType Directory -Force -Path $demoDst | Out-Null
    Get-ChildItem -Path $demoSrc -Force | Where-Object { $_.Name -notin @(".git", ".anuket", "anuket-demo") } |
        ForEach-Object { Copy-Item -Path $_.FullName -Destination $demoDst -Recurse -Force }
    foreach ($stale in @("docs\health-check.md", "docs\api-notes.md"))
    {
        $stalePath = Join-Path $demoDst $stale
        if (Test-Path $stalePath) { Remove-Item -Force $stalePath }
    }
}

# ---------------------------------------------------------------------------
# Checksums + archive
# ---------------------------------------------------------------------------

$sumsPath = Join-Path $stageDir "SHA256SUMS.txt"
$sumLines = Get-ChildItem -Path $stageDir -Recurse -File |
    Where-Object { $_.FullName -ne $sumsPath } |
    Sort-Object FullName |
    ForEach-Object {
        $rel = $_.FullName.Substring($stageDir.Length + 1).Replace('\', '/')
        $hash = (Get-FileHash -Path $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $rel"
    }
[System.IO.File]::WriteAllLines($sumsPath, [string[]]$sumLines, (New-Object System.Text.UTF8Encoding($false)))

Add-Type -AssemblyName System.IO.Compression.FileSystem
$zipPath = Join-Path $distDir ($stageName + ".zip")
if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $stageDir,
    $zipPath,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $true)

$zipHash = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$zipName = Split-Path -Leaf $zipPath

# ---------------------------------------------------------------------------
# Windows installer (Inno Setup)
# ---------------------------------------------------------------------------

$setupPath = $null
if ($SkipInstaller)
{
    Write-Host "   installer: skipped (-SkipInstaller)"
}
else
{
    $iscc = Find-Iscc
    if (-not $iscc)
    {
        throw "ISCC.exe (Inno Setup 6) was not found; install Inno Setup 6, set ISCC_PATH, or pass -SkipInstaller"
    }
    $issPath = Join-Path $repoRoot "installer\anuket.iss"
    if (-not (Test-Path -LiteralPath $issPath)) { throw "missing installer script: $issPath" }

    Write-Host "==> compiling Windows installer (Inno Setup: $iscc)"
    & $iscc "/DAppVersion=$Version" "/DArch=$arch" $issPath
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup compilation failed with exit code $LASTEXITCODE" }

    $setupPath = Join-Path $distDir ("anuket-v$Version-windows-$arch-setup.exe")
    if (-not (Test-Path -LiteralPath $setupPath)) { throw "installer was not produced: $setupPath" }

    # The setup shares the Anuket application icon.
    Add-Type -AssemblyName System.Drawing
    $setupIcon = [System.Drawing.Icon]::ExtractAssociatedIcon($setupPath)
    if ($null -eq $setupIcon) { throw "no icon resource embedded in $setupPath" }
    $setupIconSize = "{0}x{1}" -f $setupIcon.Width, $setupIcon.Height
    $setupIcon.Dispose()
    Write-Host "   installer: $setupPath (embedded icon $setupIconSize)"

    if ($setupSignParams)
    {
        Write-Host "==> signing $(Split-Path -Leaf $setupPath) with the self-signed indoctrinatedrecluse certificate"
        $setupSign = @{ Path = $setupPath }
        if ($setupSignParams.ContainsKey("Thumbprint")) { $setupSign.Thumbprint = $setupSignParams.Thumbprint }
        $LASTEXITCODE = 0
        & (Join-Path $PSScriptRoot "sign.ps1") @setupSign
        if ($LASTEXITCODE -ne 0) { throw "installer code signing failed" }
        $signedSetup = $true
    }
}

# Release checksums: one manifest covering the zip and the setup executable.
$releaseSums = @("{0}  {1}" -f $zipHash, $zipName)
if ($setupPath -and (Test-Path -LiteralPath $setupPath))
{
    $setupHash = (Get-FileHash -Path $setupPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $setupName = Split-Path -Leaf $setupPath
    $releaseSums += ("{0}  {1}" -f $setupHash, $setupName)
}
[System.IO.File]::WriteAllText(
    (Join-Path $distDir "SHA256SUMS.txt"),
    (($releaseSums -join "`n") + "`n"),
    (New-Object System.Text.UTF8Encoding($false)))

$zipSize = [math]::Round((Get-Item $zipPath).Length / 1MB, 1)

# Package-manager manifests for this exact zip (Scoop + winget).
$manifestScript = Join-Path $PSScriptRoot "update-package-manifests.ps1"
if (Test-Path $manifestScript)
{
    & $manifestScript -Version $Version -ZipPath $zipPath
}

Write-Host "==> packages ready"
Write-Host "   folder: $stageDir"
Write-Host "   zip:    $zipPath ($zipSize MB)"
Write-Host "   sha256: $zipHash"
if ($setupPath -and (Test-Path -LiteralPath $setupPath))
{
    $setupSize = [math]::Round((Get-Item $setupPath).Length / 1MB, 1)
    Write-Host "   setup:  $setupPath ($setupSize MB)"
    if ($signedSetup) { Write-Host "   setup signed: yes (self-signed indoctrinatedrecluse)" }
}

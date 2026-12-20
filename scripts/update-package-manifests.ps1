<#
.SYNOPSIS
    Generates Scoop and winget manifests for an Anuket portable release zip.

.DESCRIPTION
    Reads the portable archive produced by scripts/build-portable.ps1, hashes it
    and renders package-manager manifests into packaging/:

      packaging/scoop/anuket.json
      packaging/winget/<version>/indoctrinatedrecluse.Anuket.yaml
      packaging/winget/<version>/indoctrinatedrecluse.Anuket.installer.yaml
      packaging/winget/<version>/indoctrinatedrecluse.Anuket.locale.en-US.yaml

    Every download URL points at the GitHub release asset
    https://github.com/indoctrinatedrecluse/Anuket/releases/download/v<version>/<zip>
    and the checksums are the SHA-256 of the exact zip. build-portable.ps1 runs
    this script automatically after creating the archive; the release workflow
    publishes the generated files alongside the zip.

.PARAMETER Version
    Package version (defaults to `[workspace.package] version` in Cargo.toml).

.PARAMETER ZipPath
    Path to the portable zip (defaults to
    dist/anuket-v<version>-windows-<arch>-portable.zip, x64 first, then arm64).

.PARAMETER OutDir
    Output directory for the manifests, relative to the repository root
    (default: packaging).

.PARAMETER ReleaseBaseUrl
    Override the release download base URL (default:
    https://github.com/indoctrinatedrecluse/Anuket/releases/download/v<version>).

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/update-package-manifests.ps1

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/update-package-manifests.ps1 -ZipPath dist\anuket-v1.4.0-windows-x64-portable.zip
#>
param(
    [string]$Version = "",
    [string]$ZipPath = "",
    [string]$OutDir = "packaging",
    [string]$ReleaseBaseUrl = ""
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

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

if (-not $ZipPath)
{
    $candidates = @(
        "dist\anuket-v$Version-windows-x64-portable.zip",
        "dist\anuket-v$Version-windows-arm64-portable.zip"
    )
    foreach ($candidate in $candidates)
    {
        $full = Join-Path $repoRoot $candidate
        if (Test-Path $full) { $ZipPath = $full; break }
    }
    if (-not $ZipPath)
    {
        throw "portable zip for $Version not found under dist/ - run scripts/build-portable.ps1 first"
    }
}
elseif (-not [System.IO.Path]::IsPathRooted($ZipPath))
{
    $ZipPath = Join-Path $repoRoot $ZipPath
}

if (-not (Test-Path $ZipPath))
{
    throw "portable zip not found: $ZipPath"
}

$zip = Get-Item $ZipPath
$zipName = $zip.Name
$stageName = [System.IO.Path]::GetFileNameWithoutExtension($zipName)
$arch = "x64"
if ($zipName -match '-(arm64|aarch64)-portable\.zip$')
{
    $arch = "arm64"
}
elseif ($zipName -notmatch '-(x64|x86_64)-portable\.zip$')
{
    throw "cannot determine architecture from zip name '$zipName'"
}
$scoopArch = if ($arch -eq "arm64") { "arm64" } else { "64bit" }

$shaLower = (Get-FileHash -Path $zip.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
$shaUpper = $shaLower.ToUpperInvariant()
$size = $zip.Length

if (-not $ReleaseBaseUrl)
{
    $ReleaseBaseUrl = "https://github.com/indoctrinatedrecluse/Anuket/releases/download/v$Version"
}
$ReleaseBaseUrl = $ReleaseBaseUrl.TrimEnd('/')
$url = "$ReleaseBaseUrl/$zipName"
$releaseNotesUrl = "https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v$Version"
$repoUrl = "https://github.com/indoctrinatedrecluse/Anuket"

$outRoot = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $repoRoot $OutDir }
$scoopDir = Join-Path $outRoot "scoop"
$wingetDir = Join-Path $outRoot "winget\$Version"
New-Item -ItemType Directory -Force -Path $scoopDir | Out-Null
New-Item -ItemType Directory -Force -Path $wingetDir | Out-Null

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

# ---------------------------------------------------------------------------
# Scoop manifest
# ---------------------------------------------------------------------------

$scoop = [ordered]@{
    version = $Version
    description = "Local-first unified agentic IDE: native desktop shell, first-party agent runtime, Git studio and API client in one Rust workspace."
    homepage = $repoUrl
    license = "LGPL-3.0-only"
    architecture = [ordered]@{
        $scoopArch = [ordered]@{
            url = $url
            hash = $shaLower
            extract_dir = $stageName
        }
    }
    bin = "anuket.exe"
    shortcuts = @(, @("anuket.exe", "Anuket"))
    checkver = [ordered]@{
        github = $repoUrl
    }
    autoupdate = [ordered]@{
        architecture = [ordered]@{
            $scoopArch = [ordered]@{
                url = "https://github.com/indoctrinatedrecluse/Anuket/releases/download/v`$version/anuket-v`$version-windows-$arch-portable.zip"
                extract_dir = "anuket-v`$version-windows-$arch-portable"
            }
        }
    }
}
$scoopJson = ($scoop | ConvertTo-Json -Depth 10) + "`n"
$scoopPath = Join-Path $scoopDir "anuket.json"
[System.IO.File]::WriteAllText($scoopPath, $scoopJson, $utf8NoBom)

# ---------------------------------------------------------------------------
# winget manifests (version, installer, default locale)
# ---------------------------------------------------------------------------

$manifestVersion = "1.10.0"
$packageId = "indoctrinatedrecluse.Anuket"

$versionYaml = @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.version.$manifestVersion.schema.json
# Generated by scripts/update-package-manifests.ps1 - do not edit by hand.
PackageIdentifier: $packageId
PackageVersion: $Version
DefaultLocale: en-US
ManifestType: version
ManifestVersion: $manifestVersion
"@

$installerYaml = @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.installer.$manifestVersion.schema.json
# Generated by scripts/update-package-manifests.ps1 - do not edit by hand.
PackageIdentifier: $packageId
PackageVersion: $Version
InstallerType: zip
NestedInstallerType: portable
NestedInstallerFiles:
  - RelativeFilePath: "$stageName\anuket.exe"
    PortableCommandAlias: anuket
Installers:
  - Architecture: $arch
    InstallerUrl: $url
    InstallerSha256: $shaUpper
ManifestType: installer
ManifestVersion: $manifestVersion
"@

$localeYaml = @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.defaultLocale.$manifestVersion.schema.json
# Generated by scripts/update-package-manifests.ps1 - do not edit by hand.
PackageIdentifier: $packageId
PackageVersion: $Version
PackageLocale: en-US
Publisher: indoctrinatedrecluse
PublisherUrl: https://github.com/indoctrinatedrecluse
PublisherSupportUrl: https://github.com/indoctrinatedrecluse/Anuket/issues
Author: Abhishek Mitra (indoctrinatedrecluse)
PackageName: Anuket
PackageUrl: $repoUrl
License: LGPL-3.0-only
LicenseUrl: https://github.com/indoctrinatedrecluse/Anuket/blob/master/LICENSE
Copyright: Copyright (C) 2026 Abhishek Mitra (indoctrinatedrecluse)
ShortDescription: Local-first unified agentic IDE in one native Rust workspace.
Description: |-
  Anuket is a native, local-first agentic IDE written in Rust that combines a
  GPUI desktop shell, a first-party plan/act agent runtime, an IDE with LSP and
  tree-sitter intelligence, Git Studio, an API client, project intelligence and
  local SQLite persistence in one workspace. This portable archive needs no
  installer or admin rights.
Moniker: anuket
Tags:
  - ide
  - agent
  - ai
  - rust
  - git
  - api-client
ReleaseNotesUrl: $releaseNotesUrl
ManifestType: defaultLocale
ManifestVersion: $manifestVersion
"@

$versionPath = Join-Path $wingetDir "$packageId.yaml"
$installerPath = Join-Path $wingetDir "$packageId.installer.yaml"
$localePath = Join-Path $wingetDir "$packageId.locale.en-US.yaml"
[System.IO.File]::WriteAllText($versionPath, ($versionYaml -replace "`r`n", "`n") + "`n", $utf8NoBom)
[System.IO.File]::WriteAllText($installerPath, ($installerYaml -replace "`r`n", "`n") + "`n", $utf8NoBom)
[System.IO.File]::WriteAllText($localePath, ($localeYaml -replace "`r`n", "`n") + "`n", $utf8NoBom)

Write-Host "==> package manifests ready"
Write-Host "   version:   $Version ($arch)"
Write-Host "   archive:   $zipName ($size bytes)"
Write-Host "   sha256:    $shaLower"
Write-Host "   scoop:     $scoopPath"
Write-Host "   winget:    $wingetDir"

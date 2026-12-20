<#
.SYNOPSIS
    Signs one or more executables with the self-signed indoctrinatedrecluse code-signing certificate.

.DESCRIPTION
    Locates the indoctrinatedrecluse code-signing certificate (from the current
    user's personal store, by -Thumbprint, or by importing -PfxPath) and applies
    an Authenticode SHA-256 signature using signtool.exe from the Windows SDK,
    falling back to Set-AuthenticodeSignature when signtool is unavailable.

    After signing, each file is verified with Get-AuthenticodeSignature and the
    embedded signer certificate thumbprint is checked against the signing
    certificate. Because the chain is self-signed and its root is not in the
    machine's trusted root store by default, the verification status is reported
    as-is and does not fail the script unless the signature is missing or was
    created by a different certificate.

.PARAMETER Path
    One or more executable files to sign.

.PARAMETER Thumbprint
    Thumbprint of the signing certificate in Cert:\CurrentUser\My. When omitted
    an existing unexpired code-signing certificate for -Subject is used.

.PARAMETER Subject
    Subject of the code-signing certificate to look up in the store.

.PARAMETER TimestampUrl
    Optional RFC 3161 timestamp server (for example
    http://timestamp.digicert.com). Omitted by default so signing works
    offline.

.PARAMETER PfxPath
    Optional PFX file to import temporarily into Cert:\CurrentUser\My for
    signing (removed again afterwards).

.PARAMETER PfxPassword
    Password for -PfxPath.

.PARAMETER AllowUntrusted
    Kept for script compatibility; untrusted-root verification status is always
    reported as a warning rather than a hard failure.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/sign.ps1 -Path target\release\anuket.exe

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/sign.ps1 -Path dist\anuket-v1.3.0-windows-x64-portable\anuket.exe -TimestampUrl http://timestamp.digicert.com
#>
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string[]]$Path,
    [string]$Thumbprint = "",
    [string]$Subject = "CN=indoctrinatedrecluse, O=indoctrinatedrecluse",
    [string]$TimestampUrl = "",
    [string]$PfxPath = "",
    [string]$PfxPassword = "",
    [switch]$AllowUntrusted
)

$ErrorActionPreference = "Stop"

function Find-SignTool
{
    if ($env:SIGNTOOL_PATH -and (Test-Path -LiteralPath $env:SIGNTOOL_PATH)) { return $env:SIGNTOOL_PATH }
    $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $roots = @(
        "C:\Program Files (x86)\Windows Kits\10\bin",
        "C:\Program Files\Windows Kits\10\bin"
    )
    foreach ($root in $roots)
    {
        if (-not (Test-Path -LiteralPath $root)) { continue }
        $candidates = @(Get-ChildItem -Path $root -Filter signtool.exe -Recurse -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match '\\x64\\' } |
            Sort-Object FullName -Descending)
        if ($candidates.Count -gt 0) { return $candidates[0].FullName }
    }
    return $null
}

$store = "Cert:\CurrentUser\My"
$imported = $null
$cert = $null

if ($Thumbprint)
{
    $cert = Get-Item -Path (Join-Path $store $Thumbprint) -ErrorAction Stop
}
elseif ($PfxPath)
{
    if (-not $PfxPassword) { throw "PfxPassword is required when -PfxPath is used" }
    $secure = ConvertTo-SecureString -String $PfxPassword -AsPlainText -Force
    $imported = @(Import-PfxCertificate -FilePath $PfxPath -CertStoreLocation $store -Password $secure)
    $cert = $imported | Where-Object { $_.HasPrivateKey } | Select-Object -First 1
}
else
{
    $cert = Get-ChildItem -Path $store -CodeSigningCert |
        Where-Object { $_.HasPrivateKey -and $_.Subject -eq $Subject -and $_.NotAfter -gt (Get-Date).AddDays(1) } |
        Sort-Object NotAfter -Descending |
        Select-Object -First 1
}

if ($null -eq $cert)
{
    throw "no code-signing certificate for '$Subject' found in $store; run scripts/new-signing-cert.ps1 first"
}
if (-not $cert.HasPrivateKey)
{
    throw "certificate $($cert.Thumbprint) has no private key and cannot sign"
}

$signtool = Find-SignTool
if ($signtool) { Write-Host "==> signing with signtool: $signtool" }
else { Write-Host "==> signing with Set-AuthenticodeSignature (signtool not found)" }
Write-Host "   certificate: $($cert.Subject) [$($cert.Thumbprint)]"

try
{
    foreach ($file in $Path)
    {
        $full = (Resolve-Path -LiteralPath $file).Path
        if ($signtool)
        {
            $arguments = @("sign", "/fd", "SHA256", "/sha1", $cert.Thumbprint, "/d", "Anuket")
            if ($TimestampUrl) { $arguments += @("/tr", $TimestampUrl, "/td", "SHA256") }
            $arguments += $full
            & $signtool @arguments | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "signtool failed for $full (exit code $LASTEXITCODE)" }
        }
        else
        {
            $signArgs = @{
                FilePath = $full
                Certificate = $cert
                HashAlgorithm = "SHA256"
            }
            if ($TimestampUrl) { $signArgs.TimestampServer = $TimestampUrl }
            Set-AuthenticodeSignature @signArgs | Out-Null
        }

        $verify = Get-AuthenticodeSignature -FilePath $full
        $signerMatch = $null -ne $verify.SignerCertificate -and
            $verify.SignerCertificate.Thumbprint -eq $cert.Thumbprint
        if (-not $signerMatch)
        {
            throw "signature missing or signed by a different certificate for $full (status=$($verify.Status): $($verify.StatusMessage))"
        }
        if ($verify.Status -eq "Valid")
        {
            Write-Host "   signed:   $file -> Valid"
        }
        else
        {
            Write-Warning ("signed:   $file -> $($verify.Status) ($($verify.StatusMessage)); " +
                "the self-signed root CA is not trusted on this machine yet " +
                "(see docs/SIGNING.md to trust indoctrinatedrecluse-root-ca.cer)")
        }
    }
}
finally
{
    if ($imported)
    {
        foreach ($item in $imported)
        {
            if ($item.Thumbprint -and (Test-Path -Path (Join-Path $store $item.Thumbprint)))
            {
                Remove-Item -Path (Join-Path $store $item.Thumbprint) -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

Write-Host "==> signing complete ($($Path.Count) file(s))"

<#
.SYNOPSIS
    Creates (or reuses) the self-signed indoctrinatedrecluse Root CA and code-signing certificate.

.DESCRIPTION
    Builds a standard two-tier self-signed chain in the current user's personal
    certificate store (Cert:\CurrentUser\My):

      root CA         CN=indoctrinatedrecluse Root CA, O=indoctrinatedrecluse
                      BasicConstraints CA=true (path length 1), KeyUsage
                      CertSign/CRLSign/DigitalSignature, RSA-4096, SHA-256
      code signing    CN=indoctrinatedrecluse, O=indoctrinatedrecluse
                      EKU Code Signing (1.3.6.1.5.5.7.3.3), KeyUsage
                      DigitalSignature, RSA-2048, SHA-256, issued by the CA

    Existing valid certificates with the same subjects are reused unless -Force
    is passed. The public certificates are exported as DER (.cer) and PEM
    (.pem) files into -OutDir so they can be shipped with the portable package
    and trusted by users. The private keys never leave the local certificate
    store unless an explicit -PfxPath export is requested.

    The PKI cmdlets (New-SelfSignedCertificate) live in Windows PowerShell 5.1,
    so when this script is invoked from PowerShell 7 it relaunches itself under
    powershell.exe automatically.

.PARAMETER Company
    Organisation / company name used in both certificate subjects. Defaults to
    `indoctrinatedrecluse`.

.PARAMETER CaCommonName
    Common name of the root CA certificate.

.PARAMETER OutDir
    Directory receiving the exported public certificates (.cer/.pem).

.PARAMETER PfxPath
    Optional path to export the code-signing certificate and private key as a
    password-protected PFX (for archiving or CI signing).

.PARAMETER PfxPassword
    Password for -PfxPath. A random password is generated when omitted.

.PARAMETER CaYears
    Validity of a newly created root CA in years (default 10).

.PARAMETER LeafYears
    Validity of a newly created code-signing certificate in years (default 3).

.PARAMETER Force
    Ignore existing certificates and generate a fresh CA + code-signing pair.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/new-signing-cert.ps1

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/new-signing-cert.ps1 -Force -OutDir dist\signing
#>
param(
    [string]$Company = "indoctrinatedrecluse",
    [string]$CaCommonName = "indoctrinatedrecluse Root CA",
    [string]$OutDir = "assets\signing",
    [string]$PfxPath = "",
    [string]$PfxPassword = "",
    [int]$CaYears = 10,
    [int]$LeafYears = 3,
    [switch]$Force
)

$ErrorActionPreference = "Stop"

# New-SelfSignedCertificate is a Windows PowerShell (PKI module) cmdlet; when
# running under PowerShell 7 relaunch the script in Windows PowerShell 5.1.
if ($PSVersionTable.PSEdition -and $PSVersionTable.PSEdition -ne "Desktop")
{
    $winPs = Join-Path $env:SystemRoot "System32\WindowsPowerShell\v1.0\powershell.exe"
    $argList = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $PSCommandPath)
    foreach ($entry in $PSBoundParameters.GetEnumerator())
    {
        if ($entry.Value -is [switch])
        {
            if ($entry.Value.IsPresent) { $argList += "-$($entry.Key)" }
        }
        else
        {
            $argList += @("-$($entry.Key)", [string]$entry.Value)
        }
    }
    & $winPs @argList
    exit $LASTEXITCODE
}

$store = "Cert:\CurrentUser\My"
$caSubject = "CN=$CaCommonName, O=$Company"
$leafSubject = "CN=$Company, O=$Company"

function Get-BasicConstraints([System.Security.Cryptography.X509Certificates.X509Certificate2]$Certificate)
{
    $ext = $Certificate.Extensions | Where-Object { $_.Oid.Value -eq "2.5.29.19" } | Select-Object -First 1
    if ($null -eq $ext) { return $null }
    try
    {
        $bc = [System.Security.Cryptography.X509Certificates.X509BasicConstraintsExtension]$ext
        return [pscustomobject]@{
            IsCA = $bc.CertificateAuthority
            PathLength = $bc.PathLengthConstraint
        }
    }
    catch
    {
        return $null
    }
}

function Get-FullPath([string]$PathValue)
{
    if ([System.IO.Path]::IsPathRooted($PathValue)) { return $PathValue }
    return (Join-Path (Get-Location).Path $PathValue)
}

function Export-PublicCert([System.Security.Cryptography.X509Certificates.X509Certificate2]$Certificate, [string]$Directory, [string]$BaseName)
{
    $cerPath = Join-Path $Directory "$BaseName.cer"
    Export-Certificate -Cert $Certificate -FilePath $cerPath -Type CERT -Force | Out-Null
    $pem = "-----BEGIN CERTIFICATE-----`n" +
        [Convert]::ToBase64String($Certificate.RawData, [System.Base64FormattingOptions]::InsertLineBreaks) +
        "`n-----END CERTIFICATE-----`n"
    $pemPath = Join-Path $Directory "$BaseName.pem"
    [System.IO.File]::WriteAllText($pemPath, $pem, (New-Object System.Text.UTF8Encoding($false)))
    return $cerPath
}

# ---------------------------------------------------------------------------
# Root CA: reuse an existing valid CA with the same subject unless -Force.
# ---------------------------------------------------------------------------

$existingCas = @()
foreach ($candidate in @(Get-ChildItem -Path $store))
{
    if (-not $candidate.HasPrivateKey) { continue }
    if ($candidate.Subject -ne $caSubject) { continue }
    if ($candidate.NotAfter -le (Get-Date).AddDays(60)) { continue }
    $bc = Get-BasicConstraints $candidate
    if ($null -ne $bc -and $bc.IsCA) { $existingCas += $candidate }
}

if ($Force)
{
    foreach ($old in $existingCas) { Remove-Item -Path $old.PSPath -Force }
    $existingCas = @()
}

$ca = $existingCas | Sort-Object NotAfter -Descending | Select-Object -First 1
if ($null -eq $ca)
{
    Write-Host "==> creating root CA: $caSubject"
    $ca = New-SelfSignedCertificate `
        -Subject $caSubject `
        -FriendlyName "$Company Root CA" `
        -CertStoreLocation $store `
        -KeyAlgorithm RSA -KeyLength 4096 -HashAlgorithm SHA256 `
        -KeyUsage CertSign, CRLSign, DigitalSignature `
        -KeyUsageProperty Sign `
        -TextExtension @("2.5.29.19={critical}{text}ca=1&pathlength=1") `
        -NotAfter (Get-Date).AddYears($CaYears) `
        -KeyExportPolicy Exportable
}
else
{
    Write-Host "==> reusing root CA: $($ca.Thumbprint)"
}

# ---------------------------------------------------------------------------
# Code-signing leaf certificate issued by the CA.
# ---------------------------------------------------------------------------

$existingLeaves = @()
foreach ($candidate in @(Get-ChildItem -Path $store -CodeSigningCert))
{
    if (-not $candidate.HasPrivateKey) { continue }
    if ($candidate.Subject -ne $leafSubject) { continue }
    if ($candidate.Issuer -ne $ca.Subject) { continue }
    if ($candidate.NotAfter -le (Get-Date).AddDays(30)) { continue }
    $existingLeaves += $candidate
}

if ($Force)
{
    foreach ($old in $existingLeaves) { Remove-Item -Path $old.PSPath -Force }
    $existingLeaves = @()
}

$leaf = $existingLeaves | Sort-Object NotAfter -Descending | Select-Object -First 1
if ($null -eq $leaf)
{
    Write-Host "==> issuing code-signing certificate: $leafSubject"
    $leaf = New-SelfSignedCertificate `
        -Subject $leafSubject `
        -FriendlyName "$Company Code Signing" `
        -CertStoreLocation $store `
        -KeyAlgorithm RSA -KeyLength 2048 -HashAlgorithm SHA256 `
        -KeyUsage DigitalSignature `
        -KeyUsageProperty Sign `
        -Type CodeSigningCert `
        -TextExtension @("2.5.29.19={critical}{text}ca=0") `
        -NotAfter (Get-Date).AddYears($LeafYears) `
        -KeyExportPolicy Exportable `
        -Signer $ca
}
else
{
    Write-Host "==> reusing code-signing certificate: $($leaf.Thumbprint)"
}

# ---------------------------------------------------------------------------
# Export public certificates (+ optional PFX for archiving / CI).
# ---------------------------------------------------------------------------

$outPath = Get-FullPath $OutDir
New-Item -ItemType Directory -Force -Path $outPath | Out-Null

$caCer = Export-PublicCert -Certificate $ca -Directory $outPath -BaseName "$Company-root-ca"
$leafCer = Export-PublicCert -Certificate $leaf -Directory $outPath -BaseName "$Company-codesign"

Write-Host "==> self-signed signing chain ready"
Write-Host "   root CA:         $($ca.Subject) [$($ca.Thumbprint)] valid until $($ca.NotAfter.ToString('yyyy-MM-dd'))"
Write-Host "   code signing:    $($leaf.Subject) [$($leaf.Thumbprint)] valid until $($leaf.NotAfter.ToString('yyyy-MM-dd'))"
Write-Host "   public certs:    $caCer"
Write-Host "                    $leafCer"

if ($PfxPath)
{
    $pfxFull = Get-FullPath $PfxPath
    $pfxParent = Split-Path -Parent $pfxFull
    if ($pfxParent -and -not (Test-Path $pfxParent)) { New-Item -ItemType Directory -Force -Path $pfxParent | Out-Null }
    $generatedPassword = $false
    if (-not $PfxPassword)
    {
        $PfxPassword = [Guid]::NewGuid().ToString("N")
        $generatedPassword = $true
    }
    $secure = ConvertTo-SecureString -String $PfxPassword -AsPlainText -Force
    Export-PfxCertificate -Cert $leaf -FilePath $pfxFull -Password $secure | Out-Null
    Write-Host "   PFX export:      $pfxFull"
    if ($generatedPassword)
    {
        Write-Host "   PFX password:    $PfxPassword (generated; store it safely)"
    }
}

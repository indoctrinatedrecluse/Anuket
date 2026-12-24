# Code signing (self-signed indoctrinatedrecluse CA)

Anuket's Windows releases are signed with a **self-signed** Authenticode chain
issued by and for `indoctrinatedrecluse`. No commercial certificate authority
is involved, so Windows will show *Unknown publisher* (and SmartScreen may
still warn) until you explicitly trust the included root CA. The signature is
real and verifiable; it proves the executable came from this build pipeline and
was not modified afterwards.

## Certificate chain

| Role | Subject | Details |
| --- | --- | --- |
| Root CA | `CN=indoctrinatedrecluse Root CA, O=indoctrinatedrecluse` | RSA-4096, SHA-256, `BasicConstraints CA=true, pathlen=1`, `KeyUsage CertSign/CRLSign/DigitalSignature`, valid 10 years |
| Code signing | `CN=indoctrinatedrecluse, O=indoctrinatedrecluse` | RSA-2048, SHA-256, EKU Code Signing (`1.3.6.1.5.5.7.3.3`), issued by the Root CA, valid 3 years |

The signed `anuket.exe` and the Windows installer
`anuket-v<version>-windows-x64-setup.exe` both carry the code-signing
certificate; the portable package ships the matching public certificates under
`signing/`:

- `signing/indoctrinatedrecluse-root-ca.cer` (DER) and `.pem`
- `signing/indoctrinatedrecluse-codesign.cer` (DER) and `.pem`

Private keys never leave the build machine's certificate store
(`Cert:\CurrentUser\My`) unless explicitly exported as a password-protected PFX.

## Verify a signature

```powershell
Get-AuthenticodeSignature .\anuket.exe, .\anuket-v1.6.0-windows-x64-setup.exe |
    Format-List Status, StatusMessage, @{n='Subject';e={$_.SignerCertificate.Subject}},
                       @{n='Issuer';e={$_.SignerCertificate.Issuer}},
                       @{n='Thumbprint';e={$_.SignerCertificate.Thumbprint}}
```

Before the root CA is trusted, expect `Status : UnknownError` with the message
*A certificate chain processed, but terminated in a root certificate which is
not trusted by the trust provider*. The signer must be
`CN=indoctrinatedrecluse, O=indoctrinatedrecluse` issued by
`CN=indoctrinatedrecluse Root CA, O=indoctrinatedrecluse`.

## Trust the root CA on your machine

Trusting the root CA is opt-in and per-user (no administrator required):

```powershell
Import-Certificate -FilePath .\signing\indoctrinatedrecluse-root-ca.cer -CertStoreLocation Cert:\CurrentUser\Root
```

Afterwards `Get-AuthenticodeSignature .\anuket.exe` reports `Status : Valid` (and
the same for the installer executable).
To remove the trust later:

```powershell
Get-ChildItem Cert:\CurrentUser\Root |
    Where-Object { $_.Subject -eq 'CN=indoctrinatedrecluse Root CA, O=indoctrinatedrecluse' } |
    Remove-Item
```

## Reproduce or sign a build yourself

```powershell
# 1. Create (or reuse) the local CA + code-signing certificate and export the
#    public certificates into assets/signing/ (generated output; gitignored,
#    and the release workflow recreates its own chain on the runner).
powershell -ExecutionPolicy Bypass -File scripts/new-signing-cert.ps1

# 2. Sign an executable from Cert:\CurrentUser\My (signtool.exe preferred,
#    Set-AuthenticodeSignature fallback). Add -TimestampUrl for RFC 3161
#    timestamping when online.
powershell -ExecutionPolicy Bypass -File scripts/sign.ps1 -Path target\release\anuket.exe

# 3. Build the portable package and installer, and self-sign both in one step.
powershell -ExecutionPolicy Bypass -File scripts/build-portable.ps1 -Sign -Offline
```

`scripts/build-portable.ps1 -Sign` creates the chain automatically when none
exists and signs both `anuket.exe` and the compiled setup executable (this is
what `.github/workflows/release.yml` does on every tag push;
GitHub's runner starts with an empty store, so each CI release gets a fresh CA
whose public certificate is shipped inside that release's `signing/` folder).
If you want stable signatures across releases, export the certificate once and
reuse it:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/new-signing-cert.ps1 -PfxPath signing.pfx
# Later / on CI:
powershell -ExecutionPolicy Bypass -File scripts/sign.ps1 -Path .\anuket.exe -PfxPath signing.pfx -PfxPassword '<password>'
```

## Limits of self-signing

- Self-signed Authenticode signatures are **not** trusted by default on other
  machines; users must trust `indoctrinatedrecluse-root-ca.cer` themselves.
- SmartScreen and browser reputation checks are not bypassed.
- If a publicly trusted signing identity is obtained later, pass its
  thumbprint with `-SigningCertThumbprint` (no script changes needed).

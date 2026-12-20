# Package-manager manifests

Generated files for installing the portable Windows archive with Scoop or
winget. They are produced by
[`scripts/update-package-manifests.ps1`](../scripts/update-package-manifests.ps1)
from the exact zip uploaded to a GitHub release, so the checksums always match
the published asset. The manifests are **build output** (`/packaging/scoop/` and
`/packaging/winget/` are gitignored); the published copies live on each release
as assets.

```text
packaging/
├─ scoop/
│  └─ anuket.json                                        # Scoop manifest
└─ winget/
   └─ <version>/
      ├─ indoctrinatedrecluse.Anuket.yaml                # winget version manifest
      ├─ indoctrinatedrecluse.Anuket.installer.yaml      # zip + portable nested installer
      └─ indoctrinatedrecluse.Anuket.locale.en-US.yaml   # default locale metadata
```

## Regenerate

```powershell
# 1. Build the portable zip (also regenerates the manifests at the end)
powershell -ExecutionPolicy Bypass -File scripts\build-portable.ps1

# 2. Or regenerate the manifests for an existing zip
powershell -ExecutionPolicy Bypass -File scripts\update-package-manifests.ps1 `
    -ZipPath dist\anuket-v1.3.1-windows-x64-portable.zip
```

Both scripts default to the `[workspace.package] version` in `Cargo.toml`. The
GitHub Actions release workflow runs the build script on every `v*` tag and
uploads the generated manifests alongside the zip and `SHA256SUMS.txt`.

## Install

Scoop (manifest fetched straight from the release):

```powershell
scoop install https://github.com/indoctrinatedrecluse/Anuket/releases/download/v1.3.1/anuket.json
```

winget (from a local build's generated manifests, or the `*.yaml` assets
downloaded from the release into one folder):

```powershell
winget install --manifest packaging\winget\1.3.1
```

Both install the portable zip and expose `anuket` on `PATH`. Neither requires
administrator rights, and neither registers an uninstaller beyond removing the
extracted folder.

## Notes

- The winget `InstallerSha256` is uppercase and the Scoop `hash` lowercase; both
  are the SHA-256 of the zip file itself (not of `anuket.exe`).
- `extract_dir` / `RelativeFilePath` point at the single top-level folder inside
  the archive (`anuket-v<version>-windows-<arch>-portable`).
- The release executable and installer are signed with a self-signed
  `indoctrinatedrecluse` certificate; package managers do not verify
  Authenticode by default, but see
  [`docs/SIGNING.md`](../docs/SIGNING.md) if you want Windows to trust it.
- Manifests are regenerated with every release and are not committed; the
  `anuket.json` and `indoctrinatedrecluse.Anuket*.yaml` files attached to the
  release are the authoritative published copies.

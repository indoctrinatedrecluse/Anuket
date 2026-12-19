#!/usr/bin/env bash
# Builds the Anuket portable packages for Linux and macOS.
#
# Produces, under dist/:
#
#   Linux:
#     dist/anuket-v<version>-linux-<arch>-portable/
#       anuket                         release executable (gpui-shell feature)
#       assets/icons/anuket.png        1024px master mark
#       examples/demo-workspace/       scripted demo project for `--provider demo`
#       docs/TROUBLESHOOTING.md        logs, crash reports, updater help
#       README.md, CHANGELOG.md, LICENSE, LICENSE.GPL-3.0
#       SHA256SUMS.txt                 checksums of every packaged file
#     dist/anuket-v<version>-linux-<arch>-portable.tar.gz
#
#   macOS:
#     dist/anuket-v<version>-macos-<arch>-portable/
#       anuket -> Anuket.app/Contents/MacOS/anuket     convenience symlink
#       Anuket.app/Contents/MacOS/anuket               release executable
#       Anuket.app/Contents/Info.plist                 bundle metadata
#       Anuket.app/Contents/Resources/anuket.icns      generated from anuket.png
#       assets/icons/anuket.png, docs/, examples/, README.md, ... (as above)
#       SHA256SUMS.txt
#     dist/anuket-v<version>-macos-<arch>-portable.tar.gz
#
#   Both:
#     dist/SHA256SUMS.txt              checksum of the produced tarball
#
# The Windows packages (portable zip, Inno Setup installer and Scoop/winget
# manifests, self-signed with the indoctrinatedrecluse Authenticode
# certificate) are built by scripts/build-portable.ps1. The Unix packages are
# not code signed; the macOS app bundle is ad-hoc signed (`codesign -s -`) so
# the arm64 executable can run without a developer certificate.
#
# Used by .github/workflows/release.yml on `v*` tag pushes and runnable
# directly on a Linux or macOS host:
#
#   ./scripts/build-portable.sh [--offline] [--target <triple>]
#
# Options:
#   --version <v>     Override the package version (default: [workspace.package]
#                     version from Cargo.toml). When running in GitHub Actions
#                     for a `v*` tag the tag must match the Cargo version.
#   --out-dir <dir>   Output directory (default: dist).
#   --target <triple> Cross-compile with `cargo build --target <triple>`; the
#                     arch suffix is derived from the triple.
#   --offline         Pass `--offline` to cargo.
#   --skip-build      Reuse an existing release executable instead of running
#                     cargo.
#   -h, --help        Show this help.

set -euo pipefail

usage() {
  awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "${BASH_SOURCE[0]}"
}

version=""
out_dir="dist"
target=""
offline=0
skip_build=0

while [ $# -gt 0 ]; do
  case "$1" in
    --version)
      [ $# -ge 2 ] || { echo "error: --version needs a value" >&2; exit 2; }
      version="$2"
      shift 2
      ;;
    --out-dir)
      [ $# -ge 2 ] || { echo "error: --out-dir needs a value" >&2; exit 2; }
      out_dir="$2"
      shift 2
      ;;
    --target)
      [ $# -ge 2 ] || { echo "error: --target needs a value" >&2; exit 2; }
      target="$2"
      shift 2
      ;;
    --offline)
      offline=1
      shift
      ;;
    --skip-build)
      skip_build=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

# ---------------------------------------------------------------------------
# Version
# ---------------------------------------------------------------------------

if [ -z "$version" ]; then
  version="$(awk '
    /^\[workspace\.package\]/ { section = 1; next }
    /^\[/ { section = 0 }
    section && $1 == "version" { gsub(/"/, "", $3); print $3; exit }
  ' Cargo.toml)"
fi
version="${version#v}"
if [ -z "$version" ]; then
  echo "error: could not read [workspace.package] version from Cargo.toml" >&2
  exit 1
fi

if [ -n "${GITHUB_REF_NAME:-}" ]; then
  case "$GITHUB_REF_NAME" in
    v*)
      tag_version="${GITHUB_REF_NAME#v}"
      if [ "$tag_version" != "$version" ]; then
        echo "error: tag $GITHUB_REF_NAME does not match Cargo.toml version $version" >&2
        exit 1
      fi
      ;;
  esac
fi

# ---------------------------------------------------------------------------
# Platform
# ---------------------------------------------------------------------------

case "$(uname -s)" in
  Linux*) os="linux" ;;
  Darwin*) os="macos" ;;
  *)
    echo "error: unsupported OS $(uname -s); Windows is built by scripts/build-portable.ps1" >&2
    exit 1
    ;;
esac

if [ -n "$target" ]; then
  case "$target" in
    *aarch64*|*arm64*) arch="arm64" ;;
    *) arch="x64" ;;
  esac
else
  case "$(uname -m)" in
    x86_64|amd64) arch="x64" ;;
    arm64|aarch64) arch="arm64" ;;
    *)
      echo "error: unsupported architecture $(uname -m)" >&2
      exit 1
      ;;
  esac
fi

bin_rel="target/release/anuket"
if [ -n "$target" ]; then
  bin_rel="target/$target/release/anuket"
fi

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    echo "error: neither sha256sum nor shasum is available" >&2
    exit 1
  fi
}

# ---------------------------------------------------------------------------
# Build
# ---------------------------------------------------------------------------

if [ "$skip_build" -eq 0 ]; then
  echo "==> cargo build --release -p anuket-app --features gpui-shell"
  cargo_args=(build --release -p anuket-app --features gpui-shell --locked)
  if [ -n "$target" ]; then cargo_args+=(--target "$target"); fi
  if [ "$offline" -eq 1 ]; then cargo_args+=(--offline); fi
  cargo "${cargo_args[@]}"
fi

if [ ! -f "$bin_rel" ]; then
  echo "error: release executable not found: $bin_rel" >&2
  exit 1
fi

# ---------------------------------------------------------------------------
# Stage
# ---------------------------------------------------------------------------

dist_dir="$repo_root/$out_dir"
stage_name="anuket-v$version-$os-$arch-portable"
stage_dir="$dist_dir/$stage_name"
mkdir -p "$dist_dir"
rm -rf "$stage_dir"
mkdir -p "$stage_dir"

copy_packaged() {
  local rel="$1"
  if [ ! -f "$repo_root/$rel" ]; then
    echo "error: missing packaged file: $rel" >&2
    exit 1
  fi
  mkdir -p "$(dirname "$stage_dir/$rel")"
  cp "$repo_root/$rel" "$stage_dir/$rel"
}

make_icns() {
  local source="$1" output="$2" work size double
  work="$(mktemp -d)"
  mkdir -p "$work/anuket.iconset"
  for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z "$size" "$size" "$source" \
      --out "$work/anuket.iconset/icon_${size}x${size}.png" >/dev/null
    sips -z "$double" "$double" "$source" \
      --out "$work/anuket.iconset/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$work/anuket.iconset" -o "$output"
  rm -rf "$work"
}

echo "==> staging $stage_name"
if [ "$os" = "linux" ]; then
  cp "$repo_root/$bin_rel" "$stage_dir/anuket"
  chmod +x "$stage_dir/anuket"
else
  bundle="$stage_dir/Anuket.app"
  contents="$bundle/Contents"
  mkdir -p "$contents/MacOS" "$contents/Resources"
  cp "$repo_root/$bin_rel" "$contents/MacOS/anuket"
  chmod +x "$contents/MacOS/anuket"
  cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>Anuket</string>
  <key>CFBundleExecutable</key>
  <string>anuket</string>
  <key>CFBundleIconFile</key>
  <string>anuket</string>
  <key>CFBundleIdentifier</key>
  <string>com.indoctrinatedrecluse.anuket</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Anuket</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$version</string>
  <key>CFBundleVersion</key>
  <string>$version</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
</dict>
</plist>
PLIST
  make_icns "$repo_root/assets/icons/anuket.png" "$contents/Resources/anuket.icns"
  # Convenience launcher at the package root so `./anuket` works like the
  # Linux/Windows portable builds.
  ln -s "Anuket.app/Contents/MacOS/anuket" "$stage_dir/anuket"

  # Ad-hoc signature (no developer certificate); required for arm64 binaries
  # to run and validates the bundle seal.
  echo "==> ad-hoc signing Anuket.app"
  codesign --force --deep --sign - "$bundle"
  codesign --verify --deep --strict "$bundle"
fi

# Icon + legal + docs (macOS keeps the icon inside the bundle as .icns; the
# png is shipped alongside on both platforms for desktop entries/docs).
copy_packaged "assets/icons/anuket.png"
copy_packaged "LICENSE"
copy_packaged "LICENSE.GPL-3.0"
copy_packaged "README.md"
if [ -f "$repo_root/CHANGELOG.md" ]; then copy_packaged "CHANGELOG.md"; fi
if [ -f "$repo_root/docs/TROUBLESHOOTING.md" ]; then copy_packaged "docs/TROUBLESHOOTING.md"; fi

# Demo workspace so the portable build can be tried without any setup:
#   ./anuket examples/demo-workspace --provider demo --prompt "..." --ui
if [ -d "$repo_root/examples/demo-workspace" ]; then
  demo_dst="$stage_dir/examples/demo-workspace"
  mkdir -p "$demo_dst"
  cp -R "$repo_root/examples/demo-workspace/." "$demo_dst/"
  rm -rf "$demo_dst/.git" "$demo_dst/.anuket" "$demo_dst/anuket-demo"
  rm -f "$demo_dst/docs/health-check.md" "$demo_dst/docs/api-notes.md"
fi

# ---------------------------------------------------------------------------
# Checksums + archive
# ---------------------------------------------------------------------------

sums_path="$stage_dir/SHA256SUMS.txt"
(
  cd "$stage_dir"
  find . -type f ! -name SHA256SUMS.txt | LC_ALL=C sort | sed 's|^\./||' |
    while IFS= read -r rel; do
      printf '%s  %s\n' "$(sha256_of "$rel")" "$rel"
    done
) > "$sums_path"

archive_name="$stage_name.tar.gz"
archive_path="$dist_dir/$archive_name"
rm -f "$archive_path"
if [ "$os" = "macos" ]; then
  COPYFILE_DISABLE=1 tar --no-mac-metadata -C "$dist_dir" -czf "$archive_path" "$stage_name"
else
  tar -C "$dist_dir" -czf "$archive_path" "$stage_name"
fi

archive_hash="$(sha256_of "$archive_path")"
printf '%s  %s\n' "$archive_hash" "$archive_name" > "$dist_dir/SHA256SUMS.txt"

archive_bytes="$(wc -c < "$archive_path" | tr -d ' ')"
archive_mb="$(awk -v bytes="$archive_bytes" 'BEGIN { printf "%.1f", bytes / 1048576 }')"

echo "==> package ready"
echo "   folder:  $stage_dir"
echo "   archive: $archive_path ($archive_mb MB)"
echo "   sha256:  $archive_hash"

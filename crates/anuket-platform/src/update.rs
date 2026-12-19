//! Update-checking primitives (§19.15 build, packaging, distribution).
//!
//! Pure logic shared by the CLI updater and tests: semantic version
//! comparison, GitHub release JSON parsing, portable-package and Windows
//! installer asset selection per platform, `SHA256SUMS.txt` parsing and
//! SHA-256 file/byte hashing. The network transport lives in `anuket-app` so
//! this crate stays dependency-light and testable offline.

use std::fmt;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Public repository slug (`owner/name`).
pub const REPO: &str = "indoctrinatedrecluse/Anuket";

/// GitHub "latest release" API endpoint polled by `anuket --check-update`.
pub const RELEASE_API_URL: &str =
    "https://api.github.com/repos/indoctrinatedrecluse/Anuket/releases/latest";

/// Human-facing releases page.
pub const RELEASES_URL: &str = "https://github.com/indoctrinatedrecluse/Anuket/releases";

/// Name of the checksum asset published alongside each portable zip.
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";

/// A loose semantic version (`MAJOR.MINOR.PATCH[-PRERELEASE]`), with an
/// optional leading `v` accepted on parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl Version {
    /// Parse `v1.2.3`, `1.2.3`, `1.2` or `1.2.3-rc.1`; build metadata (`+...`)
    /// is ignored.
    pub fn parse(raw: &str) -> Option<Version> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let without_build = without_v.split('+').next().unwrap_or(without_v);
        let (core, pre) = match without_build.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, Some(pre.to_string())),
            Some((core, _)) => (core, None),
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = match parts.next() {
            Some(part) => part.parse::<u64>().ok()?,
            None => 0,
        };
        let patch = match parts.next() {
            Some(part) => part.parse::<u64>().ok()?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Version {
            major,
            minor,
            patch,
            pre,
        })
    }

    /// True when `self` is a newer version than `other`.
    pub fn is_newer_than(&self, other: &Version) -> bool {
        let core = (self.major, self.minor, self.patch);
        let other_core = (other.major, other.minor, other.patch);
        if core != other_core {
            return core > other_core;
        }
        match (&self.pre, &other.pre) {
            (None, None) => false,
            (None, Some(_)) => true,
            (Some(_), None) => false,
            (Some(left), Some(right)) => left > right,
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = &self.pre {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

/// One downloadable release artifact as returned by the GitHub API.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub content_type: String,
}

/// GitHub release payload (only the fields the updater needs).
#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

/// Outcome of comparing the running build with the latest published release.
#[derive(Debug, Clone)]
pub struct UpdateCheck {
    pub current: String,
    pub latest: String,
    pub platform: String,
    pub update_available: bool,
    pub release_url: Option<String>,
    pub published_at: Option<String>,
    pub notes: Option<String>,
    pub asset: Option<ReleaseAsset>,
    pub installer: Option<ReleaseAsset>,
    pub checksums_asset: Option<ReleaseAsset>,
}

impl UpdateCheck {
    /// Multi-line human-readable report used by `anuket --check-update`.
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("Anuket {} ({})\n", self.current, self.platform));
        let published = self
            .published_at
            .as_deref()
            .map(|date| format!(" (published {date})"))
            .unwrap_or_default();
        out.push_str(&format!("Latest release: {}{published}\n", self.latest));
        out.push_str(&format!(
            "Update available: {}\n",
            if self.update_available { "yes" } else { "no" }
        ));
        if let Some(url) = &self.release_url {
            out.push_str(&format!("Release page: {url}\n"));
        }
        match &self.asset {
            Some(asset) => out.push_str(&format!(
                "Platform package: {} ({} bytes)\n",
                asset.name, asset.size
            )),
            None => out.push_str(
                "Platform package: (this release has no portable archive for the current platform)\n",
            ),
        }
        if let Some(installer) = &self.installer {
            out.push_str(&format!(
                "Windows installer: {} ({} bytes)\n",
                installer.name, installer.size
            ));
        }
        out.push_str(&format!(
            "Checksums: {}\n",
            match &self.checksums_asset {
                Some(asset) => asset.name.as_str(),
                None => "not published",
            }
        ));
        if let Some(notes) = &self.notes {
            let trimmed = notes.trim();
            if !trimmed.is_empty() {
                out.push_str("Release notes:\n");
                let mut chars = 0usize;
                for line in trimmed.lines().take(14) {
                    if chars >= 4000 {
                        out.push_str("  ...\n");
                        break;
                    }
                    let clipped: String = line.chars().take(200).collect();
                    chars += clipped.len();
                    out.push_str("  ");
                    out.push_str(&clipped);
                    out.push('\n');
                }
            }
        }
        out
    }
}

/// Parse the raw JSON body of a GitHub release API response.
pub fn parse_release_json(text: &str) -> Result<ReleaseInfo> {
    serde_json::from_str::<ReleaseInfo>(text).context("parse GitHub release JSON")
}

/// Asset name fragments expected for the given OS / architecture.
pub fn platform_asset_markers(os: &str, arch: &str) -> Vec<&'static str> {
    match (os, arch) {
        ("windows", "x86_64" | "x64" | "amd64") => vec!["windows-x64-portable.zip"],
        ("windows", "aarch64" | "arm64") => {
            vec!["windows-arm64-portable.zip", "windows-aarch64-portable.zip"]
        }
        ("linux", "x86_64" | "x64") => vec!["linux-x64-portable", "linux-x86_64"],
        ("linux", "aarch64" | "arm64") => vec!["linux-arm64-portable", "linux-aarch64"],
        ("macos", "aarch64" | "arm64") => vec!["macos-arm64-portable", "macos-aarch64"],
        ("macos", "x86_64" | "x64") => vec!["macos-x64-portable", "macos-x86_64"],
        _ => Vec::new(),
    }
}

/// Pick the portable archive for the current platform from a release's assets.
pub fn select_platform_asset<'a>(
    assets: &'a [ReleaseAsset],
    os: &str,
    arch: &str,
) -> Option<&'a ReleaseAsset> {
    let markers = platform_asset_markers(os, arch);
    if markers.is_empty() {
        return None;
    }
    assets.iter().find(|asset| {
        let name = asset.name.to_ascii_lowercase();
        !name.contains("sha256") && markers.iter().any(|marker| name.contains(marker))
    })
}

/// Asset name fragments expected for the Windows installer (setup) of the
/// given OS / architecture. Empty on platforms without an installer.
pub fn platform_installer_markers(os: &str, arch: &str) -> Vec<&'static str> {
    match (os, arch) {
        ("windows", "x86_64" | "x64" | "amd64") => vec!["windows-x64-setup.exe"],
        ("windows", "aarch64" | "arm64") => {
            vec!["windows-arm64-setup.exe", "windows-aarch64-setup.exe"]
        }
        _ => Vec::new(),
    }
}

/// Pick the Windows installer (setup executable) for the current platform from
/// a release's assets. Never matches the portable archive or the checksum
/// manifest.
pub fn select_installer_asset<'a>(
    assets: &'a [ReleaseAsset],
    os: &str,
    arch: &str,
) -> Option<&'a ReleaseAsset> {
    let markers = platform_installer_markers(os, arch);
    if markers.is_empty() {
        return None;
    }
    assets.iter().find(|asset| {
        let name = asset.name.to_ascii_lowercase();
        !name.contains("sha256")
            && !name.contains("portable")
            && !name.ends_with(".zip")
            && markers.iter().any(|marker| name.contains(marker))
    })
}

/// Command-line arguments that make the Inno Setup installer run unattended
/// and update an existing install in place (`/UPDATE=1` skips the wizard and
/// relaunches the app). `install_dir` is passed as `/DIR=<path>`.
pub fn installer_silent_args(install_dir: Option<&Path>) -> Vec<String> {
    let mut args = vec![
        "/VERYSILENT".to_string(),
        "/SUPPRESSMSGBOXES".to_string(),
        "/NORESTART".to_string(),
        "/CLOSEAPPLICATIONS".to_string(),
        "/UPDATE=1".to_string(),
    ];
    if let Some(dir) = install_dir {
        args.push(format!("/DIR={}", dir.display()));
    }
    args
}

/// Find the published checksum manifest asset, if any.
pub fn find_checksums_asset(assets: &[ReleaseAsset]) -> Option<&ReleaseAsset> {
    assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case(CHECKSUMS_ASSET_NAME))
        .or_else(|| {
            assets.iter().find(|asset| {
                let name = asset.name.to_ascii_lowercase();
                name.contains("sha256") && !name.ends_with(".zip")
            })
        })
}

/// Evaluate a release against the running version and platform.
pub fn evaluate_release(
    release: &ReleaseInfo,
    current: &str,
    os: &str,
    arch: &str,
) -> UpdateCheck {
    let latest_version = Version::parse(&release.tag_name);
    let current_version = Version::parse(current);
    let update_available = match (&current_version, &latest_version) {
        (Some(current), Some(latest)) => latest.is_newer_than(current),
        _ => false,
    };
    let asset = select_platform_asset(&release.assets, os, arch).cloned();
    let installer = select_installer_asset(&release.assets, os, arch).cloned();
    let checksums_asset = find_checksums_asset(&release.assets).cloned();
    UpdateCheck {
        current: current.to_string(),
        latest: release.tag_name.clone(),
        platform: format!("{os} {arch}"),
        update_available,
        release_url: release.html_url.clone().or_else(|| Some(RELEASES_URL.to_string())),
        published_at: release.published_at.clone(),
        notes: release.body.clone(),
        asset,
        installer,
        checksums_asset,
    }
}

/// Extract the lowercase SHA-256 expected for `file_name` from a
/// `SHA256SUMS.txt` style manifest (`<hash>  <file>`, `<hash> *<file>` or a
/// single bare hash line).
pub fn parse_checksum_for(manifest: &str, file_name: &str) -> Option<String> {
    let mut bare: Option<String> = None;
    let mut bare_count = 0usize;
    for line in manifest.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        let hash = hash.to_ascii_lowercase();
        match parts.next() {
            Some(name) => {
                let name = name.trim_start_matches('*');
                let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
                if base.eq_ignore_ascii_case(file_name) {
                    return Some(hash);
                }
            }
            None => {
                bare = Some(hash);
                bare_count += 1;
            }
        }
    }
    if bare_count == 1 { bare } else { None }
}

/// Lowercase hex encoding of arbitrary bytes.
pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// SHA-256 of an in-memory buffer as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

/// SHA-256 of a file on disk as lowercase hex (streamed in 64 KiB chunks).
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("read {}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

/// (os, arch) of the running executable using Rust's target constants.
pub fn current_platform() -> (&'static str, &'static str) {
    (std::env::consts::OS, std::env::consts::ARCH)
}

/// Write `bytes` to a file (helper used by tests/tools that need a checksum).
pub fn write_hashed_file(path: &Path, bytes: &[u8]) -> Result<String> {
    let mut file = File::create(path).with_context(|| format!("create {}", path.display()))?;
    file.write_all(bytes)
        .with_context(|| format!("write {}", path.display()))?;
    Ok(sha256_hex(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_orders_versions() {
        let v = Version::parse("v1.2.3").unwrap();
        assert_eq!((v.major, v.minor, v.patch), (1, 2, 3));
        assert_eq!(v.to_string(), "1.2.3");
        assert_eq!(Version::parse("1.2").unwrap().to_string(), "1.2.0");
        assert_eq!(
            Version::parse("2.0.0+build.5").unwrap().to_string(),
            "2.0.0"
        );
        assert!(Version::parse("not-a-version").is_none());
        assert!(Version::parse("1.2.3.4").is_none());

        assert!(Version::parse("1.2.3").unwrap().is_newer_than(&Version::parse("1.2.2").unwrap()));
        assert!(Version::parse("1.10.0").unwrap().is_newer_than(&Version::parse("1.9.9").unwrap()));
        assert!(!Version::parse("1.2.3").unwrap().is_newer_than(&Version::parse("1.2.3").unwrap()));
        assert!(Version::parse("1.2.0").unwrap().is_newer_than(&Version::parse("1.2.0-rc.1").unwrap()));
        assert!(!Version::parse("1.2.0-rc.1").unwrap().is_newer_than(&Version::parse("1.2.0").unwrap()));
    }

    #[test]
    fn evaluates_release_and_selects_platform_asset() {
        let json = r#"{
            "tag_name": "v1.2.0",
            "name": "Anuket v1.2.0",
            "html_url": "https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.2.0",
            "body": "Highlights\n- Updater",
            "published_at": "2026-12-20T00:00:00Z",
            "prerelease": false,
            "draft": false,
            "assets": [
                {"name": "anuket-v1.2.0-windows-x64-portable.zip", "browser_download_url": "https://example.test/x64.zip", "size": 1234, "content_type": "application/zip"},
                {"name": "anuket-v1.2.0-windows-x64-setup.exe", "browser_download_url": "https://example.test/x64-setup.exe", "size": 2345, "content_type": "application/octet-stream"},
                {"name": "anuket-v1.2.0-windows-arm64-portable.zip", "browser_download_url": "https://example.test/arm64.zip", "size": 1200},
                {"name": "anuket-v1.2.0-windows-arm64-setup.exe", "browser_download_url": "https://example.test/arm64-setup.exe", "size": 2300},
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://example.test/SHA256SUMS.txt", "size": 90}
            ]
        }"#;
        let release = parse_release_json(json).unwrap();
        let check = evaluate_release(&release, "1.1.0", "windows", "x86_64");
        assert!(check.update_available);
        assert_eq!(check.latest, "v1.2.0");
        assert_eq!(check.asset.as_ref().unwrap().name, "anuket-v1.2.0-windows-x64-portable.zip");
        assert_eq!(check.installer.as_ref().unwrap().name, "anuket-v1.2.0-windows-x64-setup.exe");
        assert_eq!(check.checksums_asset.as_ref().unwrap().name, "SHA256SUMS.txt");
        let rendered = check.render();
        assert!(rendered.contains("Update available: yes"), "{rendered}");
        assert!(rendered.contains("anuket-v1.2.0-windows-x64-portable.zip"), "{rendered}");
        assert!(rendered.contains("Windows installer: anuket-v1.2.0-windows-x64-setup.exe"), "{rendered}");

        let arm = evaluate_release(&release, "1.1.0", "windows", "aarch64");
        assert_eq!(arm.asset.as_ref().unwrap().name, "anuket-v1.2.0-windows-arm64-portable.zip");
        assert_eq!(arm.installer.as_ref().unwrap().name, "anuket-v1.2.0-windows-arm64-setup.exe");

        let current = evaluate_release(&release, "1.2.0", "windows", "x86_64");
        assert!(!current.update_available);

        let unsupported = evaluate_release(&release, "1.0.0", "plan9", "mips");
        assert!(unsupported.update_available);
        assert!(unsupported.asset.is_none());
        assert!(unsupported.installer.is_none());
    }

    #[test]
    fn build_installer_silent_args_includes_update_and_dir() {
        let args = installer_silent_args(None);
        assert!(args.contains(&"/VERYSILENT".to_string()));
        assert!(args.contains(&"/SUPPRESSMSGBOXES".to_string()));
        assert!(args.contains(&"/NORESTART".to_string()));
        assert!(args.contains(&"/CLOSEAPPLICATIONS".to_string()));
        assert!(args.contains(&"/UPDATE=1".to_string()));
        assert!(!args.iter().any(|arg| arg.starts_with("/DIR=")));

        let dir = Path::new("C:\\Users\\me\\AppData\\Local\\Programs\\Anuket");
        let args = installer_silent_args(Some(dir));
        assert!(args.contains(&format!("/DIR={}", dir.display())));
    }

    #[test]
    fn parses_checksum_manifests() {
        let hash_a = "a".repeat(64);
        let hash_b = "B".repeat(64);
        let manifest = format!(
            "{hash_a}  anuket-v1.1.0-windows-x64-portable.zip\n{hash_b} *other.zip\n"
        );
        assert_eq!(
            parse_checksum_for(&manifest, "anuket-v1.1.0-windows-x64-portable.zip"),
            Some(hash_a.clone())
        );
        assert_eq!(parse_checksum_for(&manifest, "other.zip"), Some(hash_b.to_lowercase()));
        assert_eq!(parse_checksum_for(&manifest, "missing.zip"), None);
        assert_eq!(parse_checksum_for(&format!("{hash_a}\n"), "anything.zip"), Some(hash_a.clone()));
        assert_eq!(parse_checksum_for("not a checksum", "anything.zip"), None);
    }

    #[test]
    fn hashes_bytes_and_files() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("anuket-update-test-{suffix}"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("payload.bin");
        let hash = write_hashed_file(&file, b"abc").unwrap();
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_file(&file).unwrap(), hash);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

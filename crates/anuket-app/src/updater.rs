//! In-app updater transport (Phase 10, §19.15).
//!
//! Checks GitHub Releases for a newer Anuket build and downloads the Windows
//! installer (when the release publishes one) or the portable package for the
//! current platform, verifying it against the published `SHA256SUMS.txt`
//! asset. Pure parsing and comparison live in `anuket_platform::update`.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anuket_platform::update::{self, ReleaseAsset, UpdateCheck};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

const USER_AGENT: &str = concat!("anuket/", env!("CARGO_PKG_VERSION"));
const API_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

/// Release API URL: explicit flag first, then `ANUKET_UPDATE_URL`, then the
/// repository's GitHub "latest release" endpoint.
pub fn release_api_url(override_url: Option<&str>) -> String {
    if let Some(url) = override_url {
        if !url.trim().is_empty() {
            return url.trim().to_string();
        }
    }
    if let Ok(url) = std::env::var("ANUKET_UPDATE_URL") {
        if !url.trim().is_empty() {
            return url.trim().to_string();
        }
    }
    update::RELEASE_API_URL.to_string()
}

fn http_client(timeout: Duration) -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::limited(10))
        .user_agent(USER_AGENT)
        .build()
        .context("build HTTP client")
}

/// Fetch the latest release metadata and compare it with this build.
pub fn check_for_update(api_url: &str) -> Result<UpdateCheck> {
    let client = http_client(API_TIMEOUT)?;
    let response = client
        .get(api_url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .with_context(|| format!("request {api_url}"))?;
    let status = response.status();
    if !status.is_success() {
        anyhow::bail!(
            "release API returned HTTP {} for {}",
            status.as_u16(),
            api_url
        );
    }
    let body = response
        .text()
        .with_context(|| format!("read release response from {api_url}"))?;
    let release = update::parse_release_json(&body)?;
    let (os, arch) = update::current_platform();
    Ok(update::evaluate_release(
        &release,
        env!("CARGO_PKG_VERSION"),
        os,
        arch,
    ))
}

/// Which package the updater downloaded (and how it should be installed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatePackageKind {
    /// Windows setup executable built with Inno Setup.
    Installer,
    /// Portable archive (zip on Windows, tarball elsewhere).
    Portable,
}

impl UpdatePackageKind {
    pub fn label(self) -> &'static str {
        match self {
            UpdatePackageKind::Installer => "Windows installer",
            UpdatePackageKind::Portable => "portable package",
        }
    }
}

/// Result of a verified update package download.
#[derive(Debug, Clone)]
pub struct DownloadedUpdate {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    pub expected_sha256: String,
    pub verified: bool,
    pub kind: UpdatePackageKind,
}

/// Pick the asset the updater should download: the Windows installer when the
/// release publishes one for this platform, otherwise the portable package.
pub fn package_asset(check: &UpdateCheck) -> Option<(&ReleaseAsset, UpdatePackageKind)> {
    if let Some(installer) = check.installer.as_ref() {
        return Some((installer, UpdatePackageKind::Installer));
    }
    check
        .asset
        .as_ref()
        .map(|asset| (asset, UpdatePackageKind::Portable))
}

fn fetch_text(client: &reqwest::blocking::Client, url: &str) -> Result<String> {
    let response = client
        .get(url)
        .send()
        .with_context(|| format!("request {url}"))?;
    let status = response.status();
    if !status.is_success() {
        anyhow::bail!("HTTP {} for {}", status.as_u16(), url);
    }
    response.text().with_context(|| format!("read {url}"))
}

fn download_to_file(
    client: &reqwest::blocking::Client,
    asset: &ReleaseAsset,
    path: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(u64, String)> {
    let mut response = client
        .get(&asset.browser_download_url)
        .send()
        .with_context(|| format!("request {}", asset.browser_download_url))?;
    let status = response.status();
    if !status.is_success() {
        anyhow::bail!(
            "download of {} returned HTTP {}",
            asset.name,
            status.as_u16()
        );
    }
    let total_size = asset.size.max(response.content_length().unwrap_or(0));
    let mut file =
        File::create(path).with_context(|| format!("create {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    progress(0, total_size);
    loop {
        let read = response
            .read(&mut buffer)
            .with_context(|| format!("download {}", asset.name))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read])
            .with_context(|| format!("write {}", path.display()))?;
        total += read as u64;
        progress(total, total_size.max(total));
    }
    file.flush()
        .with_context(|| format!("flush {}", path.display()))?;
    Ok((total, update::hex_encode(&hasher.finalize())))
}

/// Download the installer or portable package matching this platform into
/// `dest_dir`, verifying it against the release's `SHA256SUMS.txt` asset. The
/// package is staged as `<name>.part` and only renamed into place after
/// verification. `progress(downloaded, total)` is called while streaming.
pub fn download_update_with_progress<F>(
    check: &UpdateCheck,
    dest_dir: &Path,
    mut progress: F,
) -> Result<DownloadedUpdate>
where
    F: FnMut(u64, u64),
{
    let (asset, kind) = package_asset(check).context(
        "the latest release has no installer or portable package matching this platform",
    )?;
    fs::create_dir_all(dest_dir)
        .with_context(|| format!("create download directory {}", dest_dir.display()))?;
    let client = http_client(DOWNLOAD_TIMEOUT)?;

    let checksums_asset = check.checksums_asset.as_ref().context(
        "the latest release does not publish a SHA256SUMS file; refusing to download unverified",
    )?;
    let manifest = fetch_text(&client, &checksums_asset.browser_download_url)
        .with_context(|| format!("fetch checksums asset {}", checksums_asset.name))?;
    let expected = update::parse_checksum_for(&manifest, &asset.name).with_context(|| {
        format!(
            "{} has no SHA-256 entry for {}",
            checksums_asset.name, asset.name
        )
    })?;

    let target = dest_dir.join(&asset.name);
    let staging = dest_dir.join(format!("{}.part", asset.name));
    let (bytes, sha256) = match download_to_file(&client, asset, &staging, &mut progress) {
        Ok(result) => result,
        Err(error) => {
            let _ = fs::remove_file(&staging);
            return Err(error);
        }
    };
    if !expected.eq_ignore_ascii_case(&sha256) {
        let _ = fs::remove_file(&staging);
        anyhow::bail!(
            "checksum mismatch for {}: expected {expected}, got {sha256}",
            asset.name
        );
    }
    if target.exists() {
        fs::remove_file(&target)
            .with_context(|| format!("replace existing {}", target.display()))?;
    }
    fs::rename(&staging, &target)
        .with_context(|| format!("move download into {}", target.display()))?;
    Ok(DownloadedUpdate {
        path: target,
        bytes,
        sha256,
        expected_sha256: expected,
        verified: true,
        kind,
    })
}

/// Download the update package for this platform, verifying it against the
/// release's `SHA256SUMS.txt` asset.
pub fn download_update(check: &UpdateCheck, dest_dir: &Path) -> Result<DownloadedUpdate> {
    download_update_with_progress(check, dest_dir, |_, _| {})
}

/// True when `dir` looks like a Windows setup install directory: the Inno
/// Setup uninstaller lives next to the executable there.
pub fn is_install_dir(dir: &Path) -> bool {
    ["unins000.exe", "unins001.exe"]
        .iter()
        .any(|name| dir.join(name).exists())
}

/// Directory of the running executable when Anuket was installed by the
/// Windows setup (as opposed to running the portable zip or a dev build).
pub fn installed_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    is_install_dir(&dir).then_some(dir)
}

/// Directory where the in-app updater downloads and verifies packages before
/// installing them.
pub fn default_update_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("anuket").join("updates");
    }
    std::env::temp_dir().join("anuket-updates")
}

/// Build a command for a detached helper (installer, file manager, shell
/// opener) that never inherits this process's standard handles. An installed
/// Windows build launched from a shortcut frees its console and has no valid
/// std handles left, so inheriting them makes `CreateProcess` fail with
/// "The request is not supported" (os error 50); NUL handles always work and
/// these helpers are GUI processes that need no console I/O.
fn detached_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Launch a downloaded Windows setup unattended, updating the existing
/// install in place. Inno Setup closes the running app (via
/// `/CLOSEAPPLICATIONS`), upgrades the files and relaunches Anuket because
/// `/UPDATE=1` marks an update pass.
pub fn spawn_silent_installer(setup: &Path, install_dir: &Path) -> Result<()> {
    let mut command = detached_command(setup);
    for arg in update::installer_silent_args(Some(install_dir)) {
        #[cfg(target_os = "windows")]
        if let Some(dir) = arg.strip_prefix("/DIR=") {
            use std::os::windows::process::CommandExt;
            // Inno Setup wants the value quoted when it contains spaces; pass
            // it raw so the standard argument escaping leaves the quotes alone.
            command.raw_arg(format!("/DIR=\"{dir}\""));
            continue;
        }
        command.arg(arg);
    }
    command
        .spawn()
        .with_context(|| format!("launch installer {}", setup.display()))?;
    Ok(())
}

/// Launch a downloaded Windows setup interactively so the user can install
/// Anuket or update a portable copy through the wizard.
pub fn spawn_interactive_installer(setup: &Path) -> Result<()> {
    detached_command(setup)
        .spawn()
        .with_context(|| format!("launch installer {}", setup.display()))?;
    Ok(())
}

/// Reveal a downloaded file in the OS file manager.
pub fn reveal_in_explorer(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = detached_command("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = detached_command("open").arg("-R").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(parent) = path.parent() {
            let _ = detached_command("xdg-open").arg(parent).spawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn host_package_name(version: &str) -> String {
        let (os, arch) = update::current_platform();
        let arch = match arch {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            other => other,
        };
        format!("anuket-{version}-{os}-{arch}-portable.zip")
    }

    struct TestServer {
        addr: std::net::SocketAddr,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn new<F>(build: F) -> Self
        where
            F: FnOnce(std::net::SocketAddr) -> Vec<(String, Vec<u8>)>,
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let responses = build(addr);
            let handle = thread::spawn(move || {
                for (path, body) in responses {
                    let Ok((mut stream, _)) = listener.accept() else {
                        break;
                    };
                    let mut buffer = [0u8; 8192];
                    let read = stream.read(&mut buffer).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                    let request_path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_string();
                    let (status, payload) = if request_path == path {
                        ("200 OK", body)
                    } else {
                        ("404 Not Found", b"not found".to_vec())
                    };
                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(&payload);
                    let _ = stream.flush();
                }
            });
            TestServer {
                addr,
                handle: Some(handle),
            }
        }

        fn addr(&self) -> std::net::SocketAddr {
            self.addr
        }

        fn finish(mut self) {
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    #[test]
    fn checks_and_downloads_update_with_checksum_verification() {
        let package = host_package_name("v99.0.0");
        let payload = b"pretend-portable-zip-bytes".to_vec();
        let hash = update::sha256_hex(&payload);
        let size = payload.len();
        let server_package = package.clone();
        let server_payload = payload.clone();
        let server_hash = hash.clone();
        let server = TestServer::new(move |addr| {
            let base = format!("http://{addr}");
            let json = format!(
                r#"{{
                    "tag_name": "v99.0.0",
                    "html_url": "{base}/release",
                    "body": "Test release",
                    "assets": [
                        {{"name": "{server_package}", "browser_download_url": "{base}/download/{server_package}", "size": {size}}},
                        {{"name": "SHA256SUMS.txt", "browser_download_url": "{base}/SHA256SUMS.txt", "size": 80}}
                    ]
                }}"#
            );
            vec![
                ("/releases/latest".to_string(), json.into_bytes()),
                (
                    "/SHA256SUMS.txt".to_string(),
                    format!("{server_hash}  {server_package}\n").into_bytes(),
                ),
                (format!("/download/{server_package}"), server_payload),
            ]
        });

        let base = format!("http://{}", server.addr());
        let check = check_for_update(&format!("{base}/releases/latest")).unwrap();
        assert!(check.update_available, "{check:?}");
        assert_eq!(check.asset.as_ref().unwrap().name, package);

        let dir = std::env::temp_dir().join(format!(
            "anuket-updater-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut progress_calls = 0usize;
        let mut last_progress = (0u64, 0u64);
        let downloaded = download_update_with_progress(&check, &dir, |done, total| {
            progress_calls += 1;
            last_progress = (done, total);
        })
        .unwrap();
        assert!(downloaded.verified);
        assert_eq!(downloaded.kind, UpdatePackageKind::Portable);
        assert_eq!(downloaded.sha256, hash);
        assert_eq!(downloaded.expected_sha256, hash);
        assert_eq!(downloaded.bytes as usize, payload.len());
        assert_eq!(fs::read(&downloaded.path).unwrap(), payload);
        assert!(!dir.join(format!("{package}.part")).exists());
        assert!(progress_calls >= 2, "progress callbacks: {progress_calls}");
        assert_eq!(last_progress, (payload.len() as u64, payload.len() as u64));
        let _ = fs::remove_dir_all(&dir);
        server.finish();
    }

    #[test]
    fn rejects_checksum_mismatch_and_cleans_up() {
        let package = host_package_name("v99.0.0");
        let payload = b"tampered-bytes".to_vec();
        let wrong_hash = update::sha256_hex(b"something else");
        let server = TestServer::new({
            let package = package.clone();
            move |_addr| {
                vec![
                    (
                        "/SHA256SUMS.txt".to_string(),
                        format!("{wrong_hash}  {package}\n").into_bytes(),
                    ),
                    (format!("/download/{package}"), payload),
                ]
            }
        });
        let base = format!("http://{}", server.addr());
        let check = UpdateCheck {
            current: "1.0.0".to_string(),
            latest: "v99.0.0".to_string(),
            platform: "test".to_string(),
            update_available: true,
            release_url: None,
            published_at: None,
            notes: None,
            asset: Some(ReleaseAsset {
                name: package.clone(),
                browser_download_url: format!("{base}/download/{package}"),
                size: 15,
                content_type: String::new(),
            }),
            checksums_asset: Some(ReleaseAsset {
                name: "SHA256SUMS.txt".to_string(),
                browser_download_url: format!("{base}/SHA256SUMS.txt"),
                size: 80,
                content_type: String::new(),
            }),
            installer: None,
        };
        let dir = std::env::temp_dir().join(format!(
            "anuket-updater-mismatch-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let error = download_update(&check, &dir).unwrap_err();
        assert!(error.to_string().contains("checksum mismatch"), "{error:#}");
        assert!(!dir.join(&package).exists());
        assert!(!dir.join(format!("{package}.part")).exists());
        let _ = fs::remove_dir_all(&dir);
        server.finish();
    }

    #[test]
    fn prefers_installer_and_detects_install_dirs() {
        let make = |name: &str| ReleaseAsset {
            name: name.to_string(),
            browser_download_url: format!("https://example.test/{name}"),
            size: 10,
            content_type: String::new(),
        };
        let check = UpdateCheck {
            current: "1.0.0".to_string(),
            latest: "v2.0.0".to_string(),
            platform: "windows x86_64".to_string(),
            update_available: true,
            release_url: None,
            published_at: None,
            notes: None,
            asset: Some(make("anuket-v2.0.0-windows-x64-portable.zip")),
            installer: Some(make("anuket-v2.0.0-windows-x64-setup.exe")),
            checksums_asset: None,
        };
        let (asset, kind) = package_asset(&check).unwrap();
        assert_eq!(kind, UpdatePackageKind::Installer);
        assert_eq!(asset.name, "anuket-v2.0.0-windows-x64-setup.exe");

        let portable_only = UpdateCheck {
            installer: None,
            ..check.clone()
        };
        let (asset, kind) = package_asset(&portable_only).unwrap();
        assert_eq!(kind, UpdatePackageKind::Portable);
        assert_eq!(asset.name, "anuket-v2.0.0-windows-x64-portable.zip");

        let dir = std::env::temp_dir().join(format!(
            "anuket-install-dir-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        assert!(!is_install_dir(&dir));
        fs::write(dir.join("unins000.exe"), b"stub").unwrap();
        assert!(is_install_dir(&dir));
        let _ = fs::remove_dir_all(&dir);
    }
}

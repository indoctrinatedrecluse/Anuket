//! In-app updater transport (Phase 10, §19.15).
//!
//! Checks GitHub Releases for a newer Anuket build and downloads the portable
//! package for the current platform, verifying it against the published
//! `SHA256SUMS.txt` asset. Pure parsing and comparison live in
//! `anuket_platform::update`.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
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

/// Result of a verified portable package download.
#[derive(Debug, Clone)]
pub struct DownloadedUpdate {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    pub expected_sha256: String,
    pub verified: bool,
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
    let mut file =
        File::create(path).with_context(|| format!("create {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total: u64 = 0;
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
    }
    file.flush()
        .with_context(|| format!("flush {}", path.display()))?;
    Ok((total, update::hex_encode(&hasher.finalize())))
}

/// Download the portable package matching this platform into `dest_dir`,
/// verifying it against the release's `SHA256SUMS.txt` asset. The archive is
/// staged as `<name>.part` and only renamed into place after verification.
pub fn download_update(check: &UpdateCheck, dest_dir: &Path) -> Result<DownloadedUpdate> {
    let asset = check.asset.as_ref().context(
        "the latest release has no portable package matching this platform",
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
    let (bytes, sha256) = match download_to_file(&client, asset, &staging) {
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
    })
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
        let downloaded = download_update(&check, &dir).unwrap();
        assert!(downloaded.verified);
        assert_eq!(downloaded.sha256, hash);
        assert_eq!(downloaded.expected_sha256, hash);
        assert_eq!(downloaded.bytes as usize, payload.len());
        assert_eq!(fs::read(&downloaded.path).unwrap(), payload);
        assert!(!dir.join(format!("{package}.part")).exists());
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
}

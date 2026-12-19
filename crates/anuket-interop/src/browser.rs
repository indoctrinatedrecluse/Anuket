//! Browser automation hooks.
//!
//! Detects Playwright projects and a local headless-capable browser
//! (Chromium / Chrome / Edge / Brave) and builds the commands used for UI
//! verification: screenshots, DOM dumps and Playwright test runs. Playwright
//! itself is optional and only reported/commanded when present; screenshots
//! use the browser's built-in headless flags.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::Context;

/// Default screenshot viewport width.
pub const DEFAULT_VIEWPORT_WIDTH: u32 = 1280;
/// Default screenshot viewport height.
pub const DEFAULT_VIEWPORT_HEIGHT: u32 = 800;

/// A resolved external command (program + arguments).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl BrowserCommand {
    pub fn command_line(&self) -> String {
        if self.args.is_empty() {
            self.program.clone()
        } else {
            format!("{} {}", self.program, self.args.join(" "))
        }
    }
}

/// Detected browser automation tooling for a project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowserTooling {
    pub playwright: bool,
    pub playwright_source: Option<String>,
    pub playwright_test_command: Option<BrowserCommand>,
    pub browser_executable: Option<PathBuf>,
    pub browser_kind: Option<String>,
}

impl BrowserTooling {
    /// Human-readable status lines for CLI / UI display.
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        match (&self.playwright, &self.playwright_source) {
            (true, Some(source)) => lines.push(format!("playwright: detected ({source})")),
            (true, None) => lines.push("playwright: detected".to_string()),
            (false, _) => lines.push("playwright: not detected".to_string()),
        }
        if let Some(command) = &self.playwright_test_command {
            lines.push(format!("playwright test: {}", command.command_line()));
        }
        match (&self.browser_executable, &self.browser_kind) {
            (Some(path), Some(kind)) => {
                lines.push(format!("browser: {kind} at {}", path.display()));
            }
            (Some(path), None) => lines.push(format!("browser: {}", path.display())),
            _ => lines.push(
                "browser: none detected (install Chrome/Chromium/Edge or set ANUKET_BROWSER)"
                    .to_string(),
            ),
        }
        lines
    }
}

fn playwright_config(root: &Path) -> Option<String> {
    for name in [
        "playwright.config.ts",
        "playwright.config.js",
        "playwright.config.mjs",
        "playwright.config.cjs",
        "playwright.config.mts",
    ] {
        if root.join(name).is_file() {
            return Some(name.to_string());
        }
    }
    let package = std::fs::read_to_string(root.join("package.json")).ok()?;
    let has_dependency = package.contains("\"@playwright/test\"")
        || package.contains("\"playwright\"")
        || package.contains("\"playwright-core\"");
    has_dependency.then(|| "package.json".to_string())
}

fn npx_command(args: &[&str]) -> BrowserCommand {
    #[cfg(windows)]
    {
        let mut full = vec!["/C".to_string(), "npx".to_string()];
        full.extend(args.iter().map(|arg| arg.to_string()));
        return BrowserCommand {
            program: "cmd".to_string(),
            args: full,
        };
    }
    #[allow(unreachable_code)]
    BrowserCommand {
        program: "npx".to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
    }
}

fn playwright_test_command(root: &Path) -> BrowserCommand {
    #[cfg(windows)]
    let local = root.join("node_modules").join(".bin").join("playwright.cmd");
    #[cfg(not(windows))]
    let local = root.join("node_modules").join(".bin").join("playwright");
    if local.is_file() {
        return BrowserCommand {
            program: local.to_string_lossy().into_owned(),
            args: vec!["test".to_string()],
        };
    }
    npx_command(&["playwright", "test"])
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_string())
            .split(';')
            .map(|ext| ext.to_ascii_lowercase())
            .filter(|ext| !ext.is_empty())
            .collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let direct = dir.join(name);
            if direct.is_file() {
                return Some(direct);
            }
            if cfg!(windows) && direct.extension().is_none() {
                for ext in &exts {
                    let candidate = dir.join(format!("{name}{ext}"));
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    None
}

fn well_known_browsers() -> Vec<(&'static str, PathBuf)> {
    let mut candidates: Vec<(&'static str, PathBuf)> = Vec::new();
    #[cfg(windows)]
    {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            roots.push(PathBuf::from(pf));
        }
        if let Some(pf86) = std::env::var_os("ProgramFiles(x86)") {
            roots.push(PathBuf::from(pf86));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            roots.push(PathBuf::from(local));
        }
        for root in &roots {
            candidates.push((
                "chrome",
                root.join("Google").join("Chrome").join("Application").join("chrome.exe"),
            ));
            candidates.push((
                "edge",
                root.join("Microsoft").join("Edge").join("Application").join("msedge.exe"),
            ));
            candidates.push((
                "chromium",
                root.join("Chromium").join("Application").join("chrome.exe"),
            ));
            candidates.push((
                "brave",
                root.join("BraveSoftware")
                    .join("Brave-Browser")
                    .join("Application")
                    .join("brave.exe"),
            ));
        }
    }
    #[cfg(target_os = "macos")]
    {
        candidates.push((
            "chrome",
            PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        ));
        candidates.push((
            "chromium",
            PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
        ));
        candidates.push((
            "edge",
            PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
        ));
        candidates.push((
            "brave",
            PathBuf::from("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
        ));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for (kind, path) in [
            ("chrome", "/usr/bin/google-chrome"),
            ("chrome", "/usr/bin/google-chrome-stable"),
            ("chromium", "/usr/bin/chromium"),
            ("chromium", "/usr/bin/chromium-browser"),
            ("chromium", "/snap/bin/chromium"),
            ("edge", "/usr/bin/microsoft-edge"),
            ("brave", "/usr/bin/brave-browser"),
        ] {
            candidates.push((kind, PathBuf::from(path)));
        }
    }
    candidates
}

/// Find a local Chromium-family browser executable: `ANUKET_BROWSER` env
/// override, then PATH, then well-known install locations.
pub fn find_browser() -> Option<(String, PathBuf)> {
    if let Some(explicit) = std::env::var_os("ANUKET_BROWSER") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(("custom".to_string(), path));
        }
    }
    const PATH_BROWSERS: &[(&str, &str)] = &[
        ("chrome", "google-chrome"),
        ("chrome", "google-chrome-stable"),
        ("chrome", "chrome"),
        ("chromium", "chromium"),
        ("chromium", "chromium-browser"),
        ("edge", "msedge"),
        ("edge", "microsoft-edge"),
        ("brave", "brave-browser"),
    ];
    for (kind, name) in PATH_BROWSERS {
        if let Some(path) = find_in_path(&[name]) {
            return Some((kind.to_string(), path));
        }
    }
    for (kind, path) in well_known_browsers() {
        if path.is_file() {
            return Some((kind.to_string(), path));
        }
    }
    None
}

/// Detect Playwright and a local browser for the given project root.
pub fn detect_browser_tooling(root: &Path) -> BrowserTooling {
    let playwright_source = playwright_config(root);
    let playwright = playwright_source.is_some();
    let browser = find_browser();
    BrowserTooling {
        playwright,
        playwright_source,
        playwright_test_command: playwright.then(|| playwright_test_command(root)),
        browser_kind: browser.as_ref().map(|(kind, _)| kind.clone()),
        browser_executable: browser.map(|(_, path)| path),
    }
}

/// Build the headless Chromium-family screenshot command.
pub fn screenshot_command(
    browser: &Path,
    url: &str,
    output: &Path,
    width: u32,
    height: u32,
) -> BrowserCommand {
    BrowserCommand {
        program: browser.to_string_lossy().into_owned(),
        args: vec![
            "--headless=new".to_string(),
            "--disable-gpu".to_string(),
            "--hide-scrollbars".to_string(),
            "--no-first-run".to_string(),
            "--disable-extensions".to_string(),
            format!("--window-size={width},{height}"),
            format!("--screenshot={}", output.to_string_lossy()),
            url.to_string(),
        ],
    }
}

/// Build the headless DOM dump command (`--dump-dom` prints HTML to stdout).
pub fn dom_dump_command(browser: &Path, url: &str) -> BrowserCommand {
    BrowserCommand {
        program: browser.to_string_lossy().into_owned(),
        args: vec![
            "--headless=new".to_string(),
            "--disable-gpu".to_string(),
            "--no-first-run".to_string(),
            "--disable-extensions".to_string(),
            "--dump-dom".to_string(),
            url.to_string(),
        ],
    }
}

/// Capture a headless screenshot of `url` to `output`; returns the absolute
/// output path. Times out (and kills the browser) after `timeout_secs`.
pub async fn capture_screenshot(
    browser: &Path,
    url: &str,
    output: &Path,
    width: u32,
    height: u32,
    timeout_secs: u64,
) -> anyhow::Result<PathBuf> {
    let output = if output.is_absolute() {
        output.to_path_buf()
    } else {
        std::env::current_dir()?.join(output)
    };
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create screenshot directory {}", parent.display()))?;
        }
    }
    let command = screenshot_command(browser, url, &output, width, height);
    let child = tokio::process::Command::new(&command.program)
        .args(&command.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("launch browser {}", command.program))?;
    let waited = tokio::time::timeout(
        Duration::from_secs(timeout_secs.max(1)),
        child.wait_with_output(),
    )
    .await;
    match waited {
        Ok(Ok(result)) => {
            if !result.status.success() {
                let stderr = String::from_utf8_lossy(&result.stderr);
                let tail: Vec<&str> = stderr
                    .lines()
                    .rev()
                    .take(5)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                anyhow::bail!(
                    "browser exited with {}: {}",
                    result.status,
                    tail.join(" | ")
                );
            }
        }
        Ok(Err(error)) => return Err(error.into()),
        Err(_) => anyhow::bail!("browser screenshot timed out after {timeout_secs}s"),
    }
    if !output.is_file() {
        anyhow::bail!("browser did not write {}", output.display());
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "anuket-browser-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_playwright_from_package_json_and_config() {
        let root = temp_root("pw");
        std::fs::write(
            root.join("package.json"),
            r#"{ "devDependencies": { "@playwright/test": "1.50.0" } }"#,
        )
        .unwrap();
        let tooling = detect_browser_tooling(&root);
        assert!(tooling.playwright);
        assert_eq!(tooling.playwright_source.as_deref(), Some("package.json"));
        let command = tooling.playwright_test_command.as_ref().expect("command");
        assert!(
            command.command_line().contains("playwright test"),
            "{}",
            command.command_line()
        );
        let lines = tooling.summary_lines();
        assert!(lines.iter().any(|line| line.contains("playwright: detected")));
        let _ = std::fs::remove_dir_all(&root);

        let config_root = temp_root("pw-config");
        std::fs::write(config_root.join("playwright.config.ts"), "export default {};\n")
            .unwrap();
        let tooling = detect_browser_tooling(&config_root);
        assert!(tooling.playwright);
        assert_eq!(
            tooling.playwright_source.as_deref(),
            Some("playwright.config.ts")
        );
        let _ = std::fs::remove_dir_all(&config_root);

        let plain = temp_root("plain");
        let tooling = detect_browser_tooling(&plain);
        assert!(!tooling.playwright);
        assert!(tooling.playwright_test_command.is_none());
        assert!(
            tooling
                .summary_lines()
                .iter()
                .any(|line| line.contains("playwright: not detected"))
        );
        let _ = std::fs::remove_dir_all(&plain);
    }

    #[test]
    fn builds_screenshot_and_dom_commands() {
        let browser = Path::new("/opt/browsers/chrome");
        let output = Path::new("/tmp/shot.png");
        let shot = screenshot_command(browser, "https://example.test", output, 1440, 900);
        assert_eq!(shot.program, "/opt/browsers/chrome");
        assert!(shot.args.contains(&"--headless=new".to_string()));
        assert!(shot.args.contains(&"--window-size=1440,900".to_string()));
        assert!(
            shot.args
                .iter()
                .any(|arg| arg == &format!("--screenshot={}", output.to_string_lossy())),
            "{:?}",
            shot.args
        );
        assert_eq!(shot.args.last().map(String::as_str), Some("https://example.test"));

        let dom = dom_dump_command(browser, "https://example.test");
        assert!(dom.args.contains(&"--dump-dom".to_string()));
        assert_eq!(dom.args.last().map(String::as_str), Some("https://example.test"));
        assert!(dom.command_line().contains("--dump-dom"));
    }
}

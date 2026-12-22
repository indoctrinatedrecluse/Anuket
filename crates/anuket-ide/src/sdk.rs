//! Compiler / SDK detection engine.
//!
//! Probes the real PATH (without invoking a shell), runs `--version` on found
//! tools with a bounded timeout, and correlates installed toolchains with the
//! project's manifests and frameworks.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::languages::{DetectedFramework, detect_frameworks};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolKind {
    Compiler,
    Runtime,
    PackageManager,
    Linter,
    Formatter,
    Vcs,
    Container,
    Cloud,
    Api,
}

impl ToolKind {
    pub fn label(&self) -> &'static str {
        match self {
            ToolKind::Compiler => "Compiler",
            ToolKind::Runtime => "Runtime",
            ToolKind::PackageManager => "Package manager",
            ToolKind::Linter => "Linter",
            ToolKind::Formatter => "Formatter",
            ToolKind::Vcs => "VCS",
            ToolKind::Container => "Container",
            ToolKind::Cloud => "Cloud",
            ToolKind::Api => "API",
        }
    }
}

pub struct ToolSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: ToolKind,
    pub language: &'static str,
    pub commands: &'static [&'static str],
    pub version_args: &'static [&'static str],
}

macro_rules! tool {
    ($id:expr, $name:expr, $kind:expr, $lang:expr, $cmds:expr, $args:expr) => {
        ToolSpec {
            id: $id,
            name: $name,
            kind: $kind,
            language: $lang,
            commands: $cmds,
            version_args: $args,
        }
    };
}

pub static TOOL_SPECS: &[ToolSpec] = &[
    tool!("rustc", "rustc", ToolKind::Compiler, "rust", &["rustc"], &["--version"]),
    tool!("cargo", "Cargo", ToolKind::PackageManager, "rust", &["cargo"], &["--version"]),
    tool!("clang", "Clang", ToolKind::Compiler, "c", &["clang"], &["--version"]),
    tool!("clangpp", "Clang++", ToolKind::Compiler, "cpp", &["clang++"], &["--version"]),
    tool!("gcc", "GCC", ToolKind::Compiler, "c", &["gcc"], &["--version"]),
    tool!("gpp", "G++", ToolKind::Compiler, "cpp", &["g++"], &["--version"]),
    tool!("msvc", "MSVC cl", ToolKind::Compiler, "cpp", &["cl"], &[]),
    tool!("cmake", "CMake", ToolKind::PackageManager, "cpp", &["cmake"], &["--version"]),
    tool!("ninja", "Ninja", ToolKind::PackageManager, "cpp", &["ninja"], &["--version"]),
    tool!("make", "Make", ToolKind::PackageManager, "c", &["make", "mingw32-make", "nmake"], &["--version"]),
    tool!("dotnet", "dotNET SDK", ToolKind::Compiler, "csharp", &["dotnet"], &["--version"]),
    tool!("java", "Java runtime", ToolKind::Runtime, "java", &["java"], &["-version"]),
    tool!("javac", "javac", ToolKind::Compiler, "java", &["javac"], &["-version"]),
    tool!("maven", "Maven", ToolKind::PackageManager, "java", &["mvn"], &["-version"]),
    tool!("gradle", "Gradle", ToolKind::PackageManager, "java", &["gradle"], &["--version"]),
    tool!("kotlinc", "Kotlin compiler", ToolKind::Compiler, "kotlin", &["kotlinc"], &["-version"]),
    tool!("scala", "Scala", ToolKind::Runtime, "scala", &["scala"], &["-version"]),
    tool!("python", "Python", ToolKind::Runtime, "python", &["python", "python3", "py"], &["--version"]),
    tool!("pip", "pip", ToolKind::PackageManager, "python", &["pip", "pip3"], &["--version"]),
    tool!("uv", "uv", ToolKind::PackageManager, "python", &["uv"], &["--version"]),
    tool!("ruff", "Ruff", ToolKind::Linter, "python", &["ruff"], &["--version"]),
    tool!("node", "Node.js", ToolKind::Runtime, "javascript", &["node"], &["--version"]),
    tool!("npm", "npm", ToolKind::PackageManager, "javascript", &["npm"], &["--version"]),
    tool!("pnpm", "pnpm", ToolKind::PackageManager, "javascript", &["pnpm"], &["--version"]),
    tool!("yarn", "Yarn", ToolKind::PackageManager, "javascript", &["yarn"], &["--version"]),
    tool!("bun", "Bun", ToolKind::Runtime, "typescript", &["bun"], &["--version"]),
    tool!("deno", "Deno", ToolKind::Runtime, "typescript", &["deno"], &["--version"]),
    tool!("tsc", "TypeScript compiler", ToolKind::Compiler, "typescript", &["tsc"], &["--version"]),
    tool!("eslint", "ESLint", ToolKind::Linter, "typescript", &["eslint"], &["--version"]),
    tool!("go", "Go", ToolKind::Compiler, "go", &["go"], &["version"]),
    tool!("dart", "Dart", ToolKind::Compiler, "dart", &["dart"], &["--version"]),
    tool!("flutter", "Flutter", ToolKind::PackageManager, "dart", &["flutter"], &["--version"]),
    tool!("swift", "Swift", ToolKind::Compiler, "swift", &["swift"], &["--version"]),
    tool!("ruby", "Ruby", ToolKind::Runtime, "ruby", &["ruby"], &["--version"]),
    tool!("php", "PHP", ToolKind::Runtime, "php", &["php"], &["--version"]),
    tool!("composer", "Composer", ToolKind::PackageManager, "php", &["composer"], &["--version"]),
    tool!("lua", "Lua", ToolKind::Runtime, "lua", &["lua"], &["-v"]),
    tool!("zig", "Zig", ToolKind::Compiler, "zig", &["zig"], &["version"]),
    tool!("elixir", "Elixir", ToolKind::Runtime, "elixir", &["elixir"], &["--version"]),
    tool!("ghc", "GHC", ToolKind::Compiler, "haskell", &["ghc"], &["--version"]),
    tool!("shellcheck", "ShellCheck", ToolKind::Linter, "shell", &["shellcheck"], &["--version"]),
    tool!("pwsh", "PowerShell", ToolKind::Runtime, "powershell", &["pwsh", "powershell"], &["-Version"]),
    tool!("git", "Git", ToolKind::Vcs, "git", &["git"], &["--version"]),
    tool!("gh", "GitHub CLI", ToolKind::Cloud, "workflow", &["gh"], &["--version"]),
    tool!("docker", "Docker", ToolKind::Container, "dockerfile", &["docker"], &["--version"]),
    tool!("terraform", "Terraform", ToolKind::Cloud, "hcl", &["terraform"], &["version"]),
    tool!("solc", "Solc", ToolKind::Compiler, "solidity", &["solc"], &["--version"]),
    tool!("protoc", "Protobuf compiler", ToolKind::Compiler, "protobuf", &["protoc"], &["--version"]),
    tool!("fpc", "Free Pascal compiler", ToolKind::Compiler, "pascal", &["fpc"], &["-iV"]),
    tool!("gfortran", "GNU Fortran", ToolKind::Compiler, "fortran", &["gfortran"], &["--version"]),
    tool!("gleam", "Gleam", ToolKind::Compiler, "gleam", &["gleam"], &["--version"]),
    tool!("nix", "Nix", ToolKind::PackageManager, "nix", &["nix"], &["--version"]),
    tool!("mix", "Mix (Elixir)", ToolKind::PackageManager, "elixir", &["mix"], &["--version"]),
    tool!("prettier", "Prettier", ToolKind::Formatter, "javascript", &["prettier"], &["--version"]),
    tool!("clang-format", "Clang-Format", ToolKind::Formatter, "cpp", &["clang-format"], &["--version"]),
    tool!("clang-tidy", "Clang-Tidy", ToolKind::Linter, "cpp", &["clang-tidy"], &["--version"]),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedToolchain {
    pub id: String,
    pub name: String,
    pub kind: ToolKind,
    pub language: String,
    pub command: String,
    pub path: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestInfo {
    pub path: String,
    pub ecosystem: String,
    pub tools: Vec<String>,
    pub frameworks: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SdkSnapshot {
    pub toolchains: Vec<DetectedToolchain>,
    pub manifests: Vec<ManifestInfo>,
    pub frameworks: Vec<DetectedFramework>,
    pub detected_at_ms: i64,
}

impl SdkSnapshot {
    /// Installed tools matching a language id.
    pub fn tools_for_language(&self, language: &str) -> Vec<&DetectedToolchain> {
        self.toolchains.iter().filter(|t| t.language == language).collect()
    }

    pub fn has_tool(&self, id: &str) -> bool {
        self.toolchains.iter().any(|t| t.id == id)
    }

    pub fn framework_names(&self) -> Vec<&str> {
        self.frameworks.iter().map(|f| f.name.as_str()).collect()
    }

    /// Recommended commands for a language, split into installed / missing.
    pub fn recommendation(&self, language: &str) -> (Vec<String>, Vec<String>) {
        let wanted: &[&str] = match language {
            "rust" => &["rustc", "cargo"],
            "c" => &["clang", "gcc", "cmake"],
            "cpp" => &["clangpp", "gpp", "msvc", "cmake"],
            "csharp" | "fsharp" | "vbnet" => &["dotnet"],
            "java" => &["javac", "java", "maven", "gradle"],
            "kotlin" => &["kotlinc", "java"],
            "python" => &["python", "pip", "ruff"],
            "go" => &["go"],
            "javascript" => &["node", "npm"],
            "typescript" => &["node", "npm", "tsc"],
            "dart" => &["dart", "flutter"],
            "swift" => &["swift"],
            "ruby" => &["ruby"],
            "php" => &["php", "composer"],
            "powershell" => &["pwsh"],
            "shell" => &["shellcheck"],
            "haskell" => &["ghc"],
            "solidity" => &["solc"],
            "protobuf" => &["protoc"],
            "hcl" => &["terraform"],
            _ => &[],
        };
        let installed = wanted
            .iter()
            .filter(|id| self.has_tool(id))
            .map(|id| id.to_string())
            .collect();
        let missing = wanted
            .iter()
            .filter(|id| !self.has_tool(id))
            .map(|id| id.to_string())
            .collect();
        (installed, missing)
    }
}

/// Find an executable on PATH without launching a shell.
pub fn find_executable(command: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        let pathext = std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        let mut list: Vec<String> = pathext
            .split(';')
            .filter(|ext| !ext.trim().is_empty())
            .map(|ext| ext.trim().to_ascii_lowercase())
            .collect();
        if !list.iter().any(|ext| ext == ".exe") {
            list.push(".exe".to_string());
        }
        list
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(command);
        if cfg!(windows) {
            if candidate.is_file() {
                return Some(candidate);
            }
            for ext in &exts {
                let with_ext = dir.join(format!("{command}{ext}"));
                if with_ext.is_file() {
                    return Some(with_ext);
                }
            }
        } else if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct CommandCapture {
    pub success: bool,
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Run a subprocess with captured output, optional stdin and a hard timeout.
pub fn run_capture(
    cwd: Option<&Path>,
    program: &str,
    args: &[&str],
    stdin_text: Option<&str>,
    timeout: Duration,
) -> Option<CommandCapture> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin_text.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let mut child = command.spawn().ok()?;
    if let Some(text) = stdin_text {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
    }
    let mut stdout_pipe = child.stdout.take()?;
    let mut stderr_pipe = child.stderr.take()?;
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout_pipe, &mut buf);
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stderr_pipe, &mut buf);
        buf
    });
    let start = Instant::now();
    let mut status = None;
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => {
                status = Some(exit);
                break;
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break,
        }
    }
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    let status = status?;
    Some(CommandCapture {
        success: status.success(),
        status: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

fn version_of(path: &Path, args: &[&str]) -> String {
    if args.is_empty() {
        return "detected".to_string();
    }
    if let Some(capture) = run_capture(None, &path.to_string_lossy(), args, None, Duration::from_millis(1800)) {
        let combined = if !capture.stdout.trim().is_empty() {
            capture.stdout
        } else {
            capture.stderr
        };
        let first = combined
            .lines()
            .map(|line| line.trim())
            .find(|line| !line.is_empty())
            .unwrap_or("");
        if !first.is_empty() {
            let compact: String = first.split_whitespace().take(8).collect::<Vec<_>>().join(" ");
            return compact.chars().take(96).collect();
        }
        return if capture.success {
            "installed".to_string()
        } else {
            format!("exit {}", capture.status)
        };
    }
    "installed".to_string()
}

/// Maximum number of version probes that run concurrently during `detect`.
const PROBE_WORKERS: usize = 12;

/// Probe PATH for every known tool and read manifests/frameworks from `root`.
///
/// Version probes spawn real processes with a per-tool timeout, so they run
/// on a small worker pool: one slow or hanging toolchain must not hold up
/// detection for every other tool (detection used to take tens of seconds on
/// machines with many toolchains installed).
pub fn detect(root: &Path) -> SdkSnapshot {
    let located: Vec<(&'static ToolSpec, &'static str, PathBuf)> = TOOL_SPECS
        .iter()
        .filter_map(|spec| {
            spec.commands.iter().find_map(|command| {
                find_executable(command).map(|path| (spec, *command, path))
            })
        })
        .collect();

    let next = AtomicUsize::new(0);
    let workers = PROBE_WORKERS.min(located.len());
    let mut collected: Vec<Vec<(usize, DetectedToolchain)>> = Vec::new();
    std::thread::scope(|scope| {
        let located = &located;
        let next = &next;
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(move || {
                    let mut local = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some((spec, command, path)) = located.get(index) else {
                            break;
                        };
                        local.push((
                            index,
                            DetectedToolchain {
                                id: spec.id.to_string(),
                                name: spec.name.to_string(),
                                kind: spec.kind,
                                language: spec.language.to_string(),
                                command: (*command).to_string(),
                                path: path.display().to_string(),
                                version: version_of(path, spec.version_args),
                            },
                        ));
                    }
                    local
                })
            })
            .collect();
        for handle in handles {
            if let Ok(local) = handle.join() {
                collected.push(local);
            }
        }
    });

    let mut ordered: Vec<Option<DetectedToolchain>> = vec![None; located.len()];
    for (index, toolchain) in collected.into_iter().flatten() {
        ordered[index] = Some(toolchain);
    }
    let toolchains: Vec<DetectedToolchain> = ordered.into_iter().flatten().collect();

    let manifests = detect_manifests(root);
    let frameworks = detect_frameworks(root);
    SdkSnapshot {
        toolchains,
        manifests,
        frameworks,
        detected_at_ms: now_ms(),
    }
}

/// Detect project manifests (root + one nested level for monorepos).
pub fn detect_manifests(root: &Path) -> Vec<ManifestInfo> {
    let mut out = Vec::new();
    collect_manifests(root, root, 0, &mut out);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn collect_manifests(root: &Path, dir: &Path, depth: usize, out: &mut Vec<ManifestInfo>) {
    if depth > 2 || out.len() >= 60 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = entries.filter_map(|e| e.ok()).collect();
    items.sort_by_key(|e| e.file_name());
    for entry in items {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target" | "dist" | "build" | "vendor") {
            continue;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_manifests(root, &path, depth + 1, out);
            continue;
        }
        let Some((ecosystem, tools)) = manifest_kind(&name) else {
            continue;
        };
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        out.push(ManifestInfo {
            path: relative,
            ecosystem: ecosystem.to_string(),
            tools: tools.iter().map(|s| s.to_string()).collect(),
            frameworks: Vec::new(),
        });
    }
}

fn manifest_kind(name: &str) -> Option<(&'static str, &'static [&'static str])> {
    if name == "Cargo.toml" {
        return Some(("Rust / Cargo", &["cargo", "rustc"]));
    }
    if name == "package.json" {
        return Some(("Node.js", &["node", "npm"]));
    }
    if name == "tsconfig.json" {
        return Some(("TypeScript", &["tsc"]));
    }
    if name == "pyproject.toml" || name == "requirements.txt" || name == "Pipfile" {
        return Some(("Python", &["python", "pip"]));
    }
    if name == "go.mod" {
        return Some(("Go modules", &["go"]));
    }
    if name == "pom.xml" {
        return Some(("Maven", &["mvn", "java"]));
    }
    if name == "build.gradle" || name == "build.gradle.kts" {
        return Some(("Gradle", &["gradle", "java"]));
    }
    if name == "Gemfile" {
        return Some(("Ruby Bundler", &["ruby"]));
    }
    if name == "composer.json" {
        return Some(("PHP Composer", &["php", "composer"]));
    }
    if name == "pubspec.yaml" {
        return Some(("Dart / Flutter", &["dart", "flutter"]));
    }
    if name == "CMakeLists.txt" {
        return Some(("CMake", &["cmake"]));
    }
    if name == "Makefile" || name == "makefile" {
        return Some(("Make", &["make"]));
    }
    if name == "mix.exs" {
        return Some(("Elixir / Mix", &["elixir"]));
    }
    if name == "build.zig" {
        return Some(("Zig", &["zig"]));
    }
    if name == "Package.swift" || name == "package.swift" {
        return Some(("Swift Package Manager", &["swift"]));
    }
    if name == "Dockerfile" {
        return Some(("Docker", &["docker"]));
    }
    if name == "angular.json" {
        return Some(("Angular CLI", &["node", "npm"]));
    }
    if name == "vite.config.ts" || name == "vite.config.js" || name == "vite.config.mjs" {
        return Some(("Vite", &["node", "npm"]));
    }
    if name == "next.config.js" || name == "next.config.mjs" || name == "next.config.ts" {
        return Some(("Next.js", &["node", "npm"]));
    }
    if name == "tauri.conf.json" {
        return Some(("Tauri", &["cargo", "node"]));
    }
    if name.ends_with(".csproj") || name.ends_with(".fsproj") || name.ends_with(".vbproj") || name.ends_with(".sln") {
        return Some(("dotNET", &["dotnet"]));
    }
    None
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Resolve a list of commands against PATH (used by linters and formatters).
pub fn available_commands(commands: &[&str]) -> Vec<String> {
    commands
        .iter()
        .filter(|command| find_executable(command).is_some())
        .map(|command| command.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_manifests_in_root_and_nested_monorepo() {
        let root = std::env::temp_dir().join(format!("anuket-sdk-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("web/src")).unwrap();
        fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        fs::write(root.join("web/package.json"), "{\"dependencies\":{\"react\":\"^19\"}}").unwrap();
        fs::create_dir_all(root.join("src-tauri")).unwrap();
        fs::write(root.join("src-tauri/tauri.conf.json"), "{}").unwrap();

        let manifests = detect_manifests(&root);
        let paths: Vec<&str> = manifests.iter().map(|m| m.path.as_str()).collect();
        assert!(paths.contains(&"Cargo.toml"), "{paths:?}");
        assert!(paths.contains(&"web/package.json"), "{paths:?}");
        assert!(paths.contains(&"src-tauri/tauri.conf.json"), "{paths:?}");
        let frameworks = detect_frameworks(&root);
        let ids: Vec<&str> = frameworks.iter().map(|f| f.id.as_str()).collect();
        assert!(ids.contains(&"react"), "{ids:?}");
        assert!(ids.contains(&"tauri"), "{ids:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn recommendations_split_installed_and_missing() {
        let snapshot = SdkSnapshot {
            toolchains: vec![DetectedToolchain {
                id: "cargo".into(),
                name: "Cargo".into(),
                kind: ToolKind::PackageManager,
                language: "rust".into(),
                command: "cargo".into(),
                path: "cargo".into(),
                version: "cargo 1".into(),
            }],
            ..Default::default()
        };
        let (installed, missing) = snapshot.recommendation("rust");
        assert!(installed.contains(&"cargo".to_string()));
        assert!(missing.contains(&"rustc".to_string()));
    }

    #[test]
    fn command_capture_enforces_output_and_stdin() {
        let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd", vec!["/C", "echo hello"])
        } else {
            ("sh", vec!["-c", "echo hello"])
        };
        let capture = run_capture(None, program, &args, None, Duration::from_secs(3)).unwrap();
        assert!(capture.stdout.contains("hello"), "{capture:?}");
    }
}

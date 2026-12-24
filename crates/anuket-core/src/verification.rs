//! Verification loop: test runner detection, failure parsing, and a fix loop.
//!
//! [`detect_test_runners`] scans a project root for well-known test runner
//! markers (Cargo, npm/jest/vitest, pytest, go, …). [`run_test_runners`] runs
//! them with timeout and cancellation and parses the output through
//! [`parse_runner_output`] (cargo, pytest, go test, jest/vitest and a generic
//! fallback). [`run_fix_loop`] verifies, hands the parsed failures to an agent
//! factory, and repeats until the suite passes or the round budget is spent.
//!
//! The runner is deliberately driven through `tokio::process` directly rather
//! than `anuket-terminal` so nested `cargo test` runs can drop the outer
//! `CARGO_TARGET_DIR` (avoiding target contention and nested cargo lock
//! deadlocks).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anuket_agent::{Agent, AgentRun};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Default per-runner timeout for test execution.
pub const DEFAULT_TEST_TIMEOUT_SECS: u64 = 300;
/// Default number of agent fix rounds before giving up.
pub const DEFAULT_FIX_ATTEMPTS: usize = 3;
/// Upper bound on captured runner output used for parsing.
const MAX_RUNNER_OUTPUT_CHARS: usize = 400_000;
/// Upper bound on the excerpt kept for reports and fix prompts.
const MAX_EXCERPT_CHARS: usize = 12_000;
/// Failures listed in one fix prompt.
const MAX_PROMPT_FAILURES: usize = 15;
/// Characters kept per failure message in a fix prompt.
const MAX_PROMPT_FAILURE_MESSAGE_CHARS: usize = 600;
/// Characters kept per runner output excerpt in a fix prompt.
const MAX_PROMPT_EXCERPT_CHARS: usize = 8_000;
/// Headless approval steps allowed per agent fix turn.
const MAX_APPROVAL_STEPS: usize = 64;

/// Which parser understands a runner's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestFramework {
    Cargo,
    Pytest,
    GoTest,
    JestVitest,
    Generic,
}

/// A detected (or explicitly supplied) test runner command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestRunner {
    /// Display name, e.g. `cargo test`.
    pub name: String,
    /// Language ecosystem, e.g. `rust`.
    pub language: String,
    /// Marker that triggered detection, e.g. `Cargo.toml`.
    pub source: String,
    pub program: String,
    pub args: Vec<String>,
}

impl TestRunner {
    pub fn new(
        name: impl Into<String>,
        language: impl Into<String>,
        source: impl Into<String>,
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            language: language.into(),
            source: source.into(),
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    pub fn command_line(&self) -> String {
        if self.args.is_empty() {
            self.program.clone()
        } else {
            format!("{} {}", self.program, self.args.join(" "))
        }
    }

    pub fn framework(&self) -> TestFramework {
        framework_for(self)
    }
}

/// Pick the output parser for a runner from its program and arguments.
pub fn framework_for(runner: &TestRunner) -> TestFramework {
    let program = runner.program.to_ascii_lowercase();
    let args: Vec<String> = runner.args.iter().map(|a| a.to_ascii_lowercase()).collect();
    let command = format!("{program} {}", args.join(" "));
    if program == "cargo"
        || program.ends_with("/cargo")
        || program.ends_with("\\cargo")
        || command.contains("cargo test")
    {
        return TestFramework::Cargo;
    }
    if command.contains("pytest") {
        return TestFramework::Pytest;
    }
    if program == "go" || program.ends_with("/go") || program.ends_with("\\go") {
        return TestFramework::GoTest;
    }
    if command.contains("jest")
        || command.contains("vitest")
        || command.contains("npm test")
        || command.contains("npm run test")
        || command.contains("yarn test")
        || command.contains("pnpm test")
        || command.contains("bun test")
    {
        return TestFramework::JestVitest;
    }
    TestFramework::Generic
}

/// One parsed test failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestFailure {
    pub suite: Option<String>,
    pub name: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
}

impl TestFailure {
    /// `file:line` location when known.
    pub fn location(&self) -> Option<String> {
        match (&self.file, self.line) {
            (Some(file), Some(line)) => Some(format!("{file}:{line}")),
            (Some(file), None) => Some(file.clone()),
            _ => None,
        }
    }
}

/// Counts and failures parsed from one runner's output.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedTestOutput {
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
    pub failures: Vec<TestFailure>,
}

/// Result of running one test runner.
#[derive(Debug, Clone)]
pub struct TestRunSummary {
    pub runner: TestRunner,
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
    pub failures: Vec<TestFailure>,
    pub success: bool,
    pub exit_code: i32,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u64,
    /// Bounded head+tail excerpt of the runner output.
    pub output_excerpt: String,
}

impl TestRunSummary {
    pub fn describe(&self) -> String {
        let status = if self.success {
            "passed"
        } else if self.cancelled {
            "cancelled"
        } else if self.timed_out {
            "timed out"
        } else {
            "failed"
        };
        let failures = if self.failures.is_empty() {
            String::new()
        } else {
            format!(", {} failure(s) parsed", self.failures.len())
        };
        format!(
            "{}: {status} ({} passed, {} failed, {} ignored) in {} ms{failures}",
            self.runner.name, self.passed, self.failed, self.ignored, self.duration_ms
        )
    }
}

/// Strip a Windows verbatim prefix (`\\?\C:\…`) so child processes receive a
/// plain working-directory path.
pub fn plain_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

fn exists(root: &Path, name: &str) -> bool {
    root.join(name).exists()
}

fn file_contains(root: &Path, name: &str, needle: &str) -> bool {
    std::fs::read_to_string(root.join(name))
        .map(|text| text.contains(needle))
        .unwrap_or(false)
}

fn has_extension(root: &Path, ext: &str) -> bool {
    std::fs::read_dir(root)
        .map(|entries| {
            entries.flatten().any(|entry| {
                entry.path().extension().and_then(|value| value.to_str()) == Some(ext)
            })
        })
        .unwrap_or(false)
}

fn dir_has_extension(root: &Path, dir: &str, ext: &str) -> bool {
    let path = root.join(dir);
    let Ok(entries) = std::fs::read_dir(&path) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let entry_path = entry.path();
        if entry_path.is_dir() {
            dir_has_extension(&path, &entry.file_name().to_string_lossy(), ext)
        } else {
            entry_path.extension().and_then(|value| value.to_str()) == Some(ext)
        }
    })
}

fn package_json_has_test_script(root: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(root.join("package.json")) else {
        return false;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    json.get("scripts")
        .and_then(|scripts| scripts.get("test"))
        .and_then(|value| value.as_str())
        .map(|script| {
            let script = script.trim();
            !script.is_empty() && !script.contains("no test specified")
        })
        .unwrap_or(false)
}

fn package_json_mentions(root: &Path, needle: &str) -> bool {
    file_contains(root, "package.json", needle)
}

fn js_config_exists(root: &Path, tool: &str) -> bool {
    ["js", "cjs", "mjs", "ts", "cts", "mts", "json"]
        .iter()
        .any(|ext| exists(root, &format!("{tool}.config.{ext}")))
}

/// Wrap Windows batch-based package managers through `cmd /C` so they resolve
/// `npm.cmd` / `npx.cmd` without relying on shell execution elsewhere.
fn wrapped(program: &str, args: &[&str]) -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        if matches!(program, "npm" | "npx" | "yarn" | "pnpm" | "bun") {
            let mut full = vec!["/C".to_string(), program.to_string()];
            full.extend(args.iter().map(|arg| arg.to_string()));
            return ("cmd".to_string(), full);
        }
    }
    (
        program.to_string(),
        args.iter().map(|arg| arg.to_string()).collect(),
    )
}

fn python_program() -> &'static str {
    if cfg!(windows) { "python" } else { "python3" }
}

/// Detect supported test runners for a project root. The result is ordered by
/// ecosystem and may be empty when nothing matches.
pub fn detect_test_runners(root: &Path) -> Vec<TestRunner> {
    let mut runners = Vec::new();
    let mut push = |name: &str, language: &str, source: &str, program: &str, args: &[&str]| {
        let (program, args) = wrapped(program, args);
        runners.push(TestRunner::new(name, language, source, program, args));
    };

    // Rust
    if exists(root, "Cargo.toml") {
        push("cargo test", "rust", "Cargo.toml", "cargo", &["test"]);
    }

    // JavaScript / TypeScript
    if exists(root, "package.json") {
        if package_json_has_test_script(root) {
            push("npm test", "javascript", "package.json", "npm", &["test"]);
        } else if js_config_exists(root, "jest") || package_json_mentions(root, "\"jest\"") {
            push("jest", "javascript", "jest config", "npx", &["jest"]);
        } else if js_config_exists(root, "vitest") || package_json_mentions(root, "vitest") {
            push("vitest", "typescript", "vitest config", "npx", &["vitest", "run"]);
        }
    }

    // Python
    let pytest_marker = exists(root, "pytest.ini")
        || exists(root, "conftest.py")
        || exists(root, "tox.ini")
        || exists(root, "setup.cfg")
        || file_contains(root, "pyproject.toml", "pytest")
        || dir_has_extension(root, "tests", "py")
        || (exists(root, "requirements.txt") && file_contains(root, "requirements.txt", "pytest"));
    if exists(root, "manage.py") && !pytest_marker {
        push("django test", "python", "manage.py", python_program(), &["manage.py", "test"]);
    } else if pytest_marker {
        push("pytest", "python", "pytest config", python_program(), &["-m", "pytest", "-q"]);
    }

    // Go
    if exists(root, "go.mod") {
        push("go test", "go", "go.mod", "go", &["test", "./..."]);
    }

    // Ruby
    if exists(root, "Gemfile") {
        if exists(root, "spec") {
            push("rspec", "ruby", "Gemfile", "bundle", &["exec", "rspec"]);
        } else {
            push("rake test", "ruby", "Gemfile", "bundle", &["exec", "rake", "test"]);
        }
    }

    // Java / Kotlin
    if exists(root, "pom.xml") {
        push("maven test", "java", "pom.xml", "mvn", &["test"]);
    } else if exists(root, "build.gradle") || exists(root, "build.gradle.kts") {
        push("gradle test", "java", "build.gradle", "gradle", &["test"]);
    }

    // .NET
    if has_extension(root, "csproj") || has_extension(root, "sln") {
        push("dotnet test", "csharp", "*.csproj", "dotnet", &["test"]);
    }

    // PHP
    if exists(root, "phpunit.xml") || exists(root, "phpunit.xml.dist") || exists(root, "composer.json") {
        push("phpunit", "php", "phpunit.xml", "phpunit", &[]);
    }

    // Swift
    if exists(root, "Package.swift") {
        push("swift test", "swift", "Package.swift", "swift", &["test"]);
    }

    // Elixir
    if exists(root, "mix.exs") {
        push("mix test", "elixir", "mix.exs", "mix", &["test"]);
    }

    // Zig
    if exists(root, "build.zig") {
        push("zig build test", "zig", "build.zig", "zig", &["build", "test"]);
    }

    // Dart / Flutter
    if exists(root, "pubspec.yaml") {
        push("flutter test", "dart", "pubspec.yaml", "flutter", &["test"]);
    }

    // Deno
    if exists(root, "deno.json") || exists(root, "deno.jsonc") {
        push("deno test", "typescript", "deno.json", "deno", &["test"]);
    }

    // C / C++ via CTest
    if exists(root, "CMakeLists.txt") {
        push("ctest", "cpp", "CMakeLists.txt", "ctest", &["--output-on-failure"]);
    }

    // Generic Makefile
    if exists(root, "Makefile") || exists(root, "makefile") {
        if file_contains(root, "Makefile", "\ntest:") || file_contains(root, "makefile", "\ntest:") {
            push("make test", "make", "Makefile", "make", &["test"]);
        }
    }

    runners
}

// ---------------------------------------------------------------------------
// Output parsing
// ---------------------------------------------------------------------------

/// Remove ANSI escape sequences (colors, cursor moves) from runner output.
pub fn strip_ansi(input: &str) -> String {
    if !input.contains('\u{1b}') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            out.push(ch);
            continue;
        }
        // Skip CSI (`ESC [ ... final`) or a two-character escape sequence.
        if chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            chars.next();
        }
    }
    out
}

/// Parse `path:line:column` or `path:line` locations.
fn parse_location(text: &str) -> Option<(String, u32)> {
    let trimmed = text.trim().trim_end_matches(':').trim();
    let mut parts = trimmed.rsplitn(3, ':');
    let _col = parts.next()?;
    let line = parts.next()?;
    let path = parts.next();
    if let Some(path) = path {
        if let Ok(line) = line.trim().parse::<u32>() {
            let path = path.trim();
            if !path.is_empty() {
                return Some((path.to_string(), line));
            }
        }
    }
    // Fallback for `path:line` without a column.
    let mut parts = trimmed.rsplitn(2, ':');
    let line = parts.next()?.trim().parse::<u32>().ok()?;
    let path = parts.next()?.trim();
    if path.is_empty() {
        None
    } else {
        Some((path.to_string(), line))
    }
}

/// Parse a runner's raw output with the parser matching its framework.
pub fn parse_runner_output(runner: &TestRunner, output: &str) -> ParsedTestOutput {
    let cleaned = strip_ansi(output);
    match runner.framework() {
        TestFramework::Cargo => parse_cargo(&cleaned),
        TestFramework::Pytest => parse_pytest(&cleaned),
        TestFramework::GoTest => parse_go(&cleaned),
        TestFramework::JestVitest => parse_js(&cleaned),
        TestFramework::Generic => ParsedTestOutput::default(),
    }
}

fn parse_cargo(output: &str) -> ParsedTestOutput {
    let mut out = ParsedTestOutput::default();
    let lines: Vec<&str> = output.lines().collect();
    let mut suites: Vec<String> = Vec::new();
    let mut pending: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        let trimmed = trimmed.strip_prefix("test ").map(|rest| rest.trim()).unwrap_or(trimmed);
        if let Some(rest) = lines[i].trim().strip_prefix("Running ") {
            if let Some(head) = rest.split(" (").next() {
                let head = head.trim();
                let name = head.strip_prefix("unittests ").unwrap_or(head);
                suites.push(name.to_string());
            }
            i += 1;
            continue;
        }
        if let Some(rest) = lines[i].trim().strip_prefix("Doc-tests ") {
            suites.push(format!("doc-tests {}", rest.trim()));
            i += 1;
            continue;
        }
        if lines[i].trim_start().starts_with("test ") {
            if let Some((name_part, status_part)) = trimmed.split_once(" ... ") {
                let name = name_part
                    .trim()
                    .trim_end_matches(" - should panic")
                    .trim()
                    .to_string();
                let status = status_part.trim();
                if !name.is_empty() {
                    if status.starts_with("ok") {
                        out.passed += 1;
                    } else if status.starts_with("FAILED") {
                        out.failed += 1;
                        pending.push(name);
                    } else if status.starts_with("ignored") {
                        out.ignored += 1;
                    }
                }
            }
            i += 1;
            continue;
        }
        if let Some(rest) = lines[i].trim().strip_prefix("---- ") {
            if let Some(name) = rest.strip_suffix(" stdout ----") {
                let test_name = name.trim().to_string();
                let mut block: Vec<&str> = Vec::new();
                i += 1;
                while i < lines.len() {
                    let t = lines[i].trim();
                    if t.starts_with("---- ") || t == "failures:" || t.starts_with("test result:") {
                        break;
                    }
                    block.push(lines[i]);
                    i += 1;
                }
                out.failures
                    .push(parse_cargo_failure_block(&test_name, &block));
                pending.retain(|name| name != &test_name);
                continue;
            }
        }
        i += 1;
    }
    for name in pending {
        if !out.failures.iter().any(|failure| failure.name == name) {
            out.failures.push(TestFailure {
                suite: None,
                name,
                file: None,
                line: None,
                message: "test failed (no panic output captured)".to_string(),
            });
        }
    }
    let suite = (suites.len() == 1).then(|| suites[0].clone());
    if let Some(suite) = suite {
        for failure in &mut out.failures {
            if failure.suite.is_none() {
                failure.suite = Some(suite.clone());
            }
        }
    }
    out
}

fn parse_cargo_failure_block(name: &str, block: &[&str]) -> TestFailure {
    let mut file: Option<String> = None;
    let mut line: Option<u32> = None;
    let mut before: Vec<String> = Vec::new();
    let mut after: Vec<String> = Vec::new();
    let mut found_panic = false;
    for raw in block {
        let text = raw.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(pos) = text.find("panicked at ") {
            let rest = text[pos + "panicked at ".len()..].trim();
            if let Some(inner) = rest.strip_prefix('\'') {
                // Old format: `panicked at 'message', file:line:col`.
                if let Some(split) = inner.rfind("', ") {
                    let message = inner[..split].trim().to_string();
                    let location = inner[split + 3..].trim().trim_end_matches('.');
                    if let Some((f, l)) = parse_location(location) {
                        file = Some(f);
                        line = Some(l);
                    }
                    if !message.is_empty() {
                        after.push(message);
                    }
                    found_panic = true;
                    continue;
                }
            }
            let location = rest.trim_end_matches(':').trim();
            if let Some((f, l)) = parse_location(location) {
                file = Some(f);
                line = Some(l);
            }
            found_panic = true;
        } else if found_panic {
            after.push(text.to_string());
        } else {
            before.push(text.to_string());
        }
    }
    let message_lines = if !after.is_empty() { after } else { before };
    let message = if message_lines.is_empty() {
        "test panicked".to_string()
    } else {
        message_lines.join("\n")
    };
    TestFailure {
        suite: None,
        name: name.to_string(),
        file,
        line,
        message,
    }
}

fn split_pytest_node(target: &str) -> (Option<String>, String) {
    match target.split_once("::") {
        Some((file, rest)) => (Some(file.to_string()), rest.to_string()),
        None => {
            if target.ends_with(".py") {
                (Some(target.to_string()), target.to_string())
            } else {
                (None, target.to_string())
            }
        }
    }
}

fn parse_pytest_location_line(line: &str) -> Option<(String, u32, String)> {
    let (loc, message) = line.split_once(": ")?;
    if !loc.contains(".py:") {
        return None;
    }
    let (file, line) = parse_location(loc)?;
    if !file.ends_with(".py") {
        return None;
    }
    Some((file, line, message.trim().to_string()))
}

fn parse_pytest_summary(trimmed: &str) -> Option<(usize, usize, usize)> {
    if !trimmed.starts_with('=') || !trimmed.ends_with('=') {
        return None;
    }
    let inner = trimmed.trim_matches('=').trim();
    if inner.contains("short test summary info") {
        return None;
    }
    let counts_part = inner.split(" in ").next().unwrap_or(inner).trim();
    let no_tests = counts_part.contains("no tests ran");
    if !inner.contains(" in ") && !no_tests {
        return None;
    }
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut ignored = 0usize;
    let mut any = no_tests;
    let tokens: Vec<&str> = counts_part
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|token| !token.is_empty())
        .collect();
    let mut i = 0;
    while i + 1 < tokens.len() {
        if let Ok(count) = tokens[i].parse::<usize>() {
            match tokens[i + 1] {
                "passed" => {
                    passed = count;
                    any = true;
                }
                "failed" => {
                    failed += count;
                    any = true;
                }
                "error" | "errors" => {
                    failed += count;
                    any = true;
                }
                "skipped" | "xfailed" | "xpassed" => {
                    ignored += count;
                    any = true;
                }
                _ => {}
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    any.then_some((passed, failed, ignored))
}

fn parse_pytest(output: &str) -> ParsedTestOutput {
    let mut out = ParsedTestOutput::default();
    let lines: Vec<&str> = output.lines().collect();

    // First pass: traceback section headers (`___ test_name ___`) paired with
    // the last `file.py:line: Exception` location seen in that block.
    let mut locations: HashMap<String, (String, u32)> = HashMap::new();
    let mut current_test: Option<String> = None;
    for line in &lines {
        let trimmed = line.trim();
        if trimmed.len() >= 6 && trimmed.starts_with("___") && trimmed.ends_with("___") {
            let name = trimmed.trim_matches('_').trim().to_string();
            current_test = (!name.is_empty()).then_some(name);
        } else if let Some(name) = &current_test {
            if let Some((file, line_no, _)) = parse_pytest_location_line(trimmed) {
                let leaf = name.rsplit('.').next().unwrap_or(name).to_string();
                locations.insert(leaf, (file, line_no));
            }
        }
    }

    let mut verbose_passed = 0usize;
    let mut verbose_failed = 0usize;
    let mut verbose_ignored = 0usize;
    let mut summary: Option<(usize, usize, usize)> = None;

    for line in &lines {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("FAILED ") {
            let (target, message) = match rest.split_once(" - ") {
                Some((target, message)) => (target.trim(), message.trim().to_string()),
                None => (rest.trim(), String::new()),
            };
            let (file, name) = split_pytest_node(target);
            let leaf = name.rsplit("::").next().unwrap_or(&name).to_string();
            let mut resolved_file = file.clone();
            let mut resolved_line = None;
            if let Some((loc_file, loc_line)) = locations.get(&leaf) {
                resolved_file = Some(loc_file.clone());
                resolved_line = Some(*loc_line);
            }
            out.failures.push(TestFailure {
                suite: file,
                name,
                file: resolved_file,
                line: resolved_line,
                message,
            });
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("ERROR ") {
            let (target, message) = match rest.split_once(" - ") {
                Some((target, message)) => (target.trim(), message.trim().to_string()),
                None => (rest.trim(), "error".to_string()),
            };
            if target.contains("::") {
                let (file, name) = split_pytest_node(target);
                out.failures.push(TestFailure {
                    suite: file.clone(),
                    name,
                    file,
                    line: None,
                    message,
                });
            } else if let Some((file, line_no, msg)) = parse_pytest_location_line(target) {
                out.failures.push(TestFailure {
                    suite: Some(file.clone()),
                    name: file.clone(),
                    file: Some(file),
                    line: Some(line_no),
                    message: msg,
                });
            } else {
                out.failures.push(TestFailure {
                    suite: None,
                    name: target.to_string(),
                    file: None,
                    line: None,
                    message,
                });
            }
            continue;
        }
        if let Some(counts) = parse_pytest_summary(trimmed) {
            summary = Some(counts);
            continue;
        }
        // Verbose lines: `tests/test_x.py::test_foo PASSED [ 50%]`
        if trimmed.contains("::") {
            let mut parts = trimmed.split_whitespace();
            if parts.next().map(|node| node.contains("::")).unwrap_or(false) {
                match parts.next() {
                    Some("PASSED") => verbose_passed += 1,
                    Some("FAILED") => verbose_failed += 1,
                    Some("SKIPPED") | Some("XFAIL") => verbose_ignored += 1,
                    _ => {}
                }
            }
        }
    }

    if let Some((passed, failed, ignored)) = summary {
        out.passed = passed;
        out.failed = failed;
        out.ignored = ignored;
    } else {
        out.passed = verbose_passed;
        out.failed = verbose_failed;
        out.ignored = verbose_ignored;
    }
    if out.failed == 0 && !out.failures.is_empty() {
        out.failed = out.failures.len();
    }
    out
}

fn parse_go(output: &str) -> ParsedTestOutput {
    let mut out = ParsedTestOutput::default();
    let mut current: Option<TestFailure> = None;
    let flush = |current: &mut Option<TestFailure>, out: &mut ParsedTestOutput| {
        if let Some(mut failure) = current.take() {
            if failure.message.trim().is_empty() {
                failure.message = "test failed".to_string();
            }
            out.failures.push(failure);
        }
    };
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("--- FAIL: ") {
            flush(&mut current, &mut out);
            let name = rest.split_whitespace().next().unwrap_or(rest).to_string();
            out.failed += 1;
            current = Some(TestFailure {
                suite: None,
                name,
                file: None,
                line: None,
                message: String::new(),
            });
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("--- PASS: ") {
            let _ = rest;
            flush(&mut current, &mut out);
            out.passed += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("--- SKIP: ") {
            let _ = rest;
            flush(&mut current, &mut out);
            out.ignored += 1;
            continue;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if let Some(failure) = current.as_mut() {
            if indented && !trimmed.is_empty() {
                if let Some((loc, message)) = trimmed.split_once(": ") {
                    if let Some((file, line_no)) = parse_location(loc) {
                        if file.ends_with(".go") {
                            if failure.file.is_none() {
                                failure.file = Some(file);
                                failure.line = Some(line_no);
                            }
                            if !failure.message.is_empty() {
                                failure.message.push('\n');
                            }
                            failure.message.push_str(message.trim());
                            continue;
                        }
                    }
                }
                if !failure.message.is_empty() {
                    failure.message.push('\n');
                }
                failure.message.push_str(trimmed);
            } else if !indented {
                flush(&mut current, &mut out);
            }
        }
    }
    flush(&mut current, &mut out);
    if out.failed == 0 && !out.failures.is_empty() {
        out.failed = out.failures.len();
    }
    out
}

fn parse_js_summary(trimmed: &str) -> Option<(usize, usize, usize)> {
    if !(trimmed.starts_with("Tests:") || trimmed.starts_with("Tests ")) {
        return None;
    }
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut ignored = 0usize;
    let mut any = false;
    let tokens: Vec<&str> = trimmed
        .split(|c: char| c == ',' || c == '|' || c == '(' || c == ')' || c.is_whitespace())
        .filter(|token| !token.is_empty())
        .collect();
    let mut i = 0;
    while i + 1 < tokens.len() {
        if let Ok(count) = tokens[i].parse::<usize>() {
            match tokens[i + 1] {
                "failed" => {
                    failed += count;
                    any = true;
                }
                "passed" => {
                    passed = count;
                    any = true;
                }
                "skipped" | "todo" | "pending" | "disabled" => {
                    ignored += count;
                    any = true;
                }
                _ => {}
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    any.then_some((passed, failed, ignored))
}

fn extract_js_location(block: &[String]) -> Option<(String, u32)> {
    for line in block.iter().rev() {
        let trimmed = line.trim();
        // Stack frames: `at fn (src/file.ts:12:15)` or `❯ src/file.ts:12:15`.
        let candidate = if let Some(open) = trimmed.rfind('(') {
            trimmed[open + 1..].trim_end_matches(')').trim()
        } else if let Some(rest) = trimmed.strip_prefix("at ") {
            rest.trim()
        } else if let Some(rest) = trimmed.strip_prefix('❯') {
            rest.trim()
        } else {
            continue;
        };
        if let Some((file, line_no)) = parse_location(candidate) {
            if file.contains('.') {
                return Some((file, line_no));
            }
        }
    }
    None
}

fn js_message(block: &[String]) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in block {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("at ") || trimmed.starts_with('❯') {
            continue;
        }
        if trimmed.starts_with('|') || trimmed.starts_with('>') && trimmed.contains(" | ") {
            continue;
        }
        lines.push(trimmed);
        if lines.len() >= 8 {
            break;
        }
    }
    lines.join("\n")
}

fn parse_js(output: &str) -> ParsedTestOutput {
    let mut out = ParsedTestOutput::default();
    let lines: Vec<&str> = output.lines().collect();

    // Jest-style failure bullets (`● suite › test name`).
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if let Some(rest) = trimmed.strip_prefix("● ") {
            let name = rest.trim().to_string();
            let mut block: Vec<String> = Vec::new();
            i += 1;
            while i < lines.len() {
                let t = lines[i].trim();
                if t.starts_with("● ")
                    || t.starts_with("PASS ")
                    || t.starts_with("FAIL ")
                    || t.starts_with("Test Suites:")
                    || t.starts_with("Tests:")
                    || t.starts_with("Tests ")
                    || t.starts_with("Snapshots:")
                    || t.starts_with("Time:")
                    || t.starts_with("Ran all test suites")
                {
                    break;
                }
                block.push(lines[i].to_string());
                i += 1;
            }
            if !name.eq_ignore_ascii_case("console") {
                let (file, line_no) = match extract_js_location(&block) {
                    Some((file, line)) => (Some(file), Some(line)),
                    None => (None, None),
                };
                let message = js_message(&block);
                out.failures.push(TestFailure {
                    suite: None,
                    name: name.replace('›', ">"),
                    file,
                    line: line_no,
                    message: if message.is_empty() {
                        "test failed".to_string()
                    } else {
                        message
                    },
                });
            }
            continue;
        }
        i += 1;
    }

    // Counts from the `Tests:` / `Tests  ` summary line.
    let mut summary = None;
    for line in &lines {
        let trimmed = line.trim();
        if trimmed.starts_with("Test Files") || trimmed.starts_with("Test Suites") {
            continue;
        }
        if let Some(counts) = parse_js_summary(trimmed) {
            summary = Some(counts);
        }
    }
    if let Some((passed, failed, ignored)) = summary {
        out.passed = passed;
        out.failed = failed;
        out.ignored = ignored;
    } else {
        for line in &lines {
            let t = line.trim_start();
            if t.starts_with('✓') || t.starts_with('√') || t.starts_with('✔') {
                out.passed += 1;
            } else if t.starts_with('✕') || t.starts_with('×') || t.starts_with('✗') {
                out.failed += 1;
            } else if t.starts_with('↓') || t.starts_with('○') {
                out.ignored += 1;
            }
        }
    }

    // Vitest summary failures: `FAIL  file > suite > test`.
    if out.failures.is_empty() {
        let mut j = 0;
        while j < lines.len() {
            let trimmed = lines[j].trim_start();
            if let Some(rest) = trimmed.strip_prefix("FAIL ") {
                let rest = rest.trim();
                if rest.contains(" > ") {
                    let mut parts = rest.splitn(2, " > ");
                    let file = parts.next().unwrap_or("").trim().to_string();
                    let name = parts.next().unwrap_or("").trim().replace(" > ", ">");
                    let mut block = Vec::new();
                    j += 1;
                    while j < lines.len() {
                        let t = lines[j].trim();
                        if t.starts_with("FAIL ")
                            || t.starts_with("❯ ")
                            && t.contains(".test.")
                            || t.starts_with("Tests ")
                            || t.starts_with("Tests:")
                            || t.starts_with("Test Files")
                        {
                            break;
                        }
                        block.push(lines[j].to_string());
                        j += 1;
                    }
                    let (resolved_file, line_no) = match extract_js_location(&block) {
                        Some((f, l)) => (Some(f), Some(l)),
                        None => ((!file.is_empty()).then_some(file.clone()), None),
                    };
                    let message = js_message(&block);
                    out.failures.push(TestFailure {
                        suite: None,
                        name,
                        file: resolved_file,
                        line: line_no,
                        message: if message.is_empty() {
                            "test failed".to_string()
                        } else {
                            message
                        },
                    });
                    continue;
                }
            }
            j += 1;
        }
    }

    if out.failed == 0 && !out.failures.is_empty() {
        out.failed = out.failures.len();
    }
    out
}

// ---------------------------------------------------------------------------
// Running test runners
// ---------------------------------------------------------------------------

/// Full captured output plus the parsed summary for one runner invocation.
/// Used by the Test Explorer, which shows the raw console output alongside
/// per-case statuses.
#[derive(Debug, Clone)]
pub struct TestRunCapture {
    pub summary: TestRunSummary,
    /// Runner output (stdout + stderr), bounded to the parser cap.
    pub output: String,
}

fn cap_middle(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    let head_budget = max_chars / 2;
    let tail_budget = max_chars.saturating_sub(head_budget + 32);
    let head: String = text.chars().take(head_budget).collect();
    let tail: String = text.chars().skip(total - tail_budget).collect();
    format!("{head}\n... [truncated] ...\n{tail}")
}

fn concat_streams(stdout: &str, stderr: &str) -> String {
    let mut combined = String::new();
    if !stdout.trim().is_empty() {
        combined.push_str(stdout.trim_end());
    }
    if !stderr.trim().is_empty() {
        if !combined.is_empty() {
            combined.push_str("\n\n");
        }
        combined.push_str(stderr.trim_end());
    }
    combined
}

/// Run a single test runner under `root`, with timeout and cancellation, and
/// parse its output. Spawn/timeout/cancel failures are reported in the
/// returned summary instead of erroring.
pub async fn run_test_runner(
    root: &Path,
    runner: &TestRunner,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> TestRunSummary {
    execute_test_runner(root, runner, timeout_secs, cancel).await.0
}

/// Like [`run_test_runner`], also returning the bounded raw runner output so
/// callers can render a test console.
pub async fn run_test_runner_capture(
    root: &Path,
    runner: &TestRunner,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> TestRunCapture {
    let (summary, output) = execute_test_runner(root, runner, timeout_secs, cancel).await;
    TestRunCapture { summary, output }
}

async fn execute_test_runner(
    root: &Path,
    runner: &TestRunner,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> (TestRunSummary, String) {
    let started = Instant::now();
    let cwd = plain_path(root);
    let mut command = Command::new(&runner.program);
    command
        .args(&runner.args)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if runner.framework() == TestFramework::Cargo {
        // Run the child project's own build: sharing the outer workspace's
        // target dir would contend on the cargo lock during nested runs.
        command.env_remove("CARGO_TARGET_DIR");
    }

    let mut exit_code: i32 = -1;
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut timed_out = false;
    let mut cancelled = false;
    let mut spawn_error: Option<String> = None;

    match command.spawn() {
        Ok(child) => {
            let wait = child.wait_with_output();
            let duration = Duration::from_secs(timeout_secs.max(1));
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    cancelled = true;
                }
                outcome = tokio::time::timeout(duration, wait) => match outcome {
                    Ok(Ok(output)) => {
                        exit_code = output.status.code().unwrap_or(-1);
                        stdout = String::from_utf8_lossy(&output.stdout).into_owned();
                        stderr = String::from_utf8_lossy(&output.stderr).into_owned();
                    }
                    Ok(Err(error)) => {
                        spawn_error = Some(format!(
                            "failed to wait for '{}': {error}",
                            runner.command_line()
                        ));
                    }
                    Err(_) => {
                        timed_out = true;
                    }
                },
            }
        }
        Err(error) => {
            spawn_error = Some(format!(
                "failed to start '{}': {error}",
                runner.command_line()
            ));
        }
    }

    let mut combined = concat_streams(&stdout, &stderr);
    if let Some(error) = &spawn_error {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(error);
    }
    let bounded = cap_middle(&combined, MAX_RUNNER_OUTPUT_CHARS);
    let parsed = parse_runner_output(runner, &bounded);
    let success = exit_code == 0 && !timed_out && !cancelled && spawn_error.is_none();
    let summary = TestRunSummary {
        runner: runner.clone(),
        passed: parsed.passed,
        failed: parsed.failed,
        ignored: parsed.ignored,
        failures: parsed.failures,
        success,
        exit_code,
        timed_out,
        cancelled,
        duration_ms: started.elapsed().as_millis() as u64,
        output_excerpt: cap_middle(&combined, MAX_EXCERPT_CHARS),
    };
    (summary, bounded)
}

/// Run every runner sequentially and collect one summary per runner.
pub async fn run_test_runners(
    root: &Path,
    runners: &[TestRunner],
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Vec<TestRunSummary> {
    let mut summaries = Vec::with_capacity(runners.len());
    for runner in runners {
        summaries.push(run_test_runner(root, runner, timeout_secs, cancel).await);
        if cancel.is_cancelled() {
            break;
        }
    }
    summaries
}

/// Detect the project's test runners and run them all.
pub async fn verify(
    root: &Path,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Vec<TestRunSummary> {
    let runners = detect_test_runners(root);
    run_test_runners(root, &runners, timeout_secs, cancel).await
}

/// Builds a fresh agent for one fix round.
pub type AgentFactory = Arc<dyn Fn() -> anyhow::Result<Agent> + Send + Sync>;

/// Configuration for [`run_fix_loop`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixLoopConfig {
    /// Maximum agent fix rounds after the initial verification.
    pub max_attempts: usize,
    /// Per-runner test timeout in seconds.
    pub timeout_secs: u64,
    /// Approve approval-gated tool calls inside the fix agent (otherwise they
    /// are denied and the agent cannot edit files).
    pub auto_approve: bool,
}

impl Default for FixLoopConfig {
    fn default() -> Self {
        Self {
            max_attempts: DEFAULT_FIX_ATTEMPTS,
            timeout_secs: DEFAULT_TEST_TIMEOUT_SECS,
            auto_approve: false,
        }
    }
}

/// One verification round (plus the agent fix turn that followed it, when the
/// suite did not pass and rounds remained).
#[derive(Debug, Clone)]
pub struct FixAttempt {
    pub round: usize,
    pub summaries: Vec<TestRunSummary>,
    pub passed: bool,
    pub prompt: Option<String>,
    pub session_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub agent_status: Option<String>,
    pub agent_text: String,
    pub error: Option<String>,
    pub agent_duration_ms: u64,
}

impl FixAttempt {
    pub fn passed_tests(&self) -> usize {
        self.summaries.iter().map(|summary| summary.passed).sum()
    }

    pub fn failed_tests(&self) -> usize {
        self.summaries.iter().map(|summary| summary.failed).sum()
    }

    pub fn ignored_tests(&self) -> usize {
        self.summaries.iter().map(|summary| summary.ignored).sum()
    }

    pub fn failures(&self) -> impl Iterator<Item = &TestFailure> {
        self.summaries
            .iter()
            .flat_map(|summary| summary.failures.iter())
    }

    pub fn cancelled(&self) -> bool {
        self.summaries.iter().any(|summary| summary.cancelled)
    }

    pub fn timed_out(&self) -> bool {
        self.summaries.iter().any(|summary| summary.timed_out)
    }
}

/// Result of a full fix loop run.
#[derive(Debug, Clone)]
pub struct FixLoopReport {
    pub attempts: Vec<FixAttempt>,
    pub passed: bool,
    /// Number of fix rounds attempted (agent turns or the failing round at the
    /// round budget).
    pub fix_rounds: usize,
    pub cancelled: bool,
}

impl FixLoopReport {
    pub fn final_attempt(&self) -> Option<&FixAttempt> {
        self.attempts.last()
    }

    pub fn total_agent_turns(&self) -> usize {
        self.attempts
            .iter()
            .filter(|attempt| attempt.session_id.is_some())
            .count()
    }

    pub fn describe(&self) -> String {
        let status = if self.passed {
            "passed"
        } else if self.cancelled {
            "cancelled"
        } else {
            "failed"
        };
        format!(
            "{status} after {} fix round(s) and {} verification round(s)",
            self.fix_rounds,
            self.attempts.len()
        )
    }
}

/// Request for [`run_fix_loop`].
pub struct FixLoopRequest {
    pub project_root: PathBuf,
    /// Runners to execute; empty means auto-detect under `project_root`.
    pub runners: Vec<TestRunner>,
    pub agent: AgentFactory,
    pub config: FixLoopConfig,
    pub cancel: CancellationToken,
}

impl FixLoopRequest {
    pub fn new(project_root: impl Into<PathBuf>, agent: AgentFactory) -> Self {
        Self {
            project_root: project_root.into(),
            runners: Vec::new(),
            agent,
            config: FixLoopConfig::default(),
            cancel: CancellationToken::new(),
        }
    }

    pub fn with_runners(mut self, runners: Vec<TestRunner>) -> Self {
        self.runners = runners;
        self
    }

    pub fn with_config(mut self, config: FixLoopConfig) -> Self {
        self.config = config;
        self
    }

    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    let mut short: String = text.chars().take(max_chars.saturating_sub(3)).collect();
    short.push_str("...");
    short
}

/// Compose the prompt handed to the fix agent from failed runner summaries.
pub fn build_fix_prompt(summaries: &[TestRunSummary], attempt: usize, max_attempts: usize) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "The project's test suite is failing. This is fix attempt {attempt} of {max_attempts}.\n\
         Find and fix the root cause in the source code so the tests pass. \
         Do not delete, skip or weaken tests.\n\n"
    ));
    let mut shown = 0usize;
    let mut excerpts: Vec<(String, String)> = Vec::new();
    for summary in summaries.iter().filter(|summary| !summary.success) {
        out.push_str(&format!("## Runner: {}\n", summary.runner.name));
        out.push_str(&format!("command: {}\n", summary.runner.command_line()));
        let status = if summary.timed_out {
            "timed out".to_string()
        } else if summary.cancelled {
            "cancelled".to_string()
        } else {
            format!("exit code {}", summary.exit_code)
        };
        out.push_str(&format!("status: {status}\n"));
        out.push_str(&format!(
            "tests: {} passed, {} failed, {} ignored\n",
            summary.passed, summary.failed, summary.ignored
        ));
        if !summary.failures.is_empty() {
            out.push_str("failures:\n");
            for failure in &summary.failures {
                if shown >= MAX_PROMPT_FAILURES {
                    out.push_str("  ... (more failures omitted)\n");
                    break;
                }
                shown += 1;
                let location = failure
                    .location()
                    .or_else(|| failure.suite.clone())
                    .unwrap_or_default();
                let message = truncate_chars(
                    failure.message.trim(),
                    MAX_PROMPT_FAILURE_MESSAGE_CHARS,
                );
                let message = if message.is_empty() {
                    "(no message)".to_string()
                } else {
                    message.replace('\n', " | ")
                };
                let location = if location.is_empty() {
                    String::new()
                } else {
                    format!(" ({location})")
                };
                out.push_str(&format!("- {}{location}: {message}\n", failure.name));
            }
        }
        if summary.failures.is_empty() && !summary.output_excerpt.trim().is_empty() {
            excerpts.push((
                summary.runner.name.clone(),
                truncate_chars(&summary.output_excerpt, MAX_PROMPT_EXCERPT_CHARS),
            ));
        }
        out.push('\n');
    }
    if !excerpts.is_empty() {
        out.push_str("## Failing output\n");
        for (name, excerpt) in excerpts {
            out.push_str(&format!("### {name}\n{excerpt}\n"));
        }
        out.push('\n');
    }
    out.push_str("Apply the fix with the available tools, then finish with a short summary of the changes.\n");
    out
}

async fn drive_fix_agent(
    agent: &mut Agent,
    title: &str,
    prompt: &str,
    auto_approve: bool,
    cancel: &CancellationToken,
) -> anyhow::Result<AgentRun> {
    let mut run = agent.run_task(title, prompt, cancel.clone()).await?;
    for _ in 0..MAX_APPROVAL_STEPS {
        let call_id = match &run {
            AgentRun::AwaitingApproval { call_id, .. } => *call_id,
            _ => return Ok(run),
        };
        run = if auto_approve {
            agent.approve(call_id, cancel.clone()).await?
        } else {
            agent
                .deny(
                    call_id,
                    Some("fix loop: approval required (pass --auto-approve to grant)"),
                    cancel.clone(),
                )
                .await?
        };
    }
    Ok(run)
}

fn describe_run(run: AgentRun) -> (Option<String>, String, Option<String>) {
    match run {
        AgentRun::Completed { text, .. } => (Some("completed".to_string()), text, None),
        AgentRun::Failed { error, .. } => (Some("failed".to_string()), String::new(), Some(error)),
        AgentRun::Stopped { reason, .. } => (
            Some("stopped".to_string()),
            String::new(),
            Some(format!("stopped: {reason}")),
        ),
        AgentRun::Cancelled { .. } => (
            Some("cancelled".to_string()),
            String::new(),
            Some("cancelled".to_string()),
        ),
        AgentRun::AwaitingApproval { .. } => (
            Some("awaiting_approval".to_string()),
            String::new(),
            Some("approval remained pending".to_string()),
        ),
    }
}

/// Run the verification → fix → re-verify loop.
///
/// The initial verification always runs. When tests fail and fix rounds remain
/// (and the run is not cancelled), a fresh agent is created through the
/// factory, prompted with [`build_fix_prompt`], and driven to completion with
/// headless approval handling. The loop then verifies again, until the suite
/// passes or `max_attempts` fix rounds have been used.
pub async fn run_fix_loop(request: FixLoopRequest) -> anyhow::Result<FixLoopReport> {
    let root = plain_path(&request.project_root);
    let runners = if request.runners.is_empty() {
        detect_test_runners(&root)
    } else {
        request.runners.clone()
    };
    if runners.is_empty() {
        anyhow::bail!(
            "no supported test runner detected under {} (looked for Cargo.toml, package.json, pytest config, go.mod, …)",
            root.display()
        );
    }
    let config = request.config;
    let mut attempts: Vec<FixAttempt> = Vec::new();
    let mut round = 0usize;
    loop {
        let summaries = run_test_runners(&root, &runners, config.timeout_secs, &request.cancel).await;
        let all_ok = !summaries.is_empty() && summaries.iter().all(|summary| summary.success);
        let cancelled =
            request.cancel.is_cancelled() || summaries.iter().any(|summary| summary.cancelled);
        if all_ok {
            attempts.push(FixAttempt {
                round,
                summaries,
                passed: true,
                prompt: None,
                session_id: None,
                task_id: None,
                agent_status: None,
                agent_text: String::new(),
                error: None,
                agent_duration_ms: 0,
            });
            return Ok(FixLoopReport {
                attempts,
                passed: true,
                fix_rounds: round,
                cancelled: false,
            });
        }
        if cancelled || round >= config.max_attempts {
            attempts.push(FixAttempt {
                round,
                summaries,
                passed: false,
                prompt: None,
                session_id: None,
                task_id: None,
                agent_status: None,
                agent_text: String::new(),
                error: None,
                agent_duration_ms: 0,
            });
            return Ok(FixLoopReport {
                attempts,
                passed: false,
                fix_rounds: round,
                cancelled,
            });
        }

        let prompt = build_fix_prompt(&summaries, round + 1, config.max_attempts);
        let mut agent = match (request.agent)() {
            Ok(agent) => agent,
            Err(error) => {
                attempts.push(FixAttempt {
                    round,
                    summaries,
                    passed: false,
                    prompt: Some(prompt),
                    session_id: None,
                    task_id: None,
                    agent_status: Some("error".to_string()),
                    agent_text: String::new(),
                    error: Some(format!("failed to create fix agent: {error}")),
                    agent_duration_ms: 0,
                });
                return Ok(FixLoopReport {
                    attempts,
                    passed: false,
                    fix_rounds: round + 1,
                    cancelled: request.cancel.is_cancelled(),
                });
            }
        };
        let session_id = agent.session_id;
        let task_id = agent.task_id;
        let title = format!("Fix failing tests (round {})", round + 1);
        let started = Instant::now();
        let outcome = drive_fix_agent(
            &mut agent,
            &title,
            &prompt,
            config.auto_approve,
            &request.cancel,
        )
        .await;
        let agent_duration_ms = started.elapsed().as_millis() as u64;
        let (agent_status, agent_text, error) = match outcome {
            Ok(run) => describe_run(run),
            Err(error) => (
                Some("error".to_string()),
                String::new(),
                Some(error.to_string()),
            ),
        };
        let agent_failed = agent_status.as_deref() != Some("completed");
        attempts.push(FixAttempt {
            round,
            summaries,
            passed: false,
            prompt: Some(prompt),
            session_id: Some(session_id),
            task_id,
            agent_status,
            agent_text,
            error,
            agent_duration_ms,
        });
        round += 1;
        if agent_failed {
            return Ok(FixLoopReport {
                attempts,
                passed: false,
                fix_rounds: round,
                cancelled: request.cancel.is_cancelled(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anuket_editor::DocumentService;
    use anuket_events::EventBus;
    use anuket_git::GitService;
    use anuket_models::{
        ModelProvider, ModelResponse, RunGuardrails, ScriptedProvider, ToolCallRequest,
    };
    use anuket_policy::{PermissionProfile, PolicyEngine};
    use anuket_storage::Storage;
    use anuket_tools::ToolExecutor;
    use anuket_workspace::Workspace;

    const BROKEN_LIB: &str = r#"pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_numbers() {
        assert_eq!(add(1, 2), 3);
    }

    #[test]
    fn one_plus_one_is_two() {
        assert_eq!(add(1, 1), 3, "one plus one is two");
    }
}
"#;

    const FIXED_LIB: &str = r#"pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_numbers() {
        assert_eq!(add(1, 2), 3);
    }

    #[test]
    fn one_plus_one_is_two() {
        assert_eq!(add(1, 1), 2, "one plus one is two");
    }
}
"#;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("anuket-verify-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn runner(name: &str, program: &str, args: &[&str]) -> TestRunner {
        TestRunner::new(
            name,
            "test",
            "test",
            program,
            args.iter().map(|arg| arg.to_string()),
        )
    }

    fn cargo_runner() -> TestRunner {
        runner("cargo test", "cargo", &["test"])
    }

    fn pytest_runner() -> TestRunner {
        runner("pytest", "python", &["-m", "pytest", "-q"])
    }

    fn go_runner() -> TestRunner {
        runner("go test", "go", &["test", "./..."])
    }

    fn jest_runner() -> TestRunner {
        runner("npm test", "npm", &["test"])
    }

    fn failing_runner() -> TestRunner {
        #[cfg(windows)]
        {
            runner("failing", "cmd", &["/C", "exit 1"])
        }
        #[cfg(not(windows))]
        {
            runner("failing", "sh", &["-c", "exit 1"])
        }
    }

    #[test]
    fn detects_rust_python_and_go_runners() {
        let root = temp_dir("detect-rust");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        std::fs::write(
            root.join("pyproject.toml"),
            "[tool.pytest.ini_options]\n",
        )
        .unwrap();
        std::fs::write(root.join("go.mod"), "module example.com/x\n").unwrap();
        let runners = detect_test_runners(&root);
        let names: Vec<&str> = runners.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["cargo test", "pytest", "go test"]);
        assert_eq!(runners[0].framework(), TestFramework::Cargo);
        assert_eq!(runners[1].framework(), TestFramework::Pytest);
        assert_eq!(runners[2].framework(), TestFramework::GoTest);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_javascript_and_misc_runners() {
        let root = temp_dir("detect-js");
        std::fs::write(
            root.join("package.json"),
            r#"{ "scripts": { "test": "vitest run" } }"#,
        )
        .unwrap();
        std::fs::write(root.join("App.csproj"), "<Project />\n").unwrap();
        std::fs::write(root.join("Makefile"), "all:\n\techo hi\ntest:\n\techo test\n").unwrap();
        let runners = detect_test_runners(&root);
        let names: Vec<&str> = runners.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["npm test", "dotnet test", "make test"]);
        assert_eq!(runners[0].framework(), TestFramework::JestVitest);
        assert_eq!(runners[1].framework(), TestFramework::Generic);
        let _ = std::fs::remove_dir_all(&root);

        let jest_dir = temp_dir("detect-jest");
        std::fs::write(jest_dir.join("package.json"), r#"{ "name": "x" }"#).unwrap();
        std::fs::write(jest_dir.join("jest.config.js"), "module.exports = {};\n").unwrap();
        let runners = detect_test_runners(&jest_dir);
        assert_eq!(runners.len(), 1, "{runners:?}");
        assert_eq!(runners[0].name, "jest");
        let _ = std::fs::remove_dir_all(&jest_dir);

        let empty = temp_dir("detect-empty");
        assert!(detect_test_runners(&empty).is_empty());
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn parses_cargo_test_output() {
        let output = r#"running 3 tests
test adds ... ok
test fails ... FAILED
test skipped ... ignored

failures:

---- fails stdout ----
thread 'fails' panicked at tests/it.rs:5:9:
assertion `left == right` failed
  left: 1
 right: 2

failures:
    fails

test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s
"#;
        let parsed = parse_runner_output(&cargo_runner(), output);
        assert_eq!(parsed.passed, 1);
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.ignored, 1);
        assert_eq!(parsed.failures.len(), 1);
        let failure = &parsed.failures[0];
        assert_eq!(failure.name, "fails");
        assert_eq!(failure.file.as_deref(), Some("tests/it.rs"));
        assert_eq!(failure.line, Some(5));
        assert!(failure.message.contains("left: 1"), "{}", failure.message);
    }

    #[test]
    fn parses_legacy_cargo_panic_format() {
        let failure = parse_cargo_failure_block(
            "old",
            &["thread 'old' panicked at 'assertion failed: 1 == 2', src/lib.rs:10:5"],
        );
        assert_eq!(failure.file.as_deref(), Some("src/lib.rs"));
        assert_eq!(failure.line, Some(10));
        assert!(failure.message.contains("assertion failed"));
    }

    #[test]
    fn parses_pytest_output() {
        let output = r#"=================================== FAILURES ===================================
___________________________________ test_add ___________________________________

    def test_add():
>       assert 2 + 1 == 4
E       assert 3 == 4

tests/test_math.py:4: AssertionError
=========================== short test summary info ============================
FAILED tests/test_math.py::test_add - assert 3 == 4
========================= 1 failed, 2 passed in 0.05s =========================
"#;
        let parsed = parse_runner_output(&pytest_runner(), output);
        assert_eq!(parsed.passed, 2, "{parsed:?}");
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.failures.len(), 1);
        let failure = &parsed.failures[0];
        assert_eq!(failure.name, "test_add");
        assert_eq!(failure.suite.as_deref(), Some("tests/test_math.py"));
        assert_eq!(failure.file.as_deref(), Some("tests/test_math.py"));
        assert_eq!(failure.line, Some(4));
        assert_eq!(failure.message, "assert 3 == 4");
    }

    #[test]
    fn parses_go_and_jest_output() {
        let go_output = "--- FAIL: TestAdd (0.00s)\n    math_test.go:12: got 2 want 3\n--- PASS: TestSub (0.00s)\nFAIL\nFAIL\texample.com/math\t0.005s\n";
        let parsed = parse_runner_output(&go_runner(), go_output);
        assert_eq!(parsed.passed, 1);
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.failures[0].name, "TestAdd");
        assert_eq!(parsed.failures[0].file.as_deref(), Some("math_test.go"));
        assert_eq!(parsed.failures[0].line, Some(12));
        assert_eq!(parsed.failures[0].message, "got 2 want 3");

        let jest_output = concat!(
            "FAIL  src/math.test.ts\n  math\n    \u{2715} adds numbers (3 ms)\n",
            "\n  \u{25cf} math \u{203a} adds numbers\n\n    expect(received).toBe(expected)\n\n",
            "    Expected: 3\n    Received: 2\n\n",
            "      at Object.<anonymous> (src/math.test.ts:12:15)\n\n",
            "Test Suites: 1 failed, 1 total\nTests:       1 failed, 1 skipped, 1 passed, 3 total\n",
            "Snapshots:   0 total\nTime:        0.42 s\n",
        );
        let parsed = parse_runner_output(&jest_runner(), &jest_output);
        assert_eq!(parsed.passed, 1, "{parsed:?}");
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.ignored, 1);
        assert_eq!(parsed.failures.len(), 1);
        let failure = &parsed.failures[0];
        assert!(failure.name.contains("adds numbers"), "{}", failure.name);
        assert_eq!(failure.file.as_deref(), Some("src/math.test.ts"));
        assert_eq!(failure.line, Some(12));
        assert!(failure.message.contains("Expected: 3"), "{}", failure.message);
    }

    #[test]
    fn fix_prompt_lists_failures_and_falls_back_to_output() {
        let with_failure = TestRunSummary {
            runner: cargo_runner(),
            passed: 4,
            failed: 1,
            ignored: 0,
            failures: vec![TestFailure {
                suite: None,
                name: "tests::fails".to_string(),
                file: Some("tests/it.rs".to_string()),
                line: Some(5),
                message: "assertion failed".to_string(),
            }],
            success: false,
            exit_code: 101,
            timed_out: false,
            cancelled: false,
            duration_ms: 10,
            output_excerpt: String::new(),
        };
        let prompt = build_fix_prompt(&[with_failure], 2, 3);
        assert!(prompt.contains("fix attempt 2 of 3"), "{prompt}");
        assert!(prompt.contains("tests::fails"), "{prompt}");
        assert!(prompt.contains("tests/it.rs:5"), "{prompt}");
        assert!(prompt.contains("assertion failed"), "{prompt}");

        let compile_failure = TestRunSummary {
            runner: cargo_runner(),
            passed: 0,
            failed: 0,
            ignored: 0,
            failures: Vec::new(),
            success: false,
            exit_code: 101,
            timed_out: false,
            cancelled: false,
            duration_ms: 10,
            output_excerpt: "error[E0425]: cannot find value `x` in this scope".to_string(),
        };
        let prompt = build_fix_prompt(&[compile_failure], 1, 3);
        assert!(prompt.contains("Failing output"), "{prompt}");
        assert!(prompt.contains("E0425"), "{prompt}");
    }

    #[tokio::test]
    async fn fix_loop_stops_at_round_budget() {
        let root = temp_dir("budget");
        let factory: AgentFactory = Arc::new(|| anyhow::bail!("agent must not be created"));
        let request = FixLoopRequest::new(&root, factory)
            .with_runners(vec![failing_runner()])
            .with_config(FixLoopConfig {
                max_attempts: 0,
                timeout_secs: 30,
                auto_approve: true,
            });
        let report = run_fix_loop(request).await.unwrap();
        assert!(!report.passed);
        assert_eq!(report.fix_rounds, 0);
        assert_eq!(report.attempts.len(), 1);
        assert!(report.attempts[0].prompt.is_none());
        assert!(report.attempts[0].session_id.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn verifies_cargo_project_and_fix_loop_repairs_failure() {
        let root = temp_dir("cargo");
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"verify_fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), BROKEN_LIB).unwrap();

        let runners = detect_test_runners(&root);
        assert_eq!(runners.len(), 1, "{runners:?}");
        assert_eq!(runners[0].name, "cargo test");
        assert_eq!(runners[0].framework(), TestFramework::Cargo);

        let cancel = CancellationToken::new();
        let summaries = run_test_runners(&root, &runners, 300, &cancel).await;
        assert_eq!(summaries.len(), 1);
        let summary = &summaries[0];
        assert!(!summary.success, "{}", summary.describe());
        assert_eq!(summary.passed, 1, "{summary:?}");
        assert_eq!(summary.failed, 1, "{summary:?}");
        assert!(
            summary
                .failures
                .iter()
                .any(|failure| failure.name.contains("one_plus_one_is_two")
                    && failure.message.contains("one plus one is two")),
            "{:?}",
            summary.failures
        );

        let db_path = std::env::temp_dir().join(format!("anuket-verify-{}.db", Uuid::new_v4()));
        let storage = Arc::new(Storage::open(&db_path).unwrap());
        let events = Arc::new(EventBus::new(128));
        let policy = PolicyEngine::new(PermissionProfile::Supervised);
        let editor = DocumentService::new();
        let fix_root = root.clone();
        let factory: AgentFactory = Arc::new(move || {
            let workspace = Workspace::new(fix_root.clone(), PermissionProfile::Supervised);
            let tools = Arc::new(ToolExecutor::new(
                workspace,
                policy.clone(),
                editor.clone(),
                GitService::open(fix_root.clone()),
            ));
            let provider: Arc<dyn ModelProvider> = Arc::new(ScriptedProvider::new([
                ModelResponse {
                    model: "test".to_string(),
                    text: String::new(),
                    tool_calls: vec![ToolCallRequest {
                        id: "edit_1".to_string(),
                        name: "write_file".to_string(),
                        arguments: serde_json::json!({
                            "path": "src/lib.rs",
                            "content": FIXED_LIB,
                        }),
                    }],
                    ..ModelResponse::default()
                },
                ModelResponse::text("test", "fixed the failing assertion"),
            ]));
            Ok(
                Agent::new(policy.clone(), tools, provider, events.clone(), storage.clone())
                    .with_guardrails(RunGuardrails::default()),
            )
        });
        let request = FixLoopRequest::new(&root, factory)
            .with_runners(runners)
            .with_config(FixLoopConfig {
                max_attempts: 1,
                timeout_secs: 300,
                auto_approve: true,
            });
        let report = run_fix_loop(request).await.unwrap();
        assert!(report.passed, "{}", report.describe());
        assert_eq!(report.fix_rounds, 1);
        assert_eq!(report.attempts.len(), 2);
        assert!(!report.attempts[0].passed);
        assert!(
            report.attempts[0]
                .prompt
                .as_deref()
                .unwrap()
                .contains("one_plus_one_is_two"),
            "{:?}",
            report.attempts[0].prompt
        );
        assert_eq!(report.attempts[0].agent_status.as_deref(), Some("completed"));
        assert!(report.attempts[0].session_id.is_some());
        assert!(report.attempts[0].failed_tests() >= 1);
        assert!(report.attempts[1].passed);
        assert_eq!(report.attempts[1].failed_tests(), 0);
        assert!(report.attempts[1].summaries[0].passed >= 2);
        let fixed = std::fs::read_to_string(root.join("src/lib.rs")).unwrap();
        assert!(fixed.contains("add(1, 1), 2"), "{fixed}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&db_path);
    }
}

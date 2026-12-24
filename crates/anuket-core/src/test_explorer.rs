//! Static test discovery and per-test result parsing for the Test Explorer.
//!
//! [`discover_tests`] combines [`detect_test_runners`] with a bounded source
//! walk that finds test cases for Rust, Python, Go and JavaScript/TypeScript
//! projects. [`parse_case_results`] extracts per-test statuses from runner
//! output and [`apply_results`] maps them back onto discovered cases so the
//! Test Explorer can render a live pass/fail tree next to raw console output.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::verification::{detect_test_runners, strip_ansi, TestFramework, TestRunner};

/// Maximum number of test cases discovered in one scan.
pub const MAX_DISCOVERED_CASES: usize = 4000;
/// Maximum number of source files visited by one scan.
const MAX_FILES_WALKED: usize = 8000;
/// Files larger than this are skipped during static discovery.
const MAX_FILE_BYTES: u64 = 512 * 1024;
/// Directories never searched for test sources.
const IGNORED_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "coverage",
    "venv",
    "__pycache__",
    "vendor",
    "obj",
    "Pods",
];

/// One test case discovered from source code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestCaseDef {
    /// Stable identifier: `{runner}|{suite}|{name}` (disambiguated on collision).
    pub id: String,
    /// Name of the owning runner (matches [`TestRunner::name`]).
    pub runner: String,
    pub framework: TestFramework,
    /// Group label shown in the explorer (usually the workspace-relative file).
    pub suite: String,
    /// Display name (qualified for Python classes, plain function for others).
    pub name: String,
    /// Filter argument used to run only this case.
    pub filter: String,
    pub file: Option<String>,
    pub line: Option<u32>,
}

/// Result of a discovery scan.
#[derive(Debug, Clone, Default)]
pub struct TestDiscovery {
    pub runners: Vec<TestRunner>,
    pub cases: Vec<TestCaseDef>,
    /// True when the scan stopped at the case or file budget.
    pub truncated: bool,
}

/// Outcome parsed for one test case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseOutcome {
    Passed,
    Failed,
    Ignored,
}

impl CaseOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Ignored => "ignored",
        }
    }
}

/// One per-test status parsed from runner output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCase {
    pub suite: Option<String>,
    pub name: String,
    pub outcome: CaseOutcome,
    pub duration_ms: Option<u64>,
}

/// Status update for one discovered case after a runner finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseUpdate {
    pub id: String,
    pub outcome: String,
    pub duration_ms: Option<u64>,
    pub message: Option<String>,
}

#[derive(Debug, Clone)]
struct RawCase {
    suite: String,
    name: String,
    filter: String,
    file: Option<String>,
    line: Option<u32>,
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// Detect runners and statically discover test cases under `root`.
pub fn discover_tests(root: &Path) -> TestDiscovery {
    discover_tests_limited(root, MAX_DISCOVERED_CASES)
}

/// Like [`discover_tests`] with an explicit case budget (for tests and very
/// large repositories).
pub fn discover_tests_limited(root: &Path, max_cases: usize) -> TestDiscovery {
    let runners = detect_test_runners(root);
    let rust_runner = runners.iter().find(|r| r.framework() == TestFramework::Cargo);
    let python_runner = runners.iter().find(|r| r.language == "python");
    let go_runner = runners.iter().find(|r| r.language == "go");
    let js_runner = runners
        .iter()
        .find(|r| r.framework() == TestFramework::JestVitest);
    if rust_runner.is_none()
        && python_runner.is_none()
        && go_runner.is_none()
        && js_runner.is_none()
    {
        return TestDiscovery {
            runners,
            cases: Vec::new(),
            truncated: false,
        };
    }

    let mut rust_cases: Vec<RawCase> = Vec::new();
    let mut python_cases: Vec<RawCase> = Vec::new();
    let mut go_cases: Vec<RawCase> = Vec::new();
    let mut js_cases: Vec<RawCase> = Vec::new();
    let walk_truncated = walk_sources(root, &mut |rel, path| {
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let wants_rust = ext == "rs" && rust_runner.is_some();
        let wants_python = ext == "py" && python_runner.is_some();
        let wants_go = ext == "go" && go_runner.is_some();
        let wants_js = matches!(ext.as_str(), "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs")
            && js_runner.is_some()
            && is_js_test_path(rel);
        if !(wants_rust || wants_python || wants_go || wants_js) {
            return;
        }
        let Ok(meta) = fs::metadata(path) else {
            return;
        };
        if meta.len() > MAX_FILE_BYTES {
            return;
        }
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        if wants_rust {
            parse_rust_cases(rel, &text, &mut rust_cases);
        } else if wants_python {
            parse_python_cases(rel, &text, &mut python_cases);
        } else if wants_go {
            parse_go_cases(rel, &text, &mut go_cases);
        } else if wants_js {
            parse_js_cases(rel, &text, &mut js_cases);
        }
    });

    let mut cases: Vec<TestCaseDef> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut truncated = walk_truncated;
    let mut append = |runner: &TestRunner, raw: Vec<RawCase>, cases: &mut Vec<TestCaseDef>| {
        for raw_case in raw {
            if cases.len() >= max_cases {
                truncated = true;
                break;
            }
            let base = format!(
                "{}|{}|{}",
                runner.name, raw_case.suite, raw_case.name
            );
            let mut id = base.clone();
            let mut suffix = 1usize;
            while !seen.insert(id.clone()) {
                suffix += 1;
                id = format!("{base}#{suffix}");
            }
            cases.push(TestCaseDef {
                id,
                runner: runner.name.clone(),
                framework: runner.framework(),
                suite: raw_case.suite,
                name: raw_case.name,
                filter: raw_case.filter,
                file: raw_case.file,
                line: raw_case.line,
            });
        }
    };
    if let Some(runner) = rust_runner {
        append(runner, rust_cases, &mut cases);
    }
    if let Some(runner) = python_runner {
        append(runner, python_cases, &mut cases);
    }
    if let Some(runner) = go_runner {
        append(runner, go_cases, &mut cases);
    }
    if let Some(runner) = js_runner {
        append(runner, js_cases, &mut cases);
    }
    cases.sort_by(|a, b| {
        a.runner
            .cmp(&b.runner)
            .then_with(|| a.suite.cmp(&b.suite))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.name.cmp(&b.name))
    });
    TestDiscovery {
        runners,
        cases,
        truncated,
    }
}

/// Depth-first bounded source walk. `visit` receives the workspace-relative
/// path with forward slashes plus the absolute path.
fn walk_sources(root: &Path, visit: &mut impl FnMut(&str, &Path)) -> bool {
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    let mut visited_files = 0usize;
    let mut truncated = false;
    while let Some((dir, rel_dir)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<_> = entries.flatten().collect();
        children.sort_by_key(|entry| entry.file_name());
        for entry in children {
            if visited_files >= MAX_FILES_WALKED {
                truncated = true;
                break;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let rel = if rel_dir.is_empty() {
                name.clone()
            } else {
                format!("{rel_dir}/{name}")
            };
            if file_type.is_dir() {
                if name.starts_with('.')
                    || IGNORED_DIRS
                        .iter()
                        .any(|ignored| ignored.eq_ignore_ascii_case(&name))
                {
                    continue;
                }
                stack.push((entry.path(), rel));
            } else if file_type.is_file() {
                visited_files += 1;
                visit(&rel, &entry.path());
            }
        }
        if truncated {
            break;
        }
    }
    truncated
}

fn push_raw(
    out: &mut Vec<RawCase>,
    suite: &str,
    name: String,
    filter: String,
    file: &str,
    line: usize,
) {
    if out.len() >= MAX_DISCOVERED_CASES {
        return;
    }
    out.push(RawCase {
        suite: suite.to_string(),
        name,
        filter,
        file: Some(file.to_string()),
        line: Some(line as u32),
    });
}

// ---- Rust -----------------------------------------------------------------

fn is_rust_test_attribute(line: &str) -> bool {
    const ATTRS: &[&str] = &[
        "#[test]",
        "#[test(",
        "#[tokio::test",
        "#[async_std::test",
        "#[actix_rt::test",
        "#[actix_web::test",
        "#[rstest]",
        "#[rstest(",
        "#[wasm_bindgen_test]",
        "#[wasm_bindgen_test(",
        "#[test_log::test",
        "#[tracing_test::traced_test]",
    ];
    ATTRS.iter().any(|attr| line.starts_with(attr))
}

fn rust_fn_name(line: &str) -> Option<String> {
    let mut tokens = line.split_whitespace();
    while let Some(token) = tokens.next() {
        if token == "fn" {
            let next = tokens.next()?;
            let name = next.split(['<', '(', ':', ';']).next().unwrap_or("").trim();
            if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                return Some(name.to_string());
            }
            return None;
        }
        if token.contains('{') || token.contains('}') || token.contains(';') {
            return None;
        }
    }
    None
}

fn parse_rust_cases(rel: &str, text: &str, out: &mut Vec<RawCase>) {
    let mut pending = false;
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with("#[") {
            if is_rust_test_attribute(trimmed) {
                pending = true;
            }
            if pending {
                if let Some(after) = trimmed.find(']').map(|pos| &trimmed[pos + 1..]) {
                    if let Some(name) = rust_fn_name(after) {
                        push_raw(out, rel, name.clone(), name, rel, idx + 1);
                        pending = false;
                        continue;
                    }
                }
            }
            continue;
        }
        if pending {
            if let Some(name) = rust_fn_name(trimmed) {
                push_raw(out, rel, name.clone(), name, rel, idx + 1);
            }
            pending = false;
        }
    }
}

// ---- Python ---------------------------------------------------------------

fn parse_python_cases(rel: &str, text: &str, out: &mut Vec<RawCase>) {
    let mut classes: Vec<(usize, String)> = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - trimmed.len();
        while classes
            .last()
            .is_some_and(|(class_indent, _)| *class_indent >= indent)
        {
            classes.pop();
        }
        if let Some(rest) = trimmed.strip_prefix("class ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                classes.push((indent, name));
            }
            continue;
        }
        let fn_part = trimmed
            .strip_prefix("async def ")
            .or_else(|| trimmed.strip_prefix("def "));
        if let Some(rest) = fn_part {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if name.starts_with("test") && name.len() > 4 {
                let qualified = match classes.last() {
                    Some((_, class)) => format!("{class}::{name}"),
                    None => name,
                };
                let filter = format!("{rel}::{qualified}");
                push_raw(out, rel, qualified, filter, rel, idx + 1);
            }
        }
    }
}

// ---- Go -------------------------------------------------------------------

fn parse_go_cases(rel: &str, text: &str, out: &mut Vec<RawCase>) {
    let suite = match rel.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => ".".to_string(),
    };
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("func ") else {
            continue;
        };
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !name.starts_with("Test") || name.len() <= 4 {
            continue;
        }
        if !rest.contains("*testing.T") && !rest.contains("*testing.B") {
            continue;
        }
        push_raw(out, &suite, name.clone(), name, rel, idx + 1);
    }
}

// ---- JavaScript / TypeScript ----------------------------------------------

fn is_js_test_path(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    file.contains(".test.") || file.contains(".spec.") || lower.contains("__tests__/")
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

fn js_test_calls(line: &str) -> Vec<String> {
    let bytes = line.as_bytes();
    let mut names = Vec::new();
    for needle in ["it(", "test("] {
        let mut offset = 0usize;
        while let Some(pos) = line[offset..].find(needle) {
            let start = offset + pos;
            let preceded_by_ident = start > 0 && is_ident_byte(bytes[start - 1]);
            if !preceded_by_ident {
                let after = start + needle.len();
                if let Some(name) = js_string_literal(&line[after..]) {
                    let name = name.trim().to_string();
                    if !name.is_empty() && name.chars().count() <= 200 {
                        names.push(name);
                    }
                }
            }
            offset = start + needle.len();
        }
    }
    names
}

/// Parse a leading quoted string literal (`'…'`, `"…"` or `` `…` ``).
fn js_string_literal(text: &str) -> Option<String> {
    let mut chars = text.trim_start().chars().peekable();
    let quote = chars.next()?;
    if !matches!(quote, '\'' | '"' | '`') {
        return None;
    }
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                out.push(escaped);
                continue;
            }
        }
        if ch == quote {
            return Some(out);
        }
        if ch == '\n' {
            return None;
        }
        out.push(ch);
    }
    None
}

fn parse_js_cases(rel: &str, text: &str, out: &mut Vec<RawCase>) {
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || trimmed.starts_with('*')
            || trimmed.starts_with("/*")
        {
            continue;
        }
        for name in js_test_calls(line) {
            let filter = name.clone();
            push_raw(out, rel, name, filter, rel, idx + 1);
        }
    }
}

// ---------------------------------------------------------------------------
// Runner tuning
// ---------------------------------------------------------------------------

/// Clone a runner with flags that make per-test output machine-parseable
/// (verbose pytest, verbose go test, verbose jest/vitest).
pub fn explorer_runner(runner: &TestRunner) -> TestRunner {
    let mut tuned = runner.clone();
    match runner.framework() {
        TestFramework::Pytest => {
            tuned.args.retain(|arg| arg != "-q" && arg != "--quiet");
            if !tuned.args.iter().any(|arg| arg == "-v") {
                tuned.args.push("-v".to_string());
            }
        }
        TestFramework::GoTest => {
            if !tuned.args.iter().any(|arg| arg == "-v") {
                let insert_at = tuned
                    .args
                    .iter()
                    .position(|arg| arg == "test")
                    .map(|idx| idx + 1)
                    .unwrap_or(0);
                tuned.args.insert(insert_at, "-v".to_string());
            }
        }
        TestFramework::JestVitest => {
            let command = runner.command_line().to_ascii_lowercase();
            if command.contains("jest") {
                if !tuned.args.iter().any(|arg| arg == "--verbose") {
                    tuned.args.push("--verbose".to_string());
                }
            } else if command.contains("vitest") {
                if !tuned
                    .args
                    .iter()
                    .any(|arg| arg == "--reporter=verbose")
                {
                    tuned.args.push("--reporter=verbose".to_string());
                }
            }
        }
        _ => {}
    }
    tuned
}

/// Clone a runner tuned to execute only the given discovered case.
pub fn runner_for_case(runner: &TestRunner, case: &TestCaseDef) -> TestRunner {
    let mut tuned = explorer_runner(runner);
    match runner.framework() {
        TestFramework::Cargo => {
            tuned.args.push(case.filter.clone());
        }
        TestFramework::Pytest => {
            tuned.args.push(case.filter.clone());
        }
        TestFramework::GoTest => {
            let insert_at = tuned
                .args
                .iter()
                .position(|arg| arg == "test")
                .map(|idx| idx + 1)
                .unwrap_or(0);
            tuned.args.insert(insert_at, "-run".to_string());
            tuned
                .args
                .insert(insert_at + 1, format!("^{}$", case.filter));
        }
        TestFramework::JestVitest => {
            let command = runner.command_line().to_ascii_lowercase();
            if command.contains("jest") || command.contains("vitest") {
                tuned.args.push("-t".to_string());
                tuned.args.push(case.filter.clone());
            } else if command.contains("npm ")
                || command.contains("yarn ")
                || command.contains("pnpm ")
                || command.contains("bun ")
            {
                tuned.args.push("--".to_string());
                tuned.args.push("-t".to_string());
                tuned.args.push(case.filter.clone());
            }
        }
        TestFramework::Generic => {}
    }
    tuned
}

// ---------------------------------------------------------------------------
// Result parsing
// ---------------------------------------------------------------------------

/// Extract per-test statuses from a runner's raw output.
pub fn parse_case_results(framework: TestFramework, output: &str) -> Vec<ParsedCase> {
    let cleaned = strip_ansi(output);
    match framework {
        TestFramework::Cargo => parse_cargo_case_results(&cleaned),
        TestFramework::Pytest => parse_pytest_case_results(&cleaned),
        TestFramework::GoTest => parse_go_case_results(&cleaned),
        TestFramework::JestVitest => parse_js_case_results(&cleaned),
        TestFramework::Generic => Vec::new(),
    }
}

fn parse_cargo_case_results(output: &str) -> Vec<ParsedCase> {
    let mut cases = Vec::new();
    let mut suite: Option<String> = None;
    for line in output.lines() {
        let raw = line.trim_start();
        if let Some(rest) = raw.strip_prefix("Running ") {
            let head = rest.split(" (").next().unwrap_or(rest).trim();
            let name = head.strip_prefix("unittests ").unwrap_or(head);
            suite = Some(name.replace('\\', "/"));
            continue;
        }
        if let Some(rest) = raw.strip_prefix("Doc-tests ") {
            suite = Some(format!("doc-tests {}", rest.trim()));
            continue;
        }
        let Some(rest) = raw.strip_prefix("test ") else {
            continue;
        };
        let Some((name_part, status_part)) = rest.split_once(" ... ") else {
            continue;
        };
        let name = name_part
            .trim()
            .trim_end_matches(" - should panic")
            .trim();
        if name.is_empty() || name.starts_with("result:") {
            continue;
        }
        let status = status_part.trim();
        let outcome = if status.starts_with("ok") {
            CaseOutcome::Passed
        } else if status.starts_with("FAILED") {
            CaseOutcome::Failed
        } else if status.starts_with("ignored") {
            CaseOutcome::Ignored
        } else {
            continue;
        };
        cases.push(ParsedCase {
            suite: suite.clone(),
            name: name.to_string(),
            outcome,
            duration_ms: None,
        });
    }
    cases
}

fn parse_pytest_case_results(output: &str) -> Vec<ParsedCase> {
    let mut cases = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(node) = parts.next() else {
            continue;
        };
        if !node.contains("::") {
            continue;
        }
        let Some(status) = parts.next() else {
            continue;
        };
        let outcome = match status {
            "PASSED" => CaseOutcome::Passed,
            "FAILED" | "ERROR" => CaseOutcome::Failed,
            "SKIPPED" | "XFAIL" => CaseOutcome::Ignored,
            "XPASS" => CaseOutcome::Passed,
            _ => continue,
        };
        let Some((file, rest)) = node.split_once("::") else {
            continue;
        };
        let suite = Some(file.replace('\\', "/"));
        cases.push(ParsedCase {
            suite,
            name: rest.to_string(),
            outcome,
            duration_ms: None,
        });
    }
    cases
}

fn parse_go_case_results(output: &str) -> Vec<ParsedCase> {
    let mut cases = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let (outcome, rest) = if let Some(rest) = trimmed.strip_prefix("--- PASS: ") {
            (CaseOutcome::Passed, rest)
        } else if let Some(rest) = trimmed.strip_prefix("--- FAIL: ") {
            (CaseOutcome::Failed, rest)
        } else if let Some(rest) = trimmed.strip_prefix("--- SKIP: ") {
            (CaseOutcome::Ignored, rest)
        } else {
            continue;
        };
        let name = rest.split_whitespace().next().unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        let duration_ms = rest
            .find('(')
            .and_then(|open| {
                rest[open + 1..]
                    .find("s)")
                    .map(|end| &rest[open + 1..open + 1 + end])
            })
            .and_then(|secs| secs.trim().parse::<f64>().ok())
            .map(|secs| (secs * 1000.0).round() as u64);
        cases.push(ParsedCase {
            suite: None,
            name: name.to_string(),
            outcome,
            duration_ms,
        });
    }
    cases
}

fn parse_js_duration_token(token: &str) -> Option<u64> {
    let token = token.trim();
    let (number, factor) = if let Some(ms) = token.strip_suffix("ms") {
        (ms, 1.0)
    } else if let Some(secs) = token.strip_suffix('s') {
        (secs, 1000.0)
    } else {
        return None;
    };
    let value = number.trim().parse::<f64>().ok()?;
    Some((value * factor).round() as u64)
}

fn strip_js_duration(text: &str) -> (String, Option<u64>) {
    let trimmed = text.trim();
    if trimmed.ends_with(')') {
        if let Some(open) = trimmed.rfind('(') {
            let inner = trimmed[open + 1..trimmed.len() - 1].trim();
            if let Some(ms) = parse_js_duration_token(inner) {
                return (trimmed[..open].trim().to_string(), Some(ms));
            }
        }
    }
    if let Some(split) = trimmed.rfind(char::is_whitespace) {
        let tail = trimmed[split..].trim();
        if let Some(ms) = parse_js_duration_token(tail) {
            return (trimmed[..split].trim().to_string(), Some(ms));
        }
    }
    (trimmed.to_string(), None)
}

fn parse_js_case_results(output: &str) -> Vec<ParsedCase> {
    let mut cases = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let first = trimmed.chars().next().unwrap_or(' ');
        let outcome_rest = match first {
            '✓' | '√' | '✔' => Some((CaseOutcome::Passed, &trimmed[first.len_utf8()..])),
            '✕' | '×' | '✗' => Some((CaseOutcome::Failed, &trimmed[first.len_utf8()..])),
            '↓' | '○' => Some((CaseOutcome::Ignored, &trimmed[first.len_utf8()..])),
            _ => None,
        };
        if let Some((outcome, rest)) = outcome_rest {
            let rest = rest.trim();
            if rest.is_empty() {
                continue;
            }
            // Vitest per-file summary lines: `✓ src/a.test.ts (3 tests) 12ms`.
            if rest.contains(" tests)") || rest.contains(" test)") {
                continue;
            }
            let (name, duration_ms) = strip_js_duration(rest);
            if name.is_empty() {
                continue;
            }
            cases.push(ParsedCase {
                suite: None,
                name,
                outcome,
                duration_ms,
            });
            continue;
        }
        // Vitest/Jest failure summary: `FAIL  file > suite > test name`.
        if let Some(rest) = trimmed.strip_prefix("FAIL ") {
            let rest = rest.trim();
            if let Some((file, name)) = rest.split_once(" > ") {
                let (name, duration_ms) = strip_js_duration(name);
                let name = name.replace(" > ", ">");
                if !name.is_empty() {
                    cases.push(ParsedCase {
                        suite: Some(file.trim().replace('\\', "/")),
                        name,
                        outcome: CaseOutcome::Failed,
                        duration_ms,
                    });
                }
            }
        }
    }
    cases
}

// ---------------------------------------------------------------------------
// Matching parsed results back to discovered cases
// ---------------------------------------------------------------------------

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

fn match_score(framework: TestFramework, case: &TestCaseDef, result: &ParsedCase) -> Option<u8> {
    let result_name = result.name.trim();
    let result_leaf = result_name.rsplit('>').next().unwrap_or(result_name).trim();
    let name_match = match framework {
        TestFramework::Cargo | TestFramework::Pytest => {
            result_name == case.name
                || result_name.ends_with(&format!("::{}", case.name))
        }
        TestFramework::GoTest => result_name == case.name,
        TestFramework::JestVitest => result_name == case.name || result_leaf == case.name,
        TestFramework::Generic => false,
    };
    if !name_match {
        return None;
    }
    let suite_match = result
        .suite
        .as_deref()
        .is_some_and(|suite| normalize_path(suite) == normalize_path(&case.suite));
    Some(if suite_match { 2 } else { 1 })
}

/// Map parsed per-test results onto the discovered cases of `runner`.
///
/// When the runner produced no per-test output at all, every case inherits the
/// runner's overall pass/fail status. Cases that were not reported while other
/// cases were are marked failed only when the runner itself failed (for
/// example a compile error); otherwise they keep their previous status.
pub fn apply_results(
    runner: &TestRunner,
    cases: &[TestCaseDef],
    results: &[ParsedCase],
    runner_success: bool,
) -> Vec<CaseUpdate> {
    let framework = runner.framework();
    let mut used = vec![false; results.len()];
    let mut updates = Vec::new();
    for case in cases.iter().filter(|case| case.runner == runner.name) {
        let mut best: Option<(usize, u8)> = None;
        for (idx, result) in results.iter().enumerate() {
            if used[idx] {
                continue;
            }
            if let Some(score) = match_score(framework, case, result) {
                if best.is_none_or(|(_, best_score)| score > best_score) {
                    best = Some((idx, score));
                }
            }
        }
        if let Some((idx, _)) = best {
            used[idx] = true;
            let result = &results[idx];
            updates.push(CaseUpdate {
                id: case.id.clone(),
                outcome: result.outcome.as_str().to_string(),
                duration_ms: result.duration_ms,
                message: (result.outcome == CaseOutcome::Failed)
                    .then(|| format!("Test '{}' failed.", result.name)),
            });
        } else if results.is_empty() {
            let outcome = if runner_success { "passed" } else { "failed" };
            updates.push(CaseUpdate {
                id: case.id.clone(),
                outcome: outcome.to_string(),
                duration_ms: None,
                message: (!runner_success).then(|| {
                    "No per-test output was parsed; see the runner output.".to_string()
                }),
            });
        } else if !runner_success {
            updates.push(CaseUpdate {
                id: case.id.clone(),
                outcome: "failed".to_string(),
                duration_ms: None,
                message: Some("The runner exited without reporting this test.".to_string()),
            });
        }
    }
    updates
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("anuket-tests-{tag}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    fn seed_project(root: &Path) {
        write(root, "Cargo.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n");
        write(
            root,
            "src/lib.rs",
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\n\n\
             #[cfg(test)]\nmod tests {\n    #[test]\n    fn adds_numbers() {\n        assert_eq!(2 + 2, 4);\n    }\n\n    #[tokio::test]\n    async fn async_case() {}\n}\n",
        );
        write(
            root,
            "tests/test_math.py",
            "def helper():\n    pass\n\ndef test_add():\n    assert True\n\nclass TestThing:\n    def test_method(self):\n        pass\n",
        );
        write(root, "go.mod", "module demo\n\ngo 1.22\n");
        write(
            root,
            "pkg/ready_test.go",
            "package pkg\n\nimport \"testing\"\n\nfunc TestReady(t *testing.T) {}\n",
        );
        write(
            root,
            "package.json",
            "{\"name\":\"demo\",\"scripts\":{\"test\":\"node run.js\"}}\n",
        );
        write(
            root,
            "src/app.test.js",
            "describe('app', () => {\n  test('renders header', () => {});\n  it(\"handles click\", () => {});\n});\n",
        );
    }

    #[test]
    fn discovers_cases_for_supported_ecosystems() {
        let root = temp_dir("discover");
        seed_project(&root);
        let discovery = discover_tests_limited(&root, 100);
        let runner_names: Vec<&str> = discovery.runners.iter().map(|r| r.name.as_str()).collect();
        assert!(runner_names.contains(&"cargo test"), "{runner_names:?}");
        assert!(runner_names.contains(&"pytest"), "{runner_names:?}");
        assert!(runner_names.contains(&"go test"), "{runner_names:?}");
        assert!(runner_names.contains(&"npm test"), "{runner_names:?}");

        let find = |runner: &str, name: &str| {
            discovery
                .cases
                .iter()
                .find(|case| case.runner == runner && case.name == name)
                .unwrap_or_else(|| panic!("missing case {runner}/{name}: {:?}", discovery.cases))
        };
        let rust_case = find("cargo test", "adds_numbers");
        assert_eq!(rust_case.suite, "src/lib.rs");
        assert_eq!(rust_case.file.as_deref(), Some("src/lib.rs"));
        assert!(rust_case.line.is_some());
        assert_eq!(rust_case.filter, "adds_numbers");
        find("cargo test", "async_case");

        let py_case = find("pytest", "test_add");
        assert_eq!(py_case.filter, "tests/test_math.py::test_add");
        let py_method = find("pytest", "TestThing::test_method");
        assert_eq!(py_method.filter, "tests/test_math.py::TestThing::test_method");

        let go_case = find("go test", "TestReady");
        assert_eq!(go_case.suite, "pkg");

        let js_case = find("npm test", "renders header");
        find("npm test", "handles click");
        assert_eq!(js_case.suite, "src/app.test.js");
        assert!(!discovery.truncated);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discovery_respects_case_budget() {
        let root = temp_dir("budget");
        seed_project(&root);
        let discovery = discover_tests_limited(&root, 2);
        assert_eq!(discovery.cases.len(), 2);
        assert!(discovery.truncated);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_case_results_for_each_framework() {
        let cargo = "     Running unittests src/lib.rs (target/debug/deps/demo-1)\n\
                     running 2 tests\n\
                     test adds_numbers ... ok\n\
                     test fails_badly ... FAILED\n\
                     test skipped_one ... ignored\n";
        let results = parse_case_results(TestFramework::Cargo, cargo);
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].name, "adds_numbers");
        assert_eq!(results[0].suite.as_deref(), Some("src/lib.rs"));
        assert_eq!(results[0].outcome, CaseOutcome::Passed);
        assert_eq!(results[1].outcome, CaseOutcome::Failed);
        assert_eq!(results[2].outcome, CaseOutcome::Ignored);

        let pytest = "tests/test_math.py::test_add PASSED [ 50%]\n\
                      tests/test_math.py::TestThing::test_method FAILED [100%]\n";
        let results = parse_case_results(TestFramework::Pytest, pytest);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].suite.as_deref(), Some("tests/test_math.py"));
        assert_eq!(results[0].outcome, CaseOutcome::Passed);
        assert_eq!(results[1].name, "TestThing::test_method");
        assert_eq!(results[1].outcome, CaseOutcome::Failed);

        let go = "=== RUN   TestReady\n--- PASS: TestReady (0.01s)\n--- FAIL: TestBroken (0.02s)\n";
        let results = parse_case_results(TestFramework::GoTest, go);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].outcome, CaseOutcome::Passed);
        assert_eq!(results[0].duration_ms, Some(10));
        assert_eq!(results[1].outcome, CaseOutcome::Failed);
        assert_eq!(results[1].duration_ms, Some(20));

        let js = "  ✓ renders header (4 ms)\n  × handles click 2ms\nFAIL  src/app.test.js > suite > handles click\n";
        let results = parse_case_results(TestFramework::JestVitest, js);
        assert!(results.iter().any(|r| r.name == "renders header"
            && r.outcome == CaseOutcome::Passed
            && r.duration_ms == Some(4)));
        assert!(results.iter().any(|r| r.name == "handles click"
            && r.outcome == CaseOutcome::Failed));
    }

    #[test]
    fn apply_results_matches_cases_and_falls_back() {
        let runner = TestRunner::new("cargo test", "rust", "Cargo.toml", "cargo", ["test"]);
        let case = |id: &str, name: &str| TestCaseDef {
            id: id.to_string(),
            runner: "cargo test".to_string(),
            framework: TestFramework::Cargo,
            suite: "src/lib.rs".to_string(),
            name: name.to_string(),
            filter: name.to_string(),
            file: Some("src/lib.rs".to_string()),
            line: Some(1),
        };
        let cases = vec![case("a", "alpha"), case("b", "beta")];
        let results = vec![
            ParsedCase {
                suite: Some("src/lib.rs".to_string()),
                name: "tests::alpha".to_string(),
                outcome: CaseOutcome::Passed,
                duration_ms: None,
            },
            ParsedCase {
                suite: Some("src/lib.rs".to_string()),
                name: "tests::beta".to_string(),
                outcome: CaseOutcome::Failed,
                duration_ms: None,
            },
        ];
        let updates = apply_results(&runner, &cases, &results, false);
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].outcome, "passed");
        assert_eq!(updates[1].outcome, "failed");
        assert!(updates[1].message.is_some());

        // No parsed per-test output: inherit the runner result.
        let updates = apply_results(&runner, &cases, &[], true);
        assert_eq!(updates.len(), 2);
        assert!(updates.iter().all(|update| update.outcome == "passed"));
        let updates = apply_results(&runner, &cases, &[], false);
        assert!(updates.iter().all(|update| update.outcome == "failed"));
    }

    #[test]
    fn runner_tuning_adds_verbose_flags_and_filters() {
        let pytest = TestRunner::new("pytest", "python", "pytest config", "python", ["-m", "pytest", "-q"]);
        let tuned = explorer_runner(&pytest);
        assert!(!tuned.args.iter().any(|arg| arg == "-q"));
        assert!(tuned.args.iter().any(|arg| arg == "-v"));

        let go = TestRunner::new("go test", "go", "go.mod", "go", ["test", "./..."]);
        let tuned = explorer_runner(&go);
        assert_eq!(tuned.args, vec!["test", "-v", "./..."]);
        let case = TestCaseDef {
            id: "go|pkg|TestReady".to_string(),
            runner: "go test".to_string(),
            framework: TestFramework::GoTest,
            suite: "pkg".to_string(),
            name: "TestReady".to_string(),
            filter: "TestReady".to_string(),
            file: None,
            line: None,
        };
        let filtered = runner_for_case(&go, &case);
        assert!(filtered.args.windows(2).any(|pair| pair == ["-run", "^TestReady$"]));
        assert!(filtered.args.contains(&"-v".to_string()));

        let cargo = TestRunner::new("cargo test", "rust", "Cargo.toml", "cargo", ["test"]);
        let case = TestCaseDef {
            id: "cargo|src/lib.rs|alpha".to_string(),
            runner: "cargo test".to_string(),
            framework: TestFramework::Cargo,
            suite: "src/lib.rs".to_string(),
            name: "alpha".to_string(),
            filter: "alpha".to_string(),
            file: None,
            line: None,
        };
        let filtered = runner_for_case(&cargo, &case);
        assert_eq!(filtered.args, vec!["test", "alpha"]);

        let jest = TestRunner::new("jest", "javascript", "jest config", "npx", ["jest"]);
        let js_case = TestCaseDef {
            id: "jest|a.test.js|renders header".to_string(),
            runner: "jest".to_string(),
            framework: TestFramework::JestVitest,
            suite: "a.test.js".to_string(),
            name: "renders header".to_string(),
            filter: "renders header".to_string(),
            file: None,
            line: None,
        };
        let filtered = runner_for_case(&jest, &js_case);
        assert!(filtered.args.contains(&"--verbose".to_string()));
        assert!(filtered.args.windows(2).any(|pair| pair == ["-t", "renders header"]));
    }
}

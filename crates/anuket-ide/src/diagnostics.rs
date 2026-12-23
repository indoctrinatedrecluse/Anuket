//! Diagnostics: built-in lexical/structural analysis plus external linters
//! and project checks (cargo check, go vet, ruff, shellcheck, eslint, tsc,
//! clang/gcc syntax check, python compile).
//!
//! Built-in diagnostics are fast and deterministic so the editor can run them
//! on every edit. External checks are opt-in through [`check_text`] and always
//! report real tool output; when a tool is missing nothing is fabricated.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::languages::{LanguageDef, LexerKind, detect_language, language_by_id};
use crate::sdk::{find_executable, run_capture};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DiagnosticSeverity {
    Hint,
    Info,
    Warning,
    Error,
}

impl DiagnosticSeverity {
    pub fn label(&self) -> &'static str {
        match self {
            DiagnosticSeverity::Error => "Error",
            DiagnosticSeverity::Warning => "Warning",
            DiagnosticSeverity::Info => "Info",
            DiagnosticSeverity::Hint => "Hint",
        }
    }

    pub fn glyph(&self) -> &'static str {
        match self {
            DiagnosticSeverity::Error => "E",
            DiagnosticSeverity::Warning => "W",
            DiagnosticSeverity::Info => "I",
            DiagnosticSeverity::Hint => "H",
        }
    }
}

/// A single text edit. `line` is 1-based, `col` and `delete_len` are counted in
/// Unicode scalar values (chars) within that line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEdit {
    pub line: usize,
    pub col: usize,
    pub delete_len: usize,
    pub insert: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticFix {
    pub title: String,
    pub description: String,
    pub edits: Vec<TextEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub path: String,
    /// 1-based line number.
    pub line: usize,
    /// 0-based character column.
    pub col: usize,
    pub end_col: usize,
    pub severity: DiagnosticSeverity,
    pub message: String,
    pub source: String,
    pub code: Option<String>,
    pub fix: Option<DiagnosticFix>,
}

impl Diagnostic {
    pub fn new(
        severity: DiagnosticSeverity,
        path: &str,
        line: usize,
        col: usize,
        end_col: usize,
        source: &str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            path: path.to_string(),
            line,
            col,
            end_col: end_col.max(col),
            severity,
            message: message.into(),
            source: source.to_string(),
            code: None,
            fix: None,
        }
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    pub fn with_fix(mut self, fix: DiagnosticFix) -> Self {
        self.fix = Some(fix);
        self
    }

    /// One-line label used in problems lists and hovers.
    pub fn label(&self) -> String {
        match &self.code {
            Some(code) => format!("{} [{}] {}", self.severity.label(), code, self.message),
            None => format!("{} {}", self.severity.label(), self.message),
        }
    }
}

/// Apply a fix's edits to `text`. Edits are applied bottom-up so positions
/// remain stable. Edits are line-local (columns measured in chars).
pub fn apply_fix(text: &str, fix: &DiagnosticFix) -> String {
    let mut lines: Vec<String> = text.split('\n').map(|s| s.to_string()).collect();
    let mut edits = fix.edits.clone();
    edits.sort_by(|a, b| b.line.cmp(&a.line).then_with(|| b.col.cmp(&a.col)));
    for edit in edits {
        if edit.line == 0 || edit.line > lines.len() {
            continue;
        }
        let index = edit.line - 1;
        let mut chars: Vec<char> = lines[index].chars().collect();
        let start = edit.col.min(chars.len());
        let end = (start + edit.delete_len).min(chars.len());
        let replacement: Vec<char> = edit.insert.chars().collect();
        chars.splice(start..end, replacement);
        lines[index] = chars.into_iter().collect();
    }
    lines.join("\n")
}

/// Run built-in diagnostics only (fast, safe to call on every keystroke).
pub fn analyze_document(path: &str, language: &LanguageDef, text: &str) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let lines: Vec<&str> = text.split('\n').collect();

    check_merge_markers(path, &lines, &mut diagnostics);
    check_trailing_whitespace(path, &lines, &mut diagnostics);
    if language.id == "python" || language.id == "yaml" {
        check_tabs(path, &lines, &mut diagnostics);
    }
    if language.id == "json" {
        check_json(path, text, &mut diagnostics);
    }
    if language.id == "toml" {
        check_toml(path, text, &mut diagnostics);
    }
    if language.lexer == LexerKind::Markdown {
        check_markdown(path, &lines, &mut diagnostics);
    }
    if language.lexer == LexerKind::Python {
        check_python_structure(path, &lines, &mut diagnostics);
    }
    if uses_code_lexing(language) {
        check_code_lexing(path, language, &lines, &mut diagnostics);
    }
    diagnostics.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.col.cmp(&b.col))
    });
    diagnostics
}

/// Structural syntax errors from the native tree-sitter grammar. Returns an
/// empty list for languages without a wired grammar.
pub fn tree_sitter_diagnostics(path: &str, language_id: &str, text: &str) -> Vec<Diagnostic> {
    let Some(snapshot) = anuket_editor::syntax::parse(language_id, text) else {
        return Vec::new();
    };
    snapshot
        .errors
        .into_iter()
        .map(|error| {
            let end_col = if error.end_line == error.line {
                error.end_col.max(error.col + 1)
            } else {
                error.col + 1
            };
            Diagnostic::new(
                DiagnosticSeverity::Error,
                path,
                error.line,
                error.col,
                end_col,
                "tree-sitter",
                error.message,
            )
            .with_code(if error.missing {
                "missing-token"
            } else {
                "syntax-error"
            })
        })
        .collect()
}

/// Built-in + optional external diagnostics for a file.
pub fn check_text(
    root: Option<&Path>,
    relative_path: &str,
    language_id: &str,
    text: &str,
    run_external: bool,
) -> Vec<Diagnostic> {
    let (mut diagnostics, external) =
        check_text_parts(root, relative_path, language_id, text, run_external);
    diagnostics.extend(external);
    dedupe_diagnostics(&mut diagnostics);
    diagnostics.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.col.cmp(&b.col))
            .then_with(|| a.message.cmp(&b.message))
    });
    diagnostics
}

/// Built-in diagnostics and external-checker diagnostics for a file, returned
/// separately and deduped within each source. External checkers are only
/// executed when `run_external` is true and a workspace `root` is provided.
pub fn check_text_parts(
    root: Option<&Path>,
    relative_path: &str,
    language_id: &str,
    text: &str,
    run_external: bool,
) -> (Vec<Diagnostic>, Vec<Diagnostic>) {
    let language = language_by_id(language_id)
        .or_else(|| Some(detect_language(relative_path, Some(text))))
        .unwrap_or(&crate::languages::LANGUAGES[0]);
    let mut builtin = analyze_document(relative_path, language, text);
    builtin.extend(tree_sitter_diagnostics(relative_path, language.id, text));
    dedupe_diagnostics(&mut builtin);
    let mut external = if run_external {
        root.map(|root| external_diagnostics(root, relative_path, language_id, text))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    dedupe_diagnostics(&mut external);
    (builtin, external)
}

/// Convenience: built-in diagnostics with automatic language detection.
pub fn check_document(path: &str, text: &str, run_external: bool) -> Vec<Diagnostic> {
    let language = detect_language(path, Some(text));
    check_text(None, path, language.id, text, run_external)
}

fn dedupe_diagnostics(diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.sort_by(|a, b| {
        a.line
            .cmp(&b.line)
            .then_with(|| a.col.cmp(&b.col))
            .then_with(|| a.message.cmp(&b.message))
            .then_with(|| a.source.cmp(&b.source))
    });
    diagnostics.dedup_by(|a, b| a.line == b.line && a.col == b.col && a.message == b.message);
}

fn uses_code_lexing(language: &LanguageDef) -> bool {
    matches!(
        language.lexer,
        LexerKind::CLike
            | LexerKind::Rust
            | LexerKind::Python
            | LexerKind::JsTs
            | LexerKind::Sql
            | LexerKind::Shell
            | LexerKind::PowerShell
            | LexerKind::Lua
            | LexerKind::Haskell
            | LexerKind::Matlab
    )
}

fn check_merge_markers(path: &str, lines: &[&str], out: &mut Vec<Diagnostic>) {
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let marker = if trimmed.starts_with("<<<<<<<") {
            Some("start")
        } else if trimmed.starts_with("=======") && line.trim() == "=======" {
            Some("separator")
        } else if trimmed.starts_with(">>>>>>>") {
            Some("end")
        } else if trimmed.starts_with("|||||||") {
            Some("base")
        } else {
            None
        };
        if let Some(kind) = marker {
            let col = line.chars().count() - trimmed.chars().count();
            out.push(
                Diagnostic::new(
                    DiagnosticSeverity::Error,
                    path,
                    idx + 1,
                    col,
                    line.chars().count(),
                    "merge",
                    format!("Unresolved merge conflict ({kind} marker)"),
                )
                .with_code("merge-conflict"),
            );
        }
    }
}

fn check_trailing_whitespace(path: &str, lines: &[&str], out: &mut Vec<Diagnostic>) {
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim_end_matches([' ', '\t']);
        if trimmed.len() != line.len() && !trimmed.is_empty() {
            let col = trimmed.chars().count();
            let len = line.chars().count() - col;
            out.push(
                Diagnostic::new(
                    DiagnosticSeverity::Hint,
                    path,
                    idx + 1,
                    col,
                    col + len,
                    "editor",
                    "Trailing whitespace",
                )
                .with_code("trailing-whitespace")
                .with_fix(DiagnosticFix {
                    title: "Remove trailing whitespace".to_string(),
                    description: "Delete whitespace at the end of the line.".to_string(),
                    edits: vec![TextEdit {
                        line: idx + 1,
                        col,
                        delete_len: len,
                        insert: String::new(),
                    }],
                }),
            );
        }
    }
}

fn check_tabs(path: &str, lines: &[&str], out: &mut Vec<Diagnostic>) {
    for (idx, line) in lines.iter().enumerate() {
        if let Some(col) = line.find('\t') {
            let char_col = line[..col].chars().count();
            out.push(
                Diagnostic::new(
                    DiagnosticSeverity::Warning,
                    path,
                    idx + 1,
                    char_col,
                    char_col + 1,
                    "editor",
                    "Tab character used for indentation; use spaces instead",
                )
                .with_code("tab-indentation")
                .with_fix(DiagnosticFix {
                    title: "Replace tab with spaces".to_string(),
                    description: "Expand the tab to four spaces for consistent indentation."
                        .to_string(),
                    edits: vec![TextEdit {
                        line: idx + 1,
                        col: char_col,
                        delete_len: 1,
                        insert: "    ".to_string(),
                    }],
                }),
            );
            break;
        }
    }
}

fn check_json(path: &str, text: &str, out: &mut Vec<Diagnostic>) {
    if let Err(err) = serde_json::from_str::<serde_json::Value>(text) {
        let line = err.line().max(1);
        let col = err.column().saturating_sub(1);
        out.push(
            Diagnostic::new(
                DiagnosticSeverity::Error,
                path,
                line,
                col,
                col + 1,
                "json",
                format!("Invalid JSON: {err}"),
            )
            .with_code("json-syntax"),
        );
    }
}

fn check_toml(path: &str, text: &str, out: &mut Vec<Diagnostic>) {
    if let Err(err) = toml::from_str::<toml::Value>(text) {
        let (line, col) = err
            .span()
            .map(|span| line_col_at_byte(text, span.start))
            .unwrap_or((1, 0));
        let message = err.to_string();
        out.push(
            Diagnostic::new(
                DiagnosticSeverity::Error,
                path,
                line,
                col,
                col + 1,
                "toml",
                format!("Invalid TOML: {}", message.lines().next().unwrap_or("parse error")),
            )
            .with_code("toml-syntax"),
        );
    }
}

fn check_markdown(path: &str, lines: &[&str], out: &mut Vec<Diagnostic>) {
    let mut fence_start: Option<usize> = None;
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            if fence_start.is_some() {
                fence_start = None;
            } else {
                fence_start = Some(idx + 1);
            }
        }
    }
    if let Some(line) = fence_start {
        out.push(
            Diagnostic::new(
                DiagnosticSeverity::Warning,
                path,
                line,
                0,
                3,
                "markdown",
                "Unclosed code fence",
            )
            .with_code("unclosed-fence"),
        );
    }
}

fn check_python_structure(path: &str, lines: &[&str], out: &mut Vec<Diagnostic>) {
    const BLOCK_HEADS: &[&str] = &["def ", "class ", "if ", "elif ", "else", "for ", "while ", "try", "except", "finally", "with ", "async def "];
    for (idx, line) in lines.iter().enumerate() {
        let code = strip_line_comment(line, '#');
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_head = BLOCK_HEADS.iter().any(|head| trimmed.starts_with(head));
        if is_head && !trimmed.ends_with(':') {
            // Exclude one-line constructs with inline colon+body.
            let has_inline_colon = trimmed.contains(':') && !trimmed.starts_with("def ") && !trimmed.starts_with("class ");
            if !has_inline_colon {
                let col = code.trim_end().chars().count();
                out.push(
                    Diagnostic::new(
                        DiagnosticSeverity::Warning,
                        path,
                        idx + 1,
                        col,
                        col,
                        "python",
                        "Missing ':' at the end of a block statement",
                    )
                    .with_code("python-colon")
                    .with_fix(DiagnosticFix {
                        title: "Add ':'".to_string(),
                        description: "Terminate the block statement header with a colon.".to_string(),
                        edits: vec![TextEdit {
                            line: idx + 1,
                            col,
                            delete_len: 0,
                            insert: ":".to_string(),
                        }],
                    }),
                );
            }
        }
        if trimmed.ends_with(':') && !trimmed.ends_with("::") {
            // Must be followed by an indented non-empty line.
            let indent = line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
            let mut next_is_indented = true;
            for next in &lines[idx + 1..] {
                let next_code = strip_line_comment(next, '#');
                let next_trimmed = next_code.trim();
                if next_trimmed.is_empty() {
                    continue;
                }
                let next_indent = next.chars().take_while(|c| *c == ' ' || *c == '\t').count();
                next_is_indented = next_indent > indent;
                break;
            }
            if !next_is_indented {
                out.push(
                    Diagnostic::new(
                        DiagnosticSeverity::Warning,
                        path,
                        idx + 1,
                        line.trim_end().chars().count(),
                        line.chars().count(),
                        "python",
                        "Expected an indented block after ':'",
                    )
                    .with_code("python-indent"),
                );
            }
        }
    }
}

fn strip_line_comment(line: &str, marker: char) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == marker {
            return &line[..idx];
        }
    }
    line
}

struct LexCheckState {
    block_comment: bool,
    block_comment_start: (usize, usize),
    triple: Option<char>,
    triple_start: (usize, usize),
    template: bool,
    template_start: (usize, usize),
    brackets: Vec<(char, usize, usize)>,
}

fn check_code_lexing(path: &str, language: &LanguageDef, lines: &[&str], out: &mut Vec<Diagnostic>) {
    let mut state = LexCheckState {
        block_comment: false,
        block_comment_start: (0, 0),
        triple: None,
        triple_start: (0, 0),
        template: false,
        template_start: (0, 0),
        brackets: Vec::new(),
    };
    let block = language.block_comment;
    let line_comment = language.line_comment;
    let is_rust = language.lexer == LexerKind::Rust;
    let is_python = language.lexer == LexerKind::Python;
    let is_js = language.lexer == LexerKind::JsTs;

    for (line_idx, line) in lines.iter().enumerate() {
        let line_no = line_idx + 1;
        let chars: Vec<char> = line.chars().collect();
        let len = chars.len();
        let mut i = 0usize;
        while i < len {
            if state.block_comment {
                let end = block.map(|(_, end)| end).unwrap_or("*/");
                if let Some(found) = find_str(&chars, i, end) {
                    i = found + end.chars().count();
                    state.block_comment = false;
                } else {
                    break;
                }
                continue;
            }
            if let Some(quote) = state.triple {
                let delim = if quote == '"' { "\"\"\"" } else { "'''" };
                if let Some(found) = find_str(&chars, i, delim) {
                    i = found + 3;
                    state.triple = None;
                } else {
                    break;
                }
                continue;
            }
            if state.template {
                if let Some(found) = find_char(&chars, i, '`') {
                    i = found + 1;
                    state.template = false;
                } else {
                    break;
                }
                continue;
            }
            let ch = chars[i];
            if ch.is_whitespace() {
                i += 1;
                continue;
            }
            if !line_comment.is_empty() && starts_with(&chars, i, line_comment) {
                // Disallow `#` comments mid-token for shell (e.g. `$#`).
                if line_comment != "#" || i == 0 || chars[i - 1].is_whitespace() || chars[i - 1] == ';' {
                    break;
                }
            }
            if let Some((start, end)) = block {
                if starts_with(&chars, i, start) {
                    if let Some(found) = find_str(&chars, i + start.chars().count(), end) {
                        i = found + end.chars().count();
                    } else {
                        state.block_comment = true;
                        state.block_comment_start = (line_no, i);
                        break;
                    }
                    continue;
                }
            }
            if is_python && (starts_with(&chars, i, "\"\"\"") || starts_with(&chars, i, "'''")) {
                let delim = if starts_with(&chars, i, "\"\"\"") { "\"\"\"" } else { "'''" };
                if let Some(found) = find_str(&chars, i + 3, delim) {
                    i = found + 3;
                } else {
                    state.triple = Some(delim.chars().next().unwrap_or('"'));
                    state.triple_start = (line_no, i);
                    break;
                }
                continue;
            }
            if (ch == '"' || ch == '\'' || (is_js && ch == '`')) && !(is_rust && ch == '\'') {
                let quote = ch;
                let mut j = i + 1;
                let mut closed = false;
                while j < len {
                    if chars[j] == '\\' {
                        j += 2;
                        continue;
                    }
                    if chars[j] == quote {
                        j += 1;
                        closed = true;
                        break;
                    }
                    j += 1;
                }
                if !closed {
                    if quote == '`' && is_js {
                        state.template = true;
                        state.template_start = (line_no, i);
                    } else {
                        out.push(
                            Diagnostic::new(
                                DiagnosticSeverity::Warning,
                                path,
                                line_no,
                                i,
                                len,
                                "lexer",
                                "Unterminated string literal",
                            )
                            .with_code("unterminated-string"),
                        );
                    }
                    break;
                }
                i = j;
                continue;
            }
            if is_rust && ch == '\'' {
                // Char literal vs lifetime vs C++-style digit separator.
                let prev_is_digit = i > 0 && chars[i - 1].is_ascii_digit();
                let char_literal = i + 2 < len
                    && (chars[i + 2] == '\'' || (chars[i + 1] == '\\' && find_char(&chars, i + 1, '\'').is_some()));
                if char_literal && !prev_is_digit {
                    if let Some(rel) = find_char(&chars, i + 1, '\'') {
                        i = rel + 1;
                        continue;
                    }
                }
                i += 1;
                continue;
            }
            if ch == '1' {
                // C++14 digit separators like 1'000'000.
                let mut j = i + 1;
                while j < len && (chars[j].is_ascii_digit() || chars[j] == '\'') {
                    j += 1;
                }
                i = j;
                continue;
            }
            if matches!(ch, '(' | '[' | '{') {
                state.brackets.push((ch, line_no, i));
            } else if matches!(ch, ')' | ']' | '}') {
                let expected_open = match ch {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                match state.brackets.last() {
                    Some(&(open, _, _)) if open == expected_open => {
                        state.brackets.pop();
                    }
                    Some(&(open, open_line, _)) => {
                        let expected_close = match open {
                            '(' => ')',
                            '[' => ']',
                            _ => '}',
                        };
                        out.push(
                            Diagnostic::new(
                                DiagnosticSeverity::Error,
                                path,
                                line_no,
                                i,
                                i + 1,
                                "lexer",
                                format!(
                                    "Mismatched bracket: found '{}' but '{}' opened on line {} is still open (expected '{}')",
                                    ch, open, open_line, expected_close
                                ),
                            )
                            .with_code("mismatched-bracket"),
                        );
                    }
                    None => {
                        out.push(
                            Diagnostic::new(
                                DiagnosticSeverity::Error,
                                path,
                                line_no,
                                i,
                                i + 1,
                                "lexer",
                                format!("Unexpected closing bracket '{}'", ch),
                            )
                            .with_code("unexpected-bracket"),
                        );
                    }
                }
            }
            i += 1;
        }
    }

    if state.block_comment {
        out.push(
            Diagnostic::new(
                DiagnosticSeverity::Warning,
                path,
                state.block_comment_start.0,
                state.block_comment_start.1,
                state.block_comment_start.1 + 2,
                "lexer",
                "Unclosed block comment",
            )
            .with_code("unclosed-comment"),
        );
    }
    if let Some(quote) = state.triple {
        out.push(
            Diagnostic::new(
                DiagnosticSeverity::Warning,
                path,
                state.triple_start.0,
                state.triple_start.1,
                state.triple_start.1 + 3,
                "lexer",
                format!("Unclosed triple-quoted string ({quote})"),
            )
            .with_code("unclosed-string"),
        );
    }
    if state.template {
        out.push(
            Diagnostic::new(
                DiagnosticSeverity::Warning,
                path,
                state.template_start.0,
                state.template_start.1,
                state.template_start.1 + 1,
                "lexer",
                "Unclosed template literal",
            )
            .with_code("unclosed-template"),
        );
    }
    for (open, line_no, col) in state.brackets {
        let closing = match open {
            '(' => ')',
            '[' => ']',
            _ => '}',
        };
        out.push(
            Diagnostic::new(
                DiagnosticSeverity::Error,
                path,
                line_no,
                col,
                col + 1,
                "lexer",
                format!("Unclosed '{}' (expected '{}')", open, closing),
            )
            .with_code("unclosed-bracket"),
        );
    }
}

fn starts_with(chars: &[char], at: usize, needle: &str) -> bool {
    let mut idx = at;
    for ch in needle.chars() {
        if idx >= chars.len() || chars[idx] != ch {
            return false;
        }
        idx += 1;
    }
    true
}

fn find_str(chars: &[char], from: usize, needle: &str) -> Option<usize> {
    let needle_chars: Vec<char> = needle.chars().collect();
    if needle_chars.is_empty() || from >= chars.len() {
        return None;
    }
    let mut i = from;
    while i + needle_chars.len() <= chars.len() {
        if chars[i..i + needle_chars.len()] == needle_chars[..] {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_char(chars: &[char], from: usize, needle: char) -> Option<usize> {
    (from..chars.len()).find(|&idx| chars[idx] == needle)
}

/// Convert a byte offset into (1-based line, 0-based char column).
fn line_col_at_byte(text: &str, byte_offset: usize) -> (usize, usize) {
    let clamped = byte_offset.min(text.len());
    let before = &text[..clamped];
    let line = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map(|idx| idx + 1).unwrap_or(0);
    let col = before[line_start..].chars().count();
    (line, col)
}

// ---------------------------------------------------------------------------
// External diagnostics
// ---------------------------------------------------------------------------

/// Run the appropriate external checker(s) for a language when the required
/// real tool is present. Returns an empty vector when nothing is available.
pub fn external_diagnostics(
    root: &Path,
    relative_path: &str,
    language_id: &str,
    text: &str,
) -> Vec<Diagnostic> {
    if relative_path.trim().is_empty() || !root.exists() {
        return Vec::new();
    }
    match language_id {
        "rust" => cargo_check(root, relative_path),
        "go" => go_vet(root, relative_path),
        "python" => {
            let mut out = ruff_check(root, relative_path, text);
            if out.is_empty() {
                out = python_compile(root, relative_path, text);
            }
            out
        }
        "shell" => shellcheck(root, relative_path, text),
        "javascript" | "typescript" => {
            let mut out = eslint(root, relative_path, text);
            if language_id == "typescript" {
                out.extend(tsc_check(root, relative_path));
            }
            out
        }
        "c" | "cpp" => {
            let mut out = clang_check(root, relative_path, language_id, text);
            out.extend(clang_tidy_check(root, relative_path));
            out
        }
        "pascal" => fpc_check(root, relative_path),
        "fortran" => gfortran_check(root, relative_path),
        "gleam" => gleam_check(root, relative_path),
        _ => Vec::new(),
    }
}

/// Parse `cargo check --message-format=json` output lines.
pub fn parse_cargo_json(output: &str, filter_path: Option<&str>) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if value.get("reason").and_then(|r| r.as_str()) != Some("compiler-message") {
            continue;
        }
        let Some(message) = value.get("message") else {
            continue;
        };
        let level = message.get("level").and_then(|l| l.as_str()).unwrap_or("error");
        let severity = match level {
            "error" | "error: internal compiler error" => DiagnosticSeverity::Error,
            "warning" => DiagnosticSeverity::Warning,
            "note" => DiagnosticSeverity::Info,
            "help" => DiagnosticSeverity::Hint,
            _ => DiagnosticSeverity::Info,
        };
        let text = message
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("compiler diagnostic");
        let code = message
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(|c| c.as_str())
            .map(|s| s.to_string());
        let spans = message.get("spans").and_then(|s| s.as_array()).cloned().unwrap_or_default();
        let primary = spans
            .iter()
            .find(|span| span.get("is_primary").and_then(|p| p.as_bool()).unwrap_or(false))
            .or_else(|| spans.first());
        let Some(span) = primary else {
            continue;
        };
        let file_name = span.get("file_name").and_then(|f| f.as_str()).unwrap_or("");
        if let Some(filter) = filter_path {
            let normalized = file_name.replace('\\', "/");
            let filter = filter.replace('\\', "/");
            if !(normalized == filter || normalized.ends_with(&format!("/{filter}")) || filter.ends_with(&format!("/{normalized}"))) {
                continue;
            }
        }
        let line = span.get("line_start").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
        let col = span
            .get("column_start")
            .and_then(|v| v.as_u64())
            .unwrap_or(1)
            .saturating_sub(1) as usize;
        let end_col = span
            .get("column_end")
            .and_then(|v| v.as_u64())
            .map(|v| v.saturating_sub(1) as usize)
            .unwrap_or(col + 1)
            .max(col + 1);
        let mut diagnostic = Diagnostic::new(
            severity,
            &file_name.replace('\\', "/"),
            line,
            col,
            end_col,
            "cargo",
            text,
        );
        if let Some(code) = code {
            diagnostic = diagnostic.with_code(code);
        }
        out.push(diagnostic);
    }
    out
}

fn cargo_check(root: &Path, relative_path: &str) -> Vec<Diagnostic> {
    if !root.join("Cargo.toml").is_file() || find_executable("cargo").is_none() {
        return Vec::new();
    }
    let Some(capture) = run_capture(
        Some(root),
        "cargo",
        &["check", "--message-format=json", "--quiet"],
        None,
        Duration::from_secs(30),
    ) else {
        return Vec::new();
    };
    let mut out = parse_cargo_json(&capture.stdout, Some(relative_path));
    if out.is_empty() {
        out = parse_cargo_json(&capture.stderr, Some(relative_path));
    }
    out
}

/// Parse `go vet` output lines like `./main.go:10:5: message`.
pub fn parse_go_vet(output: &str, filter_path: Option<&str>) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let Some(first_colon) = trimmed.find(':') else {
            continue;
        };
        let file = &trimmed[..first_colon];
        let rest = &trimmed[first_colon + 1..];
        let mut parts = rest.splitn(3, ':');
        let (Some(line_str), Some(col_str), Some(message)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let Ok(line_no) = line_str.trim().parse::<usize>() else {
            continue;
        };
        let Ok(col_no) = col_str.trim().parse::<usize>() else {
            continue;
        };
        let normalized_file = file.trim_start_matches("./").replace('\\', "/");
        if let Some(filter) = filter_path {
            let filter = filter.replace('\\', "/");
            if !(normalized_file == filter || normalized_file.ends_with(&format!("/{filter}")) || filter.ends_with(&format!("/{normalized_file}"))) {
                continue;
            }
        }
        out.push(Diagnostic::new(
            DiagnosticSeverity::Warning,
            &normalized_file,
            line_no,
            col_no.saturating_sub(1),
            col_no,
            "go vet",
            message.trim(),
        ));
    }
    out
}

fn go_vet(root: &Path, relative_path: &str) -> Vec<Diagnostic> {
    if find_executable("go").is_none() || !root.join("go.mod").is_file() {
        return Vec::new();
    }
    let Some(capture) = run_capture(Some(root), "go", &["vet", "./..."], None, Duration::from_secs(25)) else {
        return Vec::new();
    };
    let mut out = parse_go_vet(&capture.stderr, Some(relative_path));
    if out.is_empty() {
        out = parse_go_vet(&capture.stdout, Some(relative_path));
    }
    out
}

/// Parse Ruff JSON output (`ruff check --output-format json`).
pub fn parse_ruff_json(output: &str, relative_path: &str) -> Vec<Diagnostic> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(output.trim()) else {
        return Vec::new();
    };
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let code = item.get("code").and_then(|c| c.as_str()).unwrap_or("");
        let message = item.get("message").and_then(|m| m.as_str()).unwrap_or("ruff diagnostic");
        let location = item.get("location");
        let end_location = item.get("end_location");
        let line = location
            .and_then(|l| l.get("row"))
            .and_then(|r| r.as_u64())
            .unwrap_or(1) as usize;
        let col = location
            .and_then(|l| l.get("column"))
            .and_then(|r| r.as_u64())
            .unwrap_or(1)
            .saturating_sub(1) as usize;
        let end_col = if end_location.and_then(|l| l.get("row")).and_then(|r| r.as_u64()) == Some(line as u64) {
            end_location
                .and_then(|l| l.get("column"))
                .and_then(|r| r.as_u64())
                .map(|c| c.saturating_sub(1) as usize)
                .unwrap_or(col + 1)
        } else {
            col + 1
        };
        let mut diagnostic = Diagnostic::new(
            DiagnosticSeverity::Warning,
            relative_path,
            line,
            col,
            end_col.max(col + 1),
            "ruff",
            message,
        );
        if !code.is_empty() {
            diagnostic = diagnostic.with_code(code);
        }
        out.push(diagnostic);
    }
    out
}

fn ruff_check(root: &Path, relative_path: &str, text: &str) -> Vec<Diagnostic> {
    if find_executable("ruff").is_none() {
        return Vec::new();
    }
    let Some(capture) = run_capture(
        Some(root),
        "ruff",
        &[
            "check",
            "--output-format",
            "json",
            "--no-cache",
            "--stdin-filename",
            relative_path,
            "-",
        ],
        Some(text),
        Duration::from_secs(10),
    ) else {
        return Vec::new();
    };
    parse_ruff_json(&capture.stdout, relative_path)
}

/// Parse `clang -fsyntax-only` style stderr (`<stdin>:line:col: error: msg`).
pub fn parse_compiler_stderr(output: &str, relative_path: &str) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.splitn(4, ':');
        let (Some(_file), Some(line_str), Some(col_str), Some(rest)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(line_no) = line_str.trim().parse::<usize>() else {
            continue;
        };
        let Ok(col_no) = col_str.trim().parse::<usize>() else {
            continue;
        };
        let rest = rest.trim();
        let (severity, message) = if let Some(msg) = rest.strip_prefix("error:") {
            (DiagnosticSeverity::Error, msg.trim())
        } else if let Some(msg) = rest.strip_prefix("warning:") {
            (DiagnosticSeverity::Warning, msg.trim())
        } else if let Some(msg) = rest.strip_prefix("fatal error:") {
            (DiagnosticSeverity::Error, msg.trim())
        } else {
            continue;
        };
        out.push(Diagnostic::new(
            severity,
            relative_path,
            line_no,
            col_no.saturating_sub(1),
            col_no,
            "clang",
            message,
        ));
    }
    out
}

fn clang_check(root: &Path, relative_path: &str, language_id: &str, text: &str) -> Vec<Diagnostic> {
    let candidates: &[(&str, &str)] = if language_id == "cpp" {
        &[("clang++", "c++"), ("g++", "c++")]
    } else {
        &[("clang", "c"), ("gcc", "c")]
    };
    for (tool, std) in candidates {
        if find_executable(tool).is_none() {
            continue;
        }
        let Some(capture) = run_capture(
            Some(root),
            tool,
            &["-fsyntax-only", "-x", std, "-"],
            Some(text),
            Duration::from_secs(12),
        ) else {
            continue;
        };
        let out = parse_compiler_stderr(&capture.stderr, relative_path);
        if !out.is_empty() {
            return out;
        }
    }
    Vec::new()
}

/// Parse ShellCheck JSON output (`shellcheck --format=json`).
pub fn parse_shellcheck_json(output: &str, relative_path: &str) -> Vec<Diagnostic> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(output.trim()) else {
        return Vec::new();
    };
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let line = item.get("line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
        let column = item.get("column").and_then(|v| v.as_u64()).unwrap_or(1).saturating_sub(1) as usize;
        let end_col = item
            .get("endColumn")
            .and_then(|v| v.as_u64())
            .map(|v| v.saturating_sub(1) as usize)
            .unwrap_or(column + 1);
        let level = item.get("level").and_then(|v| v.as_str()).unwrap_or("warning");
        let severity = match level {
            "error" => DiagnosticSeverity::Error,
            "warning" => DiagnosticSeverity::Warning,
            "info" | "style" => DiagnosticSeverity::Info,
            _ => DiagnosticSeverity::Hint,
        };
        let code = item.get("code").and_then(|v| v.as_u64()).map(|c| format!("SC{c}"));
        let message = item.get("message").and_then(|v| v.as_str()).unwrap_or("shellcheck diagnostic");
        let mut diagnostic = Diagnostic::new(
            severity,
            relative_path,
            line,
            column,
            end_col.max(column + 1),
            "shellcheck",
            message,
        );
        if let Some(code) = code {
            diagnostic = diagnostic.with_code(code);
        }
        out.push(diagnostic);
    }
    out
}

fn shellcheck(root: &Path, relative_path: &str, text: &str) -> Vec<Diagnostic> {
    if find_executable("shellcheck").is_none() {
        return Vec::new();
    }
    let shell = if relative_path.ends_with(".zsh") {
        "bash"
    } else {
        "bash"
    };
    let Some(capture) = run_capture(
        Some(root),
        "shellcheck",
        &["--format=json", "--shell", shell, "-"],
        Some(text),
        Duration::from_secs(10),
    ) else {
        return Vec::new();
    };
    parse_shellcheck_json(&capture.stdout, relative_path)
}

/// Parse ESLint JSON output (`eslint --format json`).
pub fn parse_eslint_json(output: &str, relative_path: &str) -> Vec<Diagnostic> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(output.trim()) else {
        return Vec::new();
    };
    let Some(files) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for file in files {
        let Some(messages) = file.get("messages").and_then(|m| m.as_array()) else {
            continue;
        };
        for message in messages {
            let severity = match message.get("severity").and_then(|s| s.as_u64()).unwrap_or(2) {
                1 => DiagnosticSeverity::Warning,
                _ => DiagnosticSeverity::Error,
            };
            let line = message.get("line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let col = message.get("column").and_then(|v| v.as_u64()).unwrap_or(1).saturating_sub(1) as usize;
            let end_col = message
                .get("endColumn")
                .and_then(|v| v.as_u64())
                .map(|v| v.saturating_sub(1) as usize)
                .unwrap_or(col + 1);
            let text = message.get("message").and_then(|v| v.as_str()).unwrap_or("eslint diagnostic");
            let rule = message.get("ruleId").and_then(|v| v.as_str()).map(|s| s.to_string());
            let mut diagnostic = Diagnostic::new(
                severity,
                relative_path,
                line,
                col,
                end_col.max(col + 1),
                "eslint",
                text,
            );
            if let Some(rule) = rule {
                diagnostic = diagnostic.with_code(rule);
            }
            out.push(diagnostic);
        }
    }
    out
}

fn eslint(root: &Path, relative_path: &str, text: &str) -> Vec<Diagnostic> {
    let local_bin = if cfg!(windows) {
        root.join("node_modules").join(".bin").join("eslint.cmd")
    } else {
        root.join("node_modules").join(".bin").join("eslint")
    };
    let program = if local_bin.is_file() {
        local_bin.to_string_lossy().to_string()
    } else if find_executable("eslint").is_some() {
        "eslint".to_string()
    } else {
        return Vec::new();
    };
    let Some(capture) = run_capture(
        Some(root),
        &program,
        &[
            "--format",
            "json",
            "--stdin",
            "--stdin-filename",
            relative_path,
        ],
        Some(text),
        Duration::from_secs(12),
    ) else {
        return Vec::new();
    };
    parse_eslint_json(&capture.stdout, relative_path)
}

/// Parse `tsc --noEmit --pretty false` output.
pub fn parse_tsc_output(output: &str, filter_path: Option<&str>) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        // Format: `src/app.ts(12,5): error TS2322: message`
        let Some(paren) = trimmed.find('(') else {
            continue;
        };
        let file = &trimmed[..paren];
        let Some(close) = trimmed[paren..].find(')') else {
            continue;
        };
        let coords = &trimmed[paren + 1..paren + close];
        let mut coord_iter = coords.split(',');
        let (Some(line_str), Some(col_str)) = (coord_iter.next(), coord_iter.next()) else {
            continue;
        };
        let Ok(line_no) = line_str.trim().parse::<usize>() else {
            continue;
        };
        let Ok(col_no) = col_str.trim().parse::<usize>() else {
            continue;
        };
        let rest = trimmed[paren + close + 1..].trim();
        let rest = rest.strip_prefix(':').unwrap_or(rest).trim();
        let (severity, rest) = if let Some(msg) = rest.strip_prefix("error") {
            (DiagnosticSeverity::Error, msg)
        } else if let Some(msg) = rest.strip_prefix("warning") {
            (DiagnosticSeverity::Warning, msg)
        } else {
            continue;
        };
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric()).trim_start();
        let rest = rest.strip_prefix(':').unwrap_or(rest).trim();
        let normalized = file.replace('\\', "/");
        if let Some(filter) = filter_path {
            let filter = filter.replace('\\', "/");
            if !(normalized == filter || normalized.ends_with(&format!("/{filter}")) || filter.ends_with(&format!("/{normalized}"))) {
                continue;
            }
        }
        out.push(Diagnostic::new(
            severity,
            &normalized,
            line_no,
            col_no.saturating_sub(1),
            col_no,
            "tsc",
            rest,
        ));
    }
    out
}

fn tsc_check(root: &Path, relative_path: &str) -> Vec<Diagnostic> {
    if !root.join("tsconfig.json").is_file() {
        return Vec::new();
    }
    let local_bin = if cfg!(windows) {
        root.join("node_modules").join(".bin").join("tsc.cmd")
    } else {
        root.join("node_modules").join(".bin").join("tsc")
    };
    let program = if local_bin.is_file() {
        local_bin.to_string_lossy().to_string()
    } else if find_executable("tsc").is_some() {
        "tsc".to_string()
    } else {
        return Vec::new();
    };
    let Some(capture) = run_capture(
        Some(root),
        &program,
        &["--noEmit", "--pretty", "false"],
        None,
        Duration::from_secs(20),
    ) else {
        return Vec::new();
    };
    let mut out = parse_tsc_output(&capture.stdout, Some(relative_path));
    if out.is_empty() {
        out = parse_tsc_output(&capture.stderr, Some(relative_path));
    }
    out
}

/// Parse Python `compile()` SyntaxError stderr.
pub fn parse_python_compile(output: &str, relative_path: &str) -> Vec<Diagnostic> {
    let mut line_no = 1usize;
    let mut offset = 0usize;
    let mut message = String::new();
    for raw in output.lines() {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("File \"") {
            if let Some((_, after)) = rest.split_once("\", line ") {
                if let Ok(parsed) = after.trim().parse::<usize>() {
                    line_no = parsed;
                }
            }
        }
        if let Some(rest) = trimmed.strip_prefix("SyntaxError:") {
            message = rest.trim().to_string();
        }
    }
    if message.is_empty() {
        return Vec::new();
    }
    let _ = &mut offset;
    vec![Diagnostic::new(
        DiagnosticSeverity::Error,
        relative_path,
        line_no,
        0,
        1,
        "python",
        format!("SyntaxError: {message}"),
    )
    .with_code("python-syntax")]
}

fn python_compile(root: &Path, relative_path: &str, text: &str) -> Vec<Diagnostic> {
    let Some(program) = ["python", "python3", "py"].iter().find(|p| find_executable(p).is_some()) else {
        return Vec::new();
    };
    let Some(capture) = run_capture(
        Some(root),
        program,
        &[
            "-c",
            "import sys; compile(sys.stdin.read(), sys.argv[1], 'exec')",
            relative_path,
        ],
        Some(text),
        Duration::from_secs(8),
    ) else {
        return Vec::new();
    };
    parse_python_compile(&capture.stderr, relative_path)
}

/// Parse Free Pascal (`fpc`) compiler diagnostics:
/// `src/app.pas(12,5) Error: Identifier not found "foo"`
pub fn parse_fpc_output(output: &str, relative_path: &str) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for raw in output.lines() {
        let line = raw.trim();
        let Some((head, rest)) = line.split_once('(') else {
            continue;
        };
        let Some((coords, after)) = rest.split_once(')') else {
            continue;
        };
        let (ln, col) = coords
            .split_once(',')
            .map(|(l, c)| (l.trim().parse().unwrap_or(1), c.trim().parse().unwrap_or(1)))
            .unwrap_or((coords.trim().parse().unwrap_or(1), 1));
        let after = after.trim();
        let (severity, msg) = if let Some(m) = after
            .strip_prefix("Fatal:")
            .or_else(|| after.strip_prefix("Error:"))
        {
            (DiagnosticSeverity::Error, m.trim())
        } else if let Some(m) = after.strip_prefix("Warning:") {
            (DiagnosticSeverity::Warning, m.trim())
        } else if let Some(m) = after.strip_prefix("Note:") {
            (DiagnosticSeverity::Info, m.trim())
        } else {
            continue;
        };
        let path = if head.trim().is_empty() {
            relative_path.to_string()
        } else {
            head.trim().replace('\\', "/")
        };
        out.push(Diagnostic {
            path,
            line: ln,
            col,
            end_col: col,
            severity,
            source: "fpc".to_string(),
            code: None,
            message: msg.to_string(),
            fix: None,
        });
    }
    out
}

/// Parse GNU Fortran (`gfortran`) diagnostics:
/// `src/main.f90:14:8:` followed by `Error: Syntax error ...`
pub fn parse_gfortran_output(output: &str, relative_path: &str) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut pending_loc: Option<(String, usize, usize)> = None;
    for raw in output.lines() {
        let line = raw.trim();
        if let Some((path, rest)) = line.split_once(':') {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() >= 2 {
                if let (Ok(ln), Ok(col)) = (parts[0].parse::<usize>(), parts[1].parse::<usize>()) {
                    pending_loc = Some((
                        if path.is_empty() {
                            relative_path.to_string()
                        } else {
                            path.replace('\\', "/")
                        },
                        ln,
                        col,
                    ));
                    continue;
                }
            }
        }
        let sev_msg = line
            .strip_prefix("Error:")
            .map(|m| (DiagnosticSeverity::Error, m.trim()))
            .or_else(|| {
                line.strip_prefix("Fatal Error:")
                    .map(|m| (DiagnosticSeverity::Error, m.trim()))
            })
            .or_else(|| {
                line.strip_prefix("Warning:")
                    .map(|m| (DiagnosticSeverity::Warning, m.trim()))
            });
        if let Some((severity, msg)) = sev_msg {
            if let Some((path, ln, col)) = pending_loc.take() {
                out.push(Diagnostic {
                    path,
                    line: ln,
                    col,
                    end_col: col,
                    severity,
                    source: "gfortran".to_string(),
                    code: None,
                    message: msg.to_string(),
                    fix: None,
                });
            }
        }
    }
    out
}

/// Parse `clang-tidy` diagnostics:
/// `src/foo.cpp:42:9: warning: use nullptr [modernize-use-nullptr]`
pub fn parse_clang_tidy_output(output: &str, relative_path: &str) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for raw in output.lines() {
        let line = raw.trim();
        let (severity, marker) = if line.contains(": error: ") {
            (DiagnosticSeverity::Error, ": error: ")
        } else if line.contains(": warning: ") {
            (DiagnosticSeverity::Warning, ": warning: ")
        } else if line.contains(": note: ") {
            (DiagnosticSeverity::Info, ": note: ")
        } else {
            continue;
        };
        let Some((loc, rest)) = line.split_once(marker) else {
            continue;
        };
        let parts: Vec<&str> = loc.rsplitn(3, ':').collect();
        let (path, ln, col) = if parts.len() == 3 {
            if let (Ok(c), Ok(l)) = (parts[0].parse::<usize>(), parts[1].parse::<usize>()) {
                (parts[2].replace('\\', "/"), l, c)
            } else {
                (relative_path.to_string(), 1, 1)
            }
        } else {
            (relative_path.to_string(), 1, 1)
        };
        let (message, code) = if let Some((msg, tail)) = rest.rsplit_once('[') {
            if let Some(check) = tail.strip_suffix(']') {
                (msg.trim().to_string(), Some(check.to_string()))
            } else {
                (rest.to_string(), None)
            }
        } else {
            (rest.to_string(), None)
        };
        out.push(Diagnostic {
            path,
            line: ln,
            col,
            end_col: col,
            severity,
            source: "clang-tidy".to_string(),
            code,
            message,
            fix: None,
        });
    }
    out
}

/// Parse Gleam compiler diagnostics:
/// `error: Unknown variable` followed by `┌─ src/main.gleam:4:5`
pub fn parse_gleam_output(output: &str, relative_path: &str) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut pending: Option<(DiagnosticSeverity, String)> = None;
    for raw in output.lines() {
        let line = raw.trim();
        if let Some(msg) = line.strip_prefix("error:") {
            pending = Some((DiagnosticSeverity::Error, msg.trim().to_string()));
            continue;
        }
        if let Some(msg) = line.strip_prefix("warning:") {
            pending = Some((DiagnosticSeverity::Warning, msg.trim().to_string()));
            continue;
        }
        if let (Some(loc), Some((severity, message))) = (line.strip_prefix("┌─ "), pending.as_ref()) {
            let parts: Vec<&str> = loc.trim().rsplitn(3, ':').collect();
            let (path, ln, col) = if parts.len() == 3 {
                if let (Ok(c), Ok(l)) = (parts[0].parse::<usize>(), parts[1].parse::<usize>()) {
                    (parts[2].replace('\\', "/"), l, c)
                } else {
                    (relative_path.to_string(), 1, 1)
                }
            } else {
                (relative_path.to_string(), 1, 1)
            };
            out.push(Diagnostic {
                path,
                line: ln,
                col,
                end_col: col,
                severity: *severity,
                source: "gleam".to_string(),
                code: None,
                message: message.clone(),
                fix: None,
            });
            pending = None;
        }
    }
    out
}

fn fpc_check(root: &Path, relative_path: &str) -> Vec<Diagnostic> {
    if find_executable("fpc").is_none() {
        return Vec::new();
    }
    let abs = root.join(relative_path);
    let Some(capture) = run_capture(
        Some(root),
        "fpc",
        &["-Cn", "-v0ewn", &abs.to_string_lossy()],
        None,
        Duration::from_secs(10),
    ) else {
        return Vec::new();
    };
    let combined = format!("{}\n{}", capture.stdout, capture.stderr);
    parse_fpc_output(&combined, relative_path)
}

fn gfortran_check(root: &Path, relative_path: &str) -> Vec<Diagnostic> {
    if find_executable("gfortran").is_none() {
        return Vec::new();
    }
    let abs = root.join(relative_path);
    let Some(capture) = run_capture(
        Some(root),
        "gfortran",
        &["-fsyntax-only", "-Wall", &abs.to_string_lossy()],
        None,
        Duration::from_secs(10),
    ) else {
        return Vec::new();
    };
    parse_gfortran_output(&capture.stderr, relative_path)
}

fn clang_tidy_check(root: &Path, relative_path: &str) -> Vec<Diagnostic> {
    if find_executable("clang-tidy").is_none() {
        return Vec::new();
    }
    // clang-tidy without a compilation database or project config is slow and
    // noisy; only run it when the project provides one.
    let compile_db = [root.join("compile_commands.json"), root.join("build").join("compile_commands.json")]
        .into_iter()
        .find(|path| path.is_file());
    if compile_db.is_none() && !root.join(".clang-tidy").is_file() {
        return Vec::new();
    }
    let abs = root.join(relative_path);
    let mut args: Vec<String> = vec!["--quiet".to_string()];
    if let Some(dir) = compile_db.as_ref().and_then(|path| path.parent()) {
        args.push("-p".to_string());
        args.push(dir.to_string_lossy().into_owned());
    }
    args.push(abs.to_string_lossy().into_owned());
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some(capture) = run_capture(
        Some(root),
        "clang-tidy",
        &arg_refs,
        None,
        Duration::from_secs(12),
    ) else {
        return Vec::new();
    };
    let combined = format!("{}\n{}", capture.stdout, capture.stderr);
    parse_clang_tidy_output(&combined, relative_path)
}

fn gleam_check(root: &Path, relative_path: &str) -> Vec<Diagnostic> {
    if find_executable("gleam").is_none() {
        return Vec::new();
    }
    let Some(capture) = run_capture(
        Some(root),
        "gleam",
        &["check"],
        None,
        Duration::from_secs(15),
    ) else {
        return Vec::new();
    };
    let combined = format!("{}\n{}", capture.stdout, capture.stderr);
    parse_gleam_output(&combined, relative_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::languages::language_by_id;

    fn lang(id: &str) -> &'static LanguageDef {
        language_by_id(id).unwrap()
    }

    #[test]
    fn builtin_checks_brackets_strings_and_trailing_whitespace() {
        let text = "fn main() {\n    let s = \"unterminated;\n    }\n";
        let diagnostics = analyze_document("src/main.rs", lang("rust"), text);
        assert!(diagnostics.iter().any(|d| d.code.as_deref() == Some("unterminated-string")), "{diagnostics:?}");
        // `{` closed by `}`, `(` closed by `)`.
        assert!(!diagnostics.iter().any(|d| d.code.as_deref() == Some("unclosed-bracket")), "{diagnostics:?}");

        let text = "fn main() {\n    let x = (1 + 2;\n}\n";
        let diagnostics = analyze_document("src/main.rs", lang("rust"), text);
        assert!(diagnostics.iter().any(|d| d.code.as_deref() == Some("mismatched-bracket")), "{diagnostics:?}");

        let text = "fn main() {   \n}\n";
        let diagnostics = analyze_document("src/main.rs", lang("rust"), text);
        let hint = diagnostics
            .iter()
            .find(|d| d.code.as_deref() == Some("trailing-whitespace"))
            .expect("trailing whitespace hint");
        let fixed = apply_fix(text, hint.fix.as_ref().unwrap());
        assert_eq!(fixed, "fn main() {\n}\n");
    }

    #[test]
    fn json_toml_markdown_and_merge_conflicts() {
        let diagnostics = analyze_document("package.json", lang("json"), "{\n  \"name\": \"x\",\n}");
        assert!(diagnostics.iter().any(|d| d.severity == DiagnosticSeverity::Error), "{diagnostics:?}");

        let diagnostics = analyze_document("Cargo.toml", lang("toml"), "[package\nname = \"x\"");
        assert!(diagnostics.iter().any(|d| d.severity == DiagnosticSeverity::Error), "{diagnostics:?}");

        let diagnostics = analyze_document("README.md", lang("markdown"), "# Title\n```rust\nfn main() {}\n");
        assert!(diagnostics.iter().any(|d| d.code.as_deref() == Some("unclosed-fence")), "{diagnostics:?}");

        let diagnostics = analyze_document("a.rs", lang("rust"), "<<<<<<< HEAD\nlet x = 1;\n=======\nlet x = 2;\n>>>>>>> branch\n");
        assert_eq!(
            diagnostics.iter().filter(|d| d.code.as_deref() == Some("merge-conflict")).count(),
            3,
            "{diagnostics:?}"
        );
    }

    #[test]
    fn python_structure_checks_and_fixes() {
        let text = "def greet(name)\n    print(name)\n";
        let diagnostics = analyze_document("app.py", lang("python"), text);
        let colon = diagnostics
            .iter()
            .find(|d| d.code.as_deref() == Some("python-colon"))
            .expect("missing colon diagnostic");
        let fixed = apply_fix(text, colon.fix.as_ref().unwrap());
        assert!(fixed.starts_with("def greet(name):"), "{fixed:?}");

        let diagnostics = analyze_document("app.py", lang("python"), "def greet(name):\nprint(name)\n");
        assert!(diagnostics.iter().any(|d| d.code.as_deref() == Some("python-indent")), "{diagnostics:?}");

        let diagnostics = analyze_document("app.py", lang("python"), "def greet(name):\n\tprint(name)\n");
        let tab = diagnostics
            .iter()
            .find(|d| d.code.as_deref() == Some("tab-indentation"))
            .expect("tab diagnostic");
        let fixed = apply_fix("def greet(name):\n\tprint(name)\n", tab.fix.as_ref().unwrap());
        assert!(fixed.contains("\n    print(name)"), "{fixed:?}");
    }

    #[test]
    fn rust_lifetimes_and_nested_brackets_are_clean() {
        let text = "fn longest<'a>(a: &'a str, b: &'a str) -> &'a str {\n    if a.len() > b.len() { a } else { b }\n}\n";
        let diagnostics = analyze_document("src/lib.rs", lang("rust"), text);
        assert!(
            !diagnostics.iter().any(|d| d.severity >= DiagnosticSeverity::Warning),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn parses_external_linter_outputs() {
        let cargo = r#"{"reason":"compiler-message","message":{"level":"error","message":"mismatched types","code":{"code":"E0308"},"spans":[{"file_name":"src/main.rs","line_start":4,"column_start":5,"column_end":12,"is_primary":true}]}}"#;
        let parsed = parse_cargo_json(cargo, Some("src/main.rs"));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].code.as_deref(), Some("E0308"));
        assert_eq!(parsed[0].line, 4);
        assert!(parse_cargo_json(cargo, Some("src/other.rs")).is_empty());

        let go = "./main.go:10:5: unreachable code\n";
        let parsed = parse_go_vet(go, Some("main.go"));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].line, 10);
        assert_eq!(parsed[0].col, 4);

        let ruff = r#"[{"code":"F401","message":"`os` imported but unused","location":{"row":2,"column":8},"end_location":{"row":2,"column":10}}]"#;
        let parsed = parse_ruff_json(ruff, "app.py");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].code.as_deref(), Some("F401"));

        let shell = r#"[{"file":"x.sh","line":3,"column":6,"endColumn":10,"level":"warning","code":2086,"message":"Double quote to prevent globbing"}]"#;
        let parsed = parse_shellcheck_json(shell, "x.sh");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].code.as_deref(), Some("SC2086"));

        let eslint = r#"[{"filePath":"/x/app.ts","messages":[{"ruleId":"no-unused-vars","severity":2,"message":"'x' is defined but never used","line":5,"column":7,"endColumn":8}]}]"#;
        let parsed = parse_eslint_json(eslint, "app.ts");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].code.as_deref(), Some("no-unused-vars"));

        let tsc = "src/app.ts(12,5): error TS2322: Type 'string' is not assignable to type 'number'.\n";
        let parsed = parse_tsc_output(tsc, Some("src/app.ts"));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].line, 12);
        assert!(parsed[0].message.contains("not assignable"));

        let clang = "<stdin>:3:9: error: expected ';' after expression\n";
        let parsed = parse_compiler_stderr(clang, "main.cpp");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].line, 3);

        let py = "  File \"app.py\", line 4\nSyntaxError: expected ':'\n";
        let parsed = parse_python_compile(py, "app.py");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].line, 4);
    }

    #[test]
    fn parses_fpc_gfortran_clang_tidy_and_gleam() {
        let fpc = "src/app.pas(12,5) Error: Identifier not found \"foo\"\n";
        let fp = parse_fpc_output(fpc, "app.pas");
        assert_eq!(fp.len(), 1);
        assert_eq!(fp[0].source, "fpc");
        assert_eq!(fp[0].line, 12);
        assert_eq!(fp[0].col, 5);

        let gf = "src/main.f90:14:8:\n    14 | x = y +\nError: Syntax error in expression\n";
        let g = parse_gfortran_output(gf, "main.f90");
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].source, "gfortran");
        assert_eq!(g[0].line, 14);

        let ct = "src/foo.cpp:42:9: warning: use nullptr [modernize-use-nullptr]\n";
        let c = parse_clang_tidy_output(ct, "foo.cpp");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].source, "clang-tidy");
        assert_eq!(c[0].code.as_deref(), Some("modernize-use-nullptr"));

        let gl = "error: Unknown variable\n  ┌─ src/main.gleam:4:5\n";
        let gle = parse_gleam_output(gl, "main.gleam");
        assert_eq!(gle.len(), 1);
        assert_eq!(gle[0].source, "gleam");
        assert_eq!(gle[0].line, 4);
        assert_eq!(gle[0].col, 5);
    }
}

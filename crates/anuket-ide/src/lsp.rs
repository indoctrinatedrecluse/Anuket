//! Language Server Protocol client (stdio JSON-RPC 2.0).
//!
//! Anuket talks to external language servers (`rust-analyzer`, `clangd`,
//! `gopls`, `pyright`, `typescript-language-server`, ...) without pulling in
//! a heavy client framework. The transport is plain `Content-Length` framed
//! JSON over the server's stdin/stdout; the reader thread dispatches
//! responses to pending requests and turns `textDocument/publishDiagnostics`
//! notifications into the shared [`Diagnostic`] model.
//!
//! [`LspManager`] owns one client per language and a background starter
//! thread so opening a file never blocks the UI while a server warms up.
//! Missing server binaries are reported through [`LspStatus::Unavailable`]
//! instead of failing — lexical and tree-sitter diagnostics keep working.

use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

use crate::diagnostics::{Diagnostic, DiagnosticSeverity};
use crate::languages::language_by_id;
use crate::sdk::find_executable;

const INIT_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

// ---------------------------------------------------------------------------
// Framing
// ---------------------------------------------------------------------------

/// Encode one JSON-RPC message with the `Content-Length` header.
pub fn encode_lsp_message(message: &Value) -> io::Result<Vec<u8>> {
    let body = serde_json::to_vec(message).map_err(io::Error::other)?;
    let mut out = Vec::with_capacity(body.len() + 32);
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.extend_from_slice(&body);
    Ok(out)
}

/// Write one framed message and flush the stream.
pub fn write_lsp_message<W: Write>(writer: &mut W, message: &Value) -> io::Result<()> {
    let bytes = encode_lsp_message(message)?;
    writer.write_all(&bytes)?;
    writer.flush()
}

/// Read one framed message. Returns `Ok(None)` on clean EOF.
pub fn read_lsp_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if content_length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("Content-Length") {
                content_length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let Some(length) = content_length else {
        return Ok(None);
    };
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let value = serde_json::from_slice(&body)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    Ok(Some(value))
}

// ---------------------------------------------------------------------------
// URIs
// ---------------------------------------------------------------------------

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_encode_uri_path(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/' | b':');
        if keep {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_value(bytes[index + 1]), hex_value(bytes[index + 2])) {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Convert a filesystem path into a `file://` URI.
pub fn path_to_uri(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let raw = raw.strip_prefix("//?/").unwrap_or(&raw).to_string();
    if raw.starts_with("//") {
        // UNC share: file://server/share/...
        format!("file:{}", percent_encode_uri_path(&raw))
    } else {
        let rooted = if raw.starts_with('/') {
            raw
        } else {
            format!("/{raw}")
        };
        format!("file://{}", percent_encode_uri_path(&rooted))
    }
}

/// Convert a `file://` URI back into a local path string.
pub fn uri_to_path(uri: &str) -> String {
    let rest = uri.strip_prefix("file://").unwrap_or(uri);
    let decoded = percent_decode(rest);
    #[cfg(windows)]
    {
        let trimmed = decoded.trim_start_matches('/');
        if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
            return trimmed.replace('/', "\\");
        }
        decoded.replace('/', "\\")
    }
    #[cfg(not(windows))]
    {
        decoded
    }
}

// ---------------------------------------------------------------------------
// Protocol data
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspPosition {
    pub line: u32,
    pub character: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspRange {
    pub start: LspPosition,
    pub end: LspPosition,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspLocation {
    pub path: String,
    pub range: LspRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspHover {
    pub contents: String,
    pub range: Option<LspRange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspCompletionItem {
    pub label: String,
    pub kind: Option<u64>,
    pub detail: Option<String>,
    pub insert_text: String,
    pub documentation: Option<String>,
}

/// A single LSP `TextEdit` (UTF-16 range plus replacement text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspTextEdit {
    pub range: LspRange,
    pub new_text: String,
}

/// Flattened workspace edit: `(uri, range, new_text)` entries applied
/// back-to-front per file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LspWorkspaceEdit {
    pub edits: Vec<(String, LspRange, String)>,
}

/// One symbol returned by `textDocument/documentSymbol`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspDocumentSymbol {
    pub name: String,
    pub kind: u64,
    pub detail: Option<String>,
    pub range: LspRange,
    pub selection_range: LspRange,
    pub children: Vec<LspDocumentSymbol>,
}

/// One workspace symbol returned by `workspace/symbol`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspWorkspaceSymbol {
    pub name: String,
    pub kind: u64,
    pub container: Option<String>,
    pub path: String,
    pub range: LspRange,
}

/// One signature in `textDocument/signatureHelp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspSignature {
    pub label: String,
    pub documentation: Option<String>,
    pub parameters: Vec<String>,
}

/// Parsed `textDocument/signatureHelp` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspSignatureHelp {
    pub signatures: Vec<LspSignature>,
    pub active_signature: usize,
    pub active_parameter: usize,
}

/// Launch description for a language server process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspLaunch {
    pub program: String,
    pub args: Vec<String>,
}

/// State of the language server for one language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspStatus {
    Running { program: String },
    Starting { program: String },
    Unavailable { reason: String },
    NotConfigured,
}

/// Resolve the language-server command for a language id using the
/// declarative `lsp` hint in the language registry (with the argument
/// conventions of well-known servers). Returns `None` when the language has
/// no known server.
pub fn launch_for_language(language_id: &str) -> Option<LspLaunch> {
    let definition = language_by_id(language_id)?;
    let hint = definition.lsp?;
    let (program, args): (String, Vec<&str>) = match language_id {
        "rust" => ("rust-analyzer".to_string(), vec![]),
        "python" => ("pyright-langserver".to_string(), vec!["--stdio"]),
        "typescript" | "javascript" => ("typescript-language-server".to_string(), vec!["--stdio"]),
        "go" => ("gopls".to_string(), vec![]),
        "c" | "cpp" | "objectivec" => ("clangd".to_string(), vec![]),
        "shell" => ("bash-language-server".to_string(), vec!["start"]),
        "yaml" => ("yaml-language-server".to_string(), vec!["--stdio"]),
        "toml" => ("taplo".to_string(), vec!["lsp", "stdio"]),
        "dart" => ("dart".to_string(), vec!["language-server"]),
        "ruby" => ("solargraph".to_string(), vec!["stdio"]),
        "php" => ("intelephense".to_string(), vec!["--stdio"]),
        "haskell" => ("haskell-language-server".to_string(), vec!["--lsp"]),
        "hcl" => ("terraform-ls".to_string(), vec!["serve"]),
        "markdown" => ("marksman".to_string(), vec!["server"]),
        "protobuf" => ("buf".to_string(), vec!["beta", "lsp"]),
        "pascal" => ("pasls".to_string(), vec![]),
        "fortran" => ("fortls".to_string(), vec![]),
        "cobol" => ("cobol-ls".to_string(), vec![]),
        "ada" => ("ada_language_server".to_string(), vec![]),
        "gleam" => ("gleam".to_string(), vec!["lsp"]),
        "mojo" => ("mojo-lsp-server".to_string(), vec![]),
        "wgsl" => ("wgsl-analyzer".to_string(), vec![]),
        "prisma" => ("prisma-language-server".to_string(), vec!["--stdio"]),
        "nix" => ("nil".to_string(), vec![]),
        "elixir" => ("elixir-ls".to_string(), vec![]),
        "zig" => ("zls".to_string(), vec![]),
        "fsharp" => ("fsautocomplete".to_string(), vec!["--adaptive-lsp-server-enabled"]),
        "ocaml" => ("ocamllsp".to_string(), vec![]),
        "html" | "css" | "json" | "dockerfile" => (hint.to_string(), vec!["--stdio"]),
        _ => (hint.to_string(), vec![]),
    };
    Some(LspLaunch {
        program,
        args: args.into_iter().map(str::to_string).collect(),
    })
}

fn parse_position(value: &Value) -> Option<LspPosition> {
    let line = value.get("line")?.as_u64()? as u32;
    let character = value.get("character")?.as_u64()? as u32;
    Some(LspPosition { line, character })
}

fn parse_range(value: &Value) -> Option<LspRange> {
    let start = parse_position(value.get("start")?)?;
    let end = parse_position(value.get("end")?)?;
    Some(LspRange { start, end })
}

fn markup_to_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Object(map) => map
            .get("value")
            .and_then(|inner| inner.as_str())
            .unwrap_or("")
            .to_string(),
        Value::Array(items) => items
            .iter()
            .map(markup_to_string)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

fn lsp_severity(value: Option<u64>) -> DiagnosticSeverity {
    match value {
        Some(1) => DiagnosticSeverity::Error,
        Some(2) => DiagnosticSeverity::Warning,
        Some(3) => DiagnosticSeverity::Info,
        _ => DiagnosticSeverity::Hint,
    }
}

/// Convert a UTF-16 code-unit column (LSP) into a scalar-value column.
fn utf16_col_to_char(line: &str, utf16_col: u64) -> usize {
    let target = utf16_col as usize;
    let mut units = 0usize;
    for (index, ch) in line.chars().enumerate() {
        if units >= target {
            return index;
        }
        units += ch.len_utf16();
    }
    line.chars().count()
}

/// Parse `textDocument/publishDiagnostics` params into diagnostics for the
/// document path. When the document text is known, UTF-16 LSP columns are
/// converted to char columns.
pub fn parse_publish_diagnostics(
    params: &Value,
    document_text: Option<&str>,
) -> Option<(String, Vec<Diagnostic>)> {
    let uri = params.get("uri")?.as_str()?;
    let path = uri_to_path(uri);
    let lines: Option<Vec<&str>> = document_text.map(|text| text.split('\n').collect());
    let mut out = Vec::new();
    let raw_items = params
        .get("diagnostics")
        .and_then(|items| items.as_array())
        .cloned()
        .unwrap_or_default();
    for item in raw_items {
        let range = item.get("range");
        let start_line = range
            .and_then(|r| r.pointer("/start/line"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let start_char16 = range
            .and_then(|r| r.pointer("/start/character"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let end_line = range
            .and_then(|r| r.pointer("/end/line"))
            .and_then(|v| v.as_u64())
            .unwrap_or(start_line as u64) as usize;
        let end_char16 = range
            .and_then(|r| r.pointer("/end/character"))
            .and_then(|v| v.as_u64())
            .unwrap_or(start_char16);
        let (col, end_col) = match &lines {
            Some(lines) => {
                let line_text = lines.get(start_line).copied().unwrap_or("");
                let col = utf16_col_to_char(line_text, start_char16);
                let end_col = if end_line == start_line {
                    utf16_col_to_char(line_text, end_char16).max(col)
                } else {
                    line_text.chars().count().max(col)
                };
                (col, end_col)
            }
            None => {
                let col = start_char16 as usize;
                let end_col = if end_line == start_line {
                    (end_char16 as usize).max(col)
                } else {
                    col
                };
                (col, end_col)
            }
        };
        let severity = lsp_severity(item.get("severity").and_then(|v| v.as_u64()));
        let raw_message = item
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("Language server diagnostic");
        let message = raw_message
            .lines()
            .next()
            .unwrap_or(raw_message)
            .trim()
            .to_string();
        let source = item
            .get("source")
            .and_then(|s| s.as_str())
            .unwrap_or("lsp")
            .to_string();
        let code = match item.get("code") {
            Some(Value::String(text)) => Some(text.clone()),
            Some(Value::Number(number)) => Some(number.to_string()),
            _ => None,
        };
        let mut diagnostic = Diagnostic::new(
            severity,
            &path,
            start_line + 1,
            col,
            end_col,
            &source,
            message,
        );
        if let Some(code) = code {
            diagnostic = diagnostic.with_code(code);
        }
        out.push(diagnostic);
    }
    Some((path, out))
}

/// Parse a `textDocument/hover` result.
pub fn parse_hover_result(result: &Value) -> Option<LspHover> {
    if result.is_null() {
        return None;
    }
    let contents = result.get("contents").map(markup_to_string).unwrap_or_default();
    if contents.trim().is_empty() {
        return None;
    }
    let range = result.get("range").and_then(parse_range);
    Some(LspHover { contents, range })
}

/// Parse a `textDocument/definition` result (Location, Location[] or
/// LocationLink[]).
pub fn parse_definition_result(result: &Value) -> Vec<LspLocation> {
    let mut out = Vec::new();
    let mut push_location = |item: &Value| {
        if let Some(uri) = item.get("uri").and_then(|u| u.as_str()) {
            if let Some(range) = item.get("range").and_then(parse_range) {
                out.push(LspLocation {
                    path: uri_to_path(uri),
                    range,
                });
            }
            return;
        }
        if let Some(uri) = item.get("targetUri").and_then(|u| u.as_str()) {
            let range = item
                .get("targetSelectionRange")
                .or_else(|| item.get("targetRange"))
                .and_then(parse_range);
            if let Some(range) = range {
                out.push(LspLocation {
                    path: uri_to_path(uri),
                    range,
                });
            }
        }
    };
    match result {
        Value::Array(items) => {
            for item in items {
                push_location(item);
            }
        }
        Value::Object(_) => push_location(result),
        _ => {}
    }
    out
}

/// Parse a `textDocument/completion` result (CompletionList or item array).
pub fn parse_completion_result(result: &Value) -> Vec<LspCompletionItem> {
    let items: Vec<Value> = match result {
        Value::Array(items) => items.clone(),
        Value::Object(map) => map
            .get("items")
            .and_then(|items| items.as_array())
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    items
        .iter()
        .filter_map(|item| {
            let label = item.get("label")?.as_str()?.to_string();
            let insert_text = item
                .get("insertText")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    item.get("textEdit")
                        .and_then(|edit| edit.get("newText"))
                        .and_then(|v| v.as_str())
                })
                .map(|text| text.to_string())
                .unwrap_or_else(|| label.clone());
            let detail = item
                .get("detail")
                .and_then(|v| v.as_str())
                .map(|text| text.to_string());
            let kind = item.get("kind").and_then(|v| v.as_u64());
            let documentation = item
                .get("documentation")
                .map(markup_to_string)
                .filter(|text| !text.trim().is_empty());
            Some(LspCompletionItem {
                label,
                kind,
                detail,
                insert_text,
                documentation,
            })
        })
        .collect()
}

/// A parsed LSP `CodeAction` carrying title, optional kind, preference flag,
/// and flattened text edits `(uri, range, new_text)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspCodeAction {
    pub title: String,
    pub kind: Option<String>,
    pub is_preferred: bool,
    pub edits: Vec<(String, LspRange, String)>,
}

/// Collect `(uri, range, new_text)` edits from a `WorkspaceEdit`-shaped value
/// (`changes` map and/or `documentChanges` array).
fn collect_workspace_edits(edit: &Value) -> Vec<(String, LspRange, String)> {
    let mut edits = Vec::new();
    if let Some(changes) = edit.get("changes").and_then(Value::as_object) {
        for (uri, list) in changes {
            if let Some(arr) = list.as_array() {
                for te in arr {
                    if let (Some(range), Some(new_text)) = (
                        te.get("range").and_then(parse_range),
                        te.get("newText").and_then(Value::as_str),
                    ) {
                        edits.push((uri.clone(), range, new_text.to_string()));
                    }
                }
            }
        }
    }
    if let Some(doc_changes) = edit.get("documentChanges").and_then(Value::as_array) {
        for dc in doc_changes {
            let Some(uri) = dc
                .get("textDocument")
                .and_then(|td| td.get("uri"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            if let Some(arr) = dc.get("edits").and_then(Value::as_array) {
                for te in arr {
                    if let (Some(range), Some(new_text)) = (
                        te.get("range").and_then(parse_range),
                        te.get("newText").and_then(Value::as_str),
                    ) {
                        edits.push((uri.to_string(), range, new_text.to_string()));
                    }
                }
            }
        }
    }
    edits
}

/// Parse a `textDocument/codeAction` JSON-RPC result into typed [`LspCodeAction`]s.
pub fn parse_code_action_result(result: &Value) -> Vec<LspCodeAction> {
    let Some(items) = result.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(title) = item.get("title").and_then(Value::as_str) else {
            continue;
        };
        let kind = item.get("kind").and_then(Value::as_str).map(ToOwned::to_owned);
        let is_preferred = item
            .get("isPreferred")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let edits = item
            .get("edit")
            .map(collect_workspace_edits)
            .unwrap_or_default();
        out.push(LspCodeAction {
            title: title.to_string(),
            kind,
            is_preferred,
            edits,
        });
    }
    out
}

/// Parse `textDocument/references` (Location[]; LocationLink[] tolerated).
pub fn parse_references_result(result: &Value) -> Vec<LspLocation> {
    parse_definition_result(result)
}

/// Parse a `textDocument/rename` result into a flattened workspace edit.
pub fn parse_rename_result(result: &Value) -> Option<LspWorkspaceEdit> {
    if result.is_null() {
        return None;
    }
    let edits = collect_workspace_edits(result);
    if edits.is_empty() {
        return None;
    }
    Some(LspWorkspaceEdit { edits })
}

/// Parse `textDocument/formatting` (TextEdit[]).
pub fn parse_formatting_result(result: &Value) -> Vec<LspTextEdit> {
    let Some(items) = result.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|te| {
            let range = te.get("range").and_then(parse_range)?;
            let new_text = te.get("newText").and_then(Value::as_str)?.to_string();
            Some(LspTextEdit { range, new_text })
        })
        .collect()
}

/// Parse `textDocument/signatureHelp`, including both plain-string and
/// offset-array parameter labels.
pub fn parse_signature_help_result(result: &Value) -> Option<LspSignatureHelp> {
    if result.is_null() {
        return None;
    }
    let raw_signatures = result.get("signatures")?.as_array()?;
    let mut signatures = Vec::new();
    for sig in raw_signatures {
        let Some(label) = sig.get("label").and_then(Value::as_str) else {
            continue;
        };
        let documentation = sig
            .get("documentation")
            .map(markup_to_string)
            .filter(|text| !text.trim().is_empty());
        let parameters = sig
            .get("parameters")
            .and_then(Value::as_array)
            .map(|params| {
                params
                    .iter()
                    .filter_map(|param| match param.get("label") {
                        Some(Value::String(text)) => Some(text.clone()),
                        Some(Value::Array(bounds)) => {
                            let start = bounds.first().and_then(Value::as_u64)? as usize;
                            let end = bounds.get(1).and_then(Value::as_u64)? as usize;
                            label.get(start..end).map(ToOwned::to_owned)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        signatures.push(LspSignature {
            label: label.to_string(),
            documentation,
            parameters,
        });
    }
    if signatures.is_empty() {
        return None;
    }
    let active_signature = result
        .get("activeSignature")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(0)
        .min(signatures.len() - 1);
    let active_parameter = result
        .get("activeParameter")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(0);
    Some(LspSignatureHelp {
        signatures,
        active_signature,
        active_parameter,
    })
}

fn parse_document_symbol(value: &Value) -> Option<LspDocumentSymbol> {
    let name = value.get("name").and_then(Value::as_str)?.to_string();
    let kind = value.get("kind").and_then(Value::as_u64).unwrap_or(0);
    let detail = value
        .get("detail")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let range = value
        .get("range")
        .or_else(|| value.get("location").and_then(|loc| loc.get("range")))
        .and_then(parse_range);
    // `SymbolInformation` entries carry a flat `location` instead of ranges.
    let (range, selection_range) = match range {
        Some(range) => {
            let selection = value
                .get("selectionRange")
                .and_then(parse_range)
                .unwrap_or(range);
            (range, selection)
        }
        None => return None,
    };
    let children = value
        .get("children")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(parse_document_symbol).collect())
        .unwrap_or_default();
    Some(LspDocumentSymbol {
        name,
        kind,
        detail,
        range,
        selection_range,
        children,
    })
}

/// Parse `textDocument/documentSymbol` (hierarchical DocumentSymbol[] or flat
/// SymbolInformation[]).
pub fn parse_document_symbols_result(result: &Value) -> Vec<LspDocumentSymbol> {
    let Some(items) = result.as_array() else {
        return Vec::new();
    };
    items.iter().filter_map(parse_document_symbol).collect()
}

/// Parse `workspace/symbol` (SymbolInformation[] or WorkspaceSymbol[]).
pub fn parse_workspace_symbols_result(result: &Value) -> Vec<LspWorkspaceSymbol> {
    let Some(items) = result.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let name = item.get("name").and_then(Value::as_str)?.to_string();
            let kind = item.get("kind").and_then(Value::as_u64).unwrap_or(0);
            let container = item
                .get("containerName")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let location = item.get("location")?;
            let uri = location.get("uri").and_then(Value::as_str)?;
            let range = location.get("range").and_then(parse_range)?;
            Some(LspWorkspaceSymbol {
                name,
                kind,
                container,
                path: uri_to_path(uri),
                range,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

#[derive(Default)]
struct DiagnosticsStore {
    by_uri: HashMap<String, Vec<Diagnostic>>,
    generation: u64,
}

struct ClientShared {
    stdin: Mutex<ChildStdin>,
    pending: Mutex<HashMap<i64, mpsc::Sender<Value>>>,
    diagnostics: Arc<Mutex<DiagnosticsStore>>,
    doc_texts: Arc<Mutex<HashMap<String, String>>>,
    next_id: AtomicI64,
    alive: AtomicBool,
}

impl ClientShared {
    fn remember_text(&self, uri: &str, text: &str) {
        if let Ok(mut texts) = self.doc_texts.lock() {
            texts.insert(uri.to_string(), text.to_string());
        }
    }

    fn forget_text(&self, uri: &str) {
        if let Ok(mut texts) = self.doc_texts.lock() {
            texts.remove(uri);
        }
    }
}

/// One running language server process.
pub struct LspClient {
    shared: Arc<ClientShared>,
    child: Mutex<Child>,
    root: PathBuf,
    program: String,
}

impl LspClient {
    fn start(
        program: &str,
        args: &[String],
        root: &Path,
        diagnostics: Arc<Mutex<DiagnosticsStore>>,
        doc_texts: Arc<Mutex<HashMap<String, String>>>,
    ) -> io::Result<Arc<Self>> {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Keep language servers from flashing console windows.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("LSP stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("LSP stdout unavailable"))?;
        let shared = Arc::new(ClientShared {
            stdin: Mutex::new(stdin),
            pending: Mutex::new(HashMap::new()),
            diagnostics,
            doc_texts,
            next_id: AtomicI64::new(1),
            alive: AtomicBool::new(true),
        });
        let reader_shared = shared.clone();
        thread::Builder::new()
            .name("anuket-lsp-reader".to_string())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    match read_lsp_message(&mut reader) {
                        Ok(Some(message)) => handle_incoming(&reader_shared, message),
                        Ok(None) => break,
                        Err(_) => break,
                    }
                }
                reader_shared.alive.store(false, Ordering::SeqCst);
                if let Ok(mut pending) = reader_shared.pending.lock() {
                    pending.clear();
                }
            })?;
        Ok(Arc::new(Self {
            shared,
            child: Mutex::new(child),
            root: root.to_path_buf(),
            program: program.to_string(),
        }))
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn send(&self, message: &Value) -> io::Result<()> {
        let mut stdin = self
            .shared
            .stdin
            .lock()
            .map_err(|_| io::Error::other("LSP stdin poisoned"))?;
        write_lsp_message(&mut *stdin, message)
    }

    pub fn notify(&self, method: &str, params: Value) -> io::Result<()> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    pub fn request(&self, method: &str, params: Value, timeout: Duration) -> anyhow::Result<Value> {
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = mpsc::channel();
        {
            let mut pending = self
                .shared
                .pending
                .lock()
                .map_err(|_| anyhow::anyhow!("LSP pending map poisoned"))?;
            pending.insert(id, sender);
        }
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(err) = self.send(&message) {
            if let Ok(mut pending) = self.shared.pending.lock() {
                pending.remove(&id);
            }
            bail!("failed to send {method} to LSP: {err}");
        }
        match receiver.recv_timeout(timeout) {
            Ok(response) => {
                if let Some(error) = response.get("error") {
                    bail!("LSP {method} failed: {error}");
                }
                Ok(response.get("result").cloned().unwrap_or(Value::Null))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(mut pending) = self.shared.pending.lock() {
                    pending.remove(&id);
                }
                bail!("LSP {method} timed out after {} ms", timeout.as_millis());
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                bail!("LSP server exited before answering {method}");
            }
        }
    }

    /// Perform the `initialize` / `initialized` handshake.
    pub fn initialize(&self, timeout: Duration) -> anyhow::Result<()> {
        let root_uri = path_to_uri(&self.root);
        let root_name = self
            .root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("workspace");
        let params = json!({
            "processId": std::process::id(),
            "clientInfo": {
                "name": "anuket",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "rootUri": root_uri,
            "workspaceFolders": [{
                "uri": root_uri,
                "name": root_name,
            }],
            "capabilities": {
                "workspace": {
                    "configuration": false,
                    "workspaceFolders": true,
                },
                "textDocument": {
                    "synchronization": {
                        "dynamicRegistration": false,
                        "willSave": false,
                        "didSave": true,
                    },
                    "publishDiagnostics": {
                        "relatedInformation": false,
                    },
                    "hover": {
                        "contentFormat": ["markdown", "plaintext"],
                    },
                    "definition": {
                        "linkSupport": true,
                    },
                    "completion": {
                        "completionItem": {
                            "snippetSupport": false,
                            "documentationFormat": ["markdown", "plaintext"],
                        },
                    },
                },
            },
        });
        self.request("initialize", params, timeout)
            .context("initialize handshake failed")?;
        self.notify("initialized", json!({}))
            .context("sending initialized notification failed")?;
        Ok(())
    }

    pub fn did_open(
        &self,
        path: &Path,
        language_id: &str,
        version: i32,
        text: &str,
    ) -> io::Result<()> {
        let uri = path_to_uri(path);
        self.shared.remember_text(&uri, text);
        self.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": language_id,
                    "version": version,
                    "text": text,
                },
            }),
        )
    }

    pub fn did_change(&self, path: &Path, version: i32, text: &str) -> io::Result<()> {
        let uri = path_to_uri(path);
        self.shared.remember_text(&uri, text);
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{ "text": text }],
            }),
        )
    }

    pub fn did_close(&self, path: &Path) -> io::Result<()> {
        let uri = path_to_uri(path);
        self.shared.forget_text(&uri);
        self.notify(
            "textDocument/didClose",
            json!({ "textDocument": { "uri": uri } }),
        )
    }

    fn text_document_position(&self, path: &Path, line: u32, character: u32) -> Value {
        json!({
            "textDocument": { "uri": path_to_uri(path) },
            "position": { "line": line, "character": character },
        })
    }

    pub fn hover(&self, path: &Path, line: u32, character: u32, timeout: Duration) -> Option<LspHover> {
        let result = self
            .request(
                "textDocument/hover",
                self.text_document_position(path, line, character),
                timeout,
            )
            .ok()?;
        parse_hover_result(&result)
    }

    pub fn definition(&self, path: &Path, line: u32, character: u32, timeout: Duration) -> Vec<LspLocation> {
        self.request(
            "textDocument/definition",
            self.text_document_position(path, line, character),
            timeout,
        )
        .map(|result| parse_definition_result(&result))
        .unwrap_or_default()
    }

    pub fn code_actions(
        &self,
        path: &Path,
        line: u32,
        character: u32,
        timeout: Duration,
    ) -> Vec<LspCodeAction> {
        self.request(
            "textDocument/codeAction",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "range": {
                    "start": { "line": line, "character": character },
                    "end": { "line": line, "character": character },
                },
                "context": { "diagnostics": [] }
            }),
            timeout,
        )
        .map(|result| parse_code_action_result(&result))
        .unwrap_or_default()
    }

    pub fn completion(
        &self,
        path: &Path,
        line: u32,
        character: u32,
        timeout: Duration,
    ) -> Vec<LspCompletionItem> {
        self.request(
            "textDocument/completion",
            self.text_document_position(path, line, character),
            timeout,
        )
        .map(|result| parse_completion_result(&result))
        .unwrap_or_default()
    }

    pub fn references(
        &self,
        path: &Path,
        line: u32,
        character: u32,
        timeout: Duration,
    ) -> Vec<LspLocation> {
        self.request(
            "textDocument/references",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "position": { "line": line, "character": character },
                "context": { "includeDeclaration": true },
            }),
            timeout,
        )
        .map(|result| parse_references_result(&result))
        .unwrap_or_default()
    }

    pub fn rename(
        &self,
        path: &Path,
        line: u32,
        character: u32,
        new_name: &str,
        timeout: Duration,
    ) -> anyhow::Result<LspWorkspaceEdit> {
        let result = self.request(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "position": { "line": line, "character": character },
                "newName": new_name,
            }),
            timeout,
        )?;
        parse_rename_result(&result)
            .ok_or_else(|| anyhow::anyhow!("language server returned no rename edits"))
    }

    pub fn document_symbols(&self, path: &Path, timeout: Duration) -> Vec<LspDocumentSymbol> {
        self.request(
            "textDocument/documentSymbol",
            json!({ "textDocument": { "uri": path_to_uri(path) } }),
            timeout,
        )
        .map(|result| parse_document_symbols_result(&result))
        .unwrap_or_default()
    }

    pub fn workspace_symbols(&self, query: &str, timeout: Duration) -> Vec<LspWorkspaceSymbol> {
        self.request("workspace/symbol", json!({ "query": query }), timeout)
            .map(|result| parse_workspace_symbols_result(&result))
            .unwrap_or_default()
    }

    pub fn signature_help(
        &self,
        path: &Path,
        line: u32,
        character: u32,
        timeout: Duration,
    ) -> Option<LspSignatureHelp> {
        let result = self
            .request(
                "textDocument/signatureHelp",
                self.text_document_position(path, line, character),
                timeout,
            )
            .ok()?;
        parse_signature_help_result(&result)
    }

    pub fn formatting(&self, path: &Path, timeout: Duration) -> Vec<LspTextEdit> {
        self.request(
            "textDocument/formatting",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "options": { "tabSize": 4, "insertSpaces": true },
            }),
            timeout,
        )
        .map(|result| parse_formatting_result(&result))
        .unwrap_or_default()
    }

    /// Graceful `shutdown` / `exit`, then make sure the process is gone.
    pub fn shutdown(&self) {
        if self.shared.alive.swap(false, Ordering::SeqCst) {
            let _ = self.request("shutdown", Value::Null, Duration::from_millis(500));
            let _ = self.notify("exit", Value::Null);
        }
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn handle_incoming(shared: &ClientShared, message: Value) {
    if let Some(method) = message.get("method").and_then(|m| m.as_str()) {
        if let Some(id) = message.get("id").cloned() {
            // Server -> client request: answer with a neutral result so the
            // server never waits on us.
            let result = match method {
                "workspace/configuration" => {
                    let count = message
                        .get("params")
                        .and_then(|params| params.get("items"))
                        .and_then(|items| items.as_array())
                        .map(|items| items.len())
                        .unwrap_or(0);
                    Value::Array(vec![Value::Null; count])
                }
                "workspace/workspaceFolders" => Value::Array(Vec::new()),
                _ => Value::Null,
            };
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": result });
            if let Ok(mut stdin) = shared.stdin.lock() {
                let _ = write_lsp_message(&mut *stdin, &reply);
            }
        } else if method == "textDocument/publishDiagnostics" {
            if let Some(params) = message.get("params") {
                let uri = params
                    .get("uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let text = shared
                    .doc_texts
                    .lock()
                    .ok()
                    .and_then(|docs| docs.get(&uri).cloned());
                if let Some((_path, diagnostics)) = parse_publish_diagnostics(params, text.as_deref()) {
                    if let Ok(mut store) = shared.diagnostics.lock() {
                        if diagnostics.is_empty() {
                            store.by_uri.remove(&uri);
                        } else {
                            store.by_uri.insert(uri, diagnostics);
                        }
                        store.generation = store.generation.wrapping_add(1);
                    }
                }
            }
        }
        return;
    }
    if let Some(id) = message.get("id").and_then(|value| value.as_i64()) {
        if let Ok(mut pending) = shared.pending.lock() {
            if let Some(sender) = pending.remove(&id) {
                let _ = sender.send(message);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Manager
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct DocumentSync {
    path: PathBuf,
    language_id: String,
    version: i32,
    text: String,
}

#[derive(Default)]
struct ManagerState {
    clients: HashMap<String, Arc<LspClient>>,
    starting: HashSet<String>,
    unavailable: HashMap<String, String>,
    documents: HashMap<String, DocumentSync>,
}

struct ManagerInner {
    root: PathBuf,
    state: Mutex<ManagerState>,
    diagnostics: Arc<Mutex<DiagnosticsStore>>,
    doc_texts: Arc<Mutex<HashMap<String, String>>>,
}

impl ManagerInner {
    fn shutdown_all(&self) {
        let clients: Vec<Arc<LspClient>> = self
            .state
            .lock()
            .map(|mut state| {
                state.starting.clear();
                state.clients.drain().map(|(_, client)| client).collect()
            })
            .unwrap_or_default();
        for client in clients {
            client.shutdown();
        }
    }
}

impl Drop for ManagerInner {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}

/// Owns language-server clients for one workspace root.
///
/// Cheap to clone (shared inner state). Dropping the last clone shuts down
/// every running server.
#[derive(Clone)]
pub struct LspManager {
    inner: Arc<ManagerInner>,
}

impl LspManager {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            inner: Arc::new(ManagerInner {
                root: root.into(),
                state: Mutex::new(ManagerState::default()),
                diagnostics: Arc::new(Mutex::new(DiagnosticsStore::default())),
                doc_texts: Arc::new(Mutex::new(HashMap::new())),
            }),
        }
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// Monotonic counter bumped whenever diagnostics change.
    pub fn generation(&self) -> u64 {
        self.inner
            .diagnostics
            .lock()
            .map(|store| store.generation)
            .unwrap_or(0)
    }

    /// Latest diagnostics published for `path`.
    pub fn diagnostics_for(&self, path: &Path) -> Vec<Diagnostic> {
        let uri = path_to_uri(path);
        self.inner
            .diagnostics
            .lock()
            .map(|store| store.by_uri.get(&uri).cloned().unwrap_or_default())
            .unwrap_or_default()
    }

    pub fn status(&self, language_id: &str) -> LspStatus {
        let Some(launch) = launch_for_language(language_id) else {
            return LspStatus::NotConfigured;
        };
        let Ok(state) = self.inner.state.lock() else {
            return LspStatus::NotConfigured;
        };
        if state.clients.contains_key(language_id) {
            return LspStatus::Running {
                program: launch.program,
            };
        }
        if state.starting.contains(language_id) {
            return LspStatus::Starting {
                program: launch.program,
            };
        }
        if let Some(reason) = state.unavailable.get(language_id) {
            return LspStatus::Unavailable {
                reason: reason.clone(),
            };
        }
        LspStatus::NotConfigured
    }

    /// Start the language server for `language_id` in the background if it is
    /// not running yet.
    pub fn ensure_started(&self, language_id: &str) {
        let Some(launch) = launch_for_language(language_id) else {
            return;
        };
        let mut state = match self.inner.state.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        if state.clients.contains_key(language_id)
            || state.starting.contains(language_id)
            || state.unavailable.contains_key(language_id)
        {
            return;
        }
        if let Err(reason) = self.spawn_starter(language_id, &launch, &mut state) {
            state.unavailable.insert(language_id.to_string(), reason);
        }
    }

    fn spawn_starter(
        &self,
        language_id: &str,
        launch: &LspLaunch,
        state: &mut ManagerState,
    ) -> Result<(), String> {
        let resolved = find_executable(&launch.program).ok_or_else(|| {
            format!("`{}` was not found on PATH", launch.program)
        })?;
        let program = resolved.to_string_lossy().into_owned();
        let language = language_id.to_string();
        let args = launch.args.clone();
        let inner = self.inner.clone();
        state.starting.insert(language.clone());
        let thread_name = format!("anuket-lsp-{language}");
        let spawned = thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let started = match LspClient::start(
                    &program,
                    &args,
                    &inner.root,
                    inner.diagnostics.clone(),
                    inner.doc_texts.clone(),
                ) {
                    Ok(client) => match client.initialize(INIT_TIMEOUT) {
                        Ok(()) => Ok(client),
                        Err(err) => Err(format!("initialize failed: {err:#}")),
                    },
                    Err(err) => Err(format!("spawn failed: {err}")),
                };
                let mut state = match inner.state.lock() {
                    Ok(guard) => guard,
                    Err(_) => return,
                };
                state.starting.remove(&language);
                match started {
                    Ok(client) => {
                        let docs: Vec<DocumentSync> = state
                            .documents
                            .values()
                            .filter(|doc| doc.language_id == language)
                            .cloned()
                            .collect();
                        let mut open_error = None;
                        for doc in &docs {
                            if let Err(err) = client.did_open(
                                &doc.path,
                                &doc.language_id,
                                doc.version,
                                &doc.text,
                            ) {
                                open_error = Some(err.to_string());
                                break;
                            }
                        }
                        match open_error {
                            Some(err) => {
                                state
                                    .unavailable
                                    .insert(language, format!("failed to open documents: {err}"));
                            }
                            None => {
                                state.clients.insert(language, client);
                            }
                        }
                    }
                    Err(reason) => {
                        state.unavailable.insert(language, reason);
                    }
                }
            });
        if let Err(err) = spawned {
            state.starting.remove(language_id);
            return Err(format!("could not start LSP thread: {err}"));
        }
        Ok(())
    }

    /// Synchronise one document buffer with its language server. Starts the
    /// server in the background when necessary; a no-op when the text is
    /// unchanged or no server is configured for the language.
    pub fn sync_document(&self, path: &Path, language_id: &str, text: &str) {
        let Some(launch) = launch_for_language(language_id) else {
            return;
        };
        let uri = path_to_uri(path);
        let key = path.to_string_lossy().into_owned();
        if let Ok(mut texts) = self.inner.doc_texts.lock() {
            texts.insert(uri.clone(), text.to_string());
        }
        let mut state = match self.inner.state.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        if state.unavailable.contains_key(language_id) {
            return;
        }
        let existing = state.documents.get(&key).cloned();
        let changed = existing
            .as_ref()
            .map(|doc| doc.language_id != language_id || doc.text != text)
            .unwrap_or(true);
        if !changed {
            return;
        }
        let version = existing.as_ref().map(|doc| doc.version + 1).unwrap_or(1);
        let was_opened = existing
            .as_ref()
            .map(|doc| doc.language_id == language_id)
            .unwrap_or(false);
        let document = DocumentSync {
            path: path.to_path_buf(),
            language_id: language_id.to_string(),
            version,
            text: text.to_string(),
        };
        if let Some(client) = state.clients.get(language_id).cloned() {
            let result = if was_opened {
                client.did_change(path, version, text)
            } else {
                client.did_open(path, language_id, version, text)
            };
            if result.is_ok() {
                state.documents.insert(key, document);
            }
            return;
        }
        state.documents.insert(key, document);
        if state.starting.contains(language_id) {
            return;
        }
        if let Err(reason) = self.spawn_starter(language_id, &launch, &mut state) {
            state.unavailable.insert(language_id.to_string(), reason);
        }
    }

    /// Stop syncing `path`: sends `didClose` and drops its diagnostics.
    pub fn close_document(&self, path: &Path) {
        let key = path.to_string_lossy().into_owned();
        let uri = path_to_uri(path);
        let (removed, client) = {
            let Ok(mut state) = self.inner.state.lock() else {
                return;
            };
            let removed = state.documents.remove(&key);
            let client = removed
                .as_ref()
                .and_then(|doc| state.clients.get(&doc.language_id).cloned());
            (removed, client)
        };
        let Some(doc) = removed else {
            return;
        };
        if let Some(client) = client {
            let _ = client.did_close(&doc.path);
        }
        if let Ok(mut texts) = self.inner.doc_texts.lock() {
            texts.remove(&uri);
        }
        if let Ok(mut store) = self.inner.diagnostics.lock() {
            if store.by_uri.remove(&uri).is_some() {
                store.generation = store.generation.wrapping_add(1);
            }
        }
    }

    /// Close every tracked document that is not in `keep`.
    pub fn retain_documents(&self, keep: &[PathBuf]) {
        let keep_keys: HashSet<String> = keep
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let stale: Vec<PathBuf> = {
            let Ok(state) = self.inner.state.lock() else {
                return;
            };
            state
                .documents
                .iter()
                .filter(|(key, _)| !keep_keys.contains(*key))
                .map(|(_, doc)| doc.path.clone())
                .collect()
        };
        for path in stale {
            self.close_document(&path);
        }
    }

    fn client_for(&self, language_id: &str) -> Option<Arc<LspClient>> {
        self.inner
            .state
            .lock()
            .ok()
            .and_then(|state| state.clients.get(language_id).cloned())
    }

    pub fn hover(&self, path: &Path, language_id: &str, line: u32, character: u32) -> Option<LspHover> {
        let client = self.client_for(language_id)?;
        client.hover(path, line, character, REQUEST_TIMEOUT)
    }

    pub fn definition(&self, path: &Path, language_id: &str, line: u32, character: u32) -> Vec<LspLocation> {
        let Some(client) = self.client_for(language_id) else {
            return Vec::new();
        };
        client.definition(path, line, character, REQUEST_TIMEOUT)
    }

    pub fn completion(
        &self,
        path: &Path,
        language_id: &str,
        line: u32,
        character: u32,
    ) -> Vec<LspCompletionItem> {
        let Some(client) = self.client_for(language_id) else {
            return Vec::new();
        };
        client.completion(path, line, character, REQUEST_TIMEOUT)
    }

    pub fn code_actions(
        &self,
        path: &Path,
        language_id: &str,
        line: u32,
        character: u32,
    ) -> Vec<LspCodeAction> {
        let Some(client) = self.client_for(language_id) else {
            return Vec::new();
        };
        client.code_actions(path, line, character, REQUEST_TIMEOUT)
    }

    pub fn references(
        &self,
        path: &Path,
        language_id: &str,
        line: u32,
        character: u32,
    ) -> Vec<LspLocation> {
        let Some(client) = self.client_for(language_id) else {
            return Vec::new();
        };
        client.references(path, line, character, REQUEST_TIMEOUT)
    }

    pub fn rename(
        &self,
        path: &Path,
        language_id: &str,
        line: u32,
        character: u32,
        new_name: &str,
    ) -> anyhow::Result<LspWorkspaceEdit> {
        let client = self
            .client_for(language_id)
            .ok_or_else(|| anyhow::anyhow!("no language server is running for {language_id}"))?;
        client.rename(path, line, character, new_name, REQUEST_TIMEOUT)
    }

    pub fn document_symbols(
        &self,
        path: &Path,
        language_id: &str,
    ) -> Vec<LspDocumentSymbol> {
        let Some(client) = self.client_for(language_id) else {
            return Vec::new();
        };
        client.document_symbols(path, REQUEST_TIMEOUT)
    }

    pub fn workspace_symbols(&self, language_id: &str, query: &str) -> Vec<LspWorkspaceSymbol> {
        let Some(client) = self.client_for(language_id) else {
            return Vec::new();
        };
        client.workspace_symbols(query, REQUEST_TIMEOUT)
    }

    pub fn signature_help(
        &self,
        path: &Path,
        language_id: &str,
        line: u32,
        character: u32,
    ) -> Option<LspSignatureHelp> {
        let client = self.client_for(language_id)?;
        client.signature_help(path, line, character, REQUEST_TIMEOUT)
    }

    pub fn formatting(&self, path: &Path, language_id: &str) -> Vec<LspTextEdit> {
        let Some(client) = self.client_for(language_id) else {
            return Vec::new();
        };
        client.formatting(path, REQUEST_TIMEOUT)
    }

    /// Ask every running server to shut down and kill remaining processes.
    pub fn shutdown_all(&self) {
        self.inner.shutdown_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn framing_round_trips_json_rpc_messages() {
        let message = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "initialize",
            "params": { "rootUri": "file:///tmp/project" },
        });
        let encoded = encode_lsp_message(&message).expect("encode");
        let text = String::from_utf8(encoded.clone()).expect("utf8");
        assert!(text.starts_with("Content-Length: "));
        let mut reader = Cursor::new(encoded);
        let decoded = read_lsp_message(&mut reader).expect("read").expect("message");
        assert_eq!(decoded, message);
        assert!(read_lsp_message(&mut reader).expect("eof").is_none());
    }

    #[test]
    fn framing_accepts_extra_headers_and_multiple_messages() {
        let body_one = json!({"jsonrpc": "2.0", "id": 1, "result": null});
        let body_two = json!({"jsonrpc": "2.0", "method": "initialized", "params": {}});
        let raw_one = serde_json::to_vec(&body_one).unwrap();
        let raw_two = serde_json::to_vec(&body_two).unwrap();
        let mut buffer = Vec::new();
        write!(
            buffer,
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n",
            raw_one.len()
        )
        .unwrap();
        buffer.extend_from_slice(&raw_one);
        write!(buffer, "Content-Length: {}\r\n\r\n", raw_two.len()).unwrap();
        buffer.extend_from_slice(&raw_two);
        let mut reader = Cursor::new(buffer);
        assert_eq!(read_lsp_message(&mut reader).unwrap(), Some(body_one));
        assert_eq!(read_lsp_message(&mut reader).unwrap(), Some(body_two));
        assert_eq!(read_lsp_message(&mut reader).unwrap(), None);
    }

    #[test]
    fn uri_round_trips_paths_with_spaces_and_unicode() {
        let path = std::env::temp_dir().join("anuket lsp caf\u{e9}.rs");
        let uri = path_to_uri(&path);
        assert!(uri.starts_with("file://"), "{uri}");
        assert!(uri.contains("%20"), "{uri}");
        assert!(uri.contains("caf%C3%A9.rs"), "{uri}");
        let back = PathBuf::from(uri_to_path(&uri));
        assert_eq!(back, path);
    }

    #[cfg(windows)]
    #[test]
    fn windows_drive_paths_become_file_uris() {
        let uri = path_to_uri(Path::new(r"C:\work\anuket\src\main.rs"));
        assert_eq!(uri, "file:///C:/work/anuket/src/main.rs");
        assert_eq!(uri_to_path(&uri), r"C:\work\anuket\src\main.rs");
    }

    #[test]
    fn publish_diagnostics_maps_severity_and_utf16_columns() {
        let text = "let s = \"\u{1f600}\"; let x = 1;\n";
        let params = json!({
            "uri": "file:///tmp/project/src/main.rs",
            "diagnostics": [{
                "range": {
                    "start": { "line": 0, "character": 12 },
                    "end": { "line": 0, "character": 13 },
                },
                "severity": 2,
                "code": 42,
                "source": "rust-analyzer",
                "message": "unused variable: `x`\nsecond line",
            }],
        });
        let (path, diagnostics) =
            parse_publish_diagnostics(&params, Some(text)).expect("parsed diagnostics");
        assert!(path.ends_with("main.rs"), "{path}");
        assert_eq!(diagnostics.len(), 1);
        let diagnostic = &diagnostics[0];
        // The emoji is one scalar value but two UTF-16 code units.
        assert_eq!(diagnostic.line, 1);
        assert_eq!(diagnostic.col, 11);
        assert_eq!(diagnostic.end_col, 12);
        assert_eq!(diagnostic.severity, DiagnosticSeverity::Warning);
        assert_eq!(diagnostic.source, "rust-analyzer");
        assert_eq!(diagnostic.code.as_deref(), Some("42"));
        assert_eq!(diagnostic.message, "unused variable: `x`");

        // Without the buffer text the UTF-16 column is passed through.
        let (_, raw) = parse_publish_diagnostics(&params, None).expect("parsed");
        assert_eq!(raw[0].col, 12);
    }

    #[test]
    fn publish_diagnostics_with_empty_list_clears_document() {
        let params = json!({
            "uri": "file:///tmp/project/src/lib.rs",
            "diagnostics": [],
        });
        let (path, diagnostics) = parse_publish_diagnostics(&params, None).expect("parsed");
        assert!(path.ends_with("lib.rs"), "{path}");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn hover_definition_and_completion_payloads_are_parsed() {
        let hover = json!({
            "contents": { "kind": "markdown", "value": "```rust\nfn main()\n```" },
            "range": {
                "start": { "line": 1, "character": 0 },
                "end": { "line": 1, "character": 3 },
            },
        });
        let parsed = parse_hover_result(&hover).expect("hover");
        assert!(parsed.contents.contains("fn main()"));
        assert_eq!(parsed.range.unwrap().start.line, 1);
        assert!(parse_hover_result(&Value::Null).is_none());

        let definition = json!([
            {
                "uri": "file:///tmp/project/src/lib.rs",
                "range": {
                    "start": { "line": 4, "character": 2 },
                    "end": { "line": 4, "character": 9 },
                },
            }
        ]);
        let locations = parse_definition_result(&definition);
        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].range.start.line, 4);
        assert!(locations[0].path.ends_with("lib.rs"));

        let links = json!([{
            "targetUri": "file:///tmp/project/src/other.rs",
            "targetRange": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 2, "character": 0 },
            },
            "targetSelectionRange": {
                "start": { "line": 1, "character": 7 },
                "end": { "line": 1, "character": 12 },
            },
        }]);
        let locations = parse_definition_result(&links);
        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].range.start.character, 7);
        assert!(locations[0].path.ends_with("other.rs"));

        let completion = json!({
            "isIncomplete": false,
            "items": [
                { "label": "len", "kind": 2, "detail": "pub fn len(&self) -> usize", "sortText": "1" },
                {
                    "label": "push",
                    "kind": 2,
                    "textEdit": { "newText": "push(${1:value})" },
                    "documentation": { "kind": "markdown", "value": "Appends an element." }
                }
            ],
        });
        let items = parse_completion_result(&completion);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].label, "len");
        assert_eq!(items[0].insert_text, "len");
        assert_eq!(items[1].insert_text, "push(${1:value})");
        assert_eq!(items[1].documentation.as_deref(), Some("Appends an element."));
    }

    #[test]
    fn launch_table_covers_common_languages() {
        let rust = launch_for_language("rust").expect("rust launch");
        assert_eq!(rust.program, "rust-analyzer");
        assert!(rust.args.is_empty());

        let typescript = launch_for_language("typescript").expect("ts launch");
        assert_eq!(typescript.program, "typescript-language-server");
        assert_eq!(typescript.args, vec!["--stdio".to_string()]);

        let python = launch_for_language("python").expect("python launch");
        assert_eq!(python.program, "pyright-langserver");
        assert_eq!(python.args, vec!["--stdio".to_string()]);

        let shell = launch_for_language("shell").expect("shell launch");
        assert_eq!(shell.program, "bash-language-server");
        assert_eq!(shell.args, vec!["start".to_string()]);

        assert!(launch_for_language("sql").is_none());
        assert!(launch_for_language("unknown-language").is_none());
    }

    #[test]
    fn references_rename_and_formatting_payloads_are_parsed() {
        let refs = json!([
            {
                "uri": "file:///tmp/project/src/main.rs",
                "range": {
                    "start": { "line": 2, "character": 4 },
                    "end": { "line": 2, "character": 7 },
                },
            }
        ]);
        let locations = parse_references_result(&refs);
        assert_eq!(locations.len(), 1);
        assert!(locations[0].path.ends_with("main.rs"));
        assert_eq!(locations[0].range.start.line, 2);

        let rename = json!({
            "changes": {
                "file:///tmp/project/src/main.rs": [
                    {
                        "range": {
                            "start": { "line": 2, "character": 4 },
                            "end": { "line": 2, "character": 7 },
                        },
                        "newText": "total",
                    }
                ]
            },
            "documentChanges": null,
        });
        let edit = parse_rename_result(&rename).expect("rename edit");
        assert_eq!(edit.edits.len(), 1);
        assert_eq!(edit.edits[0].0, "file:///tmp/project/src/main.rs");
        assert_eq!(edit.edits[0].2, "total");
        assert!(parse_rename_result(&Value::Null).is_none());
        assert!(parse_rename_result(&json!({ "changes": {} })).is_none());

        let formatting = json!([
            {
                "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": 0, "character": 3 },
                },
                "newText": "fn ",
            }
        ]);
        let edits = parse_formatting_result(&formatting);
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].new_text, "fn ");
        assert_eq!(edits[0].range.end.character, 3);
    }

    #[test]
    fn document_and_workspace_symbols_are_parsed() {
        let document = json!([
            {
                "name": "main",
                "kind": 12,
                "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": 10, "character": 1 },
                },
                "selectionRange": {
                    "start": { "line": 0, "character": 3 },
                    "end": { "line": 0, "character": 7 },
                },
                "children": [
                    {
                        "name": "helper",
                        "kind": 12,
                        "range": {
                            "start": { "line": 2, "character": 4 },
                            "end": { "line": 5, "character": 5 },
                        },
                        "selectionRange": {
                            "start": { "line": 2, "character": 8 },
                            "end": { "line": 2, "character": 14 },
                        },
                    }
                ],
            },
            {
                "name": "flat_constant",
                "kind": 14,
                "location": {
                    "uri": "file:///tmp/project/src/lib.rs",
                    "range": {
                        "start": { "line": 4, "character": 0 },
                        "end": { "line": 4, "character": 12 },
                    },
                },
            }
        ]);
        let parsed = parse_document_symbols_result(&document);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "main");
        assert_eq!(parsed[0].selection_range.start.character, 3);
        assert_eq!(parsed[0].children.len(), 1);
        assert_eq!(parsed[0].children[0].name, "helper");
        assert_eq!(parsed[1].name, "flat_constant");
        assert_eq!(parsed[1].selection_range.start.line, 4);

        let workspace = json!([
            {
                "name": "GraphNode",
                "kind": 23,
                "containerName": "anuket_ui",
                "location": {
                    "uri": "file:///tmp/project/src/graph.rs",
                    "range": {
                        "start": { "line": 12, "character": 0 },
                        "end": { "line": 12, "character": 9 },
                    },
                },
            }
        ]);
        let symbols = parse_workspace_symbols_result(&workspace);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, "GraphNode");
        assert_eq!(symbols[0].container.as_deref(), Some("anuket_ui"));
        assert!(symbols[0].path.ends_with("graph.rs"));
    }

    #[test]
    fn signature_help_handles_string_and_offset_parameter_labels() {
        let result = json!({
            "signatures": [
                {
                    "label": "fn insert(index: usize, value: T)",
                    "documentation": { "kind": "markdown", "value": "Inserts at `index`." },
                    "parameters": [
                        { "label": "index: usize" },
                        { "label": [24, 32] }
                    ]
                },
                {
                    "label": "fn insert(value: T)",
                    "parameters": [ { "label": "value: T" } ]
                }
            ],
            "activeSignature": 0,
            "activeParameter": 1,
        });
        let help = parse_signature_help_result(&result).expect("signature help");
        assert_eq!(help.signatures.len(), 2);
        assert_eq!(help.active_signature, 0);
        assert_eq!(help.active_parameter, 1);
        assert_eq!(help.signatures[0].parameters[0], "index: usize");
        assert_eq!(help.signatures[0].parameters[1], "value: T");
        assert_eq!(
            help.signatures[0].documentation.as_deref(),
            Some("Inserts at `index`.")
        );

        // Out-of-range activeSignature is clamped, empty/null results yield None.
        let clamped = json!({
            "signatures": [{ "label": "f(x: i32)", "parameters": [] }],
            "activeSignature": 9,
            "activeParameter": 0
        });
        assert_eq!(parse_signature_help_result(&clamped).unwrap().active_signature, 0);
        assert!(parse_signature_help_result(&Value::Null).is_none());
        assert!(parse_signature_help_result(&json!({ "signatures": [] })).is_none());
    }

    #[test]
    fn manager_starts_idle_and_tracks_generation() {
        let root = std::env::temp_dir().join("anuket-lsp-manager-test");
        let manager = LspManager::new(&root);
        assert_eq!(manager.root(), root.as_path());
        assert_eq!(manager.generation(), 0);
        assert_eq!(manager.status("rust"), LspStatus::NotConfigured);
        assert!(manager.diagnostics_for(&root.join("src/main.rs")).is_empty());
        let cloned = manager.clone();
        manager.shutdown_all();
        drop(cloned);
    }
}

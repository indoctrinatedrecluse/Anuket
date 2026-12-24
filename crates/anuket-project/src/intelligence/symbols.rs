//! File walking and symbol extraction.
//!
//! Rust files are parsed with the native tree-sitter grammar exposed by
//! `anuket-editor` (`native-editor` feature). Other languages use a lexical
//! declaration scanner that tracks brace or indentation scopes. Extraction is
//! bounded and deterministic (sorted walk, stable ids).

use std::fs;
use std::path::Path;

use anuket_editor::syntax::{self, OutlineSymbol};

use super::{IndexedDocument, ProjectSymbol, SymbolKind};

pub(crate) const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
    ".idea",
    ".next",
    ".cache",
    ".qoder",
    ".anuket",
    "out",
    "vendor",
    "coverage",
    ".tox",
];
pub(crate) const MAX_FILES: usize = 4_000;
pub(crate) const MAX_FILE_BYTES: u64 = 1_048_576;
const MAX_TOTAL_BYTES: usize = 48 * 1024 * 1024;
pub(crate) const MAX_DEPTH: usize = 16;

/// One collected source file before it becomes an [`IndexedDocument`].
pub struct SourceFile {
    pub relative: String,
    pub language: String,
    pub is_code: bool,
    pub is_doc: bool,
    pub text: String,
    pub lines: Vec<String>,
}

impl SourceFile {
    pub fn into_document(self) -> IndexedDocument {
        IndexedDocument {
            relative: self.relative,
            language: self.language,
            is_code: self.is_code,
            is_doc: self.is_doc,
            text: self.text,
            lines: self.lines,
        }
    }
}

/// Walk `root` collecting supported files, skipping VCS/build directories.
pub fn collect_source_files(root: &Path) -> Vec<SourceFile> {
    let mut files: Vec<SourceFile> = Vec::new();
    let mut total = 0usize;
    walk(root, root, 0, &mut files, &mut total);
    files.sort_by(|a, b| a.relative.cmp(&b.relative));
    files
}

fn walk(root: &Path, dir: &Path, depth: usize, files: &mut Vec<SourceFile>, total: &mut usize) {
    if depth > MAX_DEPTH || files.len() >= MAX_FILES {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = read_dir.filter_map(|entry| entry.ok()).collect();
    items.sort_by_key(|entry| {
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        (
            !is_dir,
            entry.file_name().to_string_lossy().to_ascii_lowercase(),
        )
    });
    for item in items {
        if files.len() >= MAX_FILES {
            break;
        }
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = item.path();
        let Ok(ft) = item.file_type() else {
            continue;
        };
        if ft.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            walk(root, &path, depth + 1, files, total);
        } else if ft.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let Some((language, is_code, is_doc)) = language_for_ext(&ext) else {
                continue;
            };
            let Ok(metadata) = item.metadata() else {
                continue;
            };
            let len = metadata.len();
            if len > MAX_FILE_BYTES {
                continue;
            }
            let len_usize = len as usize;
            if *total + len_usize > MAX_TOTAL_BYTES {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let lines: Vec<String> = text.lines().map(ToOwned::to_owned).collect();
            *total += len_usize;
            files.push(SourceFile {
                relative,
                language: language.to_string(),
                is_code,
                is_doc,
                text,
                lines,
            });
        }
    }
}

/// Read one supported source file directly for incremental index updates.
///
/// Mirrors the walk's guards (hidden entries, skipped directories, extension
/// filter and size cap) so a delta refresh never admits a file that a full
/// build would skip, and rejects absolute or parent-traversing paths.
pub fn read_source_file(root: &Path, relative: &str) -> Option<SourceFile> {
    let rel = relative.replace('\\', "/");
    let mut rel_ref = rel.as_str();
    while let Some(stripped) = rel_ref.strip_prefix("./") {
        rel_ref = stripped;
    }
    let rel = rel_ref;
    if rel.is_empty() || rel.starts_with('/') || Path::new(rel).is_absolute() {
        return None;
    }
    let segments: Vec<&str> = rel.split('/').collect();
    for (idx, part) in segments.iter().enumerate() {
        let is_file = idx + 1 == segments.len();
        if part.is_empty() || *part == "." || *part == ".." || part.starts_with('.') {
            return None;
        }
        if !is_file && SKIP_DIRS.contains(part) {
            return None;
        }
    }
    let file_name = *segments.last()?;
    let ext = file_name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())?;
    let (language, is_code, is_doc) = language_for_ext(&ext)?;
    let path = root.join(rel);
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let text = fs::read_to_string(&path).ok()?;
    let lines: Vec<String> = text.lines().map(ToOwned::to_owned).collect();
    Some(SourceFile {
        relative: rel.to_string(),
        language: language.to_string(),
        is_code,
        is_doc,
        text,
        lines,
    })
}

/// Language metadata for a workspace-relative path: (language, is_code, is_doc).
pub fn language_for_relative(relative: &str) -> Option<(&'static str, bool, bool)> {
    let file_name = relative.rsplit('/').next().unwrap_or(relative);
    let ext = file_name
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext.is_empty() {
        return None;
    }
    language_for_ext(&ext)
}

pub(crate) fn language_for_ext(ext: &str) -> Option<(&'static str, bool, bool)> {
    Some(match ext {
        "rs" => ("rust", true, false),
        "ts" | "tsx" => ("typescript", true, false),
        "js" | "jsx" | "mjs" | "cjs" => ("javascript", true, false),
        "py" => ("python", true, false),
        "go" => ("go", true, false),
        "java" => ("java", true, false),
        "kt" | "kts" => ("kotlin", true, false),
        "cs" => ("csharp", true, false),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => ("cpp", true, false),
        "c" | "h" => ("c", true, false),
        "swift" => ("swift", true, false),
        "rb" => ("ruby", true, false),
        "php" => ("php", true, false),
        "lua" => ("lua", true, false),
        "sh" | "bash" | "zsh" | "ps1" => ("shell", true, false),
        "sql" => ("sql", true, false),
        "html" | "htm" => ("html", true, false),
        "css" | "scss" | "less" => ("css", true, false),
        "toml" => ("toml", false, false),
        "json" | "jsonc" => ("json", false, false),
        "yml" | "yaml" => ("yaml", false, false),
        "md" | "markdown" => ("markdown", false, true),
        "txt" | "rst" | "adoc" => ("text", false, true),
        "lock" | "cfg" | "ini" => ("text", false, false),
        _ => return None,
    })
}

/// Extract symbols from one source file.
pub fn extract_symbols(file: &SourceFile) -> Vec<ProjectSymbol> {
    if !file.is_code {
        return Vec::new();
    }
    match file.language.as_str() {
        "rust" => {
            let parsed = extract_rust(file);
            if !parsed.is_empty() {
                return parsed;
            }
            let mut out = Vec::new();
            extract_braced(file, &mut out);
            out.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.col.cmp(&b.col)));
            out
        }
        "python" => {
            let mut out = Vec::new();
            extract_python(file, &mut out);
            out
        }
        _ => {
            let mut out = Vec::new();
            extract_braced(file, &mut out);
            out.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.col.cmp(&b.col)));
            out
        }
    }
}

// ---------------------------------------------------------------------------
// Rust (tree-sitter)
// ---------------------------------------------------------------------------

fn extract_rust(file: &SourceFile) -> Vec<ProjectSymbol> {
    let snapshot = syntax::parse_rust(&file.text);
    if snapshot.outline.is_empty() {
        return Vec::new();
    }
    let path_is_test = is_test_path(&file.relative);
    let mut ids: Vec<String> = Vec::with_capacity(snapshot.outline.len());
    for item in &snapshot.outline {
        ids.push(super::symbol_id_for(
            &file.relative,
            item.line,
            item.col,
            &item.name,
        ));
    }
    let mut out: Vec<ProjectSymbol> = Vec::with_capacity(snapshot.outline.len());
    // (is_test, is_public) inherited flags per outline entry.
    let mut flags: Vec<(bool, bool)> = Vec::with_capacity(snapshot.outline.len());
    for (idx, item) in snapshot.outline.iter().enumerate() {
        let parent_id = item.parent.and_then(|p| ids.get(p).cloned());
        let parent_flags = item
            .parent
            .and_then(|p| flags.get(p).copied())
            .unwrap_or((false, false));
        let own_test = path_is_test || rust_test_attribute(&file.lines, item.line);
        let is_test = own_test || parent_flags.0;
        let own_public = item
            .detail
            .as_deref()
            .map(detail_is_public)
            .unwrap_or(false)
            || matches!(item.kind, syntax::SymbolKind::Trait);
        let is_public = own_public || parent_flags.1;
        flags.push((is_test, is_public));
        out.push(ProjectSymbol {
            id: ids[idx].clone(),
            name: item.name.clone(),
            qualified_name: rust_qualified_name(&snapshot.outline, idx),
            kind: map_outline_kind(item.kind),
            file: file.relative.clone(),
            line: item.line,
            end_line: item.end_line.max(item.line),
            col: item.col,
            detail: item.detail.clone(),
            parent: parent_id,
            language: file.language.clone(),
            is_test,
            is_public,
            doc: rust_doc_comment(&file.lines, item.line),
            source: "tree-sitter".to_string(),
        });
    }
    out
}

fn map_outline_kind(kind: syntax::SymbolKind) -> SymbolKind {
    match kind {
        syntax::SymbolKind::Function => SymbolKind::Function,
        syntax::SymbolKind::Method => SymbolKind::Method,
        syntax::SymbolKind::Struct => SymbolKind::Struct,
        syntax::SymbolKind::Enum => SymbolKind::Enum,
        syntax::SymbolKind::Variant => SymbolKind::Variant,
        syntax::SymbolKind::Trait => SymbolKind::Trait,
        syntax::SymbolKind::Impl => SymbolKind::Impl,
        syntax::SymbolKind::Module => SymbolKind::Module,
        syntax::SymbolKind::Const => SymbolKind::Const,
        syntax::SymbolKind::Static => SymbolKind::Static,
        syntax::SymbolKind::TypeAlias => SymbolKind::TypeAlias,
        syntax::SymbolKind::Macro => SymbolKind::Macro,
    }
}

fn detail_is_public(detail: &str) -> bool {
    detail.starts_with("pub ") || detail.starts_with("pub(")
}

fn rust_qualified_name(outline: &[OutlineSymbol], idx: usize) -> String {
    let Some(item) = outline.get(idx) else {
        return String::new();
    };
    let mut parts: Vec<&str> = vec![item.name.as_str()];
    let mut cursor = item.parent;
    let mut guard = 0usize;
    while let Some(parent_idx) = cursor {
        if guard > 64 {
            break;
        }
        guard += 1;
        let Some(parent) = outline.get(parent_idx) else {
            break;
        };
        parts.push(parent.name.as_str());
        cursor = parent.parent;
    }
    parts.reverse();
    parts.join("::")
}

fn rust_test_attribute(lines: &[String], line: usize) -> bool {
    if line <= 1 {
        return false;
    }
    let mut idx = line - 2;
    let mut steps = 0usize;
    loop {
        if steps >= 8 {
            break;
        }
        let Some(raw) = lines.get(idx) else {
            break;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with("///") || trimmed.starts_with("//!") {
            // keep scanning past doc comments and blank lines
        } else if trimmed.starts_with("#[") || trimmed.ends_with(")]") {
            if is_test_attribute_line(trimmed) {
                return true;
            }
        } else {
            break;
        }
        steps += 1;
        if idx == 0 {
            break;
        }
        idx -= 1;
    }
    false
}

fn is_test_attribute_line(attr: &str) -> bool {
    if !attr.starts_with("#[") {
        return false;
    }
    if attr.starts_with("#[cfg(") && attr.contains("test") {
        return true;
    }
    const MARKERS: &[&str] = &[
        "#[test",
        "#[tokio::test",
        "#[async_std::test",
        "#[rstest",
        "#[wasm_bindgen_test",
        "#[test_case",
        "#[proptest",
        "#[quickcheck",
    ];
    MARKERS.iter().any(|marker| attr.starts_with(marker))
        || (attr.contains("test") && attr.ends_with("::test]"))
}

fn rust_doc_comment(lines: &[String], line: usize) -> Option<String> {
    if line <= 1 {
        return None;
    }
    let mut idx = line - 2;
    let mut collected: Vec<&str> = Vec::new();
    let mut steps = 0usize;
    loop {
        if steps >= 16 {
            break;
        }
        let Some(raw) = lines.get(idx) else {
            break;
        };
        let trimmed = raw.trim();
        if let Some(rest) = trimmed
            .strip_prefix("///")
            .or_else(|| trimmed.strip_prefix("//!"))
        {
            let text = rest.trim();
            if !text.is_empty() {
                collected.push(text);
            }
        } else if trimmed.starts_with("#[") || trimmed.ends_with(")]") {
            // attribute between doc comment and item
        } else {
            break;
        }
        steps += 1;
        if idx == 0 {
            break;
        }
        idx -= 1;
    }
    if collected.is_empty() {
        return None;
    }
    collected.reverse();
    let joined = collected.join(" ");
    Some(super::search::truncate_chars(&joined, 400))
}

// ---------------------------------------------------------------------------
// Lexical extraction (non-Rust languages)
// ---------------------------------------------------------------------------

struct Decl {
    kind: SymbolKind,
    name: String,
    detail: String,
    public: bool,
    qualified_override: Option<String>,
}

fn extract_python(file: &SourceFile, out: &mut Vec<ProjectSymbol>) {
    struct Scope {
        indent: usize,
        index: usize,
    }
    let mut stack: Vec<Scope> = Vec::new();
    let path_test = is_test_path(&file.relative);
    for (i, raw) in file.lines.iter().enumerate() {
        let line_no = i + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('@') {
            continue;
        }
        let indent = indent_of(raw);
        while let Some(top) = stack.last() {
            if indent <= top.indent {
                stack.pop();
            } else {
                break;
            }
        }
        if let Some((mut kind, name)) = python_decl(trimmed) {
            for scope in &stack {
                out[scope.index].end_line = line_no;
            }
            let parent_idx = stack.last().map(|scope| scope.index);
            if let Some(parent) = parent_idx {
                if matches!(out[parent].kind, SymbolKind::Class)
                    && matches!(kind, SymbolKind::Function)
                {
                    kind = SymbolKind::Method;
                }
            }
            let parent_id = parent_idx.map(|p| out[p].id.clone());
            let parent_public = parent_idx.map(|p| out[p].is_public).unwrap_or(false);
            let qualified_name = match parent_idx {
                Some(p) => format!("{}.{}", out[p].qualified_name, name),
                None => name.clone(),
            };
            let col = raw
                .find(&name)
                .map(|byte| raw[..byte].chars().count())
                .unwrap_or(0);
            let id = super::symbol_id_for(&file.relative, line_no, col, &name);
            let is_test = path_test
                || name.starts_with("test_")
                || name == "test"
                || (matches!(kind, SymbolKind::Class) && name.starts_with("Test"));
            let detail = super::search::truncate_chars(trimmed, 88);
            out.push(ProjectSymbol {
                id,
                name: name.clone(),
                qualified_name,
                kind,
                file: file.relative.clone(),
                line: line_no,
                end_line: line_no,
                col,
                detail: Some(detail),
                parent: parent_id,
                language: file.language.clone(),
                is_test,
                is_public: !name.starts_with('_') || parent_public,
                doc: lexical_doc(&file.lines, line_no, &file.language),
                source: "lexical".to_string(),
            });
            let index = out.len() - 1;
            stack.push(Scope { indent, index });
        } else {
            for scope in &stack {
                out[scope.index].end_line = line_no;
            }
        }
    }
}

fn indent_of(raw: &str) -> usize {
    raw.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

fn python_decl(trimmed: &str) -> Option<(SymbolKind, String)> {
    let s = trimmed
        .strip_prefix("async ")
        .map(str::trim_start)
        .unwrap_or(trimmed);
    if let Some(rest) = s.strip_prefix("def ") {
        let name = ident_prefix(rest.trim_start());
        if !name.is_empty() {
            return Some((SymbolKind::Function, name));
        }
    }
    if let Some(rest) = s.strip_prefix("class ") {
        let name = ident_prefix(rest.trim_start());
        if !name.is_empty() {
            return Some((SymbolKind::Class, name));
        }
    }
    None
}

fn extract_braced(file: &SourceFile, out: &mut Vec<ProjectSymbol>) {
    struct OpenScope {
        index: usize,
        depth: usize,
    }
    let lang = file.language.as_str();
    let path_test = is_test_path(&file.relative);
    let mut stack: Vec<OpenScope> = Vec::new();
    let mut pending: Option<usize> = None;
    let mut depth: usize = 0;
    for (i, raw) in file.lines.iter().enumerate() {
        let line_no = i + 1;
        let code = strip_line_comment(raw, lang);
        let trimmed = code.trim();
        let is_comment_line =
            trimmed.starts_with('*') || trimmed.starts_with("/*") || trimmed.starts_with("*/");
        if !trimmed.is_empty() && !is_comment_line {
            let parent_kind = stack.last().map(|scope| out[scope.index].kind);
            if let Some(decl) = detect_decl(lang, trimmed, parent_kind) {
                pending = None;
                let parent_idx = stack.last().map(|scope| scope.index);
                let parent_id = parent_idx.map(|p| out[p].id.clone());
                let parent_public = parent_idx.map(|p| out[p].is_public).unwrap_or(false);
                let qualified_name = match decl.qualified_override {
                    Some(qualified) => qualified,
                    None => match parent_idx {
                        Some(p) => format!(
                            "{}{}{}",
                            out[p].qualified_name,
                            qualifier_sep(lang),
                            decl.name
                        ),
                        None => decl.name.clone(),
                    },
                };
                let col = raw
                    .find(&decl.name)
                    .map(|byte| raw[..byte].chars().count())
                    .unwrap_or(0);
                let id = super::symbol_id_for(&file.relative, line_no, col, &decl.name);
                let is_test = path_test || lexical_test_name(lang, &decl.kind, &decl.name);
                out.push(ProjectSymbol {
                    id,
                    name: decl.name,
                    qualified_name,
                    kind: decl.kind,
                    file: file.relative.clone(),
                    line: line_no,
                    end_line: line_no,
                    col,
                    detail: Some(decl.detail),
                    parent: parent_id,
                    language: file.language.clone(),
                    is_test,
                    is_public: decl.public || parent_public,
                    doc: lexical_doc(&file.lines, line_no, lang),
                    source: "lexical".to_string(),
                });
                let idx = out.len() - 1;
                if !trimmed.ends_with(';') && !trimmed.ends_with(',') {
                    pending = Some(idx);
                }
            }
        }
        if !trimmed.is_empty() && !is_comment_line {
            for ch in code.chars() {
                match ch {
                    '{' => {
                        depth += 1;
                        if let Some(idx) = pending.take() {
                            stack.push(OpenScope { index: idx, depth });
                        }
                    }
                    '}' => {
                        while let Some(top) = stack.last() {
                            if top.depth >= depth {
                                let top = stack.pop().expect("stack checked non-empty");
                                out[top.index].end_line = line_no;
                            } else {
                                break;
                            }
                        }
                        depth = depth.saturating_sub(1);
                    }
                    _ => {}
                }
            }
        }
    }
}

fn qualifier_sep(lang: &str) -> &'static str {
    if matches!(lang, "rust" | "cpp" | "c") {
        "::"
    } else {
        "."
    }
}

fn lexical_test_name(lang: &str, kind: &SymbolKind, name: &str) -> bool {
    match lang {
        "python" | "go" => {
            name.starts_with("test_")
                || name == "test"
                || (matches!(kind, SymbolKind::Class) && name.starts_with("Test"))
        }
        "javascript" | "typescript" => {
            matches!(kind, SymbolKind::Function | SymbolKind::Method)
                && (name.starts_with("test") || name.starts_with("it_"))
        }
        _ => false,
    }
}

fn detect_decl(lang: &str, trimmed: &str, parent_kind: Option<SymbolKind>) -> Option<Decl> {
    if trimmed.starts_with('@')
        || trimmed.starts_with('#')
        || trimmed.starts_with('[')
        || trimmed.starts_with('*')
        || trimmed.starts_with("/*")
    {
        return None;
    }
    match lang {
        "javascript" | "typescript" => detect_js_ts(trimmed, parent_kind),
        "go" => detect_go(trimmed),
        "rust" => detect_rust_lexical(trimmed, parent_kind),
        "ruby" => detect_ruby(trimmed),
        "python" => None,
        _ => detect_c_like(trimmed, parent_kind),
    }
}

fn detect_js_ts(trimmed: &str, parent_kind: Option<SymbolKind>) -> Option<Decl> {
    let detail = detail_of(trimmed);
    let mut s = trimmed;
    let mut public = false;
    loop {
        let before = s;
        let prefixes: &[(&str, bool)] = &[
            ("export ", true),
            ("default ", false),
            ("declare ", false),
            ("abstract ", false),
            ("async ", false),
            ("public ", true),
            ("private ", false),
            ("protected ", false),
            ("static ", false),
            ("readonly ", false),
            ("override ", false),
        ];
        for (prefix, is_public) in prefixes {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim_start();
                if *is_public {
                    public = true;
                }
            }
        }
        if s == before {
            break;
        }
    }
    if let Some(rest) = s.strip_prefix("const ") {
        if rest.trim_start().starts_with("enum ") {
            s = rest.trim_start();
        }
    }
    if let Some(name) = keyword_ident(s, "function") {
        return Some(Decl {
            kind: SymbolKind::Function,
            name,
            detail,
            public,
            qualified_override: None,
        });
    }
    if let Some(name) = keyword_ident(s, "class") {
        return Some(Decl {
            kind: SymbolKind::Class,
            name,
            detail,
            public,
            qualified_override: None,
        });
    }
    if let Some(name) = keyword_ident(s, "interface") {
        return Some(Decl {
            kind: SymbolKind::Interface,
            name,
            detail,
            public,
            qualified_override: None,
        });
    }
    if let Some(name) = keyword_ident(s, "namespace") {
        return Some(Decl {
            kind: SymbolKind::Namespace,
            name,
            detail,
            public,
            qualified_override: None,
        });
    }
    if let Some(name) = keyword_ident(s, "enum") {
        return Some(Decl {
            kind: SymbolKind::Enum,
            name,
            detail,
            public,
            qualified_override: None,
        });
    }
    if let Some(name) = keyword_ident(s, "type") {
        let rest = s.strip_prefix("type").unwrap_or("").trim_start();
        let after_name = rest.get(name.len()..).unwrap_or("").trim_start();
        if after_name.starts_with('=') || after_name.starts_with('<') {
            return Some(Decl {
                kind: SymbolKind::TypeAlias,
                name,
                detail,
                public,
                qualified_override: None,
            });
        }
    }
    // Arrow functions / function expressions assigned to a const.
    if let Some(rest) = s
        .strip_prefix("const ")
        .or_else(|| s.strip_prefix("let "))
        .or_else(|| s.strip_prefix("var "))
    {
        let rest = rest.trim_start();
        let name = ident_prefix(rest);
        if !name.is_empty() {
            let after = rest.get(name.len()..).unwrap_or("").trim_start();
            let rhs = if let Some(typed) = after.strip_prefix(':') {
                typed.find('=').map(|eq| typed[eq + 1..].trim_start())
            } else {
                after.strip_prefix('=').map(str::trim_start)
            };
            if let Some(rhs) = rhs {
                let before_arrow = rhs.split("=>").next().unwrap_or("");
                if rhs.starts_with("function")
                    || (rhs.contains("=>") && !before_arrow.contains(';'))
                {
                    return Some(Decl {
                        kind: SymbolKind::Function,
                        name,
                        detail,
                        public,
                        qualified_override: None,
                    });
                }
            }
        }
    }
    if matches!(
        parent_kind,
        Some(SymbolKind::Class | SymbolKind::Interface | SymbolKind::Namespace)
    ) {
        // Arrow class field: `name = (...) => {`
        if let Some(eq) = s.find('=') {
            if !s[eq..].starts_with("=>") {
                let lhs = s[..eq].trim().trim_end_matches('?');
                let name = ident_prefix(lhs);
                if !name.is_empty() && name.len() == lhs.len() {
                    let rhs = s[eq + 1..].trim_start();
                    if rhs.starts_with("function") || rhs.contains("=>") {
                        return Some(Decl {
                            kind: SymbolKind::Method,
                            name,
                            detail,
                            public,
                            qualified_override: None,
                        });
                    }
                }
            }
        }
        if let Some(name) = method_name_before_paren(s, parent_kind) {
            return Some(Decl {
                kind: SymbolKind::Method,
                name,
                detail,
                public,
                qualified_override: None,
            });
        }
    }
    None
}

fn method_name_before_paren(s: &str, parent_kind: Option<SymbolKind>) -> Option<String> {
    let paren = s.find('(')?;
    let prefix = s[..paren].trim_end().trim_end_matches('?');
    let name = trailing_ident(prefix);
    if name.is_empty() {
        return None;
    }
    const CONTROLS: &[&str] = &[
        "if", "for", "while", "switch", "catch", "return", "function", "typeof", "await", "new",
        "delete", "throw", "super", "import",
    ];
    if CONTROLS.contains(&name) {
        return None;
    }
    let before_name = &prefix[..prefix.len().saturating_sub(name.len())];
    if before_name.contains('=')
        || before_name.contains('.')
        || before_name.contains('!')
        || before_name.trim_end().ends_with("->")
        || before_name.trim_end().ends_with("::")
    {
        return None;
    }
    let is_interface = matches!(parent_kind, Some(SymbolKind::Interface));
    let looks_like_member =
        s.ends_with('{') || s.contains(") {") || s.ends_with(';') || is_interface;
    if !looks_like_member {
        return None;
    }
    Some(name.to_string())
}

fn detect_go(trimmed: &str) -> Option<Decl> {
    let detail = detail_of(trimmed);
    let public_name = |name: &str| {
        name.chars()
            .next()
            .map(|c| c.is_uppercase())
            .unwrap_or(false)
    };
    if let Some(rest) = trimmed.strip_prefix("func ") {
        let rest = rest.trim_start();
        if let Some(after_paren) = rest.strip_prefix('(') {
            if let Some(close) = after_paren.find(')') {
                let receiver = &after_paren[..close];
                let after = after_paren[close + 1..].trim_start();
                let name = ident_prefix(after);
                if !name.is_empty() {
                    let receiver_type = receiver_type_name(receiver);
                    let qualified = if receiver_type.is_empty() {
                        None
                    } else {
                        Some(format!("{receiver_type}.{name}"))
                    };
                    return Some(Decl {
                        kind: SymbolKind::Method,
                        public: public_name(&name),
                        qualified_override: qualified,
                        name,
                        detail,
                    });
                }
            }
        } else {
            let name = ident_prefix(rest);
            if !name.is_empty() {
                return Some(Decl {
                    kind: SymbolKind::Function,
                    public: public_name(&name),
                    qualified_override: None,
                    name,
                    detail,
                });
            }
        }
    }
    if let Some(rest) = trimmed.strip_prefix("type ") {
        let rest = rest.trim_start();
        let name = ident_prefix(rest);
        if !name.is_empty() {
            let after = rest.get(name.len()..).unwrap_or("").trim_start();
            let kind = if after.starts_with("struct") {
                SymbolKind::Struct
            } else if after.starts_with("interface") {
                SymbolKind::Interface
            } else {
                SymbolKind::TypeAlias
            };
            return Some(Decl {
                kind,
                public: public_name(&name),
                qualified_override: None,
                name,
                detail,
            });
        }
    }
    None
}

fn receiver_type_name(receiver: &str) -> String {
    let token = receiver.split_whitespace().last().unwrap_or("");
    let token = token.trim_start_matches('*').trim_start_matches('&');
    let token = token.rsplit('.').next().unwrap_or(token);
    let token = token.split('[').next().unwrap_or(token);
    ident_prefix(token)
}

fn detect_rust_lexical(trimmed: &str, parent_kind: Option<SymbolKind>) -> Option<Decl> {
    let detail = detail_of(trimmed);
    let mut s = trimmed;
    let mut public = false;
    loop {
        let before = s;
        let stripped = strip_rust_visibility(s);
        if stripped != s {
            public = true;
            s = stripped;
        }
        for prefix in ["default ", "async ", "unsafe "] {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim_start();
            }
        }
        if let Some(rest) = s.strip_prefix("const ") {
            if rest.trim_start().starts_with("fn ") {
                s = rest.trim_start();
            }
        }
        if s == before {
            break;
        }
    }
    let simple = |kind: SymbolKind, name: String, detail: String| Decl {
        kind,
        name,
        detail,
        public,
        qualified_override: None,
    };
    if let Some(rest) = s.strip_prefix("fn ") {
        let name = ident_prefix(rest.trim_start());
        if !name.is_empty() {
            let kind = if matches!(
                parent_kind,
                Some(SymbolKind::Impl | SymbolKind::Trait)
            ) {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            };
            return Some(simple(kind, name, detail));
        }
    }
    for (keyword, kind) in [
        ("struct ", SymbolKind::Struct),
        ("enum ", SymbolKind::Enum),
        ("trait ", SymbolKind::Trait),
        ("mod ", SymbolKind::Module),
        ("type ", SymbolKind::TypeAlias),
    ] {
        if let Some(rest) = s.strip_prefix(keyword) {
            let name = ident_prefix(rest.trim_start());
            if !name.is_empty() {
                return Some(simple(kind, name, detail));
            }
        }
    }
    if let Some(rest) = s.strip_prefix("static ") {
        let rest = rest.trim_start();
        let rest = rest.strip_prefix("mut ").unwrap_or(rest).trim_start();
        let name = ident_prefix(rest);
        if !name.is_empty() {
            return Some(simple(SymbolKind::Static, name, detail));
        }
    }
    if let Some(rest) = s.strip_prefix("macro_rules! ") {
        let name = ident_prefix(rest.trim_start());
        if !name.is_empty() {
            return Some(simple(SymbolKind::Macro, name, detail));
        }
    }
    if let Some(rest) = s.strip_prefix("impl") {
        let rest = rest.trim_start();
        let starts_ok = rest
            .chars()
            .next()
            .map(|c| c.is_whitespace() || c == '<' || c == '{')
            .unwrap_or(false);
        if starts_ok {
            let rest = if let Some(after) = rest.strip_prefix('<') {
                match after.find('>') {
                    Some(close) => after[close + 1..].trim_start(),
                    None => rest,
                }
            } else {
                rest
            };
            let name = if let Some(pos) = rest.find(" for ") {
                ident_prefix(rest[pos + 5..].trim_start())
            } else {
                ident_prefix(rest)
            };
            if !name.is_empty() {
                return Some(simple(SymbolKind::Impl, name, detail));
            }
        }
    }
    None
}

fn strip_rust_visibility(s: &str) -> &str {
    let Some(rest) = s.strip_prefix("pub") else {
        return s;
    };
    if rest.is_empty() {
        return rest;
    }
    let first = rest.chars().next();
    if first.map(|c| c.is_whitespace()).unwrap_or(false) {
        return rest.trim_start();
    }
    if let Some(inner) = rest.strip_prefix('(') {
        if let Some(close) = inner.find(')') {
            return inner[close + 1..].trim_start();
        }
    }
    s
}

fn detect_c_like(trimmed: &str, parent_kind: Option<SymbolKind>) -> Option<Decl> {
    let detail = detail_of(trimmed);
    let mut s = trimmed;
    let mut public = false;
    loop {
        let before = s;
        for prefix in [
            "public ",
            "private ",
            "protected ",
            "internal ",
            "static ",
            "final ",
            "abstract ",
            "sealed ",
            "open ",
            "data ",
            "override ",
            "suspend ",
            "inline ",
            "virtual ",
            "extern ",
            "partial ",
            "unsafe ",
            "readonly ",
            "export ",
            "friend ",
            "synchronized ",
        ] {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim_start();
                if prefix == "public " || prefix == "open " || prefix == "export " {
                    public = true;
                }
            }
        }
        if let Some(rest) = s.strip_prefix("public:") {
            s = rest.trim_start();
            public = true;
        }
        if s == before {
            break;
        }
    }
    if let Some(rest) = s.strip_prefix("fun ") {
        let rest = rest.trim_start();
        if let Some(paren) = rest.find('(') {
            let before_paren = rest[..paren].trim();
            if let Some(dot) = before_paren.rfind('.') {
                let name = ident_prefix(&before_paren[dot + 1..]);
                if !name.is_empty() {
                    return Some(Decl {
                        kind: SymbolKind::Method,
                        name,
                        detail,
                        public,
                        qualified_override: None,
                    });
                }
            }
        }
        let name = ident_prefix(rest);
        if !name.is_empty() {
            return Some(Decl {
                kind: SymbolKind::Function,
                name,
                detail,
                public,
                qualified_override: None,
            });
        }
    }
    if let Some(rest) = s.strip_prefix("func ") {
        let name = ident_prefix(rest.trim_start());
        if !name.is_empty() {
            return Some(Decl {
                kind: SymbolKind::Function,
                name,
                detail,
                public,
                qualified_override: None,
            });
        }
    }
    const TYPE_KEYWORDS: &[(&str, SymbolKind)] = &[
        ("class ", SymbolKind::Class),
        ("interface ", SymbolKind::Interface),
        ("enum ", SymbolKind::Enum),
        ("struct ", SymbolKind::Struct),
        ("trait ", SymbolKind::Trait),
        ("protocol ", SymbolKind::Interface),
        ("namespace ", SymbolKind::Namespace),
        ("object ", SymbolKind::Class),
        ("extension ", SymbolKind::Class),
        ("record ", SymbolKind::Struct),
    ];
    for (keyword, kind) in TYPE_KEYWORDS {
        if let Some(rest) = s.strip_prefix(keyword) {
            let rest = rest.trim_start();
            let rest = if *keyword == "enum " {
                rest.strip_prefix("class ").unwrap_or(rest).trim_start()
            } else {
                rest
            };
            let name = ident_prefix(rest);
            if !name.is_empty() {
                return Some(Decl {
                    kind: *kind,
                    name,
                    detail,
                    public,
                    qualified_override: None,
                });
            }
        }
    }
    if let Some(paren) = s.find('(') {
        let prefix = &s[..paren];
        let name = trailing_ident(prefix).to_string();
        if name.is_empty() {
            return None;
        }
        const CONTROLS: &[&str] = &[
            "if", "for", "while", "switch", "catch", "return", "sizeof", "typeof", "match",
            "else", "do", "try", "lock", "using", "with", "assert", "new", "delete", "throw",
            "await", "case", "when", "unless", "foreach",
        ];
        if CONTROLS.contains(&name.as_str()) {
            return None;
        }
        let before_name = &prefix[..prefix.len().saturating_sub(name.len())];
        let before_trimmed = before_name.trim_end();
        if before_name.contains('=') && !before_trimmed.ends_with("operator") {
            return None;
        }
        if before_trimmed.ends_with('.')
            || before_trimmed.ends_with("->")
            || before_trimmed.ends_with('!')
        {
            return None;
        }
        let ends_open = trimmed.ends_with('{') || trimmed.ends_with(')');
        if !ends_open {
            return None;
        }
        let kind = if matches!(
            parent_kind,
            Some(
                SymbolKind::Class
                    | SymbolKind::Struct
                    | SymbolKind::Interface
                    | SymbolKind::Trait
                    | SymbolKind::Impl
            )
        ) {
            SymbolKind::Method
        } else {
            SymbolKind::Function
        };
        return Some(Decl {
            kind,
            name,
            detail,
            public,
            qualified_override: None,
        });
    }
    None
}

fn detect_ruby(trimmed: &str) -> Option<Decl> {
    let detail = detail_of(trimmed);
    for (keyword, kind) in [
        ("def ", SymbolKind::Method),
        ("class ", SymbolKind::Class),
        ("module ", SymbolKind::Module),
    ] {
        if let Some(rest) = trimmed.strip_prefix(keyword) {
            let rest = rest.trim_start();
            let rest = if keyword == "def " {
                rest.strip_prefix("self.").unwrap_or(rest)
            } else {
                rest
            };
            let name = ident_prefix(rest);
            if !name.is_empty() {
                return Some(Decl {
                    kind,
                    name,
                    detail,
                    public: true,
                    qualified_override: None,
                });
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Lexical helpers
// ---------------------------------------------------------------------------

fn detail_of(trimmed: &str) -> String {
    super::search::truncate_chars(trimmed, 88)
}

fn ident_prefix(rest: &str) -> String {
    rest.chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .collect()
}

fn trailing_ident(text: &str) -> &str {
    let trimmed = text.trim_end();
    let start = trimmed
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '$')
        .last()
        .map(|(idx, _)| idx)
        .unwrap_or(trimmed.len());
    &trimmed[start..]
}

fn keyword_ident(s: &str, keyword: &str) -> Option<String> {
    let rest = s.strip_prefix(keyword)?;
    let ok = match rest.chars().next() {
        None => true,
        Some(c) => c.is_whitespace() || c == '*',
    };
    if !ok {
        return None;
    }
    let rest = rest.trim_start().trim_start_matches('*').trim_start();
    let name = ident_prefix(rest);
    if name.is_empty() { None } else { Some(name) }
}

fn strip_line_comment<'a>(line: &'a str, lang: &str) -> &'a str {
    let bytes = line.as_bytes();
    let hash_comment = matches!(lang, "python" | "ruby" | "shell");
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '/' if !in_single && !in_double => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    return &line[..i];
                }
            }
            '#' if hash_comment && !in_single && !in_double => return &line[..i],
            _ => {}
        }
        i += 1;
    }
    line
}

fn lexical_doc(lines: &[String], line: usize, lang: &str) -> Option<String> {
    if line <= 1 {
        return None;
    }
    let mut idx = line - 2;
    let mut collected: Vec<&str> = Vec::new();
    let mut steps = 0usize;
    loop {
        if steps >= 12 {
            break;
        }
        let Some(raw) = lines.get(idx) else {
            break;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            break;
        }
        if trimmed.starts_with('@') || trimmed.starts_with("#[") {
            // decorator / attribute: keep scanning upward
        } else if let Some(rest) = strip_comment_prefix(trimmed, lang) {
            let text = rest.trim();
            if !text.is_empty() {
                collected.push(text);
            }
        } else {
            break;
        }
        steps += 1;
        if idx == 0 {
            break;
        }
        idx -= 1;
    }
    if collected.is_empty() {
        return None;
    }
    collected.reverse();
    let joined = collected.join(" ");
    Some(super::search::truncate_chars(&joined, 400))
}

fn strip_comment_prefix<'a>(trimmed: &'a str, lang: &str) -> Option<&'a str> {
    if let Some(rest) = trimmed
        .strip_prefix("///")
        .or_else(|| trimmed.strip_prefix("//!"))
        .or_else(|| trimmed.strip_prefix("//"))
    {
        return Some(rest);
    }
    if matches!(lang, "python" | "ruby" | "shell") {
        if let Some(rest) = trimmed.strip_prefix('#') {
            return Some(rest);
        }
    }
    if let Some(rest) = trimmed
        .strip_prefix("/**")
        .or_else(|| trimmed.strip_prefix("/*"))
    {
        return Some(rest.trim_end_matches("*/"));
    }
    if let Some(rest) = trimmed.strip_prefix('*') {
        return Some(rest.trim_end_matches("*/"));
    }
    None
}

/// True when a path looks like test code (directory, file stem or naming
/// convention).
pub(crate) fn is_test_path(relative: &str) -> bool {
    let lower = relative.to_ascii_lowercase();
    let file_name = lower.rsplit('/').next().unwrap_or(&lower);
    let stem = file_name.split('.').next().unwrap_or(file_name);
    lower.split('/').any(|part| {
        matches!(
            part,
            "tests" | "test" | "__tests__" | "spec" | "specs" | "testing"
        )
    }) || matches!(stem, "test" | "tests" | "spec" | "specs")
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || stem.ends_with("_tests")
        || stem.ends_with("_spec")
        || lower.contains(".test.")
        || lower.contains(".spec.")
}

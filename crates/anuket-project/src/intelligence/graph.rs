//! Symbol and dependency graph construction plus symbol-centric queries.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{
    file_node, symbol_node, symbols, EdgeKind, IndexedDocument, ProjectEdge, ProjectIndex,
    ProjectSymbol, SymbolKind,
};

const MAX_EDGES: usize = 60_000;
const MAX_TARGETS_PER_NAME: usize = 6;
const MAX_RELATIONS: usize = 40;

/// Identifiers too generic to be useful as reference targets.
const STOPLIST: &[&str] = &[
    "self", "Self", "new", "main", "test", "tests", "default", "len", "iter", "map", "clone",
    "from", "into", "some", "none", "ok", "err", "vec", "string", "result", "option", "true",
    "false", "null", "void", "type", "name", "value", "file", "line", "path", "data", "text",
    "error", "init", "get", "set", "push", "pop", "next", "pub", "use", "mod", "fn", "let",
    "mut", "const", "static", "struct", "enum", "impl", "trait", "class", "function", "return",
    "import", "export", "package", "public", "private", "bool", "str", "usize", "u32", "u64",
    "i32", "i64", "f32", "f64",
];

struct EdgeSink {
    edges: Vec<ProjectEdge>,
    seen: HashSet<(String, String, EdgeKind)>,
}

impl EdgeSink {
    fn new() -> Self {
        Self {
            edges: Vec::new(),
            seen: HashSet::new(),
        }
    }

    fn add(
        &mut self,
        from: &str,
        to: &str,
        kind: EdgeKind,
        file: &str,
        line: Option<usize>,
    ) -> bool {
        if from == to || self.edges.len() >= MAX_EDGES {
            return false;
        }
        if self.seen.insert((from.to_string(), to.to_string(), kind)) {
            self.edges.push(ProjectEdge {
                from: from.to_string(),
                to: to.to_string(),
                kind,
                file: file.to_string(),
                line,
            });
            true
        } else {
            false
        }
    }
}

/// Build the graph edges for a set of documents and symbols.
pub fn build_edges(documents: &[IndexedDocument], symbols: &[ProjectSymbol]) -> Vec<ProjectEdge> {
    let mut sink = EdgeSink::new();
    for sym in symbols {
        if let Some(parent) = &sym.parent {
            sink.add(
                &symbol_node(parent),
                &symbol_node(&sym.id),
                EdgeKind::Contains,
                &sym.file,
                Some(sym.line),
            );
        }
        sink.add(
            &file_node(&sym.file),
            &symbol_node(&sym.id),
            EdgeKind::Defines,
            &sym.file,
            Some(sym.line),
        );
    }
    build_import_edges(documents, &mut sink);
    build_extends_edges(symbols, &mut sink);
    build_reference_edges(documents, symbols, &mut sink);
    sink.edges
}

// ---------------------------------------------------------------------------
// Imports / file dependencies
// ---------------------------------------------------------------------------

fn build_import_edges(documents: &[IndexedDocument], sink: &mut EdgeSink) {
    let all_files: HashSet<&str> = documents.iter().map(|doc| doc.relative.as_str()).collect();
    let rust_files: HashSet<&str> = documents
        .iter()
        .filter(|doc| doc.language == "rust")
        .map(|doc| doc.relative.as_str())
        .collect();
    let crate_dirs = rust_crate_src_dirs(documents);
    for doc in documents {
        if !doc.is_code {
            continue;
        }
        match doc.language.as_str() {
            "rust" => {
                for (line_idx, line) in doc.lines.iter().enumerate() {
                    let line_no = line_idx + 1;
                    let trimmed = line.trim();
                    let s = strip_rust_pub(trimmed);
                    if let Some(rest) = s.strip_prefix("mod ") {
                        if rest.contains(';') {
                            let name = rest.trim().trim_end_matches(';').trim();
                            if is_identifier(name) {
                                if let Some(target) = resolve_rust_mod(&doc.relative, name, &rust_files)
                                {
                                    if target != doc.relative {
                                        sink.add(
                                            &file_node(&doc.relative),
                                            &file_node(&target),
                                            EdgeKind::Imports,
                                            &doc.relative,
                                            Some(line_no),
                                        );
                                    }
                                }
                            }
                        }
                    } else if let Some(rest) = s.strip_prefix("use ") {
                        if let Some(target) =
                            resolve_rust_use(&doc.relative, rest, &rust_files, &crate_dirs)
                        {
                            if target != doc.relative {
                                sink.add(
                                    &file_node(&doc.relative),
                                    &file_node(&target),
                                    EdgeKind::Imports,
                                    &doc.relative,
                                    Some(line_no),
                                );
                            }
                        }
                    } else if let Some(rest) = s.strip_prefix("extern crate ") {
                        let name = rest.trim().trim_end_matches(';').trim();
                        if let Some(lib_file) = crate_dirs.get(name) {
                            if lib_file != &doc.relative {
                                sink.add(
                                    &file_node(&doc.relative),
                                    &file_node(lib_file),
                                    EdgeKind::Imports,
                                    &doc.relative,
                                    Some(line_no),
                                );
                            }
                        }
                    }
                }
            }
            "javascript" | "typescript" => {
                for (line_idx, line) in doc.lines.iter().enumerate() {
                    let line_no = line_idx + 1;
                    for spec in js_import_specifiers(line) {
                        if let Some(target) = resolve_js_import(&doc.relative, &spec, &all_files) {
                            if target != doc.relative {
                                sink.add(
                                    &file_node(&doc.relative),
                                    &file_node(&target),
                                    EdgeKind::Imports,
                                    &doc.relative,
                                    Some(line_no),
                                );
                            }
                        }
                    }
                }
            }
            "python" => {
                for (line_idx, line) in doc.lines.iter().enumerate() {
                    let line_no = line_idx + 1;
                    let trimmed = line.trim();
                    for (dots, module) in python_import_specs(trimmed) {
                        if let Some(target) =
                            resolve_python_import(&doc.relative, dots, &module, &all_files)
                        {
                            if target != doc.relative {
                                sink.add(
                                    &file_node(&doc.relative),
                                    &file_node(&target),
                                    EdgeKind::Imports,
                                    &doc.relative,
                                    Some(line_no),
                                );
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn strip_rust_pub(trimmed: &str) -> &str {
    let Some(rest) = trimmed.strip_prefix("pub") else {
        return trimmed;
    };
    if rest.is_empty() {
        return rest;
    }
    if rest
        .chars()
        .next()
        .map(|c| c.is_whitespace())
        .unwrap_or(false)
    {
        return rest.trim_start();
    }
    if let Some(inner) = rest.strip_prefix('(') {
        if let Some(close) = inner.find(')') {
            return inner[close + 1..].trim_start();
        }
    }
    trimmed
}

fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_')
}

fn join_path(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn rust_module_dir(file: &str) -> String {
    let (dir, name) = match file.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", file),
    };
    let stem = name.strip_suffix(".rs").unwrap_or(name);
    if matches!(stem, "lib" | "main" | "mod") {
        dir.to_string()
    } else {
        join_path(dir, stem)
    }
}

fn rust_src_dir(file: &str) -> String {
    let parts: Vec<&str> = file.split('/').collect();
    if let Some(pos) = parts.iter().rposition(|part| *part == "src") {
        return parts[..=pos].join("/");
    }
    file.rsplit_once('/')
        .map(|(dir, _)| dir.to_string())
        .unwrap_or_default()
}

fn rust_crate_src_dirs(documents: &[IndexedDocument]) -> HashMap<String, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    for doc in documents {
        if doc.language != "rust" {
            continue;
        }
        if let Some(prefix) = doc.relative.strip_suffix("/src/lib.rs") {
            let crate_name = prefix
                .rsplit('/')
                .next()
                .unwrap_or(prefix)
                .replace('-', "_");
            if !crate_name.is_empty() {
                map.insert(crate_name, doc.relative.clone());
            }
        }
    }
    map
}

fn resolve_rust_mod(from_file: &str, name: &str, files: &HashSet<&str>) -> Option<String> {
    let parent_dir = from_file.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let file_stem = from_file
        .rsplit('/')
        .next()
        .unwrap_or("")
        .strip_suffix(".rs")
        .unwrap_or("");
    let mut bases: Vec<String> = vec![parent_dir.to_string()];
    if !matches!(file_stem, "lib" | "main" | "mod") {
        bases.push(join_path(parent_dir, file_stem));
    }
    for base in bases {
        for candidate in [
            join_path(&base, &format!("{name}.rs")),
            join_path(&base, &format!("{name}/mod.rs")),
        ] {
            if files.contains(candidate.as_str()) {
                return Some(candidate);
            }
        }
    }
    None
}

fn resolve_rust_use(
    from_file: &str,
    use_text: &str,
    files: &HashSet<&str>,
    crate_dirs: &HashMap<String, String>,
) -> Option<String> {
    let mut path = use_text.trim().trim_end_matches(';').trim();
    if let Some(pos) = path.find(" as ") {
        path = &path[..pos];
    }
    if let Some(brace) = path.find('{') {
        path = path[..brace].trim_end_matches(':').trim();
    }
    let path = path.trim_start_matches("::");
    let segments: Vec<&str> = path
        .split("::")
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() {
        return None;
    }
    let first = segments[0];
    let (base_dir, rest): (String, &[&str]) = if first == "crate" {
        (rust_src_dir(from_file), &segments[1..])
    } else if first == "self" {
        (rust_module_dir(from_file), &segments[1..])
    } else if first == "super" {
        let mut dir = rust_module_dir(from_file);
        let mut idx = 0usize;
        while idx < segments.len() && segments[idx] == "super" {
            dir = dir.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
            idx += 1;
        }
        (dir, &segments[idx..])
    } else {
        let Some(lib_file) = crate_dirs.get(first) else {
            return None;
        };
        if segments.len() == 1 {
            return Some(lib_file.clone());
        }
        (rust_src_dir(lib_file), &segments[1..])
    };
    if rest.is_empty() {
        for candidate in [
            join_path(&base_dir, "lib.rs"),
            join_path(&base_dir, "mod.rs"),
        ] {
            if files.contains(candidate.as_str()) {
                return Some(candidate);
            }
        }
        return None;
    }
    for len in (1..=rest.len()).rev() {
        let module_path = rest[..len].join("/");
        for candidate in [
            join_path(&base_dir, &format!("{module_path}.rs")),
            join_path(&base_dir, &format!("{module_path}/mod.rs")),
        ] {
            if files.contains(candidate.as_str()) {
                return Some(candidate);
            }
        }
    }
    for candidate in [
        format!("{base_dir}.rs"),
        join_path(&base_dir, "mod.rs"),
        join_path(&base_dir, "lib.rs"),
    ] {
        if files.contains(candidate.as_str()) {
            return Some(candidate);
        }
    }
    if !matches!(first, "crate" | "self" | "super") {
        if let Some(lib_file) = crate_dirs.get(first) {
            return Some(lib_file.clone());
        }
    }
    None
}

fn quoted_strings(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\'' || c == '"' || c == '`' {
            let quote = c;
            let mut value = String::new();
            for next in chars.by_ref() {
                if next == quote {
                    break;
                }
                value.push(next);
            }
            out.push(value);
        }
    }
    out
}

fn js_import_specifiers(line: &str) -> Vec<String> {
    let mentions_import = line.contains("import ")
        || line.contains("import(")
        || line.contains("require(")
        || line.contains(" from ");
    if !mentions_import {
        return Vec::new();
    }
    quoted_strings(line)
        .into_iter()
        .filter(|spec| spec.starts_with('.') || spec.starts_with('/'))
        .collect()
}

fn normalize_relative(base_dir: &str, spec: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    if !spec.starts_with('/') && !base_dir.is_empty() {
        parts.extend(base_dir.split('/').filter(|part| !part.is_empty()));
    }
    for part in spec.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return None;
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn resolve_js_import(from_file: &str, spec: &str, files: &HashSet<&str>) -> Option<String> {
    let dir = from_file.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let base = normalize_relative(dir, spec)?;
    let suffixes = [
        "",
        ".ts",
        ".tsx",
        ".js",
        ".jsx",
        ".mjs",
        ".cjs",
        "/index.ts",
        "/index.tsx",
        "/index.js",
        "/index.jsx",
    ];
    for suffix in suffixes {
        let candidate = format!("{base}{suffix}");
        if files.contains(candidate.as_str()) {
            return Some(candidate);
        }
    }
    None
}

/// Extract `(leading_dots, module)` pairs from a Python import line.
fn python_import_specs(trimmed: &str) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    if let Some(rest) = trimmed.strip_prefix("from ") {
        let Some(import_pos) = rest.find(" import ") else {
            return Vec::new();
        };
        let module_part = rest[..import_pos].trim();
        let dots = module_part.chars().take_while(|c| *c == '.').count();
        let module = module_part[dots..].trim().to_string();
        out.push((dots, module));
    } else if let Some(rest) = trimmed.strip_prefix("import ") {
        for item in rest.split(',') {
            let name = item.split_whitespace().next().unwrap_or("").trim();
            if !name.is_empty() && is_identifier(&name.replace('.', "_")) {
                out.push((0, name.to_string()));
            }
        }
    }
    out
}

fn resolve_python_import(
    from_file: &str,
    dots: usize,
    module: &str,
    files: &HashSet<&str>,
) -> Option<String> {
    let mut segments: Vec<&str> = module.split('.').filter(|s| !s.is_empty()).collect();
    if dots > 0 {
        let mut base_parts: Vec<&str> = from_file
            .rsplit_once('/')
            .map(|(dir, _)| dir.split('/').filter(|p| !p.is_empty()).collect())
            .unwrap_or_default();
        for _ in 1..dots {
            base_parts.pop();
        }
        let base = base_parts.join("/");
        for len in (0..=segments.len()).rev() {
            let sub = segments[..len].join("/");
            let prefix = join_path(&base, &sub);
            let candidates = if prefix.is_empty() {
                vec!["__init__.py".to_string()]
            } else {
                vec![format!("{prefix}.py"), join_path(&prefix, "__init__.py")]
            };
            for candidate in candidates {
                if files.contains(candidate.as_str()) {
                    return Some(candidate);
                }
            }
        }
        return None;
    }
    if segments.is_empty() {
        return None;
    }
    let dir = from_file.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    loop {
        let joined = segments.join("/");
        let mut candidates = vec![
            format!("{joined}.py"),
            join_path(&joined, "__init__.py"),
        ];
        if !dir.is_empty() {
            candidates.push(join_path(dir, &format!("{joined}.py")));
            candidates.push(join_path(dir, &join_path(&joined, "__init__.py")));
        }
        for candidate in candidates {
            if files.contains(candidate.as_str()) {
                return Some(candidate);
            }
        }
        if segments.len() <= 1 {
            break;
        }
        segments.pop();
    }
    None
}

// ---------------------------------------------------------------------------
// Extends (impl Trait for Type)
// ---------------------------------------------------------------------------

fn build_extends_edges(symbols: &[ProjectSymbol], sink: &mut EdgeSink) {
    let mut by_name: HashMap<&str, &ProjectSymbol> = HashMap::new();
    for sym in symbols {
        if matches!(
            sym.kind,
            SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Class | SymbolKind::Trait
        ) {
            by_name.entry(sym.name.as_str()).or_insert(sym);
        }
    }
    for sym in symbols {
        if !matches!(sym.kind, SymbolKind::Impl) {
            continue;
        }
        let Some(pos) = sym.name.find(" for ") else {
            continue;
        };
        let trait_raw = sym.name[..pos].trim();
        let type_raw = sym.name[pos + 5..].trim();
        let trait_name = trait_raw.split('<').next().unwrap_or(trait_raw).trim();
        let type_name = type_raw.split('<').next().unwrap_or(type_raw).trim();
        let Some(type_sym) = by_name.get(type_name) else {
            continue;
        };
        let Some(trait_sym) = by_name.get(trait_name) else {
            continue;
        };
        sink.add(
            &symbol_node(&type_sym.id),
            &symbol_node(&trait_sym.id),
            EdgeKind::Extends,
            &sym.file,
            Some(sym.line),
        );
    }
}

// ---------------------------------------------------------------------------
// References / calls
// ---------------------------------------------------------------------------

fn build_reference_edges(
    documents: &[IndexedDocument],
    symbols: &[ProjectSymbol],
    sink: &mut EdgeSink,
) {
    let mut by_name: HashMap<&str, Vec<&ProjectSymbol>> = HashMap::new();
    for sym in symbols {
        if sym.name.len() < 3 || STOPLIST.contains(&sym.name.as_str()) {
            continue;
        }
        if matches!(
            sym.kind,
            SymbolKind::Impl | SymbolKind::Module | SymbolKind::Field | SymbolKind::Variant
        ) {
            continue;
        }
        let entry = by_name.entry(sym.name.as_str()).or_default();
        if entry.len() < MAX_TARGETS_PER_NAME {
            entry.push(sym);
        }
    }
    let mut symbols_by_file: HashMap<&str, Vec<&ProjectSymbol>> = HashMap::new();
    for sym in symbols {
        symbols_by_file
            .entry(sym.file.as_str())
            .or_default()
            .push(sym);
    }
    let mut cross_file_edges = 0usize;
    for doc in documents {
        if !doc.is_code {
            continue;
        }
        let Some(file_symbols) = symbols_by_file.get(doc.relative.as_str()) else {
            continue;
        };
        let owner_by_line = owner_map(file_symbols, doc.lines.len());
        let doc_is_test = symbols::is_test_path(&doc.relative);
        for (line_idx, line) in doc.lines.iter().enumerate() {
            let line_no = line_idx + 1;
            let trimmed = line.trim();
            if trimmed.is_empty() || is_comment_or_import_line(trimmed, &doc.language) {
                continue;
            }
            let owner = owner_by_line
                .get(line_no)
                .and_then(|idx| *idx)
                .and_then(|idx| file_symbols.get(idx).copied());
            let from_node = match owner {
                Some(sym) => symbol_node(&sym.id),
                None => file_node(&doc.relative),
            };
            let owner_is_test = owner.map(|sym| sym.is_test).unwrap_or(doc_is_test);
            let mut seen_tokens: HashSet<&str> = HashSet::new();
            for token in identifier_tokens(line) {
                if !seen_tokens.insert(token) {
                    continue;
                }
                let Some(targets) = by_name.get(token) else {
                    continue;
                };
                let is_call = line_has_call(line, token);
                for target in targets {
                    if target.file == doc.relative {
                        if let Some(owner) = owner {
                            if owner.id == target.id {
                                continue;
                            }
                        }
                        if target.line == line_no {
                            continue;
                        }
                    }
                    let kind = if owner_is_test && !target.is_test {
                        EdgeKind::Tests
                    } else if is_call {
                        EdgeKind::Calls
                    } else {
                        EdgeKind::References
                    };
                    sink.add(
                        &from_node,
                        &symbol_node(&target.id),
                        kind,
                        &doc.relative,
                        Some(line_no),
                    );
                    if target.file != doc.relative && cross_file_edges < MAX_EDGES / 2 {
                        if sink.add(
                            &file_node(&doc.relative),
                            &file_node(&target.file),
                            EdgeKind::DependsOn,
                            &doc.relative,
                            Some(line_no),
                        ) {
                            cross_file_edges += 1;
                        }
                    }
                }
            }
        }
    }
}

/// For every 1-based line, the innermost symbol index in `file_symbols`.
fn owner_map(file_symbols: &[&ProjectSymbol], line_count: usize) -> Vec<Option<usize>> {
    let mut map: Vec<Option<usize>> = vec![None; line_count + 1];
    let mut order: Vec<usize> = (0..file_symbols.len()).collect();
    order.sort_by_key(|&idx| {
        let sym = file_symbols[idx];
        (
            sym.end_line.saturating_sub(sym.line),
            std::cmp::Reverse(sym.line),
        )
    });
    for idx in order {
        let sym = file_symbols[idx];
        let start = sym.line.max(1);
        if start > line_count {
            continue;
        }
        let end = sym.end_line.min(line_count).max(start);
        for line in start..=end {
            if map[line].is_none() {
                map[line] = Some(idx);
            }
        }
    }
    map
}

fn is_comment_or_import_line(trimmed: &str, lang: &str) -> bool {
    if trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with("*/")
    {
        return true;
    }
    if matches!(lang, "python" | "ruby" | "shell") && trimmed.starts_with('#') {
        return true;
    }
    if trimmed.starts_with("pub") && trimmed.contains(" use ") {
        return true;
    }
    const IMPORT_PREFIXES: &[&str] = &[
        "use ",
        "import ",
        "from ",
        "require ",
        "#include",
        "export * from",
        "export {",
        "package ",
    ];
    IMPORT_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
}

fn identifier_tokens(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (idx, ch) in line.char_indices() {
        let ident = ch.is_alphanumeric() || ch == '_';
        match (ident, start) {
            (true, None) => start = Some(idx),
            (false, Some(s)) => {
                tokens.push(&line[s..idx]);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        tokens.push(&line[s..]);
    }
    tokens
}

fn line_has_call(line: &str, token: &str) -> bool {
    let bytes = line.as_bytes();
    let mut search_from = 0usize;
    while let Some(pos) = line[search_from..].find(token) {
        let abs = search_from + pos;
        let after_start = abs + token.len();
        search_from = after_start;
        let before_ok = abs == 0 || {
            let prev = bytes[abs - 1] as char;
            !(prev.is_alphanumeric() || prev == '_')
        };
        if !before_ok {
            continue;
        }
        let after = line[after_start..].trim_start();
        let is_call = match after.chars().next() {
            Some('(') => true,
            Some('!') => after[1..].trim_start().starts_with('('),
            _ => false,
        };
        if is_call {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Graph queries
// ---------------------------------------------------------------------------

/// One related item in a symbol graph report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphRelation {
    pub relation: String,
    pub edge: String,
    pub name: String,
    pub file: String,
    pub line: Option<usize>,
    pub detail: Option<String>,
}

impl GraphRelation {
    pub fn render(&self) -> String {
        let location = match self.line {
            Some(line) => format!("{}:{}", self.file, line),
            None => self.file.clone(),
        };
        let mut out = if self.name == self.file {
            match &self.line {
                Some(_) => format!("- [{}] {location}", self.edge),
                None => format!("- [{}] {}", self.edge, self.name),
            }
        } else {
            format!("- [{}] {} ({location})", self.edge, self.name)
        };
        if let Some(detail) = &self.detail {
            out.push_str(&format!(" — {detail}"));
        }
        out
    }
}

/// Symbol-centric graph slice: callers, callees, tests and file dependencies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolGraphReport {
    pub query: String,
    pub symbol: ProjectSymbol,
    pub callers: Vec<GraphRelation>,
    pub callees: Vec<GraphRelation>,
    pub tests: Vec<GraphRelation>,
    pub dependencies: Vec<GraphRelation>,
    pub dependents: Vec<GraphRelation>,
}

impl SymbolGraphReport {
    /// Sum of all relation buckets.
    pub fn total_relations(&self) -> usize {
        self.callers.len()
            + self.callees.len()
            + self.tests.len()
            + self.dependencies.len()
            + self.dependents.len()
    }

    /// True when the symbol has no recorded relations at all.
    pub fn is_empty(&self) -> bool {
        self.total_relations() == 0
    }
}

/// Resolve `query` to the best matching symbol and collect its relations.
pub fn symbol_graph(index: &ProjectIndex, query: &str) -> Option<SymbolGraphReport> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let exact = index.find_symbols(query, true);
    let matches = if exact.is_empty() {
        index.find_symbols(query, false)
    } else {
        exact
    };
    let target = matches.first().copied()?;
    Some(build_graph_report(index, query, target))
}

/// Collect relations for one exact indexed symbol id.
pub fn symbol_graph_by_id(index: &ProjectIndex, symbol_id: &str) -> Option<SymbolGraphReport> {
    let target = index.symbols.iter().find(|symbol| symbol.id == symbol_id)?;
    Some(build_graph_report(index, &target.name, target))
}

fn build_graph_report(
    index: &ProjectIndex,
    query: &str,
    target: &ProjectSymbol,
) -> SymbolGraphReport {
    let target_node = symbol_node(&target.id);
    let target_file_node = file_node(&target.file);
    let symbol_by_node: HashMap<String, &ProjectSymbol> = index
        .symbols
        .iter()
        .map(|sym| (symbol_node(&sym.id), sym))
        .collect();
    let mut callers: Vec<GraphRelation> = Vec::new();
    let mut callees: Vec<GraphRelation> = Vec::new();
    let mut tests: Vec<GraphRelation> = Vec::new();
    let mut dependencies: Vec<GraphRelation> = Vec::new();
    let mut dependents: Vec<GraphRelation> = Vec::new();
    for edge in &index.edges {
        match edge.kind {
            EdgeKind::Contains | EdgeKind::Defines | EdgeKind::Extends => continue,
            EdgeKind::Imports | EdgeKind::DependsOn => {
                if edge.from == target_file_node && edge.to != target_file_node {
                    if let Some(path) = edge.to.strip_prefix("file:") {
                        dependencies.push(file_relation("dependency", edge.kind, path, edge.line));
                    }
                }
                if edge.to == target_file_node && edge.from != target_file_node {
                    if let Some(path) = edge.from.strip_prefix("file:") {
                        dependents.push(file_relation("dependent", edge.kind, path, edge.line));
                    }
                }
            }
            EdgeKind::Calls | EdgeKind::References | EdgeKind::Tests => {
                if edge.to == target_node {
                    if let Some(caller) = symbol_by_node.get(&edge.from) {
                        if edge.kind == EdgeKind::Tests || caller.is_test {
                            tests.push(symbol_relation("test", edge.kind, caller));
                        } else {
                            callers.push(symbol_relation("caller", edge.kind, caller));
                        }
                    }
                }
                if edge.from == target_node {
                    if let Some(callee) = symbol_by_node.get(&edge.to) {
                        callees.push(symbol_relation("callee", edge.kind, callee));
                    }
                }
            }
        }
    }
    // Same-file test symbols are related to the target even when the call is
    // indirect (e.g. helpers exercised through a test module).
    if !target.is_test {
        for sym in &index.symbols {
            if sym.is_test && sym.file == target.file && sym.id != target.id {
                tests.push(GraphRelation {
                    relation: "test".to_string(),
                    edge: "same_file".to_string(),
                    name: sym.name.clone(),
                    file: sym.file.clone(),
                    line: Some(sym.line),
                    detail: sym.detail.clone(),
                });
            }
        }
    }
    sort_relations(&mut callers);
    sort_relations(&mut callees);
    sort_relations(&mut tests);
    sort_relations(&mut dependencies);
    sort_relations(&mut dependents);
    SymbolGraphReport {
        query: query.to_string(),
        symbol: target.clone(),
        callers,
        callees,
        tests,
        dependencies,
        dependents,
    }
}

fn symbol_relation(relation: &str, edge: EdgeKind, symbol: &ProjectSymbol) -> GraphRelation {
    GraphRelation {
        relation: relation.to_string(),
        edge: edge.as_str().to_string(),
        name: symbol.name.clone(),
        file: symbol.file.clone(),
        line: Some(symbol.line),
        detail: symbol.detail.clone(),
    }
}

fn file_relation(relation: &str, edge: EdgeKind, path: &str, line: Option<usize>) -> GraphRelation {
    GraphRelation {
        relation: relation.to_string(),
        edge: edge.as_str().to_string(),
        name: path.to_string(),
        file: path.to_string(),
        line,
        detail: None,
    }
}

fn sort_relations(list: &mut Vec<GraphRelation>) {
    list.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.edge.cmp(&b.edge))
    });
    list.dedup_by(|a, b| {
        a.name == b.name && a.file == b.file && a.line == b.line && a.edge == b.edge
    });
    list.truncate(MAX_RELATIONS);
}

/// Render a symbol graph report for tools / CLI output.
pub fn format_graph_report(report: &SymbolGraphReport) -> String {
    let symbol = &report.symbol;
    let mut out = String::new();
    out.push_str(&format!(
        "symbol: {} [{}] {}:{}-{}\n",
        symbol.name,
        symbol.kind.as_str(),
        symbol.file,
        symbol.line,
        symbol.end_line
    ));
    out.push_str(&format!("qualified: {}\n", symbol.qualified_name));
    if let Some(detail) = &symbol.detail {
        out.push_str(&format!("signature: {detail}\n"));
    }
    append_relations(&mut out, "callers", &report.callers);
    append_relations(&mut out, "callees", &report.callees);
    append_relations(&mut out, "tests", &report.tests);
    append_relations(&mut out, "dependencies", &report.dependencies);
    append_relations(&mut out, "dependents", &report.dependents);
    out
}

fn append_relations(out: &mut String, title: &str, relations: &[GraphRelation]) {
    out.push_str(&format!("{title} ({}):\n", relations.len()));
    if relations.is_empty() {
        out.push_str("  (none)\n");
        return;
    }
    for relation in relations {
        out.push_str("  ");
        out.push_str(&relation.render());
        out.push('\n');
    }
}

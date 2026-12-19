//! Context assembler (§7.5 / §8): build a bounded, provenance-carrying
//! context package for a query.
//!
//! A package contains the most relevant symbol definitions, their callers,
//! callees and related tests, the owning module headers, focused files,
//! lexical search hits, architecture notes and recent changes. Every item
//! records its file path, optional symbol, line range, index generation,
//! retrieval reason and optional commit.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{
    search, symbol_node, EdgeKind, IndexedDocument, ProjectIndex, ProjectSymbol, SymbolKind,
};

const DEFAULT_MAX_ITEMS: usize = 12;
const DEFAULT_MAX_CHARS: usize = 14_000;
const DEFAULT_MAX_LINES: usize = 60;
const MIN_MAX_CHARS: usize = 400;
const MAX_SYMBOL_DEFS: usize = 4;
const MAX_TEXT_HITS: usize = 4;
const MAX_ARCH_NOTES: usize = 2;
const MAX_QUERY_TERMS: usize = 8;

const QUERY_STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "how", "does", "what", "where", "when", "which", "who", "why",
    "into", "from", "that", "this", "these", "those", "are", "was", "were", "been", "being",
    "have", "has", "had", "will", "would", "should", "could", "can", "may", "might", "not",
    "but", "about", "over", "under", "between", "through", "during", "before", "after", "above",
    "below", "to", "of", "in", "on", "at", "by", "is", "it", "be", "as", "or", "an", "a", "we",
    "you", "they", "i", "me", "my", "our", "your", "their", "its", "all", "any", "each", "work",
    "works", "use", "used", "using", "code", "file", "files", "implemented", "implement",
    "implementation", "function", "module", "please", "explain", "find", "show",
];

/// One recent change supplied by the caller (e.g. from git history).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentChange {
    pub path: String,
    pub commit: Option<String>,
    pub summary: String,
}

/// Parameters for [`super::ProjectIndex::assemble_context`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextRequest {
    pub query: String,
    pub focus_file: Option<String>,
    pub max_items: usize,
    pub max_chars: usize,
    pub max_lines_per_item: usize,
    pub recent_changes: Vec<RecentChange>,
}

impl ContextRequest {
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            focus_file: None,
            max_items: DEFAULT_MAX_ITEMS,
            max_chars: DEFAULT_MAX_CHARS,
            max_lines_per_item: DEFAULT_MAX_LINES,
            recent_changes: Vec::new(),
        }
    }

    pub fn with_focus_file(mut self, file: impl Into<String>) -> Self {
        self.focus_file = Some(file.into());
        self
    }

    pub fn with_max_items(mut self, max: usize) -> Self {
        self.max_items = max.max(1);
        self
    }

    pub fn with_max_chars(mut self, max: usize) -> Self {
        self.max_chars = max.max(MIN_MAX_CHARS);
        self
    }

    pub fn with_max_lines(mut self, max: usize) -> Self {
        self.max_lines_per_item = max.max(4);
        self
    }

    pub fn with_recent_changes(mut self, changes: Vec<RecentChange>) -> Self {
        self.recent_changes = changes;
        self
    }
}

/// One retrieved context item with provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextItem {
    pub path: String,
    pub symbol: Option<String>,
    pub start_line: usize,
    pub end_line: usize,
    pub commit: Option<String>,
    pub generation: u64,
    pub reason: String,
    pub score: i32,
    pub content: String,
}

/// The assembled context package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextPackage {
    pub query: String,
    pub generation: u64,
    pub items: Vec<ContextItem>,
    pub total_chars: usize,
    pub truncated: bool,
}

impl ContextPackage {
    /// Render the package with a provenance header per item.
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("# Context package for \"{}\"\n", self.query));
        out.push_str(&format!(
            "- index generation: {}\n- items: {}\n- chars: {}\n- truncated: {}\n",
            self.generation,
            self.items.len(),
            self.total_chars,
            self.truncated
        ));
        for (idx, item) in self.items.iter().enumerate() {
            out.push_str(&format!(
                "\n## {}. {}:{}-{}",
                idx + 1,
                item.path,
                item.start_line,
                item.end_line
            ));
            if let Some(symbol) = &item.symbol {
                out.push_str(&format!(" — `{symbol}`"));
            }
            out.push('\n');
            out.push_str(&format!(
                "reason: {} | generation: {} | commit: {}\n",
                item.reason,
                item.generation,
                item.commit.as_deref().unwrap_or("-")
            ));
            out.push_str("```\n");
            out.push_str(item.content.trim_end());
            out.push_str("\n```\n");
        }
        out
    }
}

struct Builder<'a> {
    request: &'a ContextRequest,
    generation: u64,
    docs: HashMap<&'a str, &'a IndexedDocument>,
    items: Vec<ContextItem>,
    ranges: HashMap<String, Vec<(usize, usize)>>,
    total_chars: usize,
    truncated: bool,
    exhausted: bool,
}

impl<'a> Builder<'a> {
    fn new(
        request: &'a ContextRequest,
        generation: u64,
        docs: HashMap<&'a str, &'a IndexedDocument>,
    ) -> Self {
        Self {
            request,
            generation,
            docs,
            items: Vec::new(),
            ranges: HashMap::new(),
            total_chars: 0,
            truncated: false,
            exhausted: false,
        }
    }

    fn exhausted(&self) -> bool {
        self.exhausted
    }

    fn remaining_chars(&self) -> usize {
        self.request
            .max_chars
            .max(MIN_MAX_CHARS)
            .saturating_sub(self.total_chars)
    }

    fn has_document(&self, path: &str) -> bool {
        self.docs.contains_key(path)
    }

    fn doc_line_count(&self, path: &str) -> usize {
        self.docs
            .get(path)
            .map(|doc| doc.lines.len())
            .unwrap_or(0)
    }

    fn paths(&self) -> Vec<String> {
        self.items.iter().map(|item| item.path.clone()).collect()
    }

    fn covers_line(&self, path: &str, line: usize) -> bool {
        self.ranges
            .get(path)
            .map(|ranges| ranges.iter().any(|(start, end)| *start <= line && line <= *end))
            .unwrap_or(false)
    }

    fn covers_range(&self, path: &str, start: usize, end: usize) -> bool {
        self.ranges
            .get(path)
            .map(|ranges| ranges.iter().any(|(s, e)| *s <= start && end <= *e))
            .unwrap_or(false)
    }

    /// Attach recent-change provenance to an already selected item of `path`.
    fn annotate_recent_change(&mut self, path: &str, commit: Option<String>, summary: &str) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.path == path) else {
            return false;
        };
        if item.commit.is_none() {
            item.commit = commit;
        }
        if !item.reason.contains("recent-change") {
            item.reason.push_str(&format!("; recent-change: {summary}"));
        }
        if item.score < 18 {
            item.score = 18;
        }
        true
    }

    fn add_symbol(&mut self, sym: &ProjectSymbol, reason: &str, score: i32) -> bool {
        self.add(
            &sym.file,
            Some(&sym.name),
            sym.line,
            sym.end_line,
            reason,
            score,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        path: &str,
        symbol: Option<&str>,
        start_line: usize,
        end_line: usize,
        reason: &str,
        score: i32,
        commit: Option<String>,
    ) -> bool {
        if self.exhausted {
            return false;
        }
        if self.items.len() >= self.request.max_items {
            self.truncated = true;
            self.exhausted = true;
            return false;
        }
        let Some(doc) = self.docs.get(path).copied() else {
            return false;
        };
        let total_lines = doc.lines.len();
        if total_lines == 0 {
            return false;
        }
        let start = start_line.max(1).min(total_lines);
        let mut end = end_line.max(start).min(total_lines);
        let max_lines = self.request.max_lines_per_item.max(1);
        let capped_end = start.saturating_add(max_lines - 1);
        let mut sliced = false;
        if end > capped_end {
            end = capped_end.min(total_lines);
            sliced = true;
        }
        // Skip ranges already covered by an existing item.
        if self
            .ranges
            .get(path)
            .map(|ranges| ranges.iter().any(|(s, e)| *s <= start && end <= *e))
            .unwrap_or(false)
        {
            return false;
        }
        // Skip broad ranges that merely wrap an already included narrow item.
        if self
            .ranges
            .get(path)
            .map(|ranges| ranges.iter().any(|(s, e)| start <= *s && *e <= end))
            .unwrap_or(false)
        {
            return false;
        }
        let mut content = doc.slice_lines(start, end);
        if content.trim().is_empty() {
            return false;
        }
        let max_chars = self.request.max_chars.max(MIN_MAX_CHARS);
        let remaining = max_chars.saturating_sub(self.total_chars);
        if remaining < 80 {
            self.truncated = true;
            self.exhausted = true;
            return false;
        }
        if content.chars().count() > remaining {
            content = search::truncate_chars(&content, remaining.saturating_sub(1));
            sliced = true;
        }
        if sliced {
            self.truncated = true;
        }
        let chars = content.chars().count();
        self.total_chars += chars;
        self.items.push(ContextItem {
            path: path.to_string(),
            symbol: symbol.map(ToOwned::to_owned),
            start_line: start,
            end_line: end,
            commit,
            generation: self.generation,
            reason: reason.to_string(),
            score,
            content,
        });
        self.ranges
            .entry(path.to_string())
            .or_default()
            .push((start, end));
        if self.total_chars >= max_chars {
            self.exhausted = true;
        }
        true
    }

    fn add_text(
        &mut self,
        path: &str,
        text: &str,
        reason: &str,
        score: i32,
        commit: Option<String>,
    ) -> bool {
        if self.exhausted {
            return false;
        }
        if self.items.len() >= self.request.max_items {
            self.truncated = true;
            self.exhausted = true;
            return false;
        }
        let remaining = self.remaining_chars();
        if remaining < 60 {
            self.truncated = true;
            self.exhausted = true;
            return false;
        }
        let mut content = text.trim().to_string();
        if content.is_empty() {
            return false;
        }
        if content.chars().count() > remaining {
            content = search::truncate_chars(&content, remaining.saturating_sub(1));
            self.truncated = true;
        }
        let chars = content.chars().count();
        self.total_chars += chars;
        self.items.push(ContextItem {
            path: path.to_string(),
            symbol: None,
            start_line: 1,
            end_line: 1,
            commit,
            generation: self.generation,
            reason: reason.to_string(),
            score,
            content,
        });
        true
    }
}

/// Assemble a bounded context package for `request`.
pub fn assemble(index: &ProjectIndex, request: &ContextRequest) -> ContextPackage {
    let query = request.query.trim().to_string();
    let terms = context_terms(&query);
    let focus_file = request.focus_file.as_deref().map(normalize_rel);
    let docs: HashMap<&str, &IndexedDocument> = index
        .documents
        .iter()
        .map(|doc| (doc.relative.as_str(), doc))
        .collect();
    let mut builder = Builder::new(request, index.generation, docs);

    // 1. Ranked symbol definitions.
    let mut scored: Vec<(i32, &ProjectSymbol)> = Vec::new();
    for sym in &index.symbols {
        let mut score = 0i32;
        let name = sym.name.to_ascii_lowercase();
        let qualified = sym.qualified_name.to_ascii_lowercase();
        let detail = sym.detail.as_deref().unwrap_or("").to_ascii_lowercase();
        let doc_text = sym.doc.as_deref().unwrap_or("").to_ascii_lowercase();
        let file = sym.file.to_ascii_lowercase();
        for term in &terms {
            if name == *term {
                score += 60;
            } else if name.starts_with(term.as_str()) {
                score += 40;
            } else if name.contains(term.as_str()) {
                score += 32;
            } else if qualified.contains(term.as_str()) {
                score += 22;
            } else if detail.contains(term.as_str()) {
                score += 10;
            } else if doc_text.contains(term.as_str()) {
                score += 8;
            }
            if file.contains(term.as_str()) {
                score += 6;
            }
        }
        if let Some(focus) = &focus_file {
            if normalize_rel(&sym.file) == *focus {
                score += 15;
            }
        }
        if matches!(sym.kind, SymbolKind::Impl | SymbolKind::Module) {
            score -= 5;
        }
        if sym.is_test {
            score -= 4;
        }
        if score > 0 {
            scored.push((score, sym));
        }
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| {
                let a_span = a.1.end_line.saturating_sub(a.1.line);
                let b_span = b.1.end_line.saturating_sub(b.1.line);
                a_span.cmp(&b_span)
            })
            .then_with(|| a.1.file.cmp(&b.1.file))
            .then_with(|| a.1.line.cmp(&b.1.line))
    });
    let top_symbols: Vec<(i32, &ProjectSymbol)> = scored.iter().take(MAX_SYMBOL_DEFS).copied().collect();
    for (score, sym) in &top_symbols {
        builder.add_symbol(sym, &format!("symbol-match: {}", sym.name), *score);
    }

    // 2. Related callers / callees / tests and owning modules.
    let symbol_by_node: HashMap<String, &ProjectSymbol> = index
        .symbols
        .iter()
        .map(|sym| (symbol_node(&sym.id), sym))
        .collect();
    for (score, sym) in &top_symbols {
        if builder.exhausted() {
            break;
        }
        let node = symbol_node(&sym.id);
        let mut callers: Vec<&ProjectSymbol> = Vec::new();
        let mut callees: Vec<&ProjectSymbol> = Vec::new();
        let mut tests: Vec<&ProjectSymbol> = Vec::new();
        for edge in &index.edges {
            if edge.to == node && edge.from != node {
                if let Some(source) = symbol_by_node.get(&edge.from) {
                    if edge.kind == EdgeKind::Tests || source.is_test {
                        tests.push(source);
                    } else if matches!(edge.kind, EdgeKind::Calls | EdgeKind::References) {
                        callers.push(source);
                    }
                }
            } else if edge.from == node
                && matches!(edge.kind, EdgeKind::Calls | EdgeKind::References)
            {
                if let Some(target) = symbol_by_node.get(&edge.to) {
                    callees.push(target);
                }
            }
        }
        dedup_symbols(&mut callers);
        dedup_symbols(&mut callees);
        dedup_symbols(&mut tests);
        let related_score = (score / 2).max(1);
        for caller in callers.iter().take(2) {
            builder.add_symbol(caller, &format!("caller of {}", sym.name), related_score);
        }
        for callee in callees.iter().take(2) {
            builder.add_symbol(callee, &format!("callee of {}", sym.name), related_score);
        }
        for test in tests.iter().take(2) {
            builder.add_symbol(test, &format!("test for {}", sym.name), related_score);
        }
        add_owner_module(&mut builder, &sym.file);
    }

    // 3. Focused file.
    if let Some(focus) = &focus_file {
        if builder.has_document(focus) {
            let lines = builder.doc_line_count(focus);
            builder.add(focus, None, 1, lines.min(40), "focus-file", 25, None);
        }
    }

    // 4. Architecture / convention notes matching query terms.
    if !terms.is_empty() && !builder.exhausted() {
        let mut notes: Vec<(i32, &str, usize)> = Vec::new();
        for doc in &index.documents {
            if !is_architecture_note(&doc.relative) {
                continue;
            }
            let mut score = 0i32;
            let mut first_line = 0usize;
            for (line_idx, line) in doc.lines.iter().enumerate() {
                let line_lower = line.to_ascii_lowercase();
                for term in &terms {
                    if line_lower.contains(term.as_str()) {
                        score += 4;
                        if first_line == 0 {
                            first_line = line_idx + 1;
                        }
                    }
                }
            }
            if score > 0 {
                for term in &terms {
                    if doc.relative.to_ascii_lowercase().contains(term.as_str()) {
                        score += 3;
                    }
                }
                notes.push((score, doc.relative.as_str(), first_line.max(1)));
            }
        }
        notes.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        for (score, path, first_line) in notes.into_iter().take(MAX_ARCH_NOTES) {
            if builder.exhausted() {
                break;
            }
            let total = builder.doc_line_count(path);
            let start = first_line.saturating_sub(2).max(1);
            let end = (start + 19).min(total);
            builder.add(path, None, start, end, "architecture-note", score, None);
        }
    }

    // 5. Lexical search hits not already covered.
    if !query.is_empty() && builder.remaining_chars() > 400 {
        let hits = index.search_text(&query, MAX_TEXT_HITS * 2);
        let mut added = 0usize;
        for hit in hits {
            if added >= MAX_TEXT_HITS || builder.exhausted() {
                break;
            }
            if builder.covers_line(&hit.file, hit.line) {
                continue;
            }
            let total = builder.doc_line_count(&hit.file);
            if total == 0 {
                continue;
            }
            let start = hit.line.saturating_sub(2).max(1);
            let end = (hit.line + 2).min(total);
            let snippet = search::truncate_chars(hit.snippet.trim(), 80);
            let reason = format!("text-match: {snippet}");
            if builder.add(&hit.file, None, start, end, &reason, hit.score, None) {
                added += 1;
            }
        }
    }

    // 6. Recent changes touching selected files or matching query terms.
    if !request.recent_changes.is_empty() && !builder.exhausted() {
        let selected_paths = builder.paths();
        let mut added = 0usize;
        for change in &request.recent_changes {
            if added >= 3 || builder.exhausted() {
                break;
            }
            let path = normalize_rel(&change.path);
            let relevant = selected_paths.iter().any(|selected| selected == &path)
                || focus_file.as_deref() == Some(path.as_str())
                || terms
                    .iter()
                    .any(|term| path.to_ascii_lowercase().contains(term.as_str()));
            if !relevant {
                continue;
            }
            let summary = search::truncate_chars(change.summary.trim(), 80);
            let reason = format!("recent-change: {summary}");
            if builder.has_document(&path) {
                let total = builder.doc_line_count(&path);
                let head_end = total.min(8);
                let added_item = if builder.covers_range(&path, 1, head_end) {
                    false
                } else {
                    builder.add(&path, None, 1, head_end, &reason, 18, change.commit.clone())
                };
                if added_item
                    || builder.annotate_recent_change(&path, change.commit.clone(), &summary)
                {
                    added += 1;
                }
            } else if !summary.is_empty()
                && builder.add_text(&path, &summary, &reason, 18, change.commit.clone())
            {
                added += 1;
            }
        }
    }

    ContextPackage {
        query,
        generation: index.generation,
        items: builder.items,
        total_chars: builder.total_chars,
        truncated: builder.truncated,
    }
}

fn add_owner_module(builder: &mut Builder<'_>, file: &str) {
    let dir = file.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    for name in [
        "mod.rs",
        "lib.rs",
        "main.rs",
        "index.ts",
        "index.tsx",
        "index.js",
        "__init__.py",
    ] {
        let candidate = join(dir, name);
        if candidate == file || !builder.has_document(&candidate) {
            continue;
        }
        let lines = builder.doc_line_count(&candidate);
        if builder.add(&candidate, None, 1, lines.min(24), "owning-module", 20, None) {
            return;
        }
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn dedup_symbols(list: &mut Vec<&ProjectSymbol>) {
    list.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.name.cmp(&b.name))
    });
    list.dedup_by(|a, b| a.id == b.id);
    list.truncate(8);
}

fn context_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for token in search::tokenize(query) {
        if token.chars().count() < 2 || QUERY_STOPWORDS.contains(&token.as_str()) {
            continue;
        }
        if !terms.contains(&token) {
            terms.push(token);
        }
        if terms.len() >= MAX_QUERY_TERMS {
            break;
        }
    }
    terms
}

fn normalize_rel(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let normalized = normalized.trim();
    normalized
        .strip_prefix("./")
        .unwrap_or(normalized)
        .to_string()
}

fn is_architecture_note(relative: &str) -> bool {
    let lower = relative.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    if file.starts_with("readme")
        || file.contains("architecture")
        || file.starts_with("design")
        || file.starts_with("contributing")
        || file.starts_with("agents")
        || file.starts_with("claude")
        || file.starts_with("decisions")
    {
        return true;
    }
    (lower.starts_with("docs/") || lower.contains("/docs/"))
        && (lower.ends_with(".md") || lower.ends_with(".txt") || lower.ends_with(".rst"))
}

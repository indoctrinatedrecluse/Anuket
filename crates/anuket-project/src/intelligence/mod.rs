//! Project intelligence index (Phase 9, §4.4 / §7.5).
//!
//! The engine builds an in-memory model of a repository: per-language
//! documents, symbols (tree-sitter for Rust, lexical extraction elsewhere),
//! a symbol/dependency graph, an inverted token index for ranked lexical
//! search, SCIP JSON ingestion and a bounded context assembler with
//! retrieval provenance. Persistence lives in `anuket-storage`; this crate
//! stays pure so tools and the core can share the same engine.

pub mod context;
pub mod graph;
pub mod scip;
pub mod search;
pub mod symbols;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

pub use context::{ContextItem, ContextPackage, ContextRequest, RecentChange};
pub use graph::{GraphRelation, SymbolGraphReport};
pub use scip::ScipIngestSummary;
pub use search::{Posting, SearchHit};

/// Stable symbol category across all supported languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Function,
    Method,
    Struct,
    Enum,
    Variant,
    Trait,
    Impl,
    Module,
    Const,
    Static,
    TypeAlias,
    Macro,
    Class,
    Interface,
    Namespace,
    Field,
    Other,
}

impl SymbolKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            SymbolKind::Function => "function",
            SymbolKind::Method => "method",
            SymbolKind::Struct => "struct",
            SymbolKind::Enum => "enum",
            SymbolKind::Variant => "variant",
            SymbolKind::Trait => "trait",
            SymbolKind::Impl => "impl",
            SymbolKind::Module => "module",
            SymbolKind::Const => "const",
            SymbolKind::Static => "static",
            SymbolKind::TypeAlias => "type_alias",
            SymbolKind::Macro => "macro",
            SymbolKind::Class => "class",
            SymbolKind::Interface => "interface",
            SymbolKind::Namespace => "namespace",
            SymbolKind::Field => "field",
            SymbolKind::Other => "other",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "function" => SymbolKind::Function,
            "method" => SymbolKind::Method,
            "struct" => SymbolKind::Struct,
            "enum" => SymbolKind::Enum,
            "variant" => SymbolKind::Variant,
            "trait" => SymbolKind::Trait,
            "impl" => SymbolKind::Impl,
            "module" => SymbolKind::Module,
            "const" => SymbolKind::Const,
            "static" => SymbolKind::Static,
            "type_alias" => SymbolKind::TypeAlias,
            "macro" => SymbolKind::Macro,
            "class" => SymbolKind::Class,
            "interface" => SymbolKind::Interface,
            "namespace" => SymbolKind::Namespace,
            "field" => SymbolKind::Field,
            "other" => SymbolKind::Other,
            _ => return None,
        })
    }
}

/// One indexed symbol definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSymbol {
    pub id: String,
    pub name: String,
    pub qualified_name: String,
    pub kind: SymbolKind,
    pub file: String,
    /// 1-based start line.
    pub line: usize,
    /// 1-based inclusive end line.
    pub end_line: usize,
    /// 0-based character column.
    pub col: usize,
    pub detail: Option<String>,
    /// Parent symbol id (`Contains` edge source) when nested.
    pub parent: Option<String>,
    pub language: String,
    pub is_test: bool,
    pub is_public: bool,
    pub doc: Option<String>,
    /// `tree-sitter`, `lexical` or `scip`.
    pub source: String,
}

/// Relation between two graph nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Contains,
    Imports,
    DependsOn,
    Calls,
    References,
    Tests,
    Defines,
    Extends,
}

impl EdgeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            EdgeKind::Contains => "contains",
            EdgeKind::Imports => "imports",
            EdgeKind::DependsOn => "depends_on",
            EdgeKind::Calls => "calls",
            EdgeKind::References => "references",
            EdgeKind::Tests => "tests",
            EdgeKind::Defines => "defines",
            EdgeKind::Extends => "extends",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "contains" => EdgeKind::Contains,
            "imports" => EdgeKind::Imports,
            "depends_on" => EdgeKind::DependsOn,
            "calls" => EdgeKind::Calls,
            "references" => EdgeKind::References,
            "tests" => EdgeKind::Tests,
            "defines" => EdgeKind::Defines,
            "extends" => EdgeKind::Extends,
            _ => return None,
        })
    }
}

/// One directed edge in the project graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    /// File where the relation occurs.
    pub file: String,
    pub line: Option<usize>,
}

/// Node key for a file in the graph.
pub fn file_node(relative: &str) -> String {
    format!("file:{relative}")
}

/// Node key for a symbol in the graph.
pub fn symbol_node(symbol_id: &str) -> String {
    format!("symbol:{symbol_id}")
}

/// Deterministic symbol identifier: `{file}:{line}:{col}:{name}`.
pub fn symbol_id_for(file: &str, line: usize, col: usize, name: &str) -> String {
    format!("{file}:{line}:{col}:{name}")
}

/// One indexed text document.
#[derive(Debug, Clone)]
pub struct IndexedDocument {
    pub relative: String,
    pub language: String,
    pub is_code: bool,
    pub is_doc: bool,
    pub text: String,
    /// 0-based vector of lines (line N is `lines[N - 1]`).
    pub lines: Vec<String>,
}

impl IndexedDocument {
    /// 1-based line lookup.
    pub fn line(&self, line: usize) -> Option<&str> {
        if line == 0 {
            return None;
        }
        self.lines.get(line - 1).map(String::as_str)
    }

    /// Inclusive 1-based slice joined with `\n`.
    pub fn slice_lines(&self, start_line: usize, end_line: usize) -> String {
        if self.lines.is_empty() || start_line == 0 {
            return String::new();
        }
        let start = start_line.min(self.lines.len());
        let end = end_line.min(self.lines.len()).max(start);
        self.lines[start - 1..end].join("\n")
    }
}

/// Count of files / lines for one language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageCount {
    pub language: String,
    pub files: usize,
    pub loc: usize,
}

/// Compact description of an index generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexSummary {
    pub generation: u64,
    pub root: String,
    pub files_indexed: usize,
    pub symbols: usize,
    pub tests: usize,
    pub edges: usize,
    pub scip_documents: usize,
    pub languages: Vec<LanguageCount>,
}

impl IndexSummary {
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "index generation {} — root {}\n",
            self.generation, self.root
        ));
        out.push_str(&format!(
            "files: {}  symbols: {} (tests: {})  edges: {}  scip documents: {}\n",
            self.files_indexed, self.symbols, self.tests, self.edges, self.scip_documents
        ));
        if !self.languages.is_empty() {
            out.push_str("languages:\n");
            for language in &self.languages {
                out.push_str(&format!(
                    "  - {}: {} files, {} loc\n",
                    language.language, language.files, language.loc
                ));
            }
        }
        out
    }
}

/// The in-memory project index for one generation.
pub struct ProjectIndex {
    pub root: PathBuf,
    pub generation: u64,
    pub files_indexed: usize,
    pub scip_documents: usize,
    pub symbols: Vec<ProjectSymbol>,
    pub edges: Vec<ProjectEdge>,
    pub documents: Vec<IndexedDocument>,
    pub(crate) token_index: HashMap<String, Vec<Posting>>,
}

impl ProjectIndex {
    /// Walk `root`, extract symbols, build the graph and the token index.
    pub fn build(root: &Path) -> Result<Self> {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let files = symbols::collect_source_files(&root);
        let mut extracted: Vec<ProjectSymbol> = Vec::new();
        for file in &files {
            extracted.extend(symbols::extract_symbols(file));
        }
        let documents: Vec<IndexedDocument> = files
            .into_iter()
            .map(symbols::SourceFile::into_document)
            .collect();
        let edges = graph::build_edges(&documents, &extracted);
        let token_index = search::build_token_index(&documents);
        Ok(Self {
            root,
            generation: 0,
            files_indexed: documents.len(),
            scip_documents: 0,
            symbols: extracted,
            edges,
            documents,
            token_index,
        })
    }

    /// Rehydrate an index from persisted symbols/edges (documents are loaded
    /// lazily with [`ProjectIndex::load_documents`]).
    pub fn from_parts(
        root: impl Into<PathBuf>,
        generation: u64,
        files_indexed: usize,
        scip_documents: usize,
        symbols: Vec<ProjectSymbol>,
        edges: Vec<ProjectEdge>,
    ) -> Self {
        Self {
            root: root.into(),
            generation,
            files_indexed,
            scip_documents,
            symbols,
            edges,
            documents: Vec::new(),
            token_index: HashMap::new(),
        }
    }

    pub fn with_generation(mut self, generation: u64) -> Self {
        self.generation = generation;
        self
    }

    /// (Re)read the repository files so text search, snippets and the context
    /// assembler work on a persisted index.
    pub fn load_documents(&mut self) -> Result<()> {
        let files = symbols::collect_source_files(&self.root);
        self.documents = files
            .into_iter()
            .map(symbols::SourceFile::into_document)
            .collect();
        if self.files_indexed == 0 {
            self.files_indexed = self.documents.len();
        }
        self.token_index = search::build_token_index(&self.documents);
        Ok(())
    }

    pub fn document(&self, relative: &str) -> Option<&IndexedDocument> {
        self.documents.iter().find(|doc| doc.relative == relative)
    }

    pub fn summary(&self) -> IndexSummary {
        let mut languages: HashMap<&str, (usize, usize)> = HashMap::new();
        if self.documents.is_empty() {
            for symbol in &self.symbols {
                let entry = languages.entry(symbol.language.as_str()).or_insert((0, 0));
                entry.0 += 1;
            }
        } else {
            for doc in &self.documents {
                let entry = languages.entry(doc.language.as_str()).or_insert((0, 0));
                entry.0 += 1;
                entry.1 += doc.lines.len();
            }
        }
        let mut counts: Vec<LanguageCount> = languages
            .into_iter()
            .map(|(language, (files, loc))| LanguageCount {
                language: language.to_string(),
                files,
                loc,
            })
            .collect();
        counts.sort_by(|a, b| {
            b.loc
                .cmp(&a.loc)
                .then_with(|| b.files.cmp(&a.files))
                .then_with(|| a.language.cmp(&b.language))
        });
        counts.truncate(12);
        IndexSummary {
            generation: self.generation,
            root: self.root.display().to_string(),
            files_indexed: self.files_indexed,
            symbols: self.symbols.len(),
            tests: self.symbols.iter().filter(|s| s.is_test).count(),
            edges: self.edges.len(),
            scip_documents: self.scip_documents,
            languages: counts,
        }
    }

    /// Ranked symbol lookup by name, qualified name, signature, doc or file.
    pub fn find_symbols(&self, query: &str, exact: bool) -> Vec<&ProjectSymbol> {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(i32, &ProjectSymbol)> = self
            .symbols
            .iter()
            .filter_map(|symbol| symbol_match_score(symbol, &needle).map(|score| (score, symbol)))
            .filter(|(score, _)| !exact || *score >= 90)
            .collect();
        hits.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.file.cmp(&b.1.file))
                .then_with(|| a.1.line.cmp(&b.1.line))
                .then_with(|| a.1.name.cmp(&b.1.name))
        });
        hits.into_iter().map(|(_, symbol)| symbol).collect()
    }

    /// Ranked full-text search over indexed documents.
    pub fn search_text(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        search::search(&self.documents, &self.token_index, query, limit)
    }

    /// Symbol-centric graph view (callers, callees, tests, dependencies).
    pub fn symbol_graph(&self, query: &str) -> Option<SymbolGraphReport> {
        graph::symbol_graph(self, query)
    }

    /// Assemble a bounded context package with per-item provenance.
    pub fn assemble_context(&self, request: &ContextRequest) -> ContextPackage {
        context::assemble(self, request)
    }
}

fn symbol_match_score(symbol: &ProjectSymbol, needle: &str) -> Option<i32> {
    let name = symbol.name.to_ascii_lowercase();
    let qualified = symbol.qualified_name.to_ascii_lowercase();
    let mut score = if name == needle {
        100
    } else if qualified == needle {
        90
    } else if name.starts_with(needle) {
        80
    } else if name.contains(needle) {
        65
    } else if qualified.contains(needle) {
        55
    } else if symbol
        .detail
        .as_deref()
        .map(|detail| detail.to_ascii_lowercase().contains(needle))
        .unwrap_or(false)
    {
        35
    } else if symbol
        .doc
        .as_deref()
        .map(|doc| doc.to_ascii_lowercase().contains(needle))
        .unwrap_or(false)
    {
        25
    } else if symbol.file.to_ascii_lowercase().contains(needle) {
        20
    } else {
        return None;
    };
    if symbol.is_public {
        score += 2;
    }
    if symbol.is_test {
        score -= 3;
    }
    Some(score)
}

/// Render symbol lookup hits for tools / CLI output.
pub fn format_symbol_hits(symbols: &[&ProjectSymbol]) -> String {
    if symbols.is_empty() {
        return "(no symbols found)".to_string();
    }
    let mut out = String::new();
    for symbol in symbols {
        out.push_str(&format!(
            "{} [{}] {}:{}-{}",
            symbol.name,
            symbol.kind.as_str(),
            symbol.file,
            symbol.line,
            symbol.end_line
        ));
        if symbol.is_test {
            out.push_str(" (test)");
        }
        out.push('\n');
        if let Some(detail) = &symbol.detail {
            out.push_str(&format!("    {detail}\n"));
        }
        if let Some(doc) = &symbol.doc {
            out.push_str(&format!("    /// {doc}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};

use uuid::Uuid;

use super::*;

fn temp_repo(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("anuket-intel-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp repo");
    dir
}

fn write_file(dir: &Path, rel: &str, content: &str) {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write test file");
}

fn symbol<'a>(index: &'a ProjectIndex, name: &str) -> &'a ProjectSymbol {
    index
        .find_symbols(name, true)
        .into_iter()
        .find(|sym| sym.name == name)
        .unwrap_or_else(|| {
            panic!(
                "missing symbol {name}; have {:?}",
                index
                    .symbols
                    .iter()
                    .map(|sym| (sym.name.clone(), sym.kind))
                    .collect::<Vec<_>>()
            )
        })
}

fn has_edge(
    index: &ProjectIndex,
    from: &str,
    to: &str,
    kind: EdgeKind,
) -> bool {
    index
        .edges
        .iter()
        .any(|edge| edge.from == from && edge.to == to && edge.kind == kind)
}

#[test]
fn rust_index_extracts_symbols_graph_search_and_context() {
    let root = temp_repo("rust");
    write_file(
        &root,
        "src/lib.rs",
        r#"/// Adds numbers.
pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

pub struct Calculator {
    total: i32,
}

impl Calculator {
    /// Creates a calculator.
    pub fn new() -> Self {
        Self { total: 0 }
    }

    pub fn compute(&mut self, x: i32) -> i32 {
        let y = add(x, self.total);
        self.total = y;
        y
    }
}

pub fn total_of(x: i32) -> i32 {
    let mut calculator = Calculator::new();
    calculator.compute(x)
}
"#,
    );
    write_file(
        &root,
        "src/tests.rs",
        r#"use crate::Calculator;

#[test]
fn calculates_sum() {
    let mut calc = Calculator::new();
    assert_eq!(calc.compute(2), 2);
}
"#,
    );

    let index = ProjectIndex::build(&root).expect("build index");
    assert_eq!(index.files_indexed, 2);

    let add = symbol(&index, "add");
    assert_eq!(add.kind, SymbolKind::Function);
    assert!(add.is_public);
    assert!(!add.is_test);
    assert_eq!(add.source, "tree-sitter");
    assert_eq!(add.doc.as_deref(), Some("Adds numbers."));

    let calculator = symbol(&index, "Calculator");
    assert_eq!(calculator.kind, SymbolKind::Struct);

    let compute = symbol(&index, "compute");
    assert_eq!(compute.kind, SymbolKind::Method);
    assert!(compute.parent.is_some(), "method must be nested in impl");
    let parent_id = compute.parent.clone().expect("parent id");
    assert!(has_edge(
        &index,
        &symbol_node(&parent_id),
        &symbol_node(&compute.id),
        EdgeKind::Contains
    ));

    let test_fn = symbol(&index, "calculates_sum");
    assert!(test_fn.is_test);
    assert_eq!(test_fn.file, "src/tests.rs");

    // Call graph: compute -> add, test -> compute (Tests), test file -> lib.
    assert!(has_edge(
        &index,
        &symbol_node(&compute.id),
        &symbol_node(&add.id),
        EdgeKind::Calls
    ));
    assert!(has_edge(
        &index,
        &symbol_node(&test_fn.id),
        &symbol_node(&compute.id),
        EdgeKind::Tests
    ));
    assert!(has_edge(
        &index,
        &file_node("src/tests.rs"),
        &file_node("src/lib.rs"),
        EdgeKind::Imports
    ));

    // Exact lookup prefers the exact name.
    let hits = index.find_symbols("add", true);
    assert_eq!(hits.first().map(|sym| sym.name.as_str()), Some("add"));

    // Graph report for `compute`.
    let report = index.symbol_graph("compute").expect("graph report");
    assert_eq!(report.symbol.id, compute.id);
    assert!(
        report.callers.iter().any(|rel| rel.name == "total_of"),
        "callers: {:?}",
        report.callers
    );
    assert!(report.tests.iter().any(|rel| rel.name == "calculates_sum"));
    assert!(
        report.callees.iter().any(|rel| rel.name == "add"),
        "callees: {:?}",
        report.callees
    );
    assert!(
        report
            .dependents
            .iter()
            .any(|rel| rel.name == "src/tests.rs"),
        "dependents: {:?}",
        report.dependents
    );
    let rendered = graph::format_graph_report(&report);
    assert!(rendered.contains("callers ("));
    assert!(rendered.contains("add"));

    // Graph report resolved directly by symbol id.
    let by_id = index.symbol_graph_by_id(&compute.id).expect("by-id report");
    assert_eq!(by_id.symbol.id, compute.id);
    assert_eq!(by_id.total_relations(), report.total_relations());
    assert!(!by_id.is_empty());
    assert!(index.symbol_graph_by_id("no-such-symbol-id").is_none());

    // Full-text search.
    let hits = index.search_text("adds numbers", 5);
    assert!(!hits.is_empty(), "expected a doc-comment hit");
    assert_eq!(hits[0].file, "src/lib.rs");
    assert_eq!(hits[0].line, 1);
    assert!(!index.search_text("comput", 3).is_empty(), "prefix match");
    assert!(index.search_text("zzzznotpresent", 3).is_empty());

    // Context package with provenance.
    let package = index.assemble_context(&ContextRequest::new("compute sum"));
    assert!(!package.items.is_empty(), "expected context items");
    assert_eq!(package.generation, index.generation);
    assert!(package
        .items
        .iter()
        .any(|item| item.reason.starts_with("symbol-match: compute")));
    let total: usize = package
        .items
        .iter()
        .map(|item| item.content.chars().count())
        .sum();
    assert_eq!(total, package.total_chars);
    for item in &package.items {
        assert!(!item.reason.is_empty());
        assert_eq!(item.generation, index.generation);
        assert!(item.start_line >= 1 && item.end_line >= item.start_line);
        assert!(!item.content.trim().is_empty());
    }
    let rendered = package.render();
    assert!(rendered.contains("reason: "));
    assert!(rendered.contains("index generation:"));

    // Budget enforcement.
    let bounded = index.assemble_context(
        &ContextRequest::new("compute sum")
            .with_max_items(1)
            .with_max_chars(400)
            .with_max_lines(8),
    );
    assert!(bounded.items.len() <= 1, "items: {}", bounded.items.len());
    assert!(bounded.total_chars <= 400);
    assert!(bounded.items[0].end_line - bounded.items[0].start_line < 8);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn scip_ingest_merges_symbols_and_reference_edges() {
    let root = temp_repo("scip");
    write_file(
        &root,
        "src/lib.rs",
        r#"pub fn host() {
    let x = 1;
    bridge(x);
}
"#,
    );
    write_file(&root, "src/bridge.rs", "\n");
    let mut index = ProjectIndex::build(&root).expect("build index");
    let host = symbol(&index, "host").clone();

    let scip = r#"{
      "documents": [
        {
          "relative_path": "src/lib.rs",
          "language": "rust",
          "occurrences": [
            {"range": [2, 4, 11], "symbol": "scip-rust . . . bridge().", "symbol_roles": 8}
          ]
        },
        {
          "relative_path": "src/bridge.rs",
          "language": "rust",
          "occurrences": [
            {"range": [0, 7, 13], "symbol": "scip-rust . . . bridge().", "symbol_roles": 1}
          ],
          "symbols": [
            {
              "symbol": "scip-rust . . . bridge().",
              "kind": 12,
              "display_name": "bridge",
              "documentation": ["Bridge helper."]
            }
          ]
        }
      ]
    }"#;
    let summary = scip::ingest_scip_json(&mut index, scip).expect("ingest scip");
    assert_eq!(summary.documents, 2);
    assert_eq!(summary.new_symbols, 1);
    assert_eq!(summary.occurrences, 1);
    assert!(summary.new_edges >= 1);
    assert_eq!(index.scip_documents, 2);

    let bridge = symbol(&index, "bridge").clone();
    assert_eq!(bridge.source, "scip");
    assert_eq!(bridge.kind, SymbolKind::Function);
    assert_eq!(bridge.doc.as_deref(), Some("Bridge helper."));
    assert_eq!(bridge.file, "src/bridge.rs");
    assert_eq!(bridge.line, 1);

    assert!(has_edge(
        &index,
        &symbol_node(&host.id),
        &symbol_node(&bridge.id),
        EdgeKind::References
    ));
    assert!(has_edge(
        &index,
        &file_node("src/lib.rs"),
        &file_node("src/bridge.rs"),
        EdgeKind::DependsOn
    ));

    // Malformed JSON is rejected.
    assert!(scip::ingest_scip_json(&mut index, "{ not json").is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn lexical_languages_extract_symbols_and_imports() {
    let root = temp_repo("lexical");
    write_file(
        &root,
        "app.py",
        r#"class Greeter:
    def greet(self, name):
        return f"hi {name}"

def test_greeter():
    greet = Greeter()
    return greet
"#,
    );
    write_file(
        &root,
        "web/util.ts",
        r#"export function helper(): string {
    return "ok";
}
"#,
    );
    write_file(
        &root,
        "web/app.ts",
        r#"import { helper } from "./util";

export class Widget {
    render(): string {
        return helper();
    }
}

export function boot() {
    return new Widget();
}
"#,
    );
    write_file(
        &root,
        "pkg/server.go",
        r#"package pkg

type Server struct{}

func (s *Server) Start() error {
    return nil
}

func NewServer() *Server {
    return &Server{}
}
"#,
    );

    let index = ProjectIndex::build(&root).expect("build index");

    let greeter = symbol(&index, "Greeter");
    assert_eq!(greeter.kind, SymbolKind::Class);
    assert_eq!(greeter.language, "python");
    assert!(greeter.is_public);
    let greet = symbol(&index, "greet");
    assert_eq!(greet.kind, SymbolKind::Method);
    assert_eq!(greet.parent.as_deref(), Some(greeter.id.as_str()));
    assert_eq!(greet.qualified_name, "Greeter.greet");
    let test_greeter = symbol(&index, "test_greeter");
    assert!(test_greeter.is_test);
    assert_eq!(test_greeter.kind, SymbolKind::Function);

    let widget = symbol(&index, "Widget");
    assert_eq!(widget.kind, SymbolKind::Class);
    assert_eq!(widget.language, "typescript");
    let render = symbol(&index, "render");
    assert_eq!(render.kind, SymbolKind::Method);
    assert_eq!(render.parent.as_deref(), Some(widget.id.as_str()));
    let boot = symbol(&index, "boot");
    assert_eq!(boot.kind, SymbolKind::Function);
    assert!(boot.is_public);
    let helper = symbol(&index, "helper");
    assert_eq!(helper.file, "web/util.ts");
    assert!(has_edge(
        &index,
        &file_node("web/app.ts"),
        &file_node("web/util.ts"),
        EdgeKind::Imports
    ));

    let server = symbol(&index, "Server");
    assert_eq!(server.kind, SymbolKind::Struct);
    assert_eq!(server.language, "go");
    let start = symbol(&index, "Start");
    assert_eq!(start.kind, SymbolKind::Method);
    assert_eq!(start.qualified_name, "Server.Start");
    assert!(start.is_public);
    let new_server = symbol(&index, "NewServer");
    assert_eq!(new_server.kind, SymbolKind::Function);
    assert!(new_server.is_public);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn context_includes_architecture_notes_and_recent_changes() {
    let root = temp_repo("context");
    write_file(
        &root,
        "README.md",
        "# Demo\n\n## Architecture\nThe watcher pipeline scans files and builds the index.\n",
    );
    write_file(
        &root,
        "src/indexer.rs",
        r#"pub fn build_index() -> usize {
    42
}

pub fn refresh() -> usize {
    build_index()
}
"#,
    );
    let mut index = ProjectIndex::build(&root).expect("build index");
    index = index.with_generation(7);

    let request = ContextRequest::new("watcher pipeline index")
        .with_focus_file("src/indexer.rs")
        .with_recent_changes(vec![RecentChange {
            path: "src/indexer.rs".to_string(),
            commit: Some("abc1234".to_string()),
            summary: "add indexer".to_string(),
        }]);
    let package = index.assemble_context(&request);
    assert_eq!(package.generation, 7);
    assert!(
        package
            .items
            .iter()
            .any(|item| item.path == "README.md" && item.reason == "architecture-note"),
        "items: {:?}",
        package
            .items
            .iter()
            .map(|item| (&item.path, &item.reason))
            .collect::<Vec<_>>()
    );
    let recent = package
        .items
        .iter()
        .find(|item| item.commit.as_deref() == Some("abc1234"));
    assert!(recent.is_some(), "expected a recent-change item");
    assert!(package
        .items
        .iter()
        .all(|item| item.generation == 7));

    // Persisted-style index: documents empty until loaded.
    let mut reloaded = ProjectIndex::from_parts(&root, 3, 0, 0, index.symbols.clone(), index.edges.clone());
    assert!(reloaded.document("src/indexer.rs").is_none());
    reloaded.load_documents().expect("load documents");
    assert!(reloaded.document("README.md").is_some());
    let package = reloaded.assemble_context(&ContextRequest::new("build_index"));
    assert_eq!(package.generation, 3);
    assert!(package
        .items
        .iter()
        .any(|item| item.symbol.as_deref() == Some("build_index")));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn incremental_delta_refreshes_only_changed_files() {
    let root = temp_repo("incremental");
    write_file(
        &root,
        "src/lib.rs",
        r#"/// Alpha docs.
pub fn alpha() -> i32 {
    1
}

pub fn beta() -> i32 {
    alpha()
}
"#,
    );
    write_file(
        &root,
        "src/helper.rs",
        r#"pub fn helper() -> i32 {
    2
}
"#,
    );
    write_file(
        &root,
        "src/old.rs",
        r#"pub fn obsolete_symbol() -> i32 {
    // obsolete_marker
    3
}
"#,
    );
    let mut index = ProjectIndex::build(&root).expect("build index");
    assert_eq!(index.files_indexed, 3);
    let alpha_doc = symbol(&index, "alpha").doc.clone();

    let mut watcher = WorkspaceWatcher::new(&root);
    assert!(watcher.poll().is_empty());

    write_file(
        &root,
        "src/lib.rs",
        r#"/// Alpha docs.
pub fn alpha() -> i32 {
    1
}

pub fn gamma() -> i32 {
    // gamma_marker
    alpha()
}
"#,
    );
    write_file(
        &root,
        "src/new.rs",
        r#"use crate::helper::helper;

pub fn delta_symbol() -> i32 {
    // delta_marker
    helper()
}
"#,
    );
    fs::remove_file(root.join("src/old.rs")).expect("remove old file");

    let delta = watcher.poll();
    assert_eq!(delta.added, vec!["src/new.rs"]);
    assert_eq!(delta.modified, vec!["src/lib.rs"]);
    assert_eq!(delta.removed, vec!["src/old.rs"]);

    let update = index.apply_delta(&delta).expect("apply delta");
    assert_eq!(update.added, 1);
    assert_eq!(update.modified, 1);
    assert_eq!(update.removed, 1);
    assert_eq!(update.files_indexed, 3);
    assert_eq!(update.symbols, index.symbols.len());
    assert_eq!(update.edges, index.edges.len());
    assert!(update.render().contains("1 added"));

    // Untouched file and modified file symbols reflect the new state.
    assert_eq!(symbol(&index, "alpha").doc, alpha_doc);
    assert!(index.find_symbols("beta", true).is_empty());
    assert!(index.find_symbols("obsolete_symbol", true).is_empty());
    let gamma = symbol(&index, "gamma").clone();
    let delta_symbol = symbol(&index, "delta_symbol").clone();
    let helper = symbol(&index, "helper").clone();
    let alpha = symbol(&index, "alpha").clone();

    // Rebuilt graph edges point at the updated symbols.
    assert!(has_edge(
        &index,
        &symbol_node(&gamma.id),
        &symbol_node(&alpha.id),
        EdgeKind::Calls
    ));
    assert!(has_edge(
        &index,
        &symbol_node(&delta_symbol.id),
        &symbol_node(&helper.id),
        EdgeKind::Calls
    ));
    assert!(has_edge(
        &index,
        &file_node("src/new.rs"),
        &file_node("src/helper.rs"),
        EdgeKind::Imports
    ));
    let report = index.symbol_graph("alpha").expect("alpha report");
    assert!(report.callers.iter().any(|rel| rel.name == "gamma"));
    assert!(!report.callers.iter().any(|rel| rel.name == "beta"));

    // Documents and the token index were refreshed for changed files only.
    assert!(index.document("src/old.rs").is_none());
    assert!(index.document("src/new.rs").is_some());
    // Query terms also split snake_case, so assert on the removed-file/uniquely
    // removed tokens rather than on shared subtokens such as `marker`.
    assert!(index.search_text("obsolete", 5).is_empty());
    assert!(index
        .search_text("obsolete_marker", 5)
        .iter()
        .all(|hit| hit.file != "src/old.rs"));
    assert!(index
        .search_text("delta_marker", 5)
        .iter()
        .any(|hit| hit.file == "src/new.rs"));
    assert!(index.search_text("removed", 5).is_empty());
    assert!(index
        .search_text("helper", 5)
        .iter()
        .any(|hit| hit.file == "src/helper.rs"));

    // Empty deltas are a no-op.
    let noop = index.apply_delta(&WatchDelta::default()).expect("noop delta");
    assert!(noop.is_empty());
    assert_eq!(noop.files_indexed, 3);

    // A modify entry for a file that no longer exists degrades to a removal.
    let vanished = WatchDelta {
        modified: vec!["src/new.rs".to_string()],
        ..WatchDelta::default()
    };
    fs::remove_file(root.join("src/new.rs")).expect("remove new file");
    let update = index.apply_delta(&vanished).expect("apply vanished");
    assert_eq!(update.modified, 0);
    assert_eq!(update.removed, 1);
    assert_eq!(update.files_indexed, 2);
    assert!(index.find_symbols("delta_symbol", true).is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn read_source_file_rejects_unsafe_or_skipped_paths() {
    let root = temp_repo("read-source");
    write_file(&root, "src/lib.rs", "pub fn ok() {}\n");
    write_file(&root, "target/artifact.rs", "pub fn skipped() {}\n");
    write_file(&root, ".hidden/file.rs", "pub fn hidden() {}\n");
    write_file(&root, "notes.bin", "binary-ish");

    let good = symbols::read_source_file(&root, "src\\lib.rs").expect("valid file");
    assert_eq!(good.relative, "src/lib.rs");
    assert_eq!(good.language, "rust");
    assert!(good.is_code);
    assert_eq!(good.lines, vec!["pub fn ok() {}"]);

    assert!(symbols::read_source_file(&root, "target/artifact.rs").is_none());
    assert!(symbols::read_source_file(&root, ".hidden/file.rs").is_none());
    assert!(symbols::read_source_file(&root, "notes.bin").is_none());
    assert!(symbols::read_source_file(&root, "src/../src/lib.rs").is_none());
    assert!(symbols::read_source_file(&root, "src/missing.rs").is_none());
    let absolute = root.join("src/lib.rs").to_string_lossy().to_string();
    assert!(symbols::read_source_file(&root, &absolute).is_none());

    let _ = fs::remove_dir_all(&root);
}

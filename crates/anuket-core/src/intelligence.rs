//! Project intelligence orchestration (Phase 9, §4.4 / §7.5).
//!
//! The pure index engine lives in `anuket-project::intelligence`; this module
//! binds it to the shared store so builds, SCIP ingestion and context
//! retrieval provenance are persisted per project.

pub use anuket_project::intelligence::*;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anuket_storage::{ContextRetrievalRow, IndexGenerationRow, ProjectEdgeRow, ProjectSymbolRow};
use anyhow::{Context, Result};
use uuid::Uuid;

use crate::AppCore;

impl AppCore {
    fn require_project(&self) -> Result<(Uuid, PathBuf)> {
        let project = self
            .project
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("open a project before using project intelligence"))?;
        Ok((project.id, project.root.clone()))
    }

    fn next_index_generation(&self, project_id: Uuid) -> Result<u64> {
        Ok(self
            .storage
            .latest_index_generation(project_id)?
            .map(|row| row.generation + 1)
            .unwrap_or(1))
    }

    /// Build a fresh in-memory index for the open project, carrying the next
    /// (unpersisted) generation number.
    pub fn build_project_index(&self) -> Result<ProjectIndex> {
        let (project_id, root) = self.require_project()?;
        let generation = self.next_index_generation(project_id)?;
        let index = ProjectIndex::build(&root)?;
        Ok(index.with_generation(generation))
    }

    /// Build a fresh index from the working tree and persist it as the next
    /// generation (symbols, edges and a history row).
    pub fn reindex_project(&self) -> Result<IndexSummary> {
        let (project_id, _) = self.require_project()?;
        let index = self.build_project_index()?;
        self.persist_project_index(project_id, &index)?;
        Ok(index.summary())
    }

    /// Load the latest persisted index generation (documents are not read
    /// until [`ProjectIndex::load_documents`] is called).
    pub fn load_persisted_project_index(&self) -> Result<Option<ProjectIndex>> {
        let (project_id, _) = self.require_project()?;
        let Some(row) = self.storage.latest_index_generation(project_id)? else {
            return Ok(None);
        };
        let symbols = self
            .storage
            .load_project_symbols(project_id)?
            .iter()
            .map(symbol_from_row)
            .collect();
        let edges = self
            .storage
            .load_project_edges(project_id)?
            .iter()
            .filter_map(edge_from_row)
            .collect();
        Ok(Some(ProjectIndex::from_parts(
            row.root,
            row.generation,
            row.files_indexed,
            row.scip_documents,
            symbols,
            edges,
        )))
    }

    /// Index used by read-only intelligence queries: the latest persisted
    /// generation with freshly read documents, or a fresh in-memory build when
    /// nothing has been persisted yet.
    pub fn project_index_for_queries(&self) -> Result<ProjectIndex> {
        match self.load_persisted_project_index()? {
            Some(mut index) => {
                index.load_documents()?;
                Ok(index)
            }
            None => self.build_project_index(),
        }
    }

    /// Merge a SCIP JSON export into the project index and persist the result
    /// as a new generation. Starts from the latest persisted snapshot when one
    /// exists, otherwise from a fresh build.
    pub fn ingest_scip_index(&self, json_text: &str) -> Result<ScipIngestSummary> {
        let (project_id, root) = self.require_project()?;
        let mut index = match self.load_persisted_project_index()? {
            Some(index) => index,
            None => ProjectIndex::build(&root)?,
        };
        index.load_documents()?;
        let generation = self.next_index_generation(project_id)?;
        index = index.with_generation(generation);
        let summary = anuket_project::intelligence::scip::ingest_scip_json(&mut index, json_text)?;
        self.persist_project_index(project_id, &index)?;
        Ok(summary)
    }

    /// Persist an assembled context package as a retrieval provenance record.
    pub fn record_context_retrieval(&self, package: &ContextPackage) -> Result<Uuid> {
        let (project_id, _) = self.require_project()?;
        let id = Uuid::new_v4();
        let row = ContextRetrievalRow {
            id,
            project_id,
            generation: package.generation,
            query: package.query.clone(),
            item_count: package.items.len(),
            total_chars: package.total_chars,
            package_json: serde_json::to_string(package)?,
            created_at_ms: 0,
        };
        self.storage.record_context_retrieval(&row)?;
        Ok(id)
    }

    /// Assemble a context package for the open project and record its
    /// provenance in one step.
    pub fn assemble_project_context(&self, request: &ContextRequest) -> Result<ContextPackage> {
        let index = self.project_index_for_queries()?;
        let package = index.assemble_context(request);
        self.record_context_retrieval(&package)?;
        Ok(package)
    }

    fn persist_project_index(
        &self,
        project_id: Uuid,
        index: &ProjectIndex,
    ) -> Result<IndexGenerationRow> {
        let row = IndexGenerationRow {
            id: Uuid::new_v4(),
            project_id,
            generation: index.generation,
            root: index.root.to_string_lossy().into_owned(),
            files_indexed: index.files_indexed,
            symbol_count: index.symbols.len(),
            edge_count: index.edges.len(),
            scip_documents: index.scip_documents,
            created_at_ms: 0,
        };
        let symbols: Vec<ProjectSymbolRow> = index.symbols.iter().map(symbol_to_row).collect();
        let edges: Vec<ProjectEdgeRow> = index.edges.iter().map(edge_to_row).collect();
        self.storage
            .record_index_generation(&row, &symbols, &edges)?;
        Ok(row)
    }
}

/// Convert an indexed symbol into its persisted row shape.
pub fn symbol_to_row(symbol: &ProjectSymbol) -> ProjectSymbolRow {
    ProjectSymbolRow {
        symbol_id: symbol.id.clone(),
        name: symbol.name.clone(),
        qualified_name: Some(symbol.qualified_name.clone()),
        kind: symbol.kind.as_str().to_string(),
        file: symbol.file.clone(),
        line: symbol.line,
        end_line: symbol.end_line,
        col: symbol.col,
        detail: symbol.detail.clone(),
        parent: symbol.parent.clone(),
        language: symbol.language.clone(),
        is_test: symbol.is_test,
        is_public: symbol.is_public,
        doc: symbol.doc.clone(),
        source: symbol.source.clone(),
    }
}

/// Convert a persisted symbol row back into the domain type.
pub fn symbol_from_row(row: &ProjectSymbolRow) -> ProjectSymbol {
    ProjectSymbol {
        id: row.symbol_id.clone(),
        name: row.name.clone(),
        qualified_name: row
            .qualified_name
            .clone()
            .unwrap_or_else(|| row.name.clone()),
        kind: SymbolKind::parse(&row.kind).unwrap_or(SymbolKind::Other),
        file: row.file.clone(),
        line: row.line,
        end_line: row.end_line.max(row.line),
        col: row.col,
        detail: row.detail.clone(),
        parent: row.parent.clone(),
        language: row.language.clone(),
        is_test: row.is_test,
        is_public: row.is_public,
        doc: row.doc.clone(),
        source: row.source.clone(),
    }
}

/// Convert an indexed graph edge into its persisted row shape.
pub fn edge_to_row(edge: &ProjectEdge) -> ProjectEdgeRow {
    ProjectEdgeRow {
        from_node: edge.from.clone(),
        to_node: edge.to.clone(),
        kind: edge.kind.as_str().to_string(),
        file: edge.file.clone(),
        line: edge.line,
    }
}

/// Convert a persisted edge row back into the domain type (unknown kinds are
/// skipped so future schema additions never poison a load).
pub fn edge_from_row(row: &ProjectEdgeRow) -> Option<ProjectEdge> {
    let kind = EdgeKind::parse(&row.kind)?;
    Some(ProjectEdge {
        from: row.from_node.clone(),
        to: row.to_node.clone(),
        kind,
        file: row.file.clone(),
        line: row.line,
    })
}

/// Parse `git log --name-only --pretty=format:%H<US>%s` output into recent
/// change entries (one per touched file, newest first, deduplicated).
pub fn parse_git_log_recent_changes(output: &str, limit: usize) -> Vec<RecentChange> {
    let mut out: Vec<RecentChange> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut current: Option<(String, String)> = None;
    for line in output.lines() {
        if out.len() >= limit {
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((sha, subject)) = line.split_once('\u{1f}') {
            let short: String = sha.chars().take(7).collect();
            current = Some((short, subject.trim().to_string()));
        } else if let Some((commit, summary)) = &current {
            let path = line.replace('\\', "/");
            if seen.insert((path.clone(), commit.clone())) {
                out.push(RecentChange {
                    path,
                    commit: Some(commit.clone()),
                    summary: summary.clone(),
                });
            }
        }
    }
    out
}

/// Collect bounded recent-change provenance from the repository's git log.
/// Returns an empty list when git is unavailable or the root is not a repo.
pub fn recent_git_changes(root: &Path, limit: usize) -> Vec<RecentChange> {
    if limit == 0 {
        return Vec::new();
    }
    let format_arg = format!("--pretty=format:%H{}%s", '\u{1f}');
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=false", "log", "-n", &limit.to_string()])
        .args(["--name-only", &format_arg])
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            parse_git_log_recent_changes(&text, limit)
        }
        _ => Vec::new(),
    }
}

/// Convenience wrapper used by tools / callers that only have a project root.
pub fn assemble_context_for_root(root: &Path, request: &ContextRequest) -> Result<ContextPackage> {
    let index = ProjectIndex::build(root)?;
    Ok(index.assemble_context(request))
}

/// Load a persisted index or build a fresh one for a bare path (helper for
/// callers outside `AppCore`).
pub fn build_index_for_root(root: &Path) -> Result<ProjectIndex> {
    ProjectIndex::build(root).with_context(|| format!("build project index for {}", root.display()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use anuket_events::EventBus;
    use anuket_storage::Storage;

    use super::*;

    fn temp_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("anuket-core-intel-{tag}-{}", Uuid::new_v4()));
        fs::create_dir_all(dir.join("src")).expect("create temp repo");
        dir
    }

    fn write_file(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, content).expect("write file");
    }

    fn open_core(root: &Path) -> AppCore {
        let storage = Storage::in_memory().expect("in-memory storage");
        let mut core = AppCore::new(storage, EventBus::new(64));
        core.open_project(root).expect("open project");
        core
    }

    #[test]
    fn reindex_persists_generations_and_context_provenance() {
        let root = temp_repo("persist");
        write_file(
            &root,
            "src/lib.rs",
            "/// Adds numbers.\npub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\npub fn total(x: i32) -> i32 {\n    add(x, 1)\n}\n",
        );
        let core = open_core(&root);

        let first = core.reindex_project().expect("first reindex");
        assert_eq!(first.generation, 1);
        assert!(first.symbols >= 2, "symbols: {}", first.symbols);
        assert!(first.edges >= 1, "edges: {}", first.edges);

        let loaded = core
            .load_persisted_project_index()
            .expect("load persisted")
            .expect("persisted index present");
        assert_eq!(loaded.generation, 1);
        assert!(loaded
            .find_symbols("add", true)
            .iter()
            .any(|symbol| symbol.name == "add"));

        let second = core.reindex_project().expect("second reindex");
        assert_eq!(second.generation, 2);
        let generations = core
            .storage
            .list_index_generations(core.project_id().expect("project id"))
            .expect("list generations");
        assert_eq!(generations.len(), 2);

        let index = core.project_index_for_queries().expect("query index");
        assert_eq!(index.generation, 2);
        assert!(!index.search_text("adds numbers", 5).is_empty());

        let package = index.assemble_context(&ContextRequest::new("add numbers"));
        assert!(!package.items.is_empty());
        assert_eq!(package.generation, 2);
        let retrieval_id = core
            .record_context_retrieval(&package)
            .expect("record retrieval");
        let rows = core
            .storage
            .load_context_retrievals(core.project_id().expect("project id"), 5)
            .expect("load retrievals");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, retrieval_id);
        assert_eq!(rows[0].generation, 2);
        assert_eq!(rows[0].query, "add numbers");
        assert_eq!(rows[0].item_count, package.items.len());
        let parsed: ContextPackage = serde_json::from_str(&rows[0].package_json).expect("package json");
        assert_eq!(parsed, package);

        // `assemble_project_context` loads, assembles and records in one step.
        let direct = core
            .assemble_project_context(&ContextRequest::new("total"))
            .expect("assemble project context");
        assert!(!direct.items.is_empty());
        let rows = core
            .storage
            .load_context_retrievals(core.project_id().expect("project id"), 5)
            .expect("load retrievals");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].query, "total");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scip_ingest_persists_next_generation() {
        let root = temp_repo("scip");
        write_file(
            &root,
            "src/lib.rs",
            "pub fn host() {\n    let x = 1;\n    bridge(x);\n}\n",
        );
        write_file(&root, "src/bridge.rs", "\n");
        let core = open_core(&root);
        let first = core.reindex_project().expect("reindex");
        assert_eq!(first.generation, 1);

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
        let summary = core.ingest_scip_index(scip).expect("ingest scip");
        assert_eq!(summary.documents, 2);
        assert_eq!(summary.new_symbols, 1);
        assert!(summary.new_edges >= 1);

        let persisted = core
            .load_persisted_project_index()
            .expect("load persisted")
            .expect("persisted index");
        assert_eq!(persisted.generation, 2);
        assert_eq!(persisted.scip_documents, 2);
        let bridge = persisted
            .find_symbols("bridge", true)
            .into_iter()
            .find(|symbol| symbol.name == "bridge")
            .expect("bridge symbol");
        assert_eq!(bridge.source, "scip");
        assert_eq!(bridge.doc.as_deref(), Some("Bridge helper."));
        assert!(persisted.edges.iter().any(|edge| {
            edge.kind == EdgeKind::References
                && edge.to.starts_with("symbol:")
                && edge.to.ends_with(":bridge")
        }));

        // Malformed SCIP leaves the persisted generation untouched.
        assert!(core.ingest_scip_index("{ nope").is_err());
        assert_eq!(
            core.storage
                .latest_index_generation(core.project_id().expect("project id"))
                .expect("latest")
                .expect("row")
                .generation,
            2
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn git_log_parser_extracts_recent_changes() {
        let log = "abcdef1234567890\u{1f}Add parser\nsrc/lib.rs\nREADME.md\n\n0123456789abcdef\u{1f}Initial commit\nsrc/main.rs\n";
        let changes = parse_git_log_recent_changes(log, 8);
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].path, "src/lib.rs");
        assert_eq!(changes[0].commit.as_deref(), Some("abcdef1"));
        assert_eq!(changes[0].summary, "Add parser");
        assert_eq!(changes[1].path, "README.md");
        assert_eq!(changes[2].path, "src/main.rs");
        assert_eq!(changes[2].commit.as_deref(), Some("0123456"));

        let limited = parse_git_log_recent_changes(log, 1);
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].path, "src/lib.rs");

        // Non-git temp directory yields no provenance instead of failing.
        let dir = temp_repo("nogit");
        let _ = recent_git_changes(&dir, 4);
        let _ = fs::remove_dir_all(&dir);
    }
}

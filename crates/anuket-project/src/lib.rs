//! Project / repository root (§7.3).
//!
//! A project owns a main workspace (human editing + integration). Task
//! workspaces (git worktrees) arrive in a later phase.
//!
//! [`intelligence`] implements the Phase 9 project intelligence service
//! (§4.4 / §7.5): tree-sitter symbol indexing, a symbol/dependency graph,
//! SCIP JSON ingestion, an in-memory full-text index, and a bounded context
//! assembler with retrieval provenance.

pub mod intelligence;

use std::path::PathBuf;

use anuket_policy::PermissionProfile;
use anuket_workspace::Workspace;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    pub root: PathBuf,
    pub main_workspace: Workspace,
}

impl Project {
    pub fn open(root: impl Into<PathBuf>) -> std::io::Result<Self> {
        let root = root.into();
        let abs = std::fs::canonicalize(&root)?;
        let name = abs
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("project")
            .to_string();
        let main_workspace = Workspace::new(abs.clone(), PermissionProfile::default());
        Ok(Self {
            id: Uuid::new_v4(),
            name,
            root: abs,
            main_workspace,
        })
    }
}

//! Append-only journal backing the demo agent.
//!
//! Records are plain `kind | detail` lines so the file can be inspected with
//! any text editor or tailed while the `agent` loop is running. The schema in
//! `data/schema.sql` mirrors the same two columns for SQL tooling.

use std::fs::{self, OpenOptions};
use std::io::Write;

#[derive(Debug, Clone)]
pub struct Entry {
    pub kind: String,
    pub detail: String,
}

pub struct Journal {
    path: Option<String>,
    entries: Vec<Entry>,
}

impl Journal {
    pub fn open(path: &str) -> Result<Self, String> {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| format!("cannot open journal {path}: {error}"))?;
        Ok(Self {
            path: Some(path.to_string()),
            entries: Vec::new(),
        })
    }

    pub fn in_memory() -> Self {
        Self {
            path: None,
            entries: Vec::new(),
        }
    }

    pub fn record(&mut self, kind: &str, detail: &str) -> Result<(), String> {
        let entry = Entry {
            kind: kind.to_string(),
            detail: detail.to_string(),
        };
        if let Some(path) = &self.path {
            let line = format!("{} | {}\n", entry.kind, entry.detail);
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|error| format!("cannot write journal {path}: {error}"))?;
            file.write_all(line.as_bytes())
                .map_err(|error| format!("cannot append to {path}: {error}"))?;
        }
        self.entries.push(entry);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn last_n(&self, count: usize) -> Vec<Entry> {
        let start = self.entries.len().saturating_sub(count);
        self.entries[start..].to_vec()
    }

    pub fn export_markdown(&self) -> String {
        let mut out = String::from("# Demo journal\n\n");
        for entry in &self.entries {
            if entry.kind == "task" {
                out.push_str(&format!("## {}\n\n", entry.detail));
            } else if entry.kind == "summary" {
                out.push_str(&format!("> {}\n\n", entry.detail));
            } else {
                out.push_str(&format!("- **{}** {}\n", entry.kind, entry.detail));
            }
        }
        out
    }

    pub fn wipe(path: &str) -> Result<(), String> {
        fs::write(path, "").map_err(|error| format!("cannot truncate {path}: {error}"))
    }
}

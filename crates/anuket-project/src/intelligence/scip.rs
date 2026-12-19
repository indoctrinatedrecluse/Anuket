//! SCIP JSON ingestion (§7.5): merge external indexer output (documents,
//! symbol metadata, definitions and references) into the project index.
//!
//! The parser accepts the standard `scip` JSON export shape in a tolerant
//! way (`relative_path` / `relativePath`, `symbol_roles` / `symbolRoles`) so
//! indexes produced by different tool versions can be loaded.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    file_node, symbol_id_for, symbol_node, symbols, EdgeKind, ProjectEdge, ProjectIndex,
    ProjectSymbol, SymbolKind,
};

/// Outcome of ingesting one SCIP JSON document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScipIngestSummary {
    pub documents: usize,
    pub occurrences: usize,
    pub new_symbols: usize,
    pub new_edges: usize,
    pub skipped: usize,
}

struct Occurrence {
    moniker: String,
    line: usize,
    col: usize,
    end_line: usize,
    is_definition: bool,
    is_test: bool,
}

struct ParsedDoc {
    rel_path: String,
    language: String,
    meta: HashMap<String, (String, SymbolKind, Option<String>)>,
    occurrences: Vec<Occurrence>,
}

/// Ingest SCIP JSON into `index`, adding SCIP-only symbols and edges.
pub fn ingest_scip_json(index: &mut ProjectIndex, json_text: &str) -> Result<ScipIngestSummary> {
    let value: Value = serde_json::from_str(json_text).context("parse SCIP JSON")?;
    let raw_documents = value
        .get("documents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut summary = ScipIngestSummary::default();
    let mut parsed_docs: Vec<ParsedDoc> = Vec::new();
    for doc_value in &raw_documents {
        let Some(doc) = doc_value.as_object() else {
            summary.skipped += 1;
            continue;
        };
        let rel_path = doc
            .get("relative_path")
            .or_else(|| doc.get("relativePath"))
            .and_then(Value::as_str)
            .map(|path| path.replace('\\', "/"));
        let Some(rel_path) = rel_path.filter(|path| !path.is_empty()) else {
            summary.skipped += 1;
            continue;
        };
        let language = doc
            .get("language")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                symbols::language_for_relative(&rel_path)
                    .map(|(language, _, _)| language.to_string())
                    .unwrap_or_else(|| "unknown".to_string())
            });
        let mut meta: HashMap<String, (String, SymbolKind, Option<String>)> = HashMap::new();
        if let Some(symbol_values) = doc.get("symbols").and_then(Value::as_array) {
            for sym in symbol_values {
                let Some(moniker) = sym.get("symbol").and_then(Value::as_str) else {
                    continue;
                };
                let raw_display = sym
                    .get("display_name")
                    .or_else(|| sym.get("displayName"))
                    .and_then(Value::as_str);
                let name = raw_display
                    .map(display_name_tail)
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| moniker_tail(moniker));
                if name.is_empty() {
                    continue;
                }
                let kind = sym
                    .get("kind")
                    .and_then(Value::as_i64)
                    .map(kind_from_scip)
                    .unwrap_or(SymbolKind::Other);
                let doc_text = scip_documentation(sym);
                meta.insert(moniker.to_string(), (name, kind, doc_text));
            }
        }
        let mut occurrences: Vec<Occurrence> = Vec::new();
        if let Some(occ_values) = doc.get("occurrences").and_then(Value::as_array) {
            for occ in occ_values {
                let Some(moniker) = occ.get("symbol").and_then(Value::as_str) else {
                    continue;
                };
                let Some(range) = occ.get("range").and_then(Value::as_array) else {
                    continue;
                };
                let nums: Vec<usize> = range
                    .iter()
                    .filter_map(|item| item.as_u64().map(|n| n as usize))
                    .collect();
                if nums.len() < 3 {
                    continue;
                }
                let line0 = nums[0];
                let col = nums[1];
                let end_line0 = if nums.len() >= 4 { nums[2] } else { line0 };
                let roles = occ
                    .get("symbol_roles")
                    .or_else(|| occ.get("symbolRoles"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                occurrences.push(Occurrence {
                    moniker: moniker.to_string(),
                    line: line0 + 1,
                    col,
                    end_line: end_line0 + 1,
                    is_definition: roles & 1 != 0,
                    is_test: roles & 0x20 != 0,
                });
            }
        }
        parsed_docs.push(ParsedDoc {
            rel_path,
            language,
            meta,
            occurrences,
        });
    }

    // Pass 1: definitions create (or reuse) symbols.
    let mut moniker_to_id: HashMap<String, String> = HashMap::new();
    for doc in &parsed_docs {
        summary.documents += 1;
        for occ in &doc.occurrences {
            if !occ.is_definition {
                continue;
            }
            if moniker_to_id.contains_key(&occ.moniker) {
                continue;
            }
            let (name, kind, doc_text) = doc
                .meta
                .get(&occ.moniker)
                .cloned()
                .unwrap_or_else(|| (moniker_tail(&occ.moniker), SymbolKind::Other, None));
            if name.is_empty() {
                summary.skipped += 1;
                continue;
            }
            let existing = index.symbols.iter().position(|sym| {
                sym.file == doc.rel_path && sym.name == name && sym.line.abs_diff(occ.line) <= 3
            });
            let symbol_id = if let Some(idx) = existing {
                let existing_symbol = &mut index.symbols[idx];
                if existing_symbol.doc.is_none() && doc_text.is_some() {
                    existing_symbol.doc = doc_text;
                }
                existing_symbol.id.clone()
            } else {
                let id = symbol_id_for(&doc.rel_path, occ.line, occ.col, &name);
                let is_test = occ.is_test || symbols::is_test_path(&doc.rel_path);
                index.symbols.push(ProjectSymbol {
                    id: id.clone(),
                    name: name.clone(),
                    qualified_name: name.clone(),
                    kind,
                    file: doc.rel_path.clone(),
                    line: occ.line,
                    end_line: occ.end_line.max(occ.line),
                    col: occ.col,
                    detail: None,
                    parent: None,
                    language: doc.language.clone(),
                    is_test,
                    is_public: !name.starts_with('_'),
                    doc: doc_text,
                    source: "scip".to_string(),
                });
                summary.new_symbols += 1;
                id
            };
            moniker_to_id.insert(occ.moniker.clone(), symbol_id);
        }
    }

    // Symbol indices per file for enclosing-scope lookups.
    let mut owners: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, sym) in index.symbols.iter().enumerate() {
        owners.entry(sym.file.clone()).or_default().push(idx);
    }
    let mut seen_edges: HashSet<(String, String, EdgeKind)> = index
        .edges
        .iter()
        .map(|edge| (edge.from.clone(), edge.to.clone(), edge.kind))
        .collect();

    // Pass 2: references become graph edges.
    for doc in &parsed_docs {
        for occ in &doc.occurrences {
            if occ.is_definition {
                continue;
            }
            summary.occurrences += 1;
            let Some(target_id) = moniker_to_id.get(&occ.moniker).cloned() else {
                summary.skipped += 1;
                continue;
            };
            let owner_idx = owners
                .get(&doc.rel_path)
                .and_then(|indices| enclosing_symbol_index(indices, &index.symbols, occ.line));
            let owner_id = owner_idx.map(|idx| index.symbols[idx].id.clone());
            let owner_is_test = owner_idx
                .map(|idx| index.symbols[idx].is_test)
                .unwrap_or_else(|| symbols::is_test_path(&doc.rel_path));
            let target_is_test = index
                .symbols
                .iter()
                .find(|sym| sym.id == target_id)
                .map(|sym| sym.is_test)
                .unwrap_or(false);
            let target_file = index
                .symbols
                .iter()
                .find(|sym| sym.id == target_id)
                .map(|sym| sym.file.clone());
            let from_node = match &owner_id {
                Some(id) => symbol_node(id),
                None => file_node(&doc.rel_path),
            };
            let to_node = symbol_node(&target_id);
            let kind = if owner_is_test && !target_is_test {
                EdgeKind::Tests
            } else {
                EdgeKind::References
            };
            if push_edge(
                index,
                &mut seen_edges,
                &from_node,
                &to_node,
                kind,
                &doc.rel_path,
                Some(occ.line),
            ) {
                summary.new_edges += 1;
            }
            if let Some(target_file) = target_file {
                if target_file != doc.rel_path
                    && push_edge(
                        index,
                        &mut seen_edges,
                        &file_node(&doc.rel_path),
                        &file_node(&target_file),
                        EdgeKind::DependsOn,
                        &doc.rel_path,
                        Some(occ.line),
                    )
                {
                    summary.new_edges += 1;
                }
            }
        }
    }
    index.scip_documents += summary.documents;
    Ok(summary)
}

fn push_edge(
    index: &mut ProjectIndex,
    seen: &mut HashSet<(String, String, EdgeKind)>,
    from: &str,
    to: &str,
    kind: EdgeKind,
    file: &str,
    line: Option<usize>,
) -> bool {
    if from == to {
        return false;
    }
    if seen.insert((from.to_string(), to.to_string(), kind)) {
        index.edges.push(ProjectEdge {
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

fn enclosing_symbol_index(
    sym_indices: &[usize],
    symbols: &[ProjectSymbol],
    line: usize,
) -> Option<usize> {
    let mut best: Option<usize> = None;
    for &idx in sym_indices {
        let Some(sym) = symbols.get(idx) else {
            continue;
        };
        if sym.line > line || line > sym.end_line {
            continue;
        }
        let better = match best {
            None => true,
            Some(cur_idx) => {
                let Some(cur) = symbols.get(cur_idx) else {
                    continue;
                };
                let sym_span = sym.end_line.saturating_sub(sym.line);
                let cur_span = cur.end_line.saturating_sub(cur.line);
                sym_span < cur_span || (sym_span == cur_span && sym.line > cur.line)
            }
        };
        if better {
            best = Some(idx);
        }
    }
    best
}

fn moniker_tail(moniker: &str) -> String {
    let trimmed = moniker.trim_end_matches(|c: char| matches!(c, '.' | ')' | '(' | '`' | '#' | '$' | ' '));
    let segment = trimmed
        .rsplit(['/', ' ', '.', '#', '$', ':', '\\'])
        .next()
        .unwrap_or(trimmed);
    let cleaned: String = segment
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if cleaned.is_empty() || cleaned.chars().all(|c| c.is_ascii_digit()) {
        // fall back to the first identifier-like token in the moniker
        trimmed
            .split(['/', ' ', '.', '#', '$', ':', '\\'])
            .rev()
            .find_map(|part| {
                let token: String = part
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if token.is_empty() || token.chars().all(|c| c.is_ascii_digit()) {
                    None
                } else {
                    Some(token)
                }
            })
            .unwrap_or_default()
    } else {
        cleaned
    }
}

fn display_name_tail(display: &str) -> String {
    let trimmed = display.trim();
    let head = trimmed.split('(').next().unwrap_or(trimmed).trim();
    let segment = head.rsplit("::").next().unwrap_or(head);
    let segment = segment.rsplit('.').next().unwrap_or(segment);
    let name: String = segment
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() {
        moniker_tail(display)
    } else {
        name
    }
}

fn kind_from_scip(kind: i64) -> SymbolKind {
    match kind {
        2 => SymbolKind::Module,
        3 | 4 => SymbolKind::Namespace,
        5 => SymbolKind::Class,
        6 | 9 => SymbolKind::Method,
        7 | 8 => SymbolKind::Field,
        10 => SymbolKind::Enum,
        11 => SymbolKind::Interface,
        12 => SymbolKind::Function,
        14 => SymbolKind::Const,
        22 => SymbolKind::Variant,
        23 => SymbolKind::Struct,
        26 => SymbolKind::TypeAlias,
        _ => SymbolKind::Other,
    }
}

fn scip_documentation(sym: &Value) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(docs) = sym.get("documentation").and_then(Value::as_array) {
        for item in docs {
            match item {
                Value::String(text) => parts.push(text.clone()),
                Value::Object(map) => {
                    if let Some(text) = map.get("text").and_then(Value::as_str) {
                        parts.push(text.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    if parts.is_empty() {
        if let Some(sig) = sym
            .get("signature_documentation")
            .or_else(|| sym.get("signatureDocumentation"))
        {
            if let Some(text) = sig.get("text").and_then(Value::as_str) {
                parts.push(text.to_string());
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(" ");
    let cleaned = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        None
    } else {
        Some(super::search::truncate_chars(&cleaned, 400))
    }
}

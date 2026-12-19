//! Inverted token index and ranked lexical search over indexed documents.
//!
//! Deliberately no vector database: lexical tokens (with snake/camel case
//! subtokens), prefix matching for query terms and a phrase boost give useful
//! results with deterministic ordering and bounded cost.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::IndexedDocument;

const MAX_QUERY_TERMS: usize = 8;
const MAX_LIMIT: usize = 200;
const MAX_SNIPPET_CHARS: usize = 200;

/// One token occurrence: document index + 1-based line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Posting {
    pub doc: u32,
    pub line: u32,
}

/// One ranked search hit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub file: String,
    pub line: usize,
    pub snippet: String,
    pub score: i32,
}

/// Tokenize text into lowercased identifier tokens plus subtokens split on
/// `_` and camelCase boundaries.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch);
        } else {
            flush_token(&mut current, &mut tokens);
        }
    }
    flush_token(&mut current, &mut tokens);
    tokens
}

fn flush_token(current: &mut String, tokens: &mut Vec<String>) {
    if current.is_empty() {
        return;
    }
    let lower = current.to_ascii_lowercase();
    if !lower.is_empty() {
        tokens.push(lower.clone());
        for part in split_identifier(current) {
            let part = part.to_ascii_lowercase();
            if !part.is_empty() && part != lower {
                tokens.push(part);
            }
        }
    }
    current.clear();
}

fn split_identifier(value: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = Vec::new();
    for piece in value.split('_') {
        if piece.is_empty() {
            continue;
        }
        let bytes = piece.as_bytes();
        let mut start = 0usize;
        for idx in 1..bytes.len() {
            let prev = bytes[idx - 1] as char;
            let cur = bytes[idx] as char;
            let boundary = (prev.is_lowercase() || prev.is_ascii_digit()) && cur.is_uppercase();
            if boundary {
                parts.push(&piece[start..idx]);
                start = idx;
            }
        }
        parts.push(&piece[start..]);
    }
    parts
}

/// Query terms: tokenized, lowercased and de-duplicated.
pub fn query_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for token in tokenize(query) {
        if !terms.contains(&token) {
            terms.push(token);
        }
        if terms.len() >= MAX_QUERY_TERMS {
            break;
        }
    }
    terms
}

/// Build the inverted index from all documents.
pub fn build_token_index(docs: &[IndexedDocument]) -> HashMap<String, Vec<Posting>> {
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    for (doc_idx, doc) in docs.iter().enumerate() {
        let doc_num = doc_idx as u32;
        for (line_idx, line) in doc.lines.iter().enumerate() {
            let mut tokens = tokenize(line);
            if tokens.is_empty() {
                continue;
            }
            tokens.sort();
            tokens.dedup();
            for token in tokens {
                index.entry(token).or_default().push(Posting {
                    doc: doc_num,
                    line: (line_idx + 1) as u32,
                });
            }
        }
    }
    index
}

/// Ranked search for `query` with at most `limit` hits.
pub fn search(
    docs: &[IndexedDocument],
    index: &HashMap<String, Vec<Posting>>,
    query: &str,
    limit: usize,
) -> Vec<SearchHit> {
    let query = query.trim();
    if query.is_empty() || limit == 0 || index.is_empty() {
        return Vec::new();
    }
    let limit = limit.min(MAX_LIMIT);
    let terms = query_terms(query);
    if terms.is_empty() {
        return Vec::new();
    }
    let mut scores: HashMap<(u32, u32), i32> = HashMap::new();
    for term in &terms {
        accumulate_term(index, term, &mut scores);
    }
    if scores.is_empty() {
        return Vec::new();
    }
    let phrase = query.to_ascii_lowercase();
    let multi_word = phrase.contains(char::is_whitespace);
    let mut hits: Vec<SearchHit> = Vec::with_capacity(scores.len());
    for ((doc_idx, line_no), mut score) in scores {
        let Some(doc) = docs.get(doc_idx as usize) else {
            continue;
        };
        let Some(line) = doc.line(line_no as usize) else {
            continue;
        };
        let file_lower = doc.relative.to_ascii_lowercase();
        for term in &terms {
            if file_lower.contains(term.as_str()) {
                score += 3;
            }
        }
        let line_lower = line.to_ascii_lowercase();
        if line_lower.contains(&phrase) {
            score += if multi_word { 30 } else { 12 };
        }
        let snippet = truncate_chars(line.trim(), MAX_SNIPPET_CHARS);
        hits.push(SearchHit {
            file: doc.relative.clone(),
            line: line_no as usize,
            snippet,
            score,
        });
    }
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
    });
    hits.truncate(limit);
    hits
}

fn accumulate_term(index: &HashMap<String, Vec<Posting>>, term: &str, scores: &mut HashMap<(u32, u32), i32>) {
    if let Some(postings) = index.get(term) {
        for posting in postings {
            *scores.entry((posting.doc, posting.line)).or_insert(0) += 10;
        }
    }
    if term.len() < 3 {
        return;
    }
    for (key, postings) in index {
        if key != term && key.starts_with(term) {
            for posting in postings {
                *scores.entry((posting.doc, posting.line)).or_insert(0) += 6;
            }
        }
    }
}

/// Render search hits for tools / CLI output.
pub fn format_hits(hits: &[SearchHit]) -> String {
    if hits.is_empty() {
        return "(no matches)".to_string();
    }
    let mut out = String::new();
    for hit in hits {
        out.push_str(&format!(
            "{}:{} [{}] {}\n",
            hit.file, hit.line, hit.score, hit.snippet
        ));
    }
    out
}

pub(crate) fn truncate_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_string();
    }
    let mut out: String = value.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

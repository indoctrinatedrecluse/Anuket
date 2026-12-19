//! Shared Document model (§6.4 / §19.4).
//!
//! The editor UI, agents, LSP, and refactors all edit through this API — never
//! through UI widgets. The scaffold stores lines in a vector; spike #1 swaps
//! the backing store to `cosmic_text::Buffer` (feature `native-editor`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anuket_workspace::Workspace;
use uuid::Uuid;

#[cfg(feature = "native-editor")]
pub mod layout;
#[cfg(feature = "native-editor")]
pub mod syntax;
#[cfg(feature = "native-editor")]
pub use layout::{DEFAULT_FONT_SIZE, DEFAULT_LINE_HEIGHT, EditorLayout};
#[cfg(feature = "native-editor")]
pub use syntax::{
    OutlineSymbol, SymbolKind, SyntaxError, SyntaxSnapshot, parse as parse_syntax,
    parse_rust as parse_rust_syntax, supports_language as supports_syntax_language,
};

#[derive(Debug, Clone)]
struct EditSnapshot {
    lines: Vec<String>,
    cursor: (usize, usize),
}

#[derive(Debug, Clone)]
pub struct Document {
    pub id: Uuid,
    pub path: PathBuf,
    pub version: u64,
    pub dirty: bool,
    lines: Vec<String>,
    undo_stack: Vec<EditSnapshot>,
    redo_stack: Vec<EditSnapshot>,
}

impl Document {
    pub fn from_text(path: PathBuf, text: &str) -> Self {
        Self {
            id: Uuid::new_v4(),
            path,
            version: 0,
            dirty: false,
            lines: split_lines(text),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Parse the current buffer with the native grammar for `language_id`
    /// (outline + structural syntax errors). Returns `None` for languages
    /// without a wired grammar.
    #[cfg(feature = "native-editor")]
    pub fn syntax_snapshot(&self, language_id: &str) -> Option<SyntaxSnapshot> {
        syntax::parse(language_id, &self.text())
    }

    /// Document outline from the native grammar (empty when unsupported).
    #[cfg(feature = "native-editor")]
    pub fn outline(&self, language_id: &str) -> Vec<OutlineSymbol> {
        self.syntax_snapshot(language_id)
            .map(|snapshot| snapshot.outline)
            .unwrap_or_default()
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Line text at `row` (empty when out of range).
    pub fn line(&self, row: usize) -> &str {
        self.lines.get(row).map(String::as_str).unwrap_or("")
    }

    /// Raw line storage (may be empty for an empty document).
    pub fn line_texts(&self) -> &[String] {
        &self.lines
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Whole-buffer replace. Increments version so derived state can invalidate.
    pub fn replace_all(&mut self, new_text: &str) {
        self.push_undo((0, 0));
        self.lines = split_lines(new_text);
        self.bump();
    }

    fn bump(&mut self) {
        self.version += 1;
        self.dirty = true;
    }

    fn push_undo(&mut self, cursor: (usize, usize)) {
        if self.undo_stack.len() >= 200 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(EditSnapshot {
            lines: self.lines.clone(),
            cursor,
        });
        self.redo_stack.clear();
    }

    fn ensure_rows(&mut self, row: usize) {
        while self.lines.len() <= row {
            self.lines.push(String::new());
        }
    }

    /// Undo the last edit, returning the cursor position to restore.
    pub fn undo(&mut self, current_cursor: (usize, usize)) -> Option<(usize, usize)> {
        let snapshot = self.undo_stack.pop()?;
        self.redo_stack.push(EditSnapshot {
            lines: std::mem::replace(&mut self.lines, snapshot.lines),
            cursor: current_cursor,
        });
        self.bump();
        Some(snapshot.cursor)
    }

    /// Redo the last undone edit, returning the cursor position to restore.
    pub fn redo(&mut self, current_cursor: (usize, usize)) -> Option<(usize, usize)> {
        let snapshot = self.redo_stack.pop()?;
        self.undo_stack.push(EditSnapshot {
            lines: std::mem::replace(&mut self.lines, snapshot.lines),
            cursor: current_cursor,
        });
        self.bump();
        Some(snapshot.cursor)
    }

    /// Insert text at a 0-based line / char-column.
    pub fn insert_text(&mut self, row: usize, col: usize, text: &str) -> (usize, usize) {
        if text.is_empty() {
            return (row, col);
        }
        self.push_undo((row, col));
        let cursor = self.insert_text_raw(row, col, text);
        self.bump();
        cursor
    }

    fn insert_text_raw(&mut self, row: usize, col: usize, text: &str) -> (usize, usize) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        self.ensure_rows(row);
        let line = self.lines[row].clone();
        let col = col.min(line.chars().count());
        let at = byte_index(&line, col);
        let pieces: Vec<&str> = normalized.split('\n').collect();
        if pieces.len() == 1 {
            let mut updated = String::with_capacity(line.len() + text.len());
            updated.push_str(&line[..at]);
            updated.push_str(pieces[0]);
            updated.push_str(&line[at..]);
            self.lines[row] = updated;
            return (row, col + pieces[0].chars().count());
        }
        let prefix = line[..at].to_string();
        let suffix = line[at..].to_string();
        let mut inserted: Vec<String> = Vec::with_capacity(pieces.len());
        inserted.push(format!("{prefix}{}", pieces[0]));
        for middle in &pieces[1..pieces.len() - 1] {
            inserted.push((*middle).to_string());
        }
        let last = pieces[pieces.len() - 1];
        inserted.push(format!("{last}{suffix}"));
        let last_cursor = (row + inserted.len() - 1, last.chars().count());
        self.lines.splice(row..=row, inserted);
        last_cursor
    }

    /// Insert a newline at the cursor with simple auto-indent (braces/colons
    /// open an extra indentation level). Returns the new cursor position.
    pub fn insert_newline(&mut self, row: usize, col: usize) -> (usize, usize) {
        self.push_undo((row, col));
        self.ensure_rows(row);
        let line = self.lines[row].clone();
        let col = col.min(line.chars().count());
        let at = byte_index(&line, col);
        let prefix = line[..at].to_string();
        let suffix = line[at..].to_string();
        let leading: String = prefix
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let trimmed = prefix.trim_end();
        let extra = if trimmed.ends_with('{') || trimmed.ends_with(':') || trimmed.ends_with('(') || trimmed.ends_with('[') {
            "    "
        } else {
            ""
        };
        let indent = format!("{leading}{extra}");
        self.lines[row] = prefix;
        self.lines.insert(row + 1, format!("{indent}{suffix}"));
        let cursor = (row + 1, indent.chars().count());
        self.bump();
        cursor
    }

    /// Backspace at the cursor (joins with the previous line at column 0).
    pub fn backspace(&mut self, row: usize, col: usize) -> (usize, usize) {
        if row >= self.lines.len() {
            return (row, col);
        }
        let line_len = self.lines[row].chars().count();
        let col = col.min(line_len);
        if col > 0 {
            self.push_undo((row, col));
            let line = self.lines[row].clone();
            let at = byte_index(&line, col);
            let prev = byte_index(&line, col - 1);
            let mut updated = String::with_capacity(line.len());
            updated.push_str(&line[..prev]);
            updated.push_str(&line[at..]);
            self.lines[row] = updated;
            self.bump();
            return (row, col - 1);
        }
        if row > 0 {
            self.push_undo((row, col));
            let current = self.lines.remove(row);
            let prev_len = self.lines[row - 1].chars().count();
            self.lines[row - 1].push_str(&current);
            self.bump();
            return (row - 1, prev_len);
        }
        (0, 0)
    }

    /// Delete forward at the cursor (joins the next line at end of line).
    pub fn delete_forward(&mut self, row: usize, col: usize) -> (usize, usize) {
        if row >= self.lines.len() {
            return (row, col);
        }
        let line_len = self.lines[row].chars().count();
        let col = col.min(line_len);
        if col < line_len {
            self.push_undo((row, col));
            let line = self.lines[row].clone();
            let at = byte_index(&line, col);
            let next = byte_index(&line, col + 1);
            let mut updated = String::with_capacity(line.len());
            updated.push_str(&line[..at]);
            updated.push_str(&line[next..]);
            self.lines[row] = updated;
            self.bump();
            return (row, col);
        }
        if row + 1 < self.lines.len() {
            self.push_undo((row, col));
            let next = self.lines.remove(row + 1);
            self.lines[row].push_str(&next);
            self.bump();
        }
        (row, col)
    }

    /// Delete a whole line; returns the new cursor position.
    pub fn delete_line(&mut self, row: usize) -> (usize, usize) {
        if self.lines.is_empty() || row >= self.lines.len() {
            return (row, 0);
        }
        self.push_undo((row, 0));
        if self.lines.len() == 1 {
            self.lines[0].clear();
        } else {
            self.lines.remove(row);
        }
        self.bump();
        (row.min(self.lines.len().saturating_sub(1)), 0)
    }

    /// Replace the inclusive range `[start, end)` (char columns) with `text`.
    pub fn replace_range(
        &mut self,
        start_row: usize,
        start_col: usize,
        end_row: usize,
        end_col: usize,
        text: &str,
    ) -> (usize, usize) {
        let (mut start_row, mut start_col, mut end_row, mut end_col) = (start_row, start_col, end_row, end_col);
        if (end_row, end_col) < (start_row, start_col) {
            std::mem::swap(&mut start_row, &mut end_row);
            std::mem::swap(&mut start_col, &mut end_col);
        }
        self.push_undo((start_row, start_col));
        self.ensure_rows(end_row);
        self.ensure_rows(start_row);
        let start_len = self.lines[start_row].chars().count();
        let start_col = start_col.min(start_len);
        let end_len = self.lines[end_row].chars().count();
        let end_col = end_col.min(end_len);
        let first = self.lines[start_row].clone();
        let last = self.lines[end_row].clone();
        let prefix = &first[..byte_index(&first, start_col)];
        let suffix = &last[byte_index(&last, end_col)..];
        let merged = format!("{prefix}{suffix}");
        self.lines.splice(start_row..=end_row, std::iter::once(merged));
        let cursor = self.insert_text_raw(start_row, start_col, text);
        self.bump();
        cursor
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&self.path, self.text())?;
        self.dirty = false;
        Ok(())
    }
}

fn byte_index(line: &str, char_col: usize) -> usize {
    line.char_indices()
        .nth(char_col)
        .map(|(idx, _)| idx)
        .unwrap_or(line.len())
}

fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n').map(|s| s.to_string()).collect()
}

/// Result of an agent/refactor edit through the Document API.
#[derive(Debug, Clone)]
pub struct EditRecord {
    pub path: PathBuf,
    pub version: u64,
    pub old_text: String,
    pub new_text: String,
    pub bytes_written: usize,
}

/// Metadata about one open document, exposed to the AI and the UI so the
/// editor's state is part of the agent's context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenDocumentInfo {
    pub path: PathBuf,
    /// Workspace-relative display path (or the raw path when outside).
    pub relative: String,
    pub version: u64,
    pub dirty: bool,
    pub line_count: usize,
    /// Beginning of the document text (bounded for prompt safety).
    pub excerpt: String,
}

#[derive(Default)]
struct DocState {
    docs: HashMap<PathBuf, Document>,
    /// Workspace-relative path for each open document.
    relatives: HashMap<PathBuf, String>,
    /// Open/edit recency order (least recent first, most recent last).
    order: Vec<PathBuf>,
}

impl DocState {
    fn touch(&mut self, path: &PathBuf) {
        if let Some(position) = self.order.iter().position(|existing| existing == path) {
            let existing = self.order.remove(position);
            self.order.push(existing);
        } else {
            self.order.push(path.clone());
        }
    }
}

/// Open documents keyed by absolute path. Agents and tools use this service.
#[derive(Clone, Default)]
pub struct DocumentService {
    state: Arc<Mutex<DocState>>,
}

impl DocumentService {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(&self, workspace: &Workspace, relative: &str) -> anyhow::Result<Document> {
        let abs = workspace.resolve(relative)?;
        let text = std::fs::read_to_string(&abs).unwrap_or_default();
        let doc = Document::from_text(abs.clone(), &text);
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("document mutex poisoned"))?;
        state.docs.insert(abs.clone(), doc.clone());
        state.relatives.insert(abs.clone(), relative.to_string());
        state.touch(&abs);
        Ok(doc)
    }

    pub fn read(&self, workspace: &Workspace, relative: &str) -> anyhow::Result<String> {
        let abs = workspace.resolve(relative)?;
        let state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("document mutex poisoned"))?;
        if let Some(doc) = state.docs.get(&abs) {
            return Ok(doc.text());
        }
        Ok(std::fs::read_to_string(&abs)?)
    }

    /// Agent/refactor edit path: update the shared document and persist it.
    pub fn replace_all(
        &self,
        workspace: &Workspace,
        relative: &str,
        new_text: &str,
    ) -> anyhow::Result<EditRecord> {
        let abs = workspace.resolve(relative)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("document mutex poisoned"))?;
        let record = apply_edit(&mut state, &abs, relative, new_text)?;
        Ok(record)
    }

    /// Exact single-occurrence replacement (surgical edit). Fails when
    /// `old_text` is missing or ambiguous, so agents cannot corrupt files with
    /// a loose match.
    pub fn replace_once(
        &self,
        workspace: &Workspace,
        relative: &str,
        old_text: &str,
        new_text: &str,
    ) -> anyhow::Result<EditRecord> {
        if old_text.is_empty() {
            anyhow::bail!("old_text must not be empty for {relative}");
        }
        let abs = workspace.resolve(relative)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("document mutex poisoned"))?;
        let existing = state
            .docs
            .get(&abs)
            .map(Document::text)
            .unwrap_or_else(|| std::fs::read_to_string(&abs).unwrap_or_default());
        let occurrences = existing.matches(old_text).count();
        if occurrences == 0 {
            anyhow::bail!("old_text was not found in {relative}");
        }
        if occurrences > 1 {
            anyhow::bail!(
                "old_text appears {occurrences} times in {relative}; include more surrounding context"
            );
        }
        let updated = existing.replacen(old_text, new_text, 1);
        apply_edit(&mut state, &abs, relative, &updated)
    }

    /// Snapshot of open documents, most recently opened/edited first.
    pub fn open_documents(&self) -> Vec<OpenDocumentInfo> {
        let Ok(state) = self.state.lock() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(state.order.len());
        for path in state.order.iter().rev() {
            let Some(doc) = state.docs.get(path) else {
                continue;
            };
            out.push(OpenDocumentInfo {
                relative: state
                    .relatives
                    .get(path)
                    .cloned()
                    .unwrap_or_else(|| display_relative(path)),
                path: path.clone(),
                version: doc.version,
                dirty: doc.dirty,
                line_count: doc.line_count(),
                excerpt: excerpt_of(&doc.text(), 80, 2_400),
            });
        }
        out
    }
}

fn display_relative(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn excerpt_of(text: &str, max_lines: usize, max_chars: usize) -> String {
    let mut out = String::new();
    for (index, line) in text.lines().take(max_lines).enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(line);
        if out.chars().count() >= max_chars {
            break;
        }
    }
    if out.chars().count() > max_chars {
        out = out.chars().take(max_chars).collect();
        out.push_str("\n...[truncated]");
    }
    out
}

fn apply_edit(
    state: &mut DocState,
    abs: &PathBuf,
    relative: &str,
    new_text: &str,
) -> anyhow::Result<EditRecord> {
    if !state.docs.contains_key(abs) {
        let existing = std::fs::read_to_string(abs).unwrap_or_default();
        state.docs.insert(abs.clone(), Document::from_text(abs.clone(), &existing));
    }
    state.relatives.insert(abs.clone(), relative.to_string());
    let doc = state
        .docs
        .get_mut(abs)
        .expect("document inserted above");
    let old_text = doc.text();
    doc.replace_all(new_text);
    doc.save()?;
    let record = EditRecord {
        path: abs.clone(),
        version: doc.version,
        old_text,
        new_text: new_text.to_string(),
        bytes_written: new_text.len(),
    };
    state.touch(abs);
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anuket_policy::PermissionProfile;

    fn temp_workspace(tag: &str) -> Workspace {
        let root = std::env::temp_dir().join(format!("anuket-editor-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        Workspace::new(root, PermissionProfile::Supervised)
    }

    #[test]
    fn replace_once_requires_a_unique_match() {
        let workspace = temp_workspace("replace");
        std::fs::write(workspace.root.join("a.txt"), "one two one").unwrap();
        let service = DocumentService::new();
        let err = service
            .replace_once(&workspace, "a.txt", "one", "1")
            .unwrap_err();
        assert!(err.to_string().contains("2 times"), "{err}");
        let err = service
            .replace_once(&workspace, "a.txt", "missing", "x")
            .unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
        let record = service
            .replace_once(&workspace, "a.txt", "two", "2")
            .unwrap();
        assert_eq!(record.old_text, "one two one");
        assert_eq!(record.new_text, "one 2 one");
        assert_eq!(
            std::fs::read_to_string(workspace.root.join("a.txt")).unwrap(),
            "one 2 one"
        );
        let _ = std::fs::remove_dir_all(&workspace.root);
    }

    #[test]
    fn open_documents_track_recency_and_metadata() {
        let workspace = temp_workspace("open");
        std::fs::write(workspace.root.join("a.txt"), "alpha\nbeta").unwrap();
        std::fs::write(workspace.root.join("b.txt"), "gamma").unwrap();
        let service = DocumentService::new();
        service.open(&workspace, "a.txt").unwrap();
        service.open(&workspace, "b.txt").unwrap();
        service
            .replace_once(&workspace, "a.txt", "beta", "delta")
            .unwrap();
        let docs = service.open_documents();
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].relative, "a.txt");
        assert_eq!(docs[0].line_count, 2);
        assert!(docs[0].excerpt.contains("delta"));
        assert_eq!(docs[1].relative, "b.txt");
        let _ = std::fs::remove_dir_all(&workspace.root);
    }

    #[test]
    fn document_editing_undo_redo_and_ranges() {
        let mut doc = Document::from_text(PathBuf::from("demo.rs"), "fn main() {\n}");
        assert_eq!(doc.line(0), "fn main() {");
        // Auto-indent after an opening brace.
        let cursor = doc.insert_newline(0, "fn main() {".chars().count());
        assert_eq!(cursor, (1, 4));
        assert_eq!(doc.text(), "fn main() {\n    \n}");
        let cursor = doc.insert_text(1, 4, "let x = 1;");
        assert_eq!(cursor, (1, 14));
        assert_eq!(doc.line(1), "    let x = 1;");
        // Multi-line insert splits rows.
        let cursor = doc.insert_text(1, 14, "\nprintln!(\"{}\", x);");
        assert_eq!(cursor, (2, 18));
        assert_eq!(doc.line(2), "println!(\"{}\", x);");
        // Backspace at column 0 joins with the previous line.
        let cursor = doc.backspace(2, 0);
        assert_eq!(cursor, (1, 14));
        assert_eq!(doc.line(1), "    let x = 1;println!(\"{}\", x);");
        // Undo/redo restore text and cursor.
        let cursor = doc.undo((1, 14)).unwrap();
        assert_eq!(cursor, (2, 0));
        assert_eq!(doc.line(2), "println!(\"{}\", x);");
        let cursor = doc.redo((2, 0)).unwrap();
        assert_eq!(cursor, (1, 14));
        assert_eq!(doc.line_count(), 3);
        // Range replace within a line.
        let cursor = doc.replace_range(1, 4, 1, 14, "return;");
        assert_eq!(cursor, (1, 11));
        assert_eq!(doc.line(1), "    return;println!(\"{}\", x);");
        // Range replace across lines merges the boundary rows.
        let mut cross = Document::from_text(PathBuf::from("cross.txt"), "alpha\nbeta\ngamma");
        let cursor = cross.replace_range(0, 2, 1, 2, "X");
        assert_eq!(cursor, (0, 3));
        assert_eq!(cross.line_count(), 2);
        assert_eq!(cross.line(0), "alXta");
        assert_eq!(cross.line(1), "gamma");
        let cursor = cross.replace_range(0, 2, 1, 0, "");
        assert_eq!(cursor, (0, 2));
        assert_eq!(cross.text(), "algamma");
        // Forward delete.
        doc.delete_forward(1, 11);
        assert_eq!(doc.line(1), "    return;rintln!(\"{}\", x);");
        // Delete whole line.
        let cursor = doc.delete_line(1);
        assert_eq!(cursor.0, 1);
        assert_eq!(doc.line(1), "}");
        assert!(doc.dirty);
        assert!(doc.can_undo());
    }
}

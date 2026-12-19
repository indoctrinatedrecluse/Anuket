//! Native tree-sitter syntax backend (feature `native-editor`).
//!
//! Grammar-backed parsing complements the fast lexer in `anuket-ide`: the
//! concrete syntax tree produces a document outline (functions, types,
//! traits, modules, ...) and structural syntax errors. Languages without a
//! wired grammar return `None` so callers keep using the lexical analyser.

use tree_sitter::{Language, Node, Parser};

/// Language id used for the bundled Rust grammar.
pub const RUST_LANGUAGE_ID: &str = "rust";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
}

impl SymbolKind {
    /// Compact glyph for outline trees.
    pub fn glyph(&self) -> &'static str {
        match self {
            SymbolKind::Function => "fn",
            SymbolKind::Method => "m",
            SymbolKind::Struct => "S",
            SymbolKind::Enum => "E",
            SymbolKind::Variant => "v",
            SymbolKind::Trait => "T",
            SymbolKind::Impl => "I",
            SymbolKind::Module => "M",
            SymbolKind::Const => "c",
            SymbolKind::Static => "s",
            SymbolKind::TypeAlias => "t",
            SymbolKind::Macro => "!",
        }
    }

    pub fn label(&self) -> &'static str {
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
            SymbolKind::TypeAlias => "type",
            SymbolKind::Macro => "macro",
        }
    }
}

/// One document outline entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineSymbol {
    pub name: String,
    pub kind: SymbolKind,
    /// 1-based line where the item starts.
    pub line: usize,
    /// 0-based character column.
    pub col: usize,
    pub end_line: usize,
    /// Collapsed header text (signature / declaration).
    pub detail: Option<String>,
    /// Index of the enclosing outline entry, when nested.
    pub parent: Option<usize>,
}

/// Structural syntax error reported by the grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    /// 1-based line.
    pub line: usize,
    /// 0-based character column.
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub message: String,
    /// True when the parser inserted a missing token instead of finding one.
    pub missing: bool,
}

/// Result of parsing one document with a native grammar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyntaxSnapshot {
    pub outline: Vec<OutlineSymbol>,
    pub errors: Vec<SyntaxError>,
    pub has_error: bool,
}

/// Grammar for a language id (`None` when no grammar is wired).
pub fn language_for(language_id: &str) -> Option<Language> {
    match language_id {
        RUST_LANGUAGE_ID => Some(tree_sitter_rust::LANGUAGE.into()),
        _ => None,
    }
}

pub fn supports_language(language_id: &str) -> bool {
    language_id == RUST_LANGUAGE_ID
}

/// Parse `text` with the grammar for `language_id`. Returns `None` when the
/// language has no wired grammar.
pub fn parse(language_id: &str, text: &str) -> Option<SyntaxSnapshot> {
    let language = language_for(language_id)?;
    let mut parser = Parser::new();
    parser.set_language(&language).ok()?;
    let tree = parser.parse(text, None)?;
    let root = tree.root_node();
    let starts = line_starts(text);
    let mut outline = Vec::new();
    collect_outline(root, text, &starts, None, &mut outline);
    let mut errors = Vec::new();
    if root.has_error() {
        collect_errors(root, text, &starts, &mut errors);
    }
    errors.sort_by(|a, b| {
        a.line
            .cmp(&b.line)
            .then_with(|| a.col.cmp(&b.col))
            .then_with(|| a.message.cmp(&b.message))
    });
    errors.dedup_by(|a, b| a.line == b.line && a.col == b.col && a.message == b.message);
    Some(SyntaxSnapshot {
        outline,
        errors,
        has_error: root.has_error(),
    })
}

/// Convenience wrapper for Rust sources.
pub fn parse_rust(text: &str) -> SyntaxSnapshot {
    parse(RUST_LANGUAGE_ID, text).unwrap_or_default()
}

fn symbol_kind(node: &Node) -> Option<SymbolKind> {
    match node.kind() {
        "function_item" | "function_signature_item" => Some(SymbolKind::Function),
        "struct_item" | "union_item" => Some(SymbolKind::Struct),
        "enum_item" => Some(SymbolKind::Enum),
        "enum_variant" => Some(SymbolKind::Variant),
        "trait_item" => Some(SymbolKind::Trait),
        "impl_item" => Some(SymbolKind::Impl),
        "mod_item" => Some(SymbolKind::Module),
        "const_item" => Some(SymbolKind::Const),
        "static_item" => Some(SymbolKind::Static),
        "type_item" => Some(SymbolKind::TypeAlias),
        "macro_definition" => Some(SymbolKind::Macro),
        _ => None,
    }
}

fn recurses_into(kind: SymbolKind) -> bool {
    matches!(
        kind,
        SymbolKind::Enum | SymbolKind::Trait | SymbolKind::Impl | SymbolKind::Module
    )
}

fn node_text<'a>(node: &Node, text: &'a str) -> &'a str {
    text.get(node.byte_range()).unwrap_or("")
}

fn symbol_name(node: &Node, kind: SymbolKind, text: &str) -> String {
    if kind == SymbolKind::Impl {
        let ty = node
            .child_by_field_name("type")
            .map(|n| node_text(&n, text).trim().to_string())
            .unwrap_or_else(|| "?".to_string());
        return match node.child_by_field_name("trait") {
            Some(tr) => format!("{} for {}", node_text(&tr, text).trim(), ty),
            None => ty,
        };
    }
    if let Some(name) = node.child_by_field_name("name") {
        return node_text(&name, text).trim().to_string();
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(child.kind(), "identifier" | "type_identifier" | "field_identifier") {
            return node_text(&child, text).trim().to_string();
        }
    }
    node.kind().to_string()
}

fn symbol_detail(node: &Node, text: &str) -> Option<String> {
    let start = node.start_byte();
    let end = node
        .child_by_field_name("body")
        .map(|body| body.start_byte())
        .unwrap_or_else(|| node.end_byte());
    let slice = text.get(start..end.max(start))?;
    let header = slice.split(['{', ';']).next().unwrap_or(slice);
    let collapsed = header.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(truncate_chars(trimmed, 88))
    }
}

fn collect_outline(
    node: Node<'_>,
    text: &str,
    starts: &[usize],
    parent: Option<usize>,
    out: &mut Vec<OutlineSymbol>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let Some(base_kind) = symbol_kind(&child) else {
            collect_outline(child, text, starts, parent, out);
            continue;
        };
        let kind = if base_kind == SymbolKind::Function
            && parent
                .and_then(|idx| out.get(idx))
                .map(|sym| matches!(sym.kind, SymbolKind::Impl | SymbolKind::Trait))
                .unwrap_or(false)
        {
            SymbolKind::Method
        } else {
            base_kind
        };
        let (line, col) = position_of(child.start_byte(), text, starts);
        let (end_line, _) = position_of(child.end_byte(), text, starts);
        let index = out.len();
        out.push(OutlineSymbol {
            name: symbol_name(&child, kind, text),
            kind,
            line,
            col,
            end_line,
            detail: symbol_detail(&child, text),
            parent,
        });
        if recurses_into(kind) {
            collect_outline(child, text, starts, Some(index), out);
        }
    }
}

fn collect_errors(node: Node<'_>, text: &str, starts: &[usize], out: &mut Vec<SyntaxError>) {
    if node.is_missing() {
        let (line, col) = position_of(node.start_byte(), text, starts);
        let (end_line, end_col) = position_of(node.end_byte(), text, starts);
        out.push(SyntaxError {
            line,
            col,
            end_line,
            end_col,
            message: format!("Missing `{}`", node.kind()),
            missing: true,
        });
        return;
    }
    if node.is_error() {
        let (line, col) = position_of(node.start_byte(), text, starts);
        let (end_line, end_col) = position_of(node.end_byte(), text, starts);
        let snippet = error_snippet(&node, text);
        let message = if snippet.is_empty() {
            "Syntax error: unexpected token".to_string()
        } else {
            format!("Syntax error: unexpected `{snippet}`")
        };
        out.push(SyntaxError {
            line,
            col,
            end_line,
            end_col,
            message,
            missing: false,
        });
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.is_error() || child.is_missing() || child.has_error() {
            collect_errors(child, text, starts, out);
        }
    }
}

fn error_snippet(node: &Node, text: &str) -> String {
    let slice = text.get(node.byte_range()).unwrap_or("");
    let collapsed = slice.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(collapsed.trim(), 32)
}

fn truncate_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_string();
    }
    let mut out: String = value.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Byte offsets where each line starts.
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

/// Convert a byte offset into (1-based line, 0-based char column).
fn position_of(byte: usize, text: &str, starts: &[usize]) -> (usize, usize) {
    let byte = byte.min(text.len());
    let line_idx = match starts.binary_search(&byte) {
        Ok(idx) => idx,
        Err(idx) => idx.saturating_sub(1),
    };
    let line_start = starts.get(line_idx).copied().unwrap_or(0);
    let col = text
        .get(line_start..byte)
        .map(|slice| slice.chars().count())
        .unwrap_or(0);
    (line_idx + 1, col)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_outline_covers_items_and_nesting() {
        let source = r#"mod inner {
    pub struct Widget {
        pub size: u32,
    }

    impl Widget {
        pub fn resize(&mut self, size: u32) {
            let _ = size;
        }
    }
}

pub enum Mode {
    Fast,
    Safe,
}

pub trait Runner {
    fn run(&self);
}

pub fn entry() {}

const LIMIT: usize = 4;
static NAME: &str = "anuket";
type Alias = Vec<u8>;
macro_rules! twice {
    ($x:expr) => { $x * 2 };
}
"#;
        let snapshot = parse_rust(source);
        assert!(!snapshot.has_error, "{:?}", snapshot.errors);
        let names: Vec<(String, SymbolKind)> = snapshot
            .outline
            .iter()
            .map(|symbol| (symbol.name.clone(), symbol.kind))
            .collect();
        assert!(names.contains(&("inner".into(), SymbolKind::Module)), "{names:?}");
        assert!(names.contains(&("Widget".into(), SymbolKind::Struct)), "{names:?}");
        assert!(names.contains(&("resize".into(), SymbolKind::Method)), "{names:?}");
        assert!(names.contains(&("Mode".into(), SymbolKind::Enum)), "{names:?}");
        assert!(names.contains(&("Fast".into(), SymbolKind::Variant)), "{names:?}");
        assert!(names.contains(&("Runner".into(), SymbolKind::Trait)), "{names:?}");
        assert!(names.contains(&("run".into(), SymbolKind::Method)), "{names:?}");
        assert!(names.contains(&("entry".into(), SymbolKind::Function)), "{names:?}");
        assert!(names.contains(&("LIMIT".into(), SymbolKind::Const)), "{names:?}");
        assert!(names.contains(&("NAME".into(), SymbolKind::Static)), "{names:?}");
        assert!(names.contains(&("Alias".into(), SymbolKind::TypeAlias)), "{names:?}");
        assert!(names.contains(&("twice".into(), SymbolKind::Macro)), "{names:?}");
        let entry = snapshot
            .outline
            .iter()
            .find(|symbol| symbol.name == "entry")
            .expect("entry symbol");
        assert_eq!(entry.parent, None);
        assert_eq!(entry.detail.as_deref(), Some("pub fn entry()"));
        let resize = snapshot
            .outline
            .iter()
            .find(|symbol| symbol.name == "resize")
            .expect("resize symbol");
        let parent = resize.parent.expect("method parent");
        assert_eq!(snapshot.outline[parent].kind, SymbolKind::Impl);
        assert_eq!(snapshot.outline[parent].name, "Widget");
    }

    #[test]
    fn rust_syntax_errors_are_reported() {
        let snapshot = parse_rust("fn main() {\n    let x = ;\n}\n");
        assert!(snapshot.has_error);
        assert!(!snapshot.errors.is_empty());
        assert!(
            snapshot.errors.iter().any(|error| error.line == 2),
            "{:?}",
            snapshot.errors
        );
    }

    #[test]
    fn columns_count_chars_not_bytes() {
        let source = "fn main() {\n    let s = \"πππ\"; let x = ;\n}\n";
        let snapshot = parse_rust(source);
        assert!(snapshot.has_error);
        let line_two = snapshot
            .errors
            .iter()
            .find(|error| error.line == 2)
            .unwrap_or_else(|| panic!("no error on line 2: {:?}", snapshot.errors));
        let line = source.lines().nth(1).unwrap();
        assert!(line.len() > line.chars().count());
        assert!(line_two.col <= line.chars().count(), "{line_two:?}");
        assert!(line_two.col < line.len(), "{line_two:?}");
    }

    #[test]
    fn unknown_language_returns_none() {
        assert!(!supports_language("python"));
        assert!(parse("python", "def f():\n    pass\n").is_none());
        assert!(supports_language("rust"));
    }
}

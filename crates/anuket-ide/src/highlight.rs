//! Lexer-based syntax highlighting with cross-line state.
//!
//! A single configurable scanner drives all supported languages through
//! [`LexerKind`]. It is intentionally allocation-light and deterministic so
//! the editor can re-highlight a line (or a whole file) on every edit.

use crate::languages::{LanguageDef, LexerKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HighlightKind {
    #[default]
    Plain,
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Function,
    Macro,
    Attribute,
    Operator,
    Punctuation,
    Constant,
    Tag,
    Property,
    Key,
    Heading,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub kind: HighlightKind,
}

impl Span {
    fn new(text: String, kind: HighlightKind) -> Self {
        Self { text, kind }
    }
}

/// State carried from one line to the next while highlighting a document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LexState {
    pub block_comment: bool,
    pub template: bool,
    pub triple_double: bool,
    pub triple_single: bool,
    pub markdown_fence: bool,
}

fn push(spans: &mut Vec<Span>, ch: char, kind: HighlightKind) {
    if let Some(last) = spans.last_mut() {
        if last.kind == kind {
            last.text.push(ch);
            return;
        }
    }
    spans.push(Span::new(ch.to_string(), kind));
}

fn push_str(spans: &mut Vec<Span>, text: &str, kind: HighlightKind) {
    let mut chars = text.chars();
    if let Some(first) = chars.next() {
        push(spans, first, kind);
        for ch in chars {
            push(spans, ch, kind);
        }
    }
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || ch == '$'
}

fn is_ident_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'
}

fn is_constant(word: &str) -> bool {
    matches!(
        word,
        "true" | "false" | "null" | "nil" | "None" | "True" | "False" | "NULL" | "TRUE" | "FALSE"
    )
}

/// Highlight one line, advancing the cross-line lexer state.
pub fn highlight_line(language: &LanguageDef, line: &str, state: &mut LexState) -> Vec<Span> {
    match language.lexer {
        LexerKind::Plain => vec![Span::new(line.to_string(), HighlightKind::Plain)],
        LexerKind::Markdown => highlight_markdown(line, state),
        LexerKind::Html => highlight_markup(language, line, state),
        _ => highlight_code(language, line, state),
    }
}

/// Convenience helper used by tests and small previews.
pub fn highlight_text(language: &LanguageDef, text: &str) -> Vec<Vec<Span>> {
    let mut state = LexState::default();
    text.lines()
        .map(|line| highlight_line(language, line, &mut state))
        .collect()
}

fn highlight_code(language: &LanguageDef, line: &str, state: &mut LexState) -> Vec<Span> {
    let chars: Vec<char> = line.chars().collect();
    let len = chars.len();
    let mut spans = Vec::new();
    let mut i = 0usize;
    let mut expect_decl_name = false;
    let block = language.block_comment;
    let line_comment = language.line_comment;

    while i < len {
        if state.block_comment {
            let end = block.map(|(_, end)| end).unwrap_or("*/");
            if let Some(offset) = find_str(&chars, i, end) {
                let end_idx = offset + end.chars().count();
                push_str(&mut spans, &chars[i..end_idx].iter().collect::<String>(), HighlightKind::Comment);
                i = end_idx;
                state.block_comment = false;
            } else {
                push_str(&mut spans, &chars[i..].iter().collect::<String>(), HighlightKind::Comment);
                i = len;
            }
            continue;
        }

        // Python triple-quoted strings.
        if language.lexer == LexerKind::Python {
            if state.triple_double || state.triple_single {
                let delim = if state.triple_double { "\"\"\"" } else { "'''" };
                if let Some(offset) = find_str(&chars, i, delim) {
                    let end_idx = offset + 3;
                    push_str(&mut spans, &chars[i..end_idx].iter().collect::<String>(), HighlightKind::String);
                    i = end_idx;
                    state.triple_double = false;
                    state.triple_single = false;
                } else {
                    push_str(&mut spans, &chars[i..].iter().collect::<String>(), HighlightKind::String);
                    i = len;
                }
                continue;
            }
            if starts_with(&chars, i, "\"\"\"") || starts_with(&chars, i, "'''") {
                let delim = if starts_with(&chars, i, "\"\"\"") { "\"\"\"" } else { "'''" };
                if let Some(offset) = find_str(&chars, i + 3, delim) {
                    let end_idx = offset + 3;
                    push_str(&mut spans, &chars[i..end_idx].iter().collect::<String>(), HighlightKind::String);
                    i = end_idx;
                } else {
                    push_str(&mut spans, &chars[i..].iter().collect::<String>(), HighlightKind::String);
                    i = len;
                    if delim == "\"\"\"" {
                        state.triple_double = true;
                    } else {
                        state.triple_single = true;
                    }
                }
                continue;
            }
        }

        // JavaScript / TypeScript multi-line template literals.
        if language.lexer == LexerKind::JsTs && state.template {
            if let Some(offset) = find_char(&chars, i, '`') {
                push_str(&mut spans, &chars[i..=offset].iter().collect::<String>(), HighlightKind::String);
                i = offset + 1;
                state.template = false;
            } else {
                push_str(&mut spans, &chars[i..].iter().collect::<String>(), HighlightKind::String);
                i = len;
            }
            continue;
        }

        let ch = chars[i];
        if ch == '\n' || ch == '\r' {
            i += 1;
            continue;
        }
        if ch.is_whitespace() {
            push(&mut spans, ch, HighlightKind::Plain);
            i += 1;
            continue;
        }

        // Comments.
        if !line_comment.is_empty() && starts_with(&chars, i, line_comment) {
            // Shell/PowerShell `#` only starts a comment at line start or after whitespace.
            let boundary_ok = if line_comment == "#" {
                i == 0 || chars[i - 1].is_whitespace() || chars[i - 1] == ';'
            } else {
                true
            };
            if boundary_ok {
                push_str(&mut spans, &chars[i..].iter().collect::<String>(), HighlightKind::Comment);
                break;
            }
        }
        if matches!(language.lexer, LexerKind::Lua) && starts_with(&chars, i, "--[[") {
            push_str(&mut spans, &chars[i..].iter().collect::<String>(), HighlightKind::Comment);
            break;
        }
        if let Some((start, end)) = block {
            if starts_with(&chars, i, start) {
                if let Some(offset) = find_str(&chars, i + start.chars().count(), end) {
                    let end_idx = offset + end.chars().count();
                    push_str(&mut spans, &chars[i..end_idx].iter().collect::<String>(), HighlightKind::Comment);
                    i = end_idx;
                } else {
                    push_str(&mut spans, &chars[i..].iter().collect::<String>(), HighlightKind::Comment);
                    state.block_comment = true;
                    break;
                }
                continue;
            }
        }

        // Rust attributes / macros.
        if language.lexer == LexerKind::Rust && ch == '#' {
            let mut j = i + 1;
            if j < len && chars[j] == '!' {
                j += 1;
            }
            if j < len && chars[j] == '[' {
                let mut depth = 0usize;
                let mut k = j;
                while k < len {
                    if chars[k] == '[' {
                        depth += 1;
                    } else if chars[k] == ']' {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            k += 1;
                            break;
                        }
                    }
                    k += 1;
                }
                push_str(&mut spans, &chars[i..k].iter().collect::<String>(), HighlightKind::Attribute);
                i = k;
                continue;
            }
        }
        if ch == '@' && i + 1 < len && is_ident_start(chars[i + 1]) {
            let mut j = i + 1;
            while j < len && is_ident_continue(chars[j]) {
                j += 1;
            }
            push_str(&mut spans, &chars[i..j].iter().collect::<String>(), HighlightKind::Attribute);
            i = j;
            continue;
        }

        // Strings.
        if ch == '"' || ch == '\'' || (language.lexer == LexerKind::JsTs && ch == '`') || (language.lexer == LexerKind::Rust && ch == '"') {
            let quote = ch;
            // Rust char literal vs lifetime: `'a` without closing quote is a lifetime.
            if quote == '\'' && language.lexer == LexerKind::Rust {
                let closes = i + 2 < len && (chars[i + 2] == '\'' || (chars[i + 1] == '\\' && find_char(&chars, i + 1, '\'').is_some()));
                if !closes {
                    push(&mut spans, ch, HighlightKind::Plain);
                    i += 1;
                    continue;
                }
            }
            let mut j = i + 1;
            let mut closed = false;
            while j < len {
                if chars[j] == '\\' {
                    j += 2;
                    continue;
                }
                if chars[j] == quote {
                    j += 1;
                    closed = true;
                    break;
                }
                j += 1;
            }
            let end = j.min(len);
            let text: String = chars[i..end].iter().collect();
            push_str(&mut spans, &text, HighlightKind::String);
            if !closed && quote == '`' && language.lexer == LexerKind::JsTs {
                state.template = true;
            }
            i = end;
            continue;
        }

        // Numbers.
        if ch.is_ascii_digit() && (i == 0 || !is_ident_continue(chars[i - 1])) {
            let mut j = i;
            while j < len && (chars[j].is_ascii_alphanumeric() || matches!(chars[j], '.' | '_' | 'x' | 'b' | 'o')) {
                j += 1;
            }
            push_str(&mut spans, &chars[i..j].iter().collect::<String>(), HighlightKind::Number);
            i = j;
            continue;
        }

        // Identifiers / keywords.
        if is_ident_start(ch) {
            let mut j = i + 1;
            while j < len && is_ident_continue(chars[j]) {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            let lower = word.to_ascii_lowercase();
            let sql_case_insensitive = language.lexer == LexerKind::Sql;
            let is_keyword = language.keywords.iter().any(|kw| {
                if sql_case_insensitive {
                    kw.eq_ignore_ascii_case(&word)
                } else {
                    *kw == word
                }
            });
            let is_type = language.types.iter().any(|ty| *ty == word);
            let next = next_non_space(&chars, j);
            let next_ch = next.map(|idx| chars[idx]);
            let kind = if expect_decl_name {
                expect_decl_name = false;
                if matches!(lower.as_str(), "class" | "struct" | "enum" | "interface" | "trait" | "type") {
                    HighlightKind::Type
                } else {
                    HighlightKind::Function
                }
            } else if is_keyword {
                if matches!(lower.as_str(), "def" | "fn" | "function" | "func" | "sub" | "proc" | "fun" | "class" | "struct" | "enum" | "interface" | "trait" | "type" | "record" | "module" | "mod") {
                    expect_decl_name = true;
                }
                if is_constant(&word) {
                    HighlightKind::Constant
                } else {
                    HighlightKind::Keyword
                }
            } else if is_constant(&word) {
                HighlightKind::Constant
            } else if is_type {
                HighlightKind::Type
            } else if next_ch == Some('!') && language.lexer == LexerKind::Rust {
                HighlightKind::Macro
            } else if next_ch == Some('(') {
                HighlightKind::Function
            } else if (language.lexer == LexerKind::Yaml || language.lexer == LexerKind::Toml) && is_key_position(&chars, j) {
                HighlightKind::Key
            } else if language.lexer == LexerKind::Css && next_ch == Some(':') {
                HighlightKind::Property
            } else {
                HighlightKind::Plain
            };
            push_str(&mut spans, &word, kind);
            i = j;
            continue;
        }

        // Variables in shell / powershell.
        if (language.lexer == LexerKind::Shell || language.lexer == LexerKind::PowerShell) && ch == '$' {
            let mut j = i + 1;
            while j < len && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            if j > i + 1 {
                push_str(&mut spans, &chars[i..j].iter().collect::<String>(), HighlightKind::Type);
                i = j;
                continue;
            }
        }

        // Operators / punctuation.
        if "(){}[];,.:".contains(ch) {
            push(&mut spans, ch, HighlightKind::Punctuation);
        } else if "+-*/%=!<>&|^~?@".contains(ch) {
            push(&mut spans, ch, HighlightKind::Operator);
        } else {
            push(&mut spans, ch, HighlightKind::Plain);
        }
        i += 1;
    }
    spans
}

fn highlight_markdown(line: &str, state: &mut LexState) -> Vec<Span> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        state.markdown_fence = !state.markdown_fence;
        return vec![Span::new(line.to_string(), HighlightKind::Attribute)];
    }
    if state.markdown_fence {
        return vec![Span::new(line.to_string(), HighlightKind::String)];
    }
    if trimmed.starts_with('#') {
        return vec![Span::new(line.to_string(), HighlightKind::Heading)];
    }
    let mut spans = Vec::new();
    let mut buf = String::new();
    let mut in_code = false;
    for ch in line.chars() {
        if ch == '`' {
            if !buf.is_empty() {
                push_str(&mut spans, &buf, if in_code { HighlightKind::String } else { HighlightKind::Plain });
                buf.clear();
            }
            push(&mut spans, ch, HighlightKind::Attribute);
            in_code = !in_code;
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        push_str(&mut spans, &buf, if in_code { HighlightKind::String } else { HighlightKind::Plain });
    }
    spans
}

fn highlight_markup(language: &LanguageDef, line: &str, state: &mut LexState) -> Vec<Span> {
    let chars: Vec<char> = line.chars().collect();
    let len = chars.len();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < len {
        if state.block_comment {
            if let Some(offset) = find_str(&chars, i, "-->") {
                let end = offset + 3;
                push_str(&mut spans, &chars[i..end].iter().collect::<String>(), HighlightKind::Comment);
                i = end;
                state.block_comment = false;
            } else {
                push_str(&mut spans, &chars[i..].iter().collect::<String>(), HighlightKind::Comment);
                break;
            }
            continue;
        }
        if starts_with(&chars, i, "<!--") {
            if let Some(offset) = find_str(&chars, i + 4, "-->") {
                let end = offset + 3;
                push_str(&mut spans, &chars[i..end].iter().collect::<String>(), HighlightKind::Comment);
                i = end;
            } else {
                push_str(&mut spans, &chars[i..].iter().collect::<String>(), HighlightKind::Comment);
                state.block_comment = true;
                break;
            }
            continue;
        }
        if language.lexer == LexerKind::Css {
            // Simple CSS: selectors/tags plain, properties before ':', values.
            if chars[i] == '{' || chars[i] == '}' {
                push(&mut spans, chars[i], HighlightKind::Punctuation);
                i += 1;
                continue;
            }
            if chars[i] == ':' {
                push(&mut spans, chars[i], HighlightKind::Punctuation);
                i += 1;
                continue;
            }
            if chars[i] == '"' || chars[i] == '\'' {
                let quote = chars[i];
                let mut j = i + 1;
                while j < len && chars[j] != quote {
                    if chars[j] == '\\' {
                        j += 1;
                    }
                    j += 1;
                }
                let end = (j + 1).min(len);
                push_str(&mut spans, &chars[i..end].iter().collect::<String>(), HighlightKind::String);
                i = end;
                continue;
            }
            if is_ident_start(chars[i]) || chars[i] == '-' || chars[i] == '#' {
                let mut j = i + 1;
                while j < len && (is_ident_continue(chars[j]) || chars[j] == '-') {
                    j += 1;
                }
                let word: String = chars[i..j].iter().collect();
                let kind = if language.keywords.iter().any(|kw| *kw == word.to_ascii_lowercase()) {
                    HighlightKind::Property
                } else if next_non_space(&chars, j).map(|idx| chars[idx]) == Some(':') {
                    HighlightKind::Property
                } else {
                    HighlightKind::Plain
                };
                push_str(&mut spans, &word, kind);
                i = j;
                continue;
            }
            if chars[i].is_ascii_digit() || (chars[i] == '#' && i + 1 < len) {
                let mut j = i + 1;
                while j < len && (chars[j].is_ascii_alphanumeric() || chars[j] == '%' || chars[j] == '.') {
                    j += 1;
                }
                push_str(&mut spans, &chars[i..j].iter().collect::<String>(), HighlightKind::Number);
                i = j;
                continue;
            }
            push(&mut spans, chars[i], HighlightKind::Plain);
            i += 1;
            continue;
        }
        if chars[i] == '<' {
            // Tag until closing '>' (or rest of line); strings inside are highlighted.
            let end = find_char(&chars, i, '>').map(|idx| idx + 1).unwrap_or(len);
            let mut j = i;
            push(&mut spans, '<', HighlightKind::Punctuation);
            j += 1;
            if j < len && matches!(chars[j], '/' | '!' | '?') {
                push(&mut spans, chars[j], HighlightKind::Punctuation);
                j += 1;
            }
            while j < end && !chars[j].is_whitespace() && chars[j] != '>' && chars[j] != '/' {
                push(&mut spans, chars[j], HighlightKind::Tag);
                j += 1;
            }
            while j < end {
                let c = chars[j];
                if c == '>' {
                    push(&mut spans, c, HighlightKind::Punctuation);
                    j += 1;
                } else if c == '"' || c == '\'' {
                    let quote = c;
                    let mut k = j + 1;
                    while k < end && chars[k] != quote {
                        k += 1;
                    }
                    let stop = (k + 1).min(end);
                    push_str(&mut spans, &chars[j..stop].iter().collect::<String>(), HighlightKind::String);
                    j = stop;
                } else if is_ident_start(c) {
                    let mut k = j + 1;
                    while k < end && (is_ident_continue(chars[k]) || chars[k] == '-') {
                        k += 1;
                    }
                    let word: String = chars[j..k].iter().collect();
                    let kind = if language.lexer == LexerKind::Html && language.keywords.iter().any(|kw| *kw == word) {
                        HighlightKind::Keyword
                    } else {
                        HighlightKind::Property
                    };
                    push_str(&mut spans, &word, kind);
                    j = k;
                } else {
                    push(&mut spans, c, HighlightKind::Plain);
                    j += 1;
                }
            }
            i = j;
            continue;
        }
        push(&mut spans, chars[i], HighlightKind::Plain);
        i += 1;
    }
    spans
}

fn find_str(chars: &[char], from: usize, needle: &str) -> Option<usize> {
    let needle_chars: Vec<char> = needle.chars().collect();
    if needle_chars.is_empty() || from + needle_chars.len() > chars.len() {
        return None;
    }
    (from..=chars.len() - needle_chars.len()).find(|&i| chars[i..i + needle_chars.len()] == needle_chars[..])
}

fn find_char(chars: &[char], from: usize, needle: char) -> Option<usize> {
    (from..chars.len()).find(|&i| chars[i] == needle)
}

fn starts_with(chars: &[char], at: usize, needle: &str) -> bool {
    let mut idx = at;
    for ch in needle.chars() {
        if idx >= chars.len() || chars[idx] != ch {
            return false;
        }
        idx += 1;
    }
    true
}

fn next_non_space(chars: &[char], from: usize) -> Option<usize> {
    (from..chars.len()).find(|&i| !chars[i].is_whitespace())
}

fn is_key_position(chars: &[char], from: usize) -> bool {
    let Some(next) = next_non_space(chars, from) else {
        return false;
    };
    matches!(chars[next], ':' | '=')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::languages::language_by_id;

    #[test]
    fn highlights_rust_keywords_strings_and_comments() {
        let lang = language_by_id("rust").unwrap();
        let spans = highlight_text(lang, "fn main() {\n    let msg = \"hello\"; // greet\n}\n");
        let kinds = |line: usize| spans[line].iter().map(|s| s.kind).collect::<Vec<_>>();
        assert!(kinds(0).contains(&HighlightKind::Keyword));
        assert!(kinds(0).contains(&HighlightKind::Function));
        assert!(kinds(1).contains(&HighlightKind::String));
        assert!(kinds(1).contains(&HighlightKind::Comment));
    }

    #[test]
    fn block_comments_and_multiline_strings_carry_state() {
        let rust = language_by_id("rust").unwrap();
        let spans = highlight_text(rust, "/* start\nstill comment\n*/ let x = 1;");
        assert!(spans[1].iter().all(|s| s.kind == HighlightKind::Comment));
        let py = language_by_id("python").unwrap();
        let spans = highlight_text(py, "x = \"\"\"\nhello\n\"\"\"\nprint(x)");
        assert!(spans[1].iter().all(|s| s.kind == HighlightKind::String));
    }

    #[test]
    fn html_tags_and_markdown_headings() {
        let html = language_by_id("html").unwrap();
        let spans = highlight_text(html, "<div class=\"a\">text</div>");
        assert!(spans[0].iter().any(|s| s.kind == HighlightKind::Tag));
        assert!(spans[0].iter().any(|s| s.kind == HighlightKind::String));
        let md = language_by_id("markdown").unwrap();
        let spans = highlight_text(md, "# Title\n`code`");
        assert_eq!(spans[0][0].kind, HighlightKind::Heading);
        assert!(spans[1].iter().any(|s| s.kind == HighlightKind::String));
    }

    #[test]
    fn highlights_expanded_languages_comments_and_keywords() {
        let cases: &[(&str, &str)] = &[
            ("pascal", "(* block *)\nprogram Demo;\nbegin WriteLn('hi'); end."),
            ("fortran", "! comment\nprogram main\nimplicit none\nend program main"),
            ("cobol", "*> comment\nIDENTIFICATION DIVISION.\nDISPLAY \"hi\"."),
            ("ada", "-- comment\nprocedure Main is\nbegin null; end Main;"),
            ("gleam", "// comment\npub fn main() { \"hi\" }"),
            ("mojo", "# comment\nfn compute(x: Int) -> Int:\n  return x"),
            ("wgsl", "/* block */\n@vertex fn vs_main() -> vec4<f32> { return vec4(1.0); }"),
            ("prisma", "// comment\nmodel User { id String }"),
            ("nix", "/* block */\nlet x = \"hello\"; in x"),
            ("elixir", "# comment\ndefmodule App do\n  def run, do: :ok\nend"),
            ("haskell", "{- block -}\nmodule Main where"),
            ("ocaml", "(* block *)\nlet x = 42 in x"),
            ("fsharp", "(* block *)\nlet x = 42"),
            ("zig", "// comment\npub fn main() void {}"),
        ];
        for (lang_id, sample) in cases {
            let lang = language_by_id(lang_id).expect(lang_id);
            let lines = highlight_text(lang, sample);
            assert!(
                lines[0].iter().any(|s| s.kind == HighlightKind::Comment),
                "expected comment highlight on line 1 for '{lang_id}', got {:?}",
                lines[0]
            );
            assert!(
                lines.iter().flatten().any(|s| s.kind == HighlightKind::Keyword),
                "expected keyword highlight for '{lang_id}', got {lines:?}"
            );
        }
    }
}

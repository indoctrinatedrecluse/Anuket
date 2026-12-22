//! Language and framework registry.
//!
//! Every supported language is described declaratively (file extensions,
//! exact filenames, shebangs, lexer family, comments, keywords, type names,
//! optional LSP/compiler hints). Frameworks are detected from real project
//! manifests rather than guessed from file names.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexerKind {
    CLike,
    Rust,
    Python,
    JsTs,
    Html,
    Css,
    Json,
    Yaml,
    Toml,
    Markdown,
    Sql,
    Shell,
    PowerShell,
    Lua,
    Haskell,
    Erlang,
    Matlab,
    Plain,
}

#[derive(Debug, Clone, Copy)]
pub struct LanguageDef {
    pub id: &'static str,
    pub name: &'static str,
    pub extensions: &'static [&'static str],
    pub filenames: &'static [&'static str],
    pub shebangs: &'static [&'static str],
    pub lexer: LexerKind,
    pub line_comment: &'static str,
    pub block_comment: Option<(&'static str, &'static str)>,
    pub keywords: &'static [&'static str],
    pub types: &'static [&'static str],
    pub lsp: Option<&'static str>,
    pub compiler: Option<&'static str>,
}

const RUST_KW: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
    "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true",
    "type", "unsafe", "use", "where", "while", "macro_rules",
];
const RUST_TY: &[&str] = &[
    "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
    "f32", "f64", "bool", "char", "str", "String", "Vec", "Option", "Result", "Box", "Arc",
    "Rc", "HashMap", "HashSet", "BTreeMap", "Path", "PathBuf", "Uuid", "Self",
];
const C_KW: &[&str] = &[
    "auto", "break", "case", "const", "continue", "default", "do", "else", "enum", "extern",
    "for", "goto", "if", "inline", "register", "restrict", "return", "sizeof", "static",
    "struct", "switch", "typedef", "union", "volatile", "while", "_Alignas", "_Bool",
];
const CPP_KW: &[&str] = &[
    "alignas", "alignof", "auto", "bool", "break", "case", "catch", "char", "class", "concept",
    "const", "constexpr", "continue", "co_await", "co_return", "co_yield", "decltype",
    "default", "delete", "do", "double", "else", "enum", "explicit", "export", "extern",
    "false", "float", "for", "friend", "if", "inline", "int", "long", "mutable", "namespace",
    "new", "noexcept", "nullptr", "operator", "private", "protected", "public", "return",
    "short", "signed", "sizeof", "static", "static_cast", "struct", "switch", "template",
    "this", "throw", "true", "try", "typedef", "typename", "union", "unsigned", "using",
    "virtual", "void", "volatile", "while",
];
const CS_KW: &[&str] = &[
    "abstract", "as", "async", "await", "base", "bool", "break", "case", "catch", "class",
    "const", "continue", "decimal", "default", "delegate", "do", "double", "else", "enum",
    "event", "explicit", "extern", "false", "finally", "fixed", "float", "for", "foreach",
    "get", "goto", "if", "implicit", "in", "init", "int", "interface", "internal", "is",
    "lock", "long", "namespace", "new", "null", "object", "operator", "out", "override",
    "params", "partial", "private", "protected", "public", "readonly", "record", "ref",
    "return", "sealed", "set", "short", "sizeof", "static", "string", "struct", "switch",
    "this", "throw", "true", "try", "typeof", "uint", "ulong", "using", "var", "virtual",
    "void", "volatile", "where", "while", "yield",
];
const JAVA_KW: &[&str] = &[
    "abstract", "assert", "boolean", "break", "byte", "case", "catch", "char", "class",
    "const", "continue", "default", "do", "double", "else", "enum", "extends", "final",
    "finally", "float", "for", "goto", "if", "implements", "import", "instanceof", "int",
    "interface", "long", "native", "new", "package", "private", "protected", "public",
    "record", "return", "sealed", "short", "static", "strictfp", "super", "switch",
    "synchronized", "this", "throw", "throws", "transient", "true", "false", "null", "try",
    "var", "void", "volatile", "while", "yield", "fun", "val", "when", "object", "data",
];
const PY_KW: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
    "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return",
    "True", "try", "while", "with", "yield", "match", "case", "self", "cls",
];
const PY_TY: &[&str] = &[
    "int", "float", "str", "bool", "bytes", "list", "dict", "set", "tuple", "object", "Any",
    "Optional", "List", "Dict", "Iterable", "Iterator", "Callable", "Union", "Never",
];
const GO_KW: &[&str] = &[
    "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough",
    "for", "func", "go", "goto", "if", "import", "interface", "map", "package", "range",
    "return", "select", "struct", "switch", "type", "var",
];
const GO_TY: &[&str] = &[
    "bool", "byte", "complex64", "complex128", "error", "float32", "float64", "int", "int8",
    "int16", "int32", "int64", "rune", "string", "uint", "uint8", "uint16", "uint32", "uint64",
    "uintptr", "any",
];
const JS_KW: &[&str] = &[
    "as", "async", "await", "break", "case", "catch", "class", "const", "continue", "debugger",
    "declare", "default", "delete", "do", "else", "enum", "export", "extends", "false",
    "finally", "for", "from", "function", "get", "if", "implements", "import", "in",
    "instanceof", "interface", "keyof", "let", "namespace", "new", "null", "of", "private",
    "protected", "public", "readonly", "return", "satisfies", "set", "static", "super",
    "switch", "this", "throw", "true", "try", "type", "typeof", "undefined", "var", "void",
    "while", "with", "yield",
];
const JS_TY: &[&str] = &[
    "string", "number", "boolean", "object", "symbol", "bigint", "any", "unknown", "never",
    "void", "Promise", "Array", "Map", "Set", "Record", "Partial", "Readonly", "Date",
    "RegExp", "Error", "React", "Response", "Request", "HTMLElement", "Element",
];
const RUBY_KW: &[&str] = &[
    "alias", "and", "begin", "break", "case", "class", "def", "defined?", "do", "else",
    "elsif", "end", "ensure", "false", "for", "if", "in", "module", "next", "nil", "not",
    "or", "redo", "rescue", "retry", "return", "self", "super", "then", "true", "undef",
    "unless", "until", "when", "while", "yield", "attr_reader", "attr_accessor",
    "attr_writer",
];
const PHP_KW: &[&str] = &[
    "abstract", "and", "array", "as", "break", "callable", "case", "catch", "class", "clone",
    "const", "continue", "declare", "default", "do", "echo", "else", "elseif", "empty",
    "enum", "eval", "exit", "extends", "final", "finally", "fn", "for", "foreach", "function",
    "global", "if", "implements", "include", "instanceof", "interface", "isset", "list",
    "match", "namespace", "new", "null", "or", "print", "private", "protected", "public",
    "readonly", "require", "return", "static", "switch", "throw", "trait", "true", "false",
    "try", "unset", "use", "var", "while", "yield",
];
const SWIFT_KW: &[&str] = &[
    "actor", "as", "async", "await", "break", "case", "catch", "class", "continue",
    "default", "defer", "deinit", "do", "else", "enum", "extension", "fallthrough", "false",
    "fileprivate", "for", "func", "guard", "if", "import", "in", "init", "inout", "internal",
    "is", "let", "nil", "operator", "override", "private", "protocol", "public", "repeat",
    "return", "self", "Self", "static", "struct", "subscript", "super", "switch", "throw",
    "throws", "true", "try", "typealias", "var", "where", "while",
];
const DART_KW: &[&str] = &[
    "abstract", "as", "async", "await", "break", "case", "catch", "class", "const",
    "continue", "covariant", "default", "deferred", "do", "dynamic", "else", "enum",
    "export", "extends", "extension", "external", "factory", "false", "final", "finally",
    "for", "Function", "get", "hide", "if", "implements", "import", "in", "interface", "is",
    "late", "library", "mixin", "new", "null", "on", "operator", "part", "required",
    "rethrow", "return", "sealed", "set", "show", "static", "super", "switch", "sync",
    "this", "throw", "true", "try", "typedef", "var", "void", "while", "with", "yield",
];
const KOTLIN_KW: &[&str] = &[
    "as", "break", "class", "continue", "do", "else", "false", "for", "fun", "if", "in",
    "interface", "is", "null", "object", "package", "return", "super", "this", "throw",
    "true", "try", "typealias", "typeof", "val", "var", "when", "while", "by", "catch",
    "constructor", "delegate", "dynamic", "field", "file", "finally", "get", "import",
    "init", "param", "property", "receiver", "set", "setparam", "where", "actual",
    "abstract", "annotation", "companion", "const", "crossinline", "data", "enum", "expect",
    "external", "final", "infix", "inline", "inner", "internal", "lateinit", "noinline",
    "open", "operator", "out", "override", "private", "protected", "public", "reified",
    "sealed", "suspend", "tailrec", "vararg",
];
const SCALA_KW: &[&str] = &[
    "abstract", "case", "catch", "class", "def", "do", "else", "enum", "export", "extends",
    "false", "final", "finally", "for", "given", "if", "implicit", "import", "lazy", "match",
    "new", "null", "object", "opaque", "override", "package", "private", "protected",
    "return", "sealed", "super", "then", "this", "throw", "trait", "true", "try", "type",
    "using", "val", "var", "while", "with", "yield",
];
const SHELL_KW: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case",
    "esac", "in", "function", "select", "time", "export", "local", "readonly", "declare",
    "typeset", "unset", "shift", "source", "return", "exit", "break", "continue", "echo",
    "printf", "read", "set", "trap",
];
const PS_KW: &[&str] = &[
    "begin", "break", "catch", "class", "continue", "data", "define", "do", "dynamicparam",
    "else", "elseif", "end", "enum", "exit", "filter", "finally", "for", "foreach", "from",
    "function", "if", "in", "param", "process", "return", "switch", "throw", "trap", "try",
    "until", "using", "var", "while", "workflow",
];
const SQL_KW: &[&str] = &[
    "ADD", "ALL", "ALTER", "AND", "ANY", "AS", "ASC", "BEGIN", "BETWEEN", "BY", "CASE",
    "CHECK", "COLUMN", "COMMIT", "CONSTRAINT", "CREATE", "CROSS", "DATABASE", "DEFAULT",
    "DELETE", "DESC", "DISTINCT", "DROP", "ELSE", "END", "EXISTS", "FOREIGN", "FROM", "FULL",
    "GROUP", "HAVING", "IN", "INDEX", "INNER", "INSERT", "INTO", "IS", "JOIN", "KEY", "LEFT",
    "LIKE", "LIMIT", "NOT", "NULL", "OFFSET", "ON", "OR", "ORDER", "OUTER", "PRIMARY",
    "REFERENCES", "RETURNING", "RIGHT", "ROLLBACK", "SELECT", "SET", "TABLE", "THEN",
    "TRANSACTION", "TRIGGER", "UNION", "UNIQUE", "UPDATE", "USING", "VALUES", "VIEW", "WHEN",
    "WHERE", "WITH",
];
const HTML_KW: &[&str] = &[
    "html", "head", "body", "div", "span", "script", "style", "link", "meta", "title",
    "section", "article", "header", "footer", "nav", "main", "form", "input", "button",
    "label", "select", "option", "textarea", "table", "tr", "td", "th", "thead", "tbody",
    "ul", "ol", "li", "a", "img", "video", "audio", "canvas", "svg", "path", "iframe",
    "template", "slot", "component",
];
const CSS_KW: &[&str] = &[
    "display", "position", "top", "right", "bottom", "left", "width", "height", "margin",
    "padding", "border", "background", "color", "font", "font-size", "font-family",
    "font-weight", "line-height", "flex", "grid", "gap", "align-items", "justify-content",
    "overflow", "z-index", "opacity", "transform", "transition", "animation", "content",
    "cursor", "box-shadow", "border-radius", "text-align", "white-space", "min-width",
    "max-width", "min-height", "max-height",
];
const LUA_KW: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if",
    "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];
const HASKELL_KW: &[&str] = &[
    "case", "class", "data", "default", "deriving", "do", "else", "forall", "foreign", "if",
    "import", "in", "infix", "infixl", "infixr", "instance", "let", "module", "newtype", "of",
    "qualified", "then", "type", "where",
];
const DOCKER_KW: &[&str] = &[
    "FROM", "RUN", "CMD", "LABEL", "EXPOSE", "ENV", "ADD", "COPY", "ENTRYPOINT", "VOLUME",
    "USER", "WORKDIR", "ARG", "ONBUILD", "STOPSIGNAL", "HEALTHCHECK", "SHELL", "AS",
];
const GENERIC_KW: &[&str] = &[
    "if", "else", "for", "while", "return", "break", "continue", "function", "class", "def",
    "fn", "let", "const", "var", "import", "from", "export", "true", "false", "null", "nil",
    "new", "try", "catch", "throw", "switch", "case", "default", "struct", "enum", "interface",
    "type", "public", "private", "protected", "static", "void", "async", "await", "yield",
];

macro_rules! lang {
    ($id:expr, $name:expr, $exts:expr, $files:expr, $shebangs:expr, $lexer:expr, $line:expr, $block:expr, $kw:expr, $ty:expr, $lsp:expr, $compiler:expr) => {
        LanguageDef {
            id: $id,
            name: $name,
            extensions: $exts,
            filenames: $files,
            shebangs: $shebangs,
            lexer: $lexer,
            line_comment: $line,
            block_comment: $block,
            keywords: $kw,
            types: $ty,
            lsp: $lsp,
            compiler: $compiler,
        }
    };
}

pub static LANGUAGES: &[LanguageDef] = &[
    lang!("rust", "Rust", &["rs"], &[], &[], LexerKind::Rust, "//", Some(("/*", "*/")), RUST_KW, RUST_TY, Some("rust-analyzer"), Some("cargo")),
    lang!("c", "C", &["c", "h"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), C_KW, &["int", "char", "float", "double", "void", "long", "short", "unsigned", "signed", "size_t", "bool", "FILE"], Some("clangd"), Some("gcc")),
    lang!("cpp", "C++", &["cpp", "cc", "cxx", "hpp", "hh", "hxx", "h", "inl", "ipp", "tpp"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), CPP_KW, &["int", "char", "float", "double", "void", "long", "short", "unsigned", "bool", "size_t", "string", "vector", "map", "set", "auto", "std", "wchar_t", "uint32_t", "uint64_t", "int64_t"], Some("clangd"), Some("clang++")),
    lang!("csharp", "C#", &["cs", "csx", "razor"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), CS_KW, &["int", "long", "short", "byte", "bool", "char", "string", "object", "decimal", "double", "float", "void", "var", "dynamic", "Task", "List", "Dictionary", "IEnumerable", "Guid", "DateTime"], Some("csharp-ls"), Some("dotnet")),
    lang!("java", "Java", &["java"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), JAVA_KW, &["int", "long", "short", "byte", "boolean", "char", "float", "double", "void", "String", "Object", "List", "Map", "Set", "Optional", "Stream", "var"], Some("jdtls"), Some("javac")),
    lang!("kotlin", "Kotlin", &["kt", "kts"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), KOTLIN_KW, &["Int", "Long", "Short", "Byte", "Boolean", "Char", "Float", "Double", "String", "Any", "Unit", "List", "Map", "Set", "Array", "Pair"], Some("kotlin-language-server"), Some("kotlinc")),
    lang!("scala", "Scala", &["scala", "sc"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), SCALA_KW, &["Int", "Long", "Short", "Byte", "Boolean", "Char", "Float", "Double", "String", "Any", "Unit", "List", "Map", "Set", "Option", "Either"], Some("metals"), Some("scala")),
    lang!("groovy", "Groovy", &["groovy", "gradle"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), GENERIC_KW, &["String", "int", "boolean", "def", "List", "Map"], Some("groovy-language-server"), Some("groovy")),
    lang!("python", "Python", &["py", "pyi", "pyw"], &[], &["python", "python3", "uv"], LexerKind::Python, "#", None, PY_KW, PY_TY, Some("pyright"), Some("python")),
    lang!("go", "Go", &["go"], &["go.mod", "go.sum"], &[], LexerKind::CLike, "//", Some(("/*", "*/")), GO_KW, GO_TY, Some("gopls"), Some("go")),
    lang!("javascript", "JavaScript", &["js", "mjs", "cjs", "jsx"], &[], &["node", "deno", "bun"], LexerKind::JsTs, "//", Some(("/*", "*/")), JS_KW, JS_TY, Some("typescript-language-server"), Some("node")),
    lang!("typescript", "TypeScript", &["ts", "mts", "cts", "tsx"], &[], &[], LexerKind::JsTs, "//", Some(("/*", "*/")), JS_KW, JS_TY, Some("typescript-language-server"), Some("tsc")),
    lang!("ruby", "Ruby", &["rb", "rake", "gemspec"], &["Gemfile", "Rakefile"], &["ruby"], LexerKind::CLike, "#", None, RUBY_KW, &["String", "Integer", "Float", "Array", "Hash", "Symbol", "NilClass", "TrueClass", "FalseClass"], Some("solargraph"), Some("ruby")),
    lang!("php", "PHP", &["php", "phtml", "inc"], &[], &["php"], LexerKind::CLike, "//", Some(("/*", "*/")), PHP_KW, &["string", "int", "float", "bool", "array", "object", "mixed", "void", "callable", "iterable"], Some("intelephense"), Some("php")),
    lang!("swift", "Swift", &["swift"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), SWIFT_KW, &["String", "Int", "Double", "Float", "Bool", "Array", "Dictionary", "Set", "Optional", "Any", "Void"], Some("sourcekit-lsp"), Some("swift")),
    lang!("objectivec", "Objective-C", &["m", "mm"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), C_KW, &["NSString", "NSObject", "NSArray", "NSDictionary", "id", "BOOL", "NSInteger", "CGFloat"], Some("clangd"), Some("clang")),
    lang!("dart", "Dart", &["dart"], &["pubspec.yaml"], &[], LexerKind::CLike, "//", Some(("/*", "*/")), DART_KW, &["String", "int", "double", "bool", "List", "Map", "Set", "Future", "Stream", "dynamic", "void", "Object", "Iterable"], Some("dart"), Some("dart")),
    lang!("svelte", "Svelte", &["svelte"], &[], &[], LexerKind::Html, "//", Some(("<!--", "-->")), HTML_KW, &[], Some("svelte-language-server"), Some("node")),
    lang!("vue", "Vue", &["vue"], &[], &[], LexerKind::Html, "//", Some(("<!--", "-->")), HTML_KW, &[], Some("vue-language-server"), Some("node")),
    lang!("astro", "Astro", &["astro"], &[], &[], LexerKind::Html, "//", Some(("<!--", "-->")), HTML_KW, &[], Some("astro-ls"), Some("node")),
    lang!("lua", "Lua", &["lua"], &[], &["lua"], LexerKind::Lua, "--", Some(("--[[", "]]")), LUA_KW, &["string", "number", "boolean", "table", "function", "nil"], Some("lua-language-server"), Some("lua")),
    lang!("perl", "Perl", &["pl", "pm", "t"], &[], &["perl"], LexerKind::CLike, "#", None, GENERIC_KW, &["my", "our", "local", "sub", "use", "strict", "warnings"], None, Some("perl")),
    lang!("r", "R", &["r", "rmd"], &[], &["Rscript"], LexerKind::CLike, "#", None, &["function", "if", "else", "for", "while", "repeat", "break", "next", "in", "TRUE", "FALSE", "NULL", "NA", "library", "return"], &["numeric", "character", "logical", "data.frame", "vector", "list", "matrix"], None, Some("Rscript")),
    lang!("julia", "Julia", &["jl"], &[], &["julia"], LexerKind::CLike, "#", Some(("#=", "=#")), &["function", "end", "if", "else", "elseif", "for", "while", "in", "begin", "let", "struct", "mutable", "module", "using", "import", "export", "return", "macro", "quote", "try", "catch", "finally", "do", "where", "const", "global", "local", "true", "false"], &["Int", "Float64", "String", "Bool", "Vector", "Matrix", "Dict", "Tuple", "Any"], None, Some("julia")),
    lang!("haskell", "Haskell", &["hs", "lhs"], &[], &["runhaskell"], LexerKind::Haskell, "--", Some(("{-", "-}")), HASKELL_KW, &["Int", "Integer", "Float", "Double", "Bool", "Char", "String", "Maybe", "Either", "IO", "Text"], Some("haskell-language-server"), Some("ghc")),
    lang!("elixir", "Elixir", &["ex", "exs"], &["mix.exs"], &["elixir"], LexerKind::CLike, "#", None, &["def", "defmodule", "defp", "defmacro", "defstruct", "defprotocol", "defimpl", "do", "end", "if", "else", "unless", "case", "cond", "with", "fn", "for", "in", "raise", "rescue", "try", "catch", "after", "import", "alias", "require", "use", "true", "false", "nil", "when"], &["String", "Integer", "Float", "Boolean", "List", "Map", "Keyword", "Atom", "Tuple"], Some("elixir-ls"), Some("elixir")),
    lang!("erlang", "Erlang", &["erl", "hrl"], &[], &[], LexerKind::Erlang, "%", None, &["after", "begin", "case", "catch", "cond", "end", "fun", "if", "let", "of", "receive", "try", "when", "andalso", "orelse", "not", "band", "bor", "bnot", "bsl", "bsr", "bxor", "div", "rem", "and", "or", "xor"], &["integer", "float", "atom", "list", "map", "tuple", "binary", "boolean", "pid", "reference"], None, Some("erlc")),
    lang!("clojure", "Clojure", &["clj", "cljs", "cljc", "edn"], &[], &[], LexerKind::CLike, ";", None, &["def", "defn", "defmacro", "defprotocol", "deftype", "defrecord", "fn", "let", "if", "do", "cond", "case", "loop", "recur", "ns", "require", "import", "use", "try", "catch", "finally", "throw", "true", "false", "nil"], &["String", "Long", "Double", "Boolean", "Keyword", "Symbol", "PersistentVector", "PersistentMap"], None, Some("clojure")),
    lang!("fsharp", "F#", &["fs", "fsi", "fsx"], &[], &[], LexerKind::Haskell, "//", Some(("(*", "*)")), &["let", "let!", "use", "function", "fun", "match", "with", "when", "if", "then", "else", "elif", "for", "to", "downto", "while", "do", "done", "type", "module", "namespace", "open", "rec", "mutable", "member", "override", "interface", "class", "struct", "end", "try", "finally", "async", "return", "yield", "true", "false", "null"], &["int", "float", "string", "bool", "list", "array", "seq", "option", "Result", "Map", "Set", "obj"], Some("fsautocomplete"), Some("dotnet")),
    lang!("ocaml", "OCaml", &["ml", "mli"], &[], &[], LexerKind::Haskell, "--", Some(("(*", "*)")), &["and", "as", "assert", "begin", "class", "constraint", "do", "done", "downto", "else", "end", "exception", "external", "false", "for", "fun", "function", "functor", "if", "in", "include", "inherit", "initializer", "lazy", "let", "match", "method", "module", "mutable", "new", "object", "of", "open", "or", "private", "rec", "sig", "struct", "then", "to", "true", "try", "type", "val", "virtual", "when", "while", "with"], &["int", "float", "bool", "char", "string", "bytes", "list", "array", "option", "result"], Some("ocaml-lsp"), Some("ocaml")),
    lang!("zig", "Zig", &["zig"], &[], &[], LexerKind::CLike, "//", None, &["const", "var", "fn", "pub", "return", "if", "else", "while", "for", "switch", "and", "or", "orelse", "break", "continue", "defer", "errdefer", "try", "catch", "unreachable", "struct", "enum", "union", "opaque", "test", "comptime", "inline", "export", "extern", "true", "false", "null", "undefined"], &["i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "usize", "isize", "f32", "f64", "bool", "void", "anytype", "type", "anyopaque"], Some("zls"), Some("zig")),
    lang!("nim", "Nim", &["nim"], &[], &[], LexerKind::CLike, "#", Some(("#[", "]#")), &["proc", "func", "method", "iterator", "template", "macro", "converter", "var", "let", "const", "type", "object", "enum", "tuple", "ref", "ptr", "if", "elif", "else", "when", "case", "of", "for", "while", "break", "continue", "return", "yield", "try", "except", "finally", "raise", "import", "from", "export", "include", "true", "false", "nil"], &["int", "int64", "float", "float64", "string", "bool", "char", "seq", "array", "openArray", "Table", "Option", "Result"], Some("nimlangserver"), Some("nim")),
    lang!("crystal", "Crystal", &["cr"], &[], &["crystal"], LexerKind::CLike, "#", None, RUBY_KW, &["Int32", "Int64", "Float64", "String", "Bool", "Array", "Hash", "Nil", "Object"], Some("crystalline"), Some("crystal")),
    lang!("vbnet", "VB.NET", &["vb"], &[], &[], LexerKind::CLike, "'", None, &["Dim", "As", "Sub", "Function", "Class", "Module", "End", "If", "Then", "Else", "ElseIf", "For", "Each", "Next", "While", "Do", "Loop", "Return", "Public", "Private", "Protected", "Friend", "Shared", "Static", "New", "Nothing", "True", "False", "Imports", "Namespace", "Try", "Catch", "Finally", "Throw", "Select", "Case", "Property", "Get", "Set"], &["Integer", "Long", "Short", "Byte", "Boolean", "Char", "String", "Object", "Double", "Decimal", "Date"], Some("vbnet-ls"), Some("dotnet")),
    lang!("powershell", "PowerShell", &["ps1", "psm1", "psd1"], &[], &["pwsh", "powershell"], LexerKind::PowerShell, "#", Some(("<#", "#>")), PS_KW, &["string", "int", "bool", "object", "array", "hashtable", "psobject", "void"], Some("powershell-es"), Some("pwsh")),
    lang!("shell", "Shell", &["sh", "bash", "zsh", "fish", "ksh"], &[".bashrc", ".zshrc", ".profile", ".bash_profile"], &["sh", "bash", "zsh"], LexerKind::Shell, "#", None, SHELL_KW, &["string", "int", "array"], Some("bash-language-server"), Some("bash")),
    lang!("batch", "Batch", &["bat", "cmd"], &[], &[], LexerKind::CLike, "REM", None, &["echo", "set", "if", "else", "for", "in", "do", "goto", "call", "exit", "setlocal", "endlocal", "shift", "pause"], &[], None, Some("cmd")),
    lang!("sql", "SQL", &["sql", "psql", "mysql", "sqlite"], &[], &[], LexerKind::Sql, "--", Some(("/*", "*/")), SQL_KW, &["INT", "INTEGER", "BIGINT", "SMALLINT", "VARCHAR", "TEXT", "BOOLEAN", "DATE", "TIMESTAMP", "DECIMAL", "FLOAT", "DOUBLE", "BLOB", "JSON", "UUID"], None, None),
    lang!("html", "HTML", &["html", "htm", "xhtml"], &[], &[], LexerKind::Html, "", Some(("<!--", "-->")), HTML_KW, &[], Some("vscode-html-languageserver"), None),
    lang!("css", "CSS", &["css", "scss", "sass", "less"], &[], &[], LexerKind::Css, "//", Some(("/*", "*/")), CSS_KW, &["px", "rem", "em", "vh", "vw", "var", "rgb", "rgba", "hsl", "calc", "flex", "grid", "block", "none", "absolute", "relative", "fixed", "sticky"], Some("vscode-css-languageserver"), None),
    lang!("json", "JSON", &["json", "jsonc", "geojson", "webmanifest"], &[".eslintrc", ".prettierrc", ".babelrc"], &[], LexerKind::Json, "//", Some(("/*", "*/")), &["true", "false", "null"], &[], Some("vscode-json-languageserver"), None),
    lang!("yaml", "YAML", &["yml", "yaml"], &["docker-compose.yml", "docker-compose.yaml"], &[], LexerKind::Yaml, "#", None, &["true", "false", "null", "yes", "no", "on", "off"], &[], Some("yaml-language-server"), None),
    lang!("toml", "TOML", &["toml"], &["Cargo.toml", "Cargo.lock", "pyproject.toml"], &[], LexerKind::Toml, "#", None, &["true", "false"], &[], Some("taplo"), None),
    lang!("xml", "XML", &["xml", "xsd", "xsl", "xslt", "plist", "csproj", "fsproj", "vbproj", "props", "targets", "resx"], &[], &[], LexerKind::Html, "", Some(("<!--", "-->")), &[], &[], Some("lemminx"), None),
    lang!("markdown", "Markdown", &["md", "markdown", "mdx"], &["README", "README.md", "LICENSE"], &[], LexerKind::Markdown, "", None, &[], &[], Some("marksman"), None),
    lang!("dockerfile", "Dockerfile", &["dockerfile"], &["Dockerfile", "Containerfile"], &[], LexerKind::CLike, "#", None, DOCKER_KW, &["scratch", "alpine", "ubuntu", "debian"], Some("dockerfile-language-server"), Some("docker")),
    lang!("makefile", "Makefile", &["mk", "mak"], &["Makefile", "GNUmakefile", "makefile"], &[], LexerKind::Shell, "#", None, &["ifeq", "ifneq", "ifdef", "ifndef", "else", "endif", "include", "define", "endef", "export", "unexport", "override", "PHONY", "all", "clean", "install", "test"], &[], None, Some("make")),
    lang!("hcl", "HCL / Terraform", &["tf", "tfvars", "hcl"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), &["resource", "data", "variable", "output", "provider", "module", "terraform", "locals", "dynamic", "for", "in", "if", "true", "false", "null"], &["string", "number", "bool", "list", "map", "object"], Some("terraform-ls"), Some("terraform")),
    lang!("graphql", "GraphQL", &["graphql", "gql"], &[], &[], LexerKind::CLike, "#", None, &["query", "mutation", "subscription", "fragment", "on", "type", "interface", "union", "enum", "input", "scalar", "schema", "extend", "directive", "true", "false", "null"], &["Int", "Float", "String", "Boolean", "ID"], Some("graphql-lsp"), None),
    lang!("protobuf", "Protocol Buffers", &["proto"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), &["syntax", "package", "import", "option", "message", "enum", "service", "rpc", "returns", "stream", "repeated", "optional", "required", "oneof", "reserved", "extend", "map", "true", "false"], &["double", "float", "int32", "int64", "uint32", "uint64", "sint32", "sint64", "fixed32", "fixed64", "sfixed32", "sfixed64", "bool", "string", "bytes"], Some("buf"), Some("protoc")),
    lang!("solidity", "Solidity", &["sol"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), &["pragma", "solidity", "import", "contract", "interface", "library", "abstract", "is", "using", "for", "struct", "enum", "event", "error", "modifier", "function", "constructor", "fallback", "receive", "public", "private", "internal", "external", "pure", "view", "payable", "returns", "return", "if", "else", "for", "while", "do", "break", "continue", "emit", "require", "revert", "assert", "mapping", "memory", "storage", "calldata", "new", "delete", "true", "false"], &["address", "uint", "uint256", "int256", "bool", "string", "bytes", "bytes32"], None, Some("solc")),
    lang!("assembly", "Assembly", &["asm", "s", "S"], &[], &[], LexerKind::CLike, ";", None, &["mov", "add", "sub", "mul", "div", "jmp", "je", "jne", "call", "ret", "push", "pop", "cmp", "lea", "xor", "and", "or", "shl", "shr", "nop", "int", "syscall"], &["rax", "rbx", "rcx", "rdx", "eax", "ebx", "ecx", "edx", "rsp", "rbp", "rsi", "rdi"], None, Some("nasm")),
    lang!("verilog", "Verilog / SystemVerilog", &["v", "sv", "vh", "svh"], &[], &[], LexerKind::CLike, "//", Some(("/*", "*/")), &["module", "endmodule", "input", "output", "inout", "wire", "reg", "logic", "always", "always_ff", "always_comb", "assign", "if", "else", "case", "endcase", "begin", "end", "for", "generate", "endgenerate", "parameter", "localparam", "function", "endfunction", "task", "endtask", "posedge", "negedge", "initial"], &["bit", "byte", "int", "integer", "real", "time"], None, Some("iverilog")),
    lang!("vhdl", "VHDL", &["vhd", "vhdl"], &[], &[], LexerKind::Haskell, "--", None, &["architecture", "begin", "end", "entity", "is", "port", "map", "signal", "variable", "constant", "process", "if", "then", "else", "elsif", "case", "when", "for", "loop", "generate", "component", "library", "use", "all", "in", "out", "downto", "to"], &["std_logic", "std_logic_vector", "integer", "natural", "boolean", "unsigned", "signed"], None, Some("ghdl")),
    lang!("matlab", "MATLAB", &["m"], &[], &[], LexerKind::Matlab, "%", Some(("%{", "%}")), &["function", "end", "if", "else", "elseif", "for", "while", "switch", "case", "otherwise", "try", "catch", "break", "continue", "return", "classdef", "properties", "methods", "events", "global", "persistent", "parfor", "true", "false"], &["double", "single", "int32", "logical", "char", "string", "cell", "struct", "table"], None, Some("matlab")),
    lang!("tex", "LaTeX", &["tex", "latex", "bib"], &[], &[], LexerKind::Sql, "%", None, &["documentclass", "usepackage", "begin", "end", "section", "subsection", "label", "ref", "cite", "textbf", "textit", "item", "includegraphics"], &[], Some("texlab"), Some("pdflatex")),
    lang!("pascal", "Pascal / Delphi", &["pas", "pp", "lpr", "dpr"], &[], &[], LexerKind::CLike, "//", Some(("(*", "*)")), &["program", "unit", "interface", "implementation", "uses", "type", "const", "var", "begin", "end", "procedure", "function", "constructor", "destructor", "class", "record", "object", "array", "of", "if", "then", "else", "case", "for", "to", "downto", "do", "while", "repeat", "until", "with", "try", "except", "finally", "raise", "and", "or", "not", "div", "mod", "in", "nil", "true", "false"], &["Integer", "Int64", "Cardinal", "Double", "Single", "Boolean", "Char", "String", "Pointer", "TObject"], Some("pasls"), Some("fpc")),
    lang!("fortran", "Fortran", &["f", "for", "f90", "f95", "f03", "f08"], &[], &[], LexerKind::CLike, "!", None, &["program", "module", "use", "implicit", "none", "integer", "real", "double", "precision", "complex", "logical", "character", "subroutine", "function", "return", "call", "if", "then", "else", "elseif", "endif", "do", "enddo", "end", "contains", "type", "allocatable", "allocate", "deallocate", "intent", "in", "out", "inout", "parameter", "print", "write", "read"], &["integer", "real", "complex", "logical", "character"], Some("fortls"), Some("gfortran")),
    lang!("cobol", "COBOL", &["cob", "cbl", "cpy"], &[], &[], LexerKind::CLike, "*>", None, &["IDENTIFICATION", "DIVISION", "PROGRAM-ID", "ENVIRONMENT", "DATA", "WORKING-STORAGE", "SECTION", "PROCEDURE", "PIC", "MOVE", "TO", "ADD", "SUBTRACT", "MULTIPLY", "DIVIDE", "COMPUTE", "IF", "ELSE", "END-IF", "PERFORM", "UNTIL", "VARYING", "END-PERFORM", "DISPLAY", "ACCEPT", "CALL", "STOP", "RUN", "EXIT", "TRUE", "FALSE"], &[], Some("cobol-ls"), Some("cobc")),
    lang!("ada", "Ada", &["adb", "ads"], &[], &[], LexerKind::Haskell, "--", None, &["with", "use", "package", "body", "is", "begin", "end", "procedure", "function", "return", "type", "subtype", "record", "array", "of", "range", "if", "then", "elsif", "else", "case", "when", "for", "in", "loop", "while", "exit", "declare", "exception", "raise", "constant", "access", "new", "null", "true", "false"], &["Integer", "Natural", "Positive", "Float", "Boolean", "Character", "String"], Some("ada_language_server"), Some("gnat")),
    lang!("gleam", "Gleam", &["gleam"], &["gleam.toml"], &[], LexerKind::Rust, "//", None, &["pub", "fn", "let", "const", "type", "opaque", "import", "as", "case", "if", "todo", "panic", "assert", "use", "echo", "True", "False"], &["Int", "Float", "String", "Bool", "List", "Result", "Option", "Nil", "BitArray"], Some("gleam"), Some("gleam")),
    lang!("mojo", "Mojo", &["mojo"], &[], &["mojo"], LexerKind::Python, "#", None, &["fn", "def", "struct", "trait", "var", "let", "alias", "import", "from", "if", "elif", "else", "for", "in", "while", "return", "raised", "try", "except", "owned", "borrowed", "inout", "mut", "comptime", "True", "False", "None"], &["Int", "Int32", "Int64", "Float32", "Float64", "Bool", "String", "SIMD", "DType", "Tensor"], Some("mojo-lsp-server"), Some("mojo")),
    lang!("wgsl", "WGSL", &["wgsl"], &[], &[], LexerKind::Rust, "//", Some(("/*", "*/")), &["fn", "let", "var", "const", "override", "struct", "alias", "if", "else", "for", "while", "loop", "switch", "case", "default", "break", "continue", "return", "discard", "enable", "true", "false"], &["f32", "f16", "i32", "u32", "bool", "vec2", "vec3", "vec4", "mat2x2", "mat3x3", "mat4x4", "array", "ptr", "texture_2d", "sampler"], Some("wgsl-analyzer"), None),
    lang!("prisma", "Prisma", &["prisma"], &["schema.prisma"], &[], LexerKind::CLike, "//", None, &["model", "enum", "datasource", "generator", "type", "view", "true", "false"], &["String", "Int", "BigInt", "Float", "Decimal", "Boolean", "DateTime", "Json", "Bytes"], Some("prisma-language-server"), Some("prisma")),
    lang!("nix", "Nix", &["nix"], &["flake.nix", "default.nix", "shell.nix"], &[], LexerKind::CLike, "#", Some(("/*", "*/")), &["let", "in", "if", "then", "else", "with", "inherit", "rec", "assert", "or", "import", "builtins", "true", "false", "null"], &[], Some("nil"), Some("nix")),
    lang!("diff", "Diff", &["diff", "patch"], &[], &[], LexerKind::CLike, "", None, &[], &[], None, None),
    lang!("ini", "INI", &["ini", "cfg", "conf", "properties", "env"], &[".gitignore", ".gitattributes", ".editorconfig", ".npmrc"], &[], LexerKind::Yaml, "#", None, &["true", "false"], &[], None, None),
    lang!("text", "Plain Text", &["txt", "log", "csv", "tsv", "lock"], &[], &[], LexerKind::Plain, "", None, &[], &[], None, None),
];

pub fn language_by_id(id: &str) -> Option<&'static LanguageDef> {
    LANGUAGES.iter().find(|language| language.id == id)
}

/// Resolve the language for a path plus optional beginning-of-file content
/// (used for shebang detection). Exact filenames win over extension matches.
pub fn detect_language(path: &str, content: Option<&str>) -> &'static LanguageDef {
    let normalized = path.replace('\\', "/");
    let file_name = normalized.rsplit('/').next().unwrap_or(&normalized);
    let lower_name = file_name.to_ascii_lowercase();
    for language in LANGUAGES {
        for exact in language.filenames {
            if exact.eq_ignore_ascii_case(file_name) || exact.eq_ignore_ascii_case(&lower_name) {
                return language;
            }
        }
    }
    // Well-known compound extensions are matched before plain extension.
    let lower_path = normalized.to_ascii_lowercase();
    if lower_path.ends_with(".d.ts") || lower_path.ends_with(".d.mts") || lower_path.ends_with(".d.cts") {
        return language_by_id("typescript").unwrap_or(&LANGUAGES[0]);
    }
    if lower_path.ends_with(".blade.php") {
        return language_by_id("php").unwrap_or(&LANGUAGES[0]);
    }
    if lower_name.starts_with("dockerfile") || lower_name.ends_with(".dockerfile") {
        return language_by_id("dockerfile").unwrap_or(&LANGUAGES[0]);
    }
    let extension = file_name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase());
    if let Some(ext) = extension.as_deref() {
        // Specific conflicts resolved by the extension manager; this fallback
        // prefers the dedicated standalone language when present.
        for language in LANGUAGES {
            if language.extensions.contains(&ext) {
                return language;
            }
        }
    }
    if let Some(text) = content {
        let first_line = text.lines().next().unwrap_or("");
        if let Some(rest) = first_line.strip_prefix("#!") {
            let lower = rest.to_ascii_lowercase();
            for language in LANGUAGES {
                for shebang in language.shebangs {
                    if lower.contains(shebang) {
                        return language;
                    }
                }
            }
        }
    }
    language_by_id("text").unwrap_or(&LANGUAGES[0])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameworkDef {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub languages: &'static [&'static str],
    pub markers: &'static [&'static str],
    pub dependencies: &'static [&'static str],
    pub description: &'static str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedFramework {
    pub id: String,
    pub name: String,
    pub category: String,
    pub languages: Vec<String>,
    pub evidence: Vec<String>,
}

macro_rules! fw {
    ($id:expr, $name:expr, $cat:expr, $langs:expr, $markers:expr, $deps:expr, $desc:expr) => {
        FrameworkDef {
            id: $id,
            name: $name,
            category: $cat,
            languages: $langs,
            markers: $markers,
            dependencies: $deps,
            description: $desc,
        }
    };
}

pub static FRAMEWORKS: &[FrameworkDef] = &[
    fw!("react", "React", "Frontend", &["javascript", "typescript"], &[], &["react", "react-dom"], "Component UI library for the web"),
    fw!("vue", "Vue", "Frontend", &["javascript", "typescript"], &["vue.config.js", "vue.config.ts"], &["vue"], "Progressive web framework"),
    fw!("angular", "Angular", "Frontend", &["typescript"], &["angular.json"], &["@angular/core"], "TypeScript single-page application framework"),
    fw!("svelte", "Svelte", "Frontend", &["javascript", "typescript"], &["svelte.config.js", "svelte.config.ts"], &["svelte", "@sveltejs/kit"], "Compiler-driven reactive UI framework"),
    fw!("solid", "SolidJS", "Frontend", &["javascript", "typescript"], &[], &["solid-js"], "Fine-grained reactive UI library"),
    fw!("vite", "Vite", "Build tool", &["javascript", "typescript"], &["vite.config.ts", "vite.config.js", "vite.config.mjs"], &["vite"], "Fast frontend dev server and bundler"),
    fw!("nextjs", "Next.js", "Frontend", &["javascript", "typescript"], &["next.config.js", "next.config.mjs", "next.config.ts"], &["next"], "React full-stack framework"),
    fw!("nuxt", "Nuxt", "Frontend", &["javascript", "typescript"], &["nuxt.config.ts", "nuxt.config.js"], &["nuxt"], "Vue full-stack framework"),
    fw!("astro", "Astro", "Frontend", &["javascript", "typescript"], &["astro.config.mjs", "astro.config.ts"], &["astro"], "Content-focused island web framework"),
    fw!("remix", "Remix", "Frontend", &["javascript", "typescript"], &[], &["@remix-run/react", "@remix-run/node"], "Web standards full-stack framework"),
    fw!("tailwind", "Tailwind CSS", "Styling", &["css", "html"], &["tailwind.config.js", "tailwind.config.ts", "tailwind.config.cjs"], &["tailwindcss"], "Utility-first CSS framework"),
    fw!("webpack", "Webpack", "Build tool", &["javascript", "typescript"], &["webpack.config.js", "webpack.config.ts"], &["webpack"], "Module bundler"),
    fw!("tauri", "Tauri", "Desktop", &["rust", "typescript"], &["src-tauri/tauri.conf.json", "tauri.conf.json"], &["tauri"], "Rust-backed desktop app framework"),
    fw!("electron", "Electron", "Desktop", &["javascript", "typescript"], &[], &["electron"], "Chromium + Node desktop runtime"),
    fw!("react_native", "React Native", "Mobile", &["javascript", "typescript"], &["metro.config.js"], &["react-native"], "Native mobile apps in React"),
    fw!("expo", "Expo", "Mobile", &["javascript", "typescript"], &["app.json", "app.config.js", "app.config.ts"], &["expo"], "React Native platform tooling"),
    fw!("flutter", "Flutter", "Mobile", &["dart"], &["pubspec.yaml"], &["flutter"], "Cross-platform UI toolkit for Dart"),
    fw!("express", "Express", "Backend", &["javascript", "typescript"], &[], &["express"], "Minimal Node.js web framework"),
    fw!("fastify", "Fastify", "Backend", &["javascript", "typescript"], &[], &["fastify"], "High-performance Node.js web framework"),
    fw!("nestjs", "NestJS", "Backend", &["typescript"], &["nest-cli.json"], &["@nestjs/core"], "Structured Node.js server framework"),
    fw!("koa", "Koa", "Backend", &["javascript", "typescript"], &[], &["koa"], "Node.js middleware framework"),
    fw!("flask", "Flask", "Backend", &["python"], &["app.py", "wsgi.py"], &["flask"], "Lightweight Python web framework"),
    fw!("django", "Django", "Backend", &["python"], &["manage.py"], &["django"], "Batteries-included Python web framework"),
    fw!("fastapi", "FastAPI", "Backend", &["python"], &[], &["fastapi"], "Async Python API framework"),
    fw!("rails", "Ruby on Rails", "Backend", &["ruby"], &["config/application.rb", "bin/rails"], &["rails"], "Convention-over-configuration Ruby framework"),
    fw!("laravel", "Laravel", "Backend", &["php"], &["artisan"], &["laravel/framework"], "PHP web application framework"),
    fw!("spring_boot", "Spring Boot", "Backend", &["java", "kotlin"], &["application.properties", "application.yml"], &["spring-boot", "org.springframework.boot"], "JVM application framework"),
    fw!("quarkus", "Quarkus", "Backend", &["java", "kotlin"], &[], &["io.quarkus", "quarkus-core"], "Cloud-native JVM framework"),
    fw!("micronaut", "Micronaut", "Backend", &["java", "kotlin"], &[], &["io.micronaut", "micronaut-core"], "JVM microservice framework"),
    fw!("aspnet", "ASP.NET Core", "Backend", &["csharp", "fsharp"], &["Program.cs", "Startup.cs"], &["Microsoft.AspNetCore", "Microsoft.NET.Sdk.Web"], "Cross-platform .NET web framework"),
    fw!("blazor", "Blazor", "Frontend", &["csharp"], &[], &["Microsoft.AspNetCore.Components", ".razor"], "C# component UI for .NET"),
    fw!("maui", "NET MAUI", "Mobile", &["csharp"], &[], &["Microsoft.Maui"], "Cross-platform .NET app framework"),
    fw!("axum", "Axum", "Backend", &["rust"], &[], &["axum"], "Tokio-based Rust web framework"),
    fw!("actix_web", "Actix Web", "Backend", &["rust"], &[], &["actix-web"], "High-performance Rust web framework"),
    fw!("rocket", "Rocket", "Backend", &["rust"], &[], &["rocket"], "Type-safe Rust web framework"),
    fw!("dioxus", "Dioxus", "Frontend", &["rust"], &[], &["dioxus"], "Rust cross-platform UI framework"),
    fw!("yew", "Yew", "Frontend", &["rust"], &[], &["yew"], "Rust WebAssembly UI framework"),
    fw!("leptos", "Leptos", "Frontend", &["rust"], &[], &["leptos"], "Fine-grained reactive Rust web framework"),
    fw!("bevy", "Bevy", "Game", &["rust"], &[], &["bevy"], "Data-driven Rust game engine"),
    fw!("gin", "Gin", "Backend", &["go"], &[], &["github.com/gin-gonic/gin"], "Fast Go web framework"),
    fw!("echo", "Echo", "Backend", &["go"], &[], &["github.com/labstack/echo"], "Go web framework"),
    fw!("fiber", "Fiber", "Backend", &["go"], &[], &["github.com/gofiber/fiber"], "Express-inspired Go framework"),
    fw!("chi", "Chi", "Backend", &["go"], &[], &["github.com/go-chi/chi"], "Lightweight Go router"),
    fw!("elysia", "Elysia", "Backend", &["typescript"], &[], &["elysia"], "Bun-first TypeScript web framework"),
    fw!("hono", "Hono", "Backend", &["typescript", "javascript"], &[], &["hono"], "Ultrafast web framework for edge runtimes"),
    fw!("trpc", "tRPC", "Backend", &["typescript"], &[], &["@trpc/server"], "End-to-end typesafe APIs"),
    fw!("prisma", "Prisma", "ORM", &["typescript", "javascript"], &["prisma/schema.prisma"], &["prisma", "@prisma/client"], "Type-safe database toolkit"),
    fw!("spring", "Spring Framework", "Backend", &["java", "kotlin"], &[], &["spring-context", "spring-webmvc"], "Spring application framework"),
    fw!("dotnet", ".NET", "Runtime", &["csharp"], &[], &["Microsoft.NET.Sdk"], ".NET SDK project"),
    fw!("cmake", "CMake", "Build tool", &["c", "cpp"], &["CMakeLists.txt"], &[], "Cross-platform C/C++ build system"),
    fw!("vcpkg", "vcpkg", "Package manager", &["c", "cpp"], &["vcpkg.json"], &[], "C/C++ package manager"),
];

fn manifest_is_interesting(name: &str) -> bool {
    matches!(
        name,
        "package.json"
            | "Cargo.toml"
            | "pyproject.toml"
            | "requirements.txt"
            | "Pipfile"
            | "go.mod"
            | "pom.xml"
            | "build.gradle"
            | "build.gradle.kts"
            | "Gemfile"
            | "composer.json"
            | "pubspec.yaml"
            | "mix.exs"
            | "CMakeLists.txt"
            | "vcpkg.json"
            | "package.swift"
    ) || name.ends_with(".csproj")
        || name.ends_with(".fsproj")
        || name.ends_with(".vbproj")
        || name == "Package.swift"
}

/// Read manifest files up to two directory levels deep so monorepos like
/// `frontend/package.json` and `src-tauri/Cargo.toml` are visible.
fn collect_manifests(root: &Path) -> Vec<(String, String)> {
    let mut manifests = Vec::new();
    fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, String)>) {
        if depth > 2 || out.len() >= 40 {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target" | "dist" | "build" | "vendor") {
                continue;
            }
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                walk(root, &path, depth + 1, out);
            } else if manifest_is_interesting(&name) {
                if let Ok(text) = fs::read_to_string(&path) {
                    let relative = path
                        .strip_prefix(root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.push((relative, text));
                }
            }
        }
    }
    walk(root, root, 0, &mut manifests);
    manifests.sort_by(|a, b| a.0.cmp(&b.0));
    manifests
}

/// Detect frameworks from real manifests. Markers that are directory prefixes
/// (e.g. `src-tauri/tauri.conf.json`) are checked via path existence.
pub fn detect_frameworks(root: &Path) -> Vec<DetectedFramework> {
    let manifests = collect_manifests(root);
    let mut detected = Vec::new();
    for framework in FRAMEWORKS {
        let mut evidence = Vec::new();
        for marker in framework.markers {
            if root.join(marker).exists() {
                evidence.push(format!("marker: {marker}"));
            }
        }
        for (relative, text) in &manifests {
            let file_name = relative.rsplit('/').next().unwrap_or(relative);
            for dep in framework.dependencies {
                if dep_matches(file_name, text, dep) {
                    evidence.push(format!("{relative}: {dep}"));
                    if evidence.len() >= 4 {
                        break;
                    }
                }
            }
            if evidence.len() >= 4 {
                break;
            }
        }
        evidence.sort();
        evidence.dedup();
        if !evidence.is_empty() {
            detected.push(DetectedFramework {
                id: framework.id.to_string(),
                name: framework.name.to_string(),
                category: framework.category.to_string(),
                languages: framework.languages.iter().map(|l| l.to_string()).collect(),
                evidence,
            });
        }
    }
    detected
}

fn dep_matches(file_name: &str, text: &str, dep: &str) -> bool {
    // For XML/TOML/Go manifests a substring check is a good dependency signal;
    // restrict package.json to quoted dependency names to avoid false matches
    // in scripts or metadata.
    if file_name == "package.json" {
        text.contains(&format!("\"{dep}\""))
    } else if file_name == "requirements.txt" {
        text.lines().any(|line| {
            let name = line
                .trim()
                .split(|c: char| c == '=' || c == '>' || c == '<' || c == '[' || c == ';' || c == ' ')
                .next()
                .unwrap_or("");
            name.eq_ignore_ascii_case(dep)
        })
    } else {
        text.contains(dep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_languages_by_extension_filename_and_shebang() {
        assert_eq!(detect_language("src/main.rs", None).id, "rust");
        assert_eq!(detect_language("web/App.tsx", None).id, "typescript");
        assert_eq!(detect_language("Dockerfile", None).id, "dockerfile");
        assert_eq!(detect_language("CMakeLists.txt", None).id, "text");
        assert_eq!(
            detect_language("scripts/run", Some("#!/usr/bin/env python3\nprint(1)")).id,
            "python"
        );
        assert_eq!(detect_language("index.d.ts", None).id, "typescript");
    }

    #[test]
    fn detects_frameworks_from_manifests() {
        let root = std::env::temp_dir().join(format!("anuket-ide-fw-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("frontend")).unwrap();
        fs::create_dir_all(root.join("backend")).unwrap();
        fs::write(
            root.join("frontend/package.json"),
            r#"{"dependencies":{"react":"^19","vite":"^7"}}"#,
        )
        .unwrap();
        fs::write(
            root.join("backend/requirements.txt"),
            "fastapi==0.115\nuvicorn\n",
        )
        .unwrap();
        let found = detect_frameworks(&root);
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert!(ids.contains(&"react"), "{ids:?}");
        assert!(ids.contains(&"vite"), "{ids:?}");
        assert!(ids.contains(&"fastapi"), "{ids:?}");
        let _ = fs::remove_dir_all(&root);
    }
}

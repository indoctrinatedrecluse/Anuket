//! GPUI-independent IDE domain services for Anuket.
//!
//! This crate owns the data and algorithms behind the native IDE surface:
//! language/framework registries, lexer-based syntax highlighting,
//! diagnostics, completions/snippets, compiler/SDK detection, extensions and
//! parser-conflict resolution, the shared notification center, agent/IDE
//! context handoff, ANSI terminal screen parsing, and the API client model.

pub mod ansi;
pub mod api;
pub mod bridge;
pub mod completion;
pub mod context;
pub mod dap;
pub mod diagnostics;
pub mod extensions;
pub mod highlight;
pub mod languages;
pub mod lsp;
pub mod notifications;
pub mod sdk;

pub use ansi::{AnsiColor, AnsiLine, AnsiSpan, TerminalScreen};
pub use api::{
    ApiCollection, ApiEnvironment, ApiHistoryEntry, ApiKeyValue, ApiRequest, ApiResponse,
    ApiWorkspace, BodyMode, HttpMethod,
};
pub use bridge::{
    BuildIntelligence, BuildStatus, DiagnosticDiff, DiagnosticLocation, EventSubscription,
    ExecutionContext, IdeIntelligenceSnapshot, NormalizedDiagnostic, ProjectIntelligenceSummary,
    TestFailure, TestIntelligence, VcsSnapshot, bridge_tool_schemas, correlate_diagnostics,
    parse_cargo_json_diagnostics, parse_cmake_diagnostics, parse_eslint_json_diagnostics,
    parse_gradle_diagnostics,
};
pub use completion::{CompletionItem, CompletionKind};
pub use context::{
    AgentContext, ContextHandoff, DiagnosticCounts, EditorSnapshot, IdeFocusPlan, PinnedContext,
    TextSelection,
};
pub use dap::{
    DapBreakpoint, DapClient, DapDebugState, DapEvaluation, DapLaunchConfig, DapStackFrame,
    DapThread, DapVariable, encode_dap_message, evaluate_arguments, parse_evaluate,
    parse_stack_frames, parse_threads, parse_variables, read_dap_message,
};
pub use diagnostics::{Diagnostic, DiagnosticFix, DiagnosticSeverity, TextEdit};
pub use extensions::{
    ConflictAudit, ConflictNote, ExtensionDef, ExtensionKind, ExtensionManager, ExtensionManifest,
    ExtensionManifestInfo, ExtensionToolchainReport, FileResolution, ManifestIssue, ManifestScan,
    ManifestSeverity, OverrideIssue, OverrideIssueKind, PatternCollision, ReconcileReport,
    manifest_dir, scan_extension_manifests, validate_extension_manifest,
};
pub use highlight::{HighlightKind, LexState, Span};
pub use languages::{DetectedFramework, LanguageDef, LexerKind};
pub use lsp::{
    LspClient, LspCodeAction, LspCompletionItem, LspDocumentSymbol, LspHover, LspLaunch,
    LspLocation, LspManager, LspPosition, LspRange, LspSignature, LspSignatureHelp, LspStatus,
    LspTextEdit, LspWorkspaceEdit, LspWorkspaceSymbol, launch_for_language,
    parse_code_action_result, parse_document_symbols_result, parse_formatting_result,
    parse_references_result, parse_rename_result, parse_signature_help_result,
    parse_workspace_symbols_result, path_to_uri, uri_to_path,
};
pub use notifications::{
    ActionKind, Notification, NotificationAction, NotificationCategory, NotificationCenter,
    NotificationDraft, NotificationLevel, suggest_fix_hint,
};
pub use sdk::{DetectedToolchain, ManifestInfo, SdkSnapshot, ToolKind};

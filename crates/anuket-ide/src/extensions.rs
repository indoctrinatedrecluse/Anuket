//! Extension catalog, manager and parser-conflict resolution engine.
//!
//! Extensions are declarative: they contribute file patterns, language ids,
//! framework overlays, capabilities and required tools. The built-in catalog is
//! derived from the language/framework registries plus tooling and linter
//! extensions. User state (disabled ids, custom extensions, explicit file
//! overrides) is persisted in `<workspace>/.anuket/extensions.json`.
//! Declarative third-party extension manifests are discovered from
//! `<workspace>/.anuket/extensions/*.json`, validated and merged into the
//! same catalog with per-manifest diagnostics surfaced to the UI.
//!
//! Overlapping patterns (for example `.h` shared by C and C++, or `.m` shared
//! by Objective-C and MATLAB) are resolved by a deterministic, content-aware
//! conflict engine: explicit user override > content heuristics > extension
//! priority > pattern specificity > built-in language fallback.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::languages::{LANGUAGES, detect_language, language_by_id};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExtensionKind {
    #[serde(alias = "language", alias = "LANGUAGE")]
    Language,
    #[serde(alias = "framework", alias = "FRAMEWORK")]
    Framework,
    #[serde(alias = "tooling", alias = "TOOLING")]
    Tooling,
    #[serde(alias = "linter", alias = "LINTER")]
    Linter,
    #[serde(alias = "theme", alias = "THEME")]
    Theme,
    #[serde(alias = "keymap", alias = "KEYMAP")]
    Keymap,
}

impl ExtensionKind {
    pub fn label(&self) -> &'static str {
        match self {
            ExtensionKind::Language => "Language",
            ExtensionKind::Framework => "Framework",
            ExtensionKind::Tooling => "Tooling",
            ExtensionKind::Linter => "Linter",
            ExtensionKind::Theme => "Theme",
            ExtensionKind::Keymap => "Keymap",
        }
    }

    pub fn glyph(&self) -> &'static str {
        match self {
            ExtensionKind::Language => "LANG",
            ExtensionKind::Framework => "FRMW",
            ExtensionKind::Tooling => "TOOL",
            ExtensionKind::Linter => "LINT",
            ExtensionKind::Theme => "THEME",
            ExtensionKind::Keymap => "KEYS",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionDef {
    pub id: String,
    pub name: String,
    pub description: String,
    pub publisher: String,
    pub kind: ExtensionKind,
    /// Languages supported or contributed by this extension.
    pub languages: Vec<String>,
    /// File globs owned by this extension (e.g. `*.rs`, `*.blade.php`).
    pub patterns: Vec<String>,
    /// Framework overlays activated when a matching file is opened.
    pub frameworks: Vec<String>,
    pub capabilities: Vec<String>,
    pub requires_tools: Vec<String>,
    /// Resolution priority; higher wins unless content heuristics override it.
    pub priority: i32,
    /// Grammar/parser owner for embedded or overlapping syntaxes.
    pub parser_owner: Option<String>,
    pub builtin: bool,
    pub enabled_by_default: bool,
}

impl ExtensionDef {
    fn caps(caps: &[&str]) -> Vec<String> {
        caps.iter().map(|s| s.to_string()).collect()
    }
}

fn language_extension(lang_id: &str) -> Option<ExtensionDef> {
    let lang = language_by_id(lang_id)?;
    let mut patterns = Vec::new();
    for file in lang.filenames {
        patterns.push((*file).to_string());
    }
    for ext in lang.extensions {
        patterns.push(format!("*.{ext}"));
    }
    if lang.id == "typescript" {
        patterns.push("*.d.ts".to_string());
        patterns.push("*.d.mts".to_string());
        patterns.push("*.d.cts".to_string());
    }
    if lang.id == "php" {
        patterns.push("*.blade.php".to_string());
        patterns.push("*.phtml".to_string());
    }
    if lang.id == "dockerfile" {
        patterns.push("Dockerfile*".to_string());
        patterns.push("*.dockerfile".to_string());
    }
    let mut capabilities = ExtensionDef::caps(&[
        "syntax-highlighting",
        "snippets",
        "completion",
        "diagnostics",
        "bracket-matching",
        "outline",
    ]);
    if lang.lsp.is_some() {
        capabilities.push("language-server".to_string());
    }
    Some(ExtensionDef {
        id: format!("anuket.lang.{}", lang.id),
        name: format!("{} Language Support", lang.name),
        description: format!(
            "{} language support: syntax highlighting, snippets, completions, diagnostics and outline.",
            lang.name
        ),
        publisher: "Anuket".to_string(),
        kind: ExtensionKind::Language,
        languages: vec![lang.id.to_string()],
        patterns,
        frameworks: Vec::new(),
        capabilities,
        requires_tools: lang.compiler.map(|c| vec![c.to_string()]).unwrap_or_default(),
        priority: 100,
        parser_owner: Some(lang.id.to_string()),
        builtin: true,
        enabled_by_default: true,
    })
}

fn framework_extension(
    suffix: &str,
    name: &str,
    description: &str,
    languages: &[&str],
    patterns: &[&str],
    frameworks: &[&str],
    parser_owner: Option<&str>,
    priority: i32,
    requires_tools: &[&str],
) -> ExtensionDef {
    ExtensionDef {
        id: format!("anuket.framework.{suffix}"),
        name: name.to_string(),
        description: description.to_string(),
        publisher: "Anuket".to_string(),
        kind: ExtensionKind::Framework,
        languages: languages.iter().map(|s| s.to_string()).collect(),
        patterns: patterns.iter().map(|s| s.to_string()).collect(),
        frameworks: frameworks.iter().map(|s| s.to_string()).collect(),
        capabilities: ExtensionDef::caps(&[
            "framework-overlay",
            "snippets",
            "components",
            "framework-intellisense",
        ]),
        requires_tools: requires_tools.iter().map(|s| s.to_string()).collect(),
        priority,
        parser_owner: parser_owner.map(|s| s.to_string()),
        builtin: true,
        enabled_by_default: true,
    }
}

fn tooling_extension(
    suffix: &str,
    name: &str,
    description: &str,
    kind: ExtensionKind,
    languages: &[&str],
    patterns: &[&str],
    capabilities: &[&str],
    requires_tools: &[&str],
) -> ExtensionDef {
    ExtensionDef {
        id: format!("anuket.tooling.{suffix}"),
        name: name.to_string(),
        description: description.to_string(),
        publisher: "Anuket".to_string(),
        kind,
        languages: languages.iter().map(|s| s.to_string()).collect(),
        patterns: patterns.iter().map(|s| s.to_string()).collect(),
        frameworks: Vec::new(),
        capabilities: ExtensionDef::caps(capabilities),
        requires_tools: requires_tools.iter().map(|s| s.to_string()).collect(),
        priority: 300,
        parser_owner: None,
        builtin: true,
        enabled_by_default: true,
    }
}

fn framework_extensions() -> Vec<ExtensionDef> {
    vec![
        framework_extension(
            "svelte",
            "Svelte Language & Components",
            "Svelte components, reactive statements, stores and SvelteKit helpers.",
            &["svelte"],
            &["*.svelte"],
            &["svelte"],
            Some("svelte"),
            260,
            &["node"],
        ),
        framework_extension(
            "vue",
            "Vue Language & Components",
            "Vue single-file components, `<script setup>`, templates and Pinia helpers.",
            &["vue"],
            &["*.vue"],
            &["vue", "nuxt"],
            Some("vue"),
            260,
            &["node"],
        ),
        framework_extension(
            "astro",
            "Astro Components",
            "Astro islands, frontmatter scripts and component templates.",
            &["astro"],
            &["*.astro"],
            &["astro"],
            Some("astro"),
            260,
            &["node"],
        ),
        framework_extension(
            "react",
            "React & JSX Support",
            "JSX/TSX highlighting, component snippets, hooks and prop completion.",
            &["javascript", "typescript"],
            &["*.jsx", "*.tsx"],
            &["react", "nextjs", "remix", "react_native", "expo"],
            None,
            240,
            &["node"],
        ),
        framework_extension(
            "nextjs",
            "Next.js App Router Support",
            "Server/client components, route handlers and metadata snippets.",
            &["javascript", "typescript"],
            &["*.config.ts", "*.config.mjs", "app/**/*.tsx", "pages/**/*.tsx"],
            &["nextjs"],
            None,
            235,
            &["node"],
        ),
        framework_extension(
            "solid",
            "SolidJS Support",
            "Fine-grained reactive components, signals and stores.",
            &["javascript", "typescript"],
            &["*.solid.tsx", "*.solid.jsx"],
            &["solid"],
            None,
            245,
            &["node"],
        ),
        framework_extension(
            "angular",
            "Angular Framework Support",
            "Components, modules, services, guards and Angular template bindings.",
            &["typescript", "html"],
            &[
                "*.component.ts",
                "*.component.html",
                "*.module.ts",
                "*.service.ts",
                "*.directive.ts",
                "*.pipe.ts",
                "*.component.spec.ts",
            ],
            &["angular"],
            None,
            250,
            &["node"],
        ),
        framework_extension(
            "vite",
            "Vite Build Support",
            "Vite config, plugins, env vars and import.meta helpers.",
            &["javascript", "typescript"],
            &["vite.config.*"],
            &["vite"],
            None,
            230,
            &["node"],
        ),
        framework_extension(
            "tauri",
            "Tauri Desktop Support",
            "Tauri commands, IPC, capabilities and config schema completion.",
            &["rust", "typescript", "json"],
            &["tauri.conf.json", "src-tauri/**/*.rs", "capabilities/*.json"],
            &["tauri"],
            Some("rust"),
            240,
            &["cargo"],
        ),
        framework_extension(
            "electron",
            "Electron Support",
            "Main/preload/renderer process snippets and IPC patterns.",
            &["javascript", "typescript"],
            &["main.js", "preload.js", "electron/**/*.js"],
            &["electron"],
            None,
            225,
            &["node"],
        ),
        framework_extension(
            "flutter",
            "Flutter Support",
            "Widget snippets, state management patterns and pubspec dependency checks.",
            &["dart"],
            &["pubspec.yaml", "lib/**/*.dart"],
            &["flutter"],
            Some("dart"),
            230,
            &["dart", "flutter"],
        ),
        framework_extension(
            "django",
            "Django Template Support",
            "Template tags, filters and URL/view snippets.",
            &["html", "python"],
            &["**/templates/**/*.html", "manage.py"],
            &["django"],
            Some("html"),
            245,
            &["python"],
        ),
        framework_extension(
            "laravel",
            "Laravel Blade Support",
            "Blade directives, components and Artisan helpers.",
            &["php", "html"],
            &["*.blade.php", "resources/views/**/*.php"],
            &["laravel"],
            Some("blade"),
            255,
            &["php"],
        ),
        framework_extension(
            "rails",
            "Rails Views Support",
            "ERB templates, Rails helpers and controller snippets.",
            &["html", "ruby"],
            &["*.erb", "*.html.erb", "app/views/**/*.erb"],
            &["rails"],
            Some("erb"),
            245,
            &["ruby"],
        ),
        framework_extension(
            "blazor",
            "Blazor & Razor Support",
            "Razor components, directives and C# interop snippets.",
            &["csharp", "html"],
            &["*.razor", "*.cshtml"],
            &["blazor", "aspnet"],
            Some("razor"),
            250,
            &["dotnet"],
        ),
        framework_extension(
            "fastapi",
            "FastAPI Support",
            "Route decorators, Pydantic models and dependency injection snippets.",
            &["python"],
            &["main.py", "app.py", "**/main.py"],
            &["fastapi"],
            None,
            210,
            &["python"],
        ),
        framework_extension(
            "flask",
            "Flask Support",
            "Blueprints, routes, templates and app factory snippets.",
            &["python"],
            &["app.py", "wsgi.py"],
            &["flask"],
            None,
            205,
            &["python"],
        ),
        framework_extension(
            "express",
            "Express Support",
            "Routing, middleware, error handlers and REST snippets.",
            &["javascript", "typescript"],
            &["**/routes/**/*.js", "**/routes/**/*.ts", "server.js", "app.js"],
            &["express", "fastify", "koa", "hono", "elysia"],
            None,
            210,
            &["node"],
        ),
        framework_extension(
            "spring",
            "Spring & JVM Frameworks",
            "Spring Boot annotations, controllers, JPA entities and config snippets.",
            &["java", "kotlin"],
            &["application.properties", "application.yml"],
            &["spring_boot", "spring", "quarkus", "micronaut"],
            None,
            210,
            &["java"],
        ),
        framework_extension(
            "axum",
            "Rust Web Frameworks",
            "Axum/Actix/Rocket handlers, extractors and tower middleware snippets.",
            &["rust"],
            &["src/routes/**/*.rs", "src/handlers/**/*.rs"],
            &["axum", "actix_web", "rocket"],
            None,
            210,
            &["cargo"],
        ),
        framework_extension(
            "gin",
            "Go Web Frameworks",
            "Gin/Echo/Fiber/Chi handlers, middleware and router snippets.",
            &["go"],
            &["**/handlers/**/*.go", "**/routes/**/*.go"],
            &["gin", "echo", "fiber", "chi"],
            None,
            210,
            &["go"],
        ),
        framework_extension(
            "cmake",
            "CMake Project Support",
            "CMakeLists.txt, targets and toolchain snippets.",
            &["c", "cpp", "text"],
            &["CMakeLists.txt", "*.cmake"],
            &["cmake", "vcpkg"],
            Some("cmake"),
            240,
            &["cmake"],
        ),
        framework_extension(
            "remix",
            "Remix / React Router",
            "Remix routes, loaders, actions, and full-stack React snippets.",
            &["typescript", "javascript"],
            &["app/routes/**/*.tsx", "app/routes/**/*.ts", "remix.config.*"],
            &["remix"],
            None,
            235,
            &["node"],
        ),
        framework_extension(
            "nuxt",
            "Nuxt",
            "Nuxt 3 pages, composables, Nitro server routes, and config support.",
            &["vue", "typescript"],
            &["nuxt.config.ts", "server/api/**/*.ts"],
            &["nuxt"],
            Some("vue"),
            245,
            &["node"],
        ),
        framework_extension(
            "qwik",
            "Qwik",
            "Resumable Qwik components, routeLoaders, and Vite integration.",
            &["typescript", "javascript"],
            &["src/routes/**/*.tsx", "qwik.env.d.ts"],
            &["qwik"],
            None,
            230,
            &["node"],
        ),
        framework_extension(
            "htmx",
            "HTMX",
            "Hypermedia attributes, swap targets, and server-fragment template hints.",
            &["html", "python", "go", "rust"],
            &["templates/**/*.html"],
            &["htmx"],
            Some("html"),
            205,
            &[],
        ),
        framework_extension(
            "tailwind",
            "Tailwind CSS",
            "Utility-first CSS config detection and class-completion overlays.",
            &["css", "html", "typescript", "javascript", "vue", "svelte"],
            &["tailwind.config.*"],
            &["tailwind"],
            Some("css"),
            215,
            &["node"],
        ),
        framework_extension(
            "phoenix",
            "Phoenix (Elixir)",
            "Phoenix LiveView, controllers, Ecto schemas, and Mix project support.",
            &["elixir", "html"],
            &["mix.exs", "**/*.heex", "lib/**/*_web/**/*.ex"],
            &["phoenix"],
            Some("elixir"),
            240,
            &["elixir", "mix"],
        ),
        framework_extension(
            "nestjs",
            "NestJS",
            "NestJS modules, controllers, providers, DTOs, and DI decorators.",
            &["typescript"],
            &["nest-cli.json", "**/*.controller.ts", "**/*.module.ts", "**/*.service.ts"],
            &["nestjs"],
            Some("typescript"),
            235,
            &["node", "tsc"],
        ),
        framework_extension(
            "aspnet",
            "ASP.NET Core",
            "Minimal APIs, MVC controllers, Entity Framework, and Razor Pages.",
            &["csharp"],
            &["Program.cs", "**/*.csproj", "**/*Controller.cs"],
            &["aspnet"],
            Some("csharp"),
            235,
            &["dotnet"],
        ),
        framework_extension(
            "sinatra",
            "Sinatra (Ruby)",
            "Lightweight Ruby HTTP routes, Rack config, and ERB templates.",
            &["ruby"],
            &["config.ru"],
            &["sinatra"],
            Some("ruby"),
            205,
            &["ruby"],
        ),
        framework_extension(
            "litestar",
            "Litestar (Python)",
            "Async Python API controllers, Pydantic/msgspec DTOs, and ASGI config.",
            &["python"],
            &["**/controllers/**/*.py"],
            &["litestar"],
            Some("python"),
            210,
            &["python"],
        ),
        framework_extension(
            "hono",
            "Hono",
            "Ultrafast edge-first TypeScript web framework for Cloudflare/Deno/Bun/Node.",
            &["typescript"],
            &["wrangler.toml", "wrangler.jsonc"],
            &["hono"],
            Some("typescript"),
            220,
            &["node"],
        ),
        framework_extension(
            "trpc",
            "tRPC",
            "End-to-end typesafe RPC routers, procedures, and client hooks.",
            &["typescript"],
            &["**/trpc/**/*.ts", "**/routers/**/*.ts"],
            &["trpc"],
            Some("typescript"),
            220,
            &["tsc"],
        ),
    ]
}

fn tooling_extensions() -> Vec<ExtensionDef> {
    vec![
        tooling_extension(
            "git-studio",
            "Git Studio",
            "Visual staging, commit graph, branch management, diffs and workflow runs.",
            ExtensionKind::Tooling,
            &[],
            &[],
            &["git-studio", "staging", "commit-graph", "workflows"],
            &["git"],
        ),
        tooling_extension(
            "api-client",
            "API Client",
            "Postman-style HTTP request workspace with collections, environments and history.",
            ExtensionKind::Tooling,
            &[],
            &[],
            &["api-client", "http", "collections"],
            &[],
        ),
        tooling_extension(
            "sdk-detector",
            "SDK & Compiler Detection",
            "Detects installed toolchains, manifests and framework requirements.",
            ExtensionKind::Tooling,
            &[],
            &[],
            &["sdk-detector", "toolchains", "recommendations"],
            &[],
        ),
        tooling_extension(
            "diagnostics-engine",
            "Built-in Diagnostics",
            "Lexical, structural and configuration diagnostics with quick fixes.",
            ExtensionKind::Tooling,
            &[],
            &[],
            &["diagnostics", "quick-fixes"],
            &[],
        ),
        tooling_extension(
            "github-actions",
            "GitHub Actions",
            "Workflow inspection, run history and dispatch integration.",
            ExtensionKind::Tooling,
            &["yaml"],
            &[".github/workflows/*.yml", ".github/workflows/*.yaml"],
            &["workflows", "workflow-runs"],
            &["gh"],
        ),
        tooling_extension(
            "docker",
            "Docker Support",
            "Dockerfile and Compose snippets, linting hints and build commands.",
            ExtensionKind::Tooling,
            &["dockerfile", "yaml"],
            &["Dockerfile*", "docker-compose.yml", "docker-compose.yaml", "compose.yml", "compose.yaml"],
            &["docker", "snippets"],
            &["docker"],
        ),
        tooling_extension(
            "eslint",
            "ESLint",
            "Real ESLint JSON diagnostics when ESLint is installed in the project or PATH.",
            ExtensionKind::Linter,
            &["javascript", "typescript"],
            &["*.js", "*.mjs", "*.cjs", "*.jsx", "*.ts", "*.tsx"],
            &["linting", "quick-fixes"],
            &["eslint"],
        ),
        tooling_extension(
            "ruff",
            "Ruff",
            "Fast Python linting via the Ruff CLI with JSON diagnostics.",
            ExtensionKind::Linter,
            &["python"],
            &["*.py", "*.pyi"],
            &["linting", "quick-fixes"],
            &["ruff"],
        ),
        tooling_extension(
            "shellcheck",
            "ShellCheck",
            "Shell script analysis via ShellCheck JSON output.",
            ExtensionKind::Linter,
            &["shell"],
            &["*.sh", "*.bash", "*.zsh"],
            &["linting"],
            &["shellcheck"],
        ),
        tooling_extension(
            "cargo-check",
            "Cargo Check",
            "Rust compiler diagnostics via `cargo check --message-format=json`.",
            ExtensionKind::Linter,
            &["rust"],
            &["*.rs"],
            &["linting", "project-check"],
            &["cargo"],
        ),
        tooling_extension(
            "go-vet",
            "Go Vet",
            "Go static analysis via `go vet`.",
            ExtensionKind::Linter,
            &["go"],
            &["*.go"],
            &["linting", "project-check"],
            &["go"],
        ),
        tooling_extension(
            "typescript-check",
            "TypeScript Checker",
            "TypeScript compiler diagnostics via `tsc --noEmit`.",
            ExtensionKind::Linter,
            &["typescript"],
            &["*.ts", "*.tsx"],
            &["linting", "project-check"],
            &["tsc"],
        ),
        tooling_extension(
            "cmake-bridge",
            "CMake Diagnostics",
            "Structured CMake configure/build error and warning parsing into the intelligence bridge.",
            ExtensionKind::Tooling,
            &["cmake", "cpp", "c"],
            &["CMakeLists.txt", "*.cmake"],
            &["build-intelligence", "diagnostics"],
            &["cmake"],
        ),
        tooling_extension(
            "gradle-bridge",
            "Gradle Diagnostics",
            "Structured Gradle Kotlin/Java compilation and task failure parsing into the bridge.",
            ExtensionKind::Tooling,
            &["kotlin", "java", "groovy"],
            &["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"],
            &["build-intelligence", "diagnostics"],
            &["gradle", "gradlew"],
        ),
        tooling_extension(
            "terraform",
            "Terraform / OpenTofu",
            "HCL infrastructure configuration detection, validation hints, and plan checks.",
            ExtensionKind::Tooling,
            &["hcl"],
            &["*.tf", "*.tfvars", "*.hcl"],
            &["infrastructure", "validation"],
            &["terraform", "tofu"],
        ),
        tooling_extension(
            "graphql",
            "GraphQL",
            "GraphQL schema and query file recognition for modern API backends and frontends.",
            ExtensionKind::Tooling,
            &["graphql"],
            &["*.graphql", "*.gql"],
            &["schema", "api"],
            &[],
        ),
        tooling_extension(
            "prisma",
            "Prisma ORM",
            "Prisma schema recognition, database modeling context, and migration awareness.",
            ExtensionKind::Tooling,
            &["prisma"],
            &["schema.prisma", "*.prisma"],
            &["database", "orm", "schema"],
            &["prisma"],
        ),
        tooling_extension(
            "protobuf",
            "Protocol Buffers & gRPC",
            "Proto3/gRPC interface definition detection for multi-service backend workspaces.",
            ExtensionKind::Tooling,
            &["proto"],
            &["*.proto"],
            &["schema", "rpc"],
            &["protoc"],
        ),
        tooling_extension(
            "prettier",
            "Prettier",
            "Formatting awareness across JavaScript, TypeScript, CSS, JSON, YAML, and Markdown.",
            ExtensionKind::Tooling,
            &["javascript", "typescript", "css", "json", "yaml", "markdown"],
            &[".prettierrc*", "prettier.config.*"],
            &["formatting"],
            &["prettier"],
        ),
        tooling_extension(
            "clang-tools",
            "Clang Format & Tidy",
            "C/C++ formatting and static-analysis integration via clang-format and clang-tidy.",
            ExtensionKind::Linter,
            &["c", "cpp"],
            &[".clang-format", ".clang-tidy", "*.c", "*.cpp", "*.cc", "*.h", "*.hpp"],
            &["linting", "formatting"],
            &["clang-format", "clang-tidy"],
        ),
        tooling_extension(
            "ide-intelligence-bridge",
            "IDE Intelligence Bridge",
            "Exposes normalized diagnostics, builds, tests, editor state, and VCS context to AI agents.",
            ExtensionKind::Tooling,
            &[],
            &[],
            &["ai-bridge", "diagnostics", "provenance"],
            &[],
        ),
        tooling_extension(
            "capability-matrix",
            "Provider Capability Matrix",
            "Displays honest per-provider and subscription CLI capabilities (streaming, tools, bridge mode).",
            ExtensionKind::Tooling,
            &[],
            &[],
            &["providers", "capabilities"],
            &[],
        ),
        tooling_extension(
            "event-subscriptions",
            "Scoped Event Subscriptions",
            "Routes diagnostic and build updates strictly to matching worktree ExecutionContexts.",
            ExtensionKind::Tooling,
            &[],
            &[],
            &["events", "worktrees", "isolation"],
            &[],
        ),
        tooling_extension(
            "notification-diagnostics",
            "Notification Diagnostic Suite",
            "Actionable fix hints, deduped build/problem alerts, and category/level group dismissals.",
            ExtensionKind::Tooling,
            &[],
            &[],
            &["notifications", "fix-hints", "triage"],
            &[],
        ),
    ]
}

fn builtin_extensions() -> Vec<ExtensionDef> {
    let mut out = Vec::new();
    for language in LANGUAGES {
        if language.id == "text" {
            continue;
        }
        if let Some(ext) = language_extension(language.id) {
            out.push(ext);
        }
    }
    out.extend(framework_extensions());
    out.extend(tooling_extensions());
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConflictNote {
    pub extension_id: String,
    pub name: String,
    pub language: String,
    pub score: i32,
    pub chosen: bool,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct FileResolution {
    pub path: String,
    pub language_id: String,
    pub language_name: String,
    pub extension_id: String,
    pub overlay_extension: Option<String>,
    pub framework_ids: Vec<String>,
    pub capabilities: Vec<String>,
    pub parser: String,
    /// How the resolution was decided: `override`, `content`, `priority` or `fallback`.
    pub resolved_by: String,
    pub conflicts: Vec<ConflictNote>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedExtensions {
    #[serde(default)]
    disabled: Vec<String>,
    #[serde(default)]
    custom: Vec<ExtensionDef>,
    #[serde(default)]
    overrides: BTreeMap<String, String>,
}

fn default_manifest_priority() -> i32 {
    250
}

fn default_manifest_enabled() -> bool {
    true
}

/// Declarative extension manifest read from `<workspace>/.anuket/extensions/*.json`.
///
/// Manifests are validated before being merged into the extension catalog.
/// Invalid manifests are skipped and reported as [`ManifestIssue`] diagnostics
/// so the Extensions panel can surface actionable errors.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub publisher: String,
    pub kind: ExtensionKind,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub patterns: Vec<String>,
    #[serde(default)]
    pub frameworks: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub requires_tools: Vec<String>,
    #[serde(default = "default_manifest_priority")]
    pub priority: i32,
    #[serde(default)]
    pub parser_owner: Option<String>,
    #[serde(default = "default_manifest_enabled")]
    pub enabled_by_default: bool,
    /// Manifest file name relative to `.anuket/extensions/` (set when scanned).
    #[serde(skip)]
    pub source_file: Option<String>,
}

impl ExtensionManifest {
    fn into_def(self) -> ExtensionDef {
        let publisher = if self.publisher.trim().is_empty() {
            "Community".to_string()
        } else {
            self.publisher
        };
        ExtensionDef {
            id: self.id,
            name: self.name,
            description: self.description,
            publisher,
            kind: self.kind,
            languages: self.languages,
            patterns: self.patterns,
            frameworks: self.frameworks,
            capabilities: self.capabilities,
            requires_tools: self.requires_tools,
            priority: self.priority,
            parser_owner: self.parser_owner,
            builtin: false,
            enabled_by_default: self.enabled_by_default,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManifestSeverity {
    Error,
    Warning,
}

impl ManifestSeverity {
    pub fn label(&self) -> &'static str {
        match self {
            ManifestSeverity::Error => "error",
            ManifestSeverity::Warning => "warning",
        }
    }
}

/// One validation or loading problem attributed to a manifest file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestIssue {
    /// Manifest file name relative to `.anuket/extensions/`.
    pub file: String,
    pub extension_id: String,
    pub severity: ManifestSeverity,
    pub message: String,
}

/// Provenance metadata for an extension loaded from an on-disk manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionManifestInfo {
    pub id: String,
    pub version: String,
    pub file: String,
}

/// Outcome of scanning `<workspace>/.anuket/extensions/*.json`.
#[derive(Debug, Clone, Default)]
pub struct ManifestScan {
    pub manifests: Vec<ExtensionManifest>,
    pub issues: Vec<ManifestIssue>,
    pub scanned_files: usize,
}

/// Directory scanned for declarative extension manifests.
pub fn manifest_dir(root: &Path) -> PathBuf {
    root.join(".anuket").join("extensions")
}

fn is_valid_extension_id(id: &str) -> bool {
    let segments: Vec<&str> = id.split('.').collect();
    if segments.len() < 2 {
        return false;
    }
    segments.iter().all(|segment| {
        let mut chars = segment.chars();
        match chars.next() {
            Some(first) if first.is_ascii_lowercase() || first.is_ascii_digit() => {}
            _ => return false,
        }
        chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    })
}

fn is_valid_version(version: &str) -> bool {
    let core = version.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

/// Validate a manifest's fields. Returns every error and warning found so the
/// UI can display the complete picture in one pass.
pub fn validate_extension_manifest(
    manifest: &ExtensionManifest,
) -> Vec<(ManifestSeverity, String)> {
    let mut issues: Vec<(ManifestSeverity, String)> = Vec::new();
    let id = manifest.id.trim();
    if id.is_empty() {
        issues.push((
            ManifestSeverity::Error,
            "extension id must not be empty".to_string(),
        ));
    } else if !is_valid_extension_id(id) {
        issues.push((
            ManifestSeverity::Error,
            format!(
                "invalid id `{id}`: expected lowercase dotted segments like `acme.tooling.foo`"
            ),
        ));
    } else if id.starts_with("anuket.") {
        issues.push((
            ManifestSeverity::Error,
            format!("id `{id}` uses the reserved `anuket.` namespace"),
        ));
    }
    if manifest.name.trim().is_empty() {
        issues.push((
            ManifestSeverity::Error,
            "extension name must not be empty".to_string(),
        ));
    }
    if manifest.version.trim().is_empty() {
        issues.push((
            ManifestSeverity::Error,
            "version is required (expected semver like `1.0.0`)".to_string(),
        ));
    } else if !is_valid_version(manifest.version.trim()) {
        issues.push((
            ManifestSeverity::Error,
            format!(
                "invalid version `{}`: expected semver like `1.0.0`",
                manifest.version.trim()
            ),
        ));
    }
    if manifest.publisher.trim().is_empty() {
        issues.push((
            ManifestSeverity::Warning,
            "publisher is empty; defaulting to `Community`".to_string(),
        ));
    }
    if manifest.description.trim().is_empty() {
        issues.push((
            ManifestSeverity::Warning,
            "description is empty".to_string(),
        ));
    }
    if manifest.patterns.is_empty()
        && manifest.languages.is_empty()
        && manifest.frameworks.is_empty()
    {
        issues.push((
            ManifestSeverity::Error,
            "manifest must declare at least one pattern, language or framework".to_string(),
        ));
    }
    for pattern in &manifest.patterns {
        let trimmed = pattern.trim();
        if trimmed.is_empty() {
            issues.push((
                ManifestSeverity::Error,
                "pattern entries must not be empty".to_string(),
            ));
        } else if trimmed.chars().any(|c| c.is_whitespace()) {
            issues.push((
                ManifestSeverity::Error,
                format!("pattern `{pattern}` must not contain whitespace"),
            ));
        }
    }
    for language in &manifest.languages {
        let trimmed = language.trim();
        if trimmed.is_empty() {
            issues.push((
                ManifestSeverity::Error,
                "language entries must not be empty".to_string(),
            ));
        } else if language_by_id(trimmed).is_none() {
            issues.push((
                ManifestSeverity::Warning,
                format!(
                    "language `{trimmed}` is not in the built-in language registry; resolution falls back to plain text"
                ),
            ));
        }
    }
    for framework in &manifest.frameworks {
        if framework.trim().is_empty() {
            issues.push((
                ManifestSeverity::Error,
                "framework entries must not be empty".to_string(),
            ));
        }
    }
    for capability in &manifest.capabilities {
        if capability.trim().is_empty() {
            issues.push((
                ManifestSeverity::Error,
                "capability entries must not be empty".to_string(),
            ));
        }
    }
    for tool in &manifest.requires_tools {
        if tool.trim().is_empty() {
            issues.push((
                ManifestSeverity::Error,
                "requires_tools entries must not be empty".to_string(),
            ));
        }
    }
    if !(0..=1000).contains(&manifest.priority) {
        issues.push((
            ManifestSeverity::Error,
            format!(
                "priority {} is outside the supported range 0..=1000",
                manifest.priority
            ),
        ));
    }
    if let Some(owner) = &manifest.parser_owner {
        let trimmed = owner.trim();
        if trimmed.is_empty() {
            issues.push((
                ManifestSeverity::Error,
                "parser_owner must not be empty when set".to_string(),
            ));
        } else if trimmed == id {
            issues.push((
                ManifestSeverity::Error,
                "parser_owner must not reference the extension itself".to_string(),
            ));
        }
    }
    issues
}

/// Scan and validate every `*.json` manifest under `<root>/.anuket/extensions/`.
/// Files are processed in sorted filename order so duplicate resolution and
/// diagnostic ordering stay deterministic.
pub fn scan_extension_manifests(root: &Path) -> ManifestScan {
    let dir = manifest_dir(root);
    let mut files: Vec<PathBuf> = match fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            })
            .collect(),
        Err(_) => return ManifestScan::default(),
    };
    files.sort();
    let builtin_ids: HashSet<String> = builtin_extensions().into_iter().map(|def| def.id).collect();
    let mut scan = ManifestScan::default();
    let mut seen_ids: HashSet<String> = HashSet::new();
    for path in files {
        scan.scanned_files += 1;
        let file = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("manifest.json")
            .to_string();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) => {
                scan.issues.push(ManifestIssue {
                    file,
                    extension_id: String::new(),
                    severity: ManifestSeverity::Error,
                    message: format!("could not read manifest: {err}"),
                });
                continue;
            }
        };
        let mut manifest: ExtensionManifest = match serde_json::from_str(&text) {
            Ok(manifest) => manifest,
            Err(err) => {
                scan.issues.push(ManifestIssue {
                    file,
                    extension_id: String::new(),
                    severity: ManifestSeverity::Error,
                    message: format!("invalid manifest JSON: {err}"),
                });
                continue;
            }
        };
        manifest.source_file = Some(file.clone());
        let id = manifest.id.trim().to_string();
        manifest.id = id.clone();
        let mut fatal = false;
        for (severity, message) in validate_extension_manifest(&manifest) {
            if severity == ManifestSeverity::Error {
                fatal = true;
            }
            scan.issues.push(ManifestIssue {
                file: file.clone(),
                extension_id: id.clone(),
                severity,
                message,
            });
        }
        if builtin_ids.contains(&id) {
            scan.issues.push(ManifestIssue {
                file: file.clone(),
                extension_id: id.clone(),
                severity: ManifestSeverity::Error,
                message: format!("id `{id}` collides with a built-in extension"),
            });
            fatal = true;
        }
        if !fatal && !id.is_empty() && !seen_ids.insert(id.clone()) {
            scan.issues.push(ManifestIssue {
                file: file.clone(),
                extension_id: id.clone(),
                severity: ManifestSeverity::Error,
                message: format!(
                    "duplicate extension id `{id}` (already loaded from an earlier manifest)"
                ),
            });
            fatal = true;
        }
        if fatal {
            continue;
        }
        scan.manifests.push(manifest);
    }
    scan
}

fn manifest_issue_dedupe_key(issue: &ManifestIssue) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in issue.file.bytes().chain([0u8]).chain(issue.message.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{}-{:016x}", issue.file, hash)
}

/// Owns the extension catalog and per-workspace enable/override state.
#[derive(Debug, Clone)]
pub struct ExtensionManager {
    state_path: PathBuf,
    defs: Vec<ExtensionDef>,
    disabled: HashSet<String>,
    overrides: BTreeMap<String, String>,
    manifest_issues: Vec<ManifestIssue>,
    manifest_scanned: usize,
    manifest_sources: BTreeMap<String, ExtensionManifestInfo>,
    manifest_ids: HashSet<String>,
}

impl Default for ExtensionManager {
    fn default() -> Self {
        Self {
            state_path: PathBuf::from(".anuket").join("extensions.json"),
            defs: builtin_extensions(),
            disabled: HashSet::new(),
            overrides: BTreeMap::new(),
            manifest_issues: Vec::new(),
            manifest_scanned: 0,
            manifest_sources: BTreeMap::new(),
            manifest_ids: HashSet::new(),
        }
    }
}

impl ExtensionManager {
    /// Load manager state from `<root>/.anuket/extensions.json` and merge any
    /// validated declarative manifests from `<root>/.anuket/extensions/*.json`.
    pub fn load(root: &Path) -> Self {
        let state_path = root.join(".anuket").join("extensions.json");
        let persisted: PersistedExtensions = fs::read_to_string(&state_path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let mut defs = builtin_extensions();
        for mut custom in persisted.custom {
            custom.builtin = false;
            if let Some(existing) = defs.iter_mut().find(|d| d.id == custom.id && !d.builtin) {
                *existing = custom;
            } else if !defs.iter().any(|d| d.id == custom.id) {
                defs.push(custom);
            }
        }
        let disabled: HashSet<String> = persisted.disabled.into_iter().collect();
        let scan = scan_extension_manifests(root);
        let manifest_scanned = scan.scanned_files;
        let manifest_issues = scan.issues;
        let mut manifest_ids: HashSet<String> = HashSet::new();
        let mut manifest_sources: BTreeMap<String, ExtensionManifestInfo> = BTreeMap::new();
        for manifest in scan.manifests {
            let id = manifest.id.clone();
            let info = ExtensionManifestInfo {
                id: id.clone(),
                version: manifest.version.trim().to_string(),
                file: manifest.source_file.clone().unwrap_or_default(),
            };
            let def = manifest.into_def();
            if let Some(existing) = defs.iter_mut().find(|d| d.id == id && !d.builtin) {
                *existing = def;
            } else {
                defs.push(def);
            }
            manifest_ids.insert(id.clone());
            manifest_sources.insert(id, info);
        }
        Self {
            state_path,
            defs,
            disabled,
            overrides: persisted.overrides,
            manifest_issues,
            manifest_scanned,
            manifest_sources,
            manifest_ids,
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        if let Some(parent) = self.state_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut disabled: Vec<String> = self.disabled.iter().cloned().collect();
        disabled.sort();
        let persisted = PersistedExtensions {
            disabled,
            custom: self
                .defs
                .iter()
                .filter(|d| !d.builtin && !self.manifest_ids.contains(&d.id))
                .cloned()
                .collect(),
            overrides: self.overrides.clone(),
        };
        fs::write(&self.state_path, serde_json::to_string_pretty(&persisted)?)?;
        Ok(())
    }

    /// Validation issues discovered while scanning on-disk manifests.
    pub fn manifest_issues(&self) -> &[ManifestIssue] {
        &self.manifest_issues
    }

    /// Number of manifest files scanned from `<workspace>/.anuket/extensions/`.
    pub fn manifest_scanned(&self) -> usize {
        self.manifest_scanned
    }

    /// Number of extensions currently provided by on-disk manifests.
    pub fn manifest_count(&self) -> usize {
        self.manifest_ids.len()
    }

    /// Provenance (version + file) for a manifest-provided extension.
    pub fn manifest_info(&self, id: &str) -> Option<&ExtensionManifestInfo> {
        self.manifest_sources.get(id)
    }

    pub fn is_manifest_extension(&self, id: &str) -> bool {
        self.manifest_ids.contains(id)
    }

    /// Re-read workspace state and extension manifests from disk, replacing all
    /// in-memory catalog, override and validation state.
    pub fn reload_from_disk(&mut self, root: &Path) {
        *self = ExtensionManager::load(root);
    }

    pub fn catalog(&self) -> &[ExtensionDef] {
        &self.defs
    }

    pub fn get(&self, id: &str) -> Option<&ExtensionDef> {
        self.defs.iter().find(|d| d.id == id)
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.enabled(id)
    }

    /// Enabled state: built-ins are enabled unless disabled; custom extensions
    /// are enabled unless disabled.
    pub fn enabled(&self, id: &str) -> bool {
        match self.get(id) {
            Some(def) => def.enabled_by_default && !self.disabled.contains(id) || (!def.builtin && !self.disabled.contains(id)),
            None => false,
        }
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> bool {
        let Some(def) = self.get(id).cloned() else {
            return false;
        };
        if enabled {
            self.disabled.remove(id);
            if !def.enabled_by_default && def.builtin {
                // Nothing else to do: absence from `disabled` means enabled.
            }
        } else {
            self.disabled.insert(id.to_string());
        }
        true
    }

    pub fn install_custom(&mut self, mut def: ExtensionDef) -> anyhow::Result<()> {
        if def.id.trim().is_empty() {
            anyhow::bail!("extension id must not be empty");
        }
        if def.name.trim().is_empty() {
            anyhow::bail!("extension name must not be empty");
        }
        if def.patterns.is_empty() && def.languages.is_empty() && def.frameworks.is_empty() {
            anyhow::bail!("extension must declare patterns, languages or frameworks");
        }
        def.builtin = false;
        if let Some(existing) = self.defs.iter_mut().find(|d| d.id == def.id) {
            if existing.builtin {
                anyhow::bail!("cannot replace built-in extension `{}`", def.id);
            }
            *existing = def;
        } else {
            self.defs.push(def);
        }
        Ok(())
    }

    pub fn uninstall(&mut self, id: &str) -> bool {
        let Some(index) = self.defs.iter().position(|d| d.id == id) else {
            return false;
        };
        if self.defs[index].builtin || self.manifest_ids.contains(id) {
            return false;
        }
        self.defs.remove(index);
        self.disabled.remove(id);
        self.overrides.retain(|_, value| value != id);
        true
    }

    pub fn overrides(&self) -> &BTreeMap<String, String> {
        &self.overrides
    }

    pub fn set_override(&mut self, pattern: &str, extension_id: &str) -> bool {
        if self.get(extension_id).is_none() {
            return false;
        }
        self.overrides.insert(pattern.to_string(), extension_id.to_string());
        true
    }

    pub fn clear_override(&mut self, pattern: &str) -> bool {
        self.overrides.remove(pattern).is_some()
    }

    fn is_active(&self, def: &ExtensionDef) -> bool {
        self.enabled(&def.id)
    }

    /// Resolve a file path (with optional content) to its owning language
    /// extension and framework overlays, resolving parsing overlaps.
    pub fn resolve_file(&self, path: &str, content: Option<&str>) -> FileResolution {
        let normalized = path.replace('\\', "/");
        let file_name = normalized.rsplit('/').next().unwrap_or(&normalized).to_string();

        // 1. Explicit per-path overrides always win.
        let mut forced_language: Option<String> = None;
        let mut forced_frameworks: Vec<String> = Vec::new();
        let mut forced_owner: Option<String> = None;
        for (pattern, ext_id) in &self.overrides {
            if !(pattern == &normalized || pattern == &file_name || glob_matches(pattern, &normalized) || glob_matches(pattern, &file_name)) {
                continue;
            }
            let Some(def) = self.get(ext_id) else {
                continue;
            };
            if !self.is_active(def) {
                continue;
            }
            match def.kind {
                ExtensionKind::Language => {
                    forced_language = def.languages.first().cloned();
                    forced_owner = Some(def.id.clone());
                }
                ExtensionKind::Framework => {
                    forced_owner = Some(def.id.clone());
                    forced_frameworks.extend(def.frameworks.iter().cloned());
                    if let Some(lang) = def.languages.first() {
                        if language_by_id(lang).is_some() {
                            forced_language.get_or_insert_with(|| lang.clone());
                        }
                    }
                }
                _ => {}
            }
            if forced_language.is_some() || !forced_frameworks.is_empty() {
                break;
            }
        }

        // 2. Collect matching language owners.
        struct Candidate<'a> {
            def: &'a ExtensionDef,
            specificity: usize,
            priority: i32,
            base_score: i32,
            matched_pattern: String,
        }
        let mut language_candidates: Vec<Candidate> = Vec::new();
        let mut framework_overlays: Vec<Candidate> = Vec::new();
        for def in &self.defs {
            if !self.is_active(def) {
                continue;
            }
            let mut best: Option<(usize, &str)> = None;
            for pattern in &def.patterns {
                if pattern_matches(pattern, &normalized, &file_name) {
                    let spec = pattern_specificity(pattern);
                    if best.map(|(s, _)| spec > s).unwrap_or(true) {
                        best = Some((spec, pattern.as_str()));
                    }
                }
            }
            let Some((specificity, matched_pattern)) = best else {
                continue;
            };
            let candidate = Candidate {
                def,
                specificity,
                priority: def.priority,
                base_score: 0,
                matched_pattern: matched_pattern.to_string(),
            };
            match def.kind {
                ExtensionKind::Language => language_candidates.push(candidate),
                ExtensionKind::Framework => framework_overlays.push(candidate),
                _ => {}
            }
        }

        // Content-aware bias for overlapping languages.
        let content_ref = content.unwrap_or("");
        for candidate in &mut language_candidates {
            let bias = content_bias(&candidate.def.id, &candidate.def.languages, content_ref, content.is_some());
            candidate.base_score = candidate.priority * 10
                + (candidate.specificity.min(60) as i32) * 2
                + bias;
        }
        for candidate in &mut framework_overlays {
            let bias = content_bias(&candidate.def.id, &candidate.def.languages, content_ref, content.is_some());
            candidate.base_score = candidate.priority * 10
                + (candidate.specificity.min(60) as i32) * 2
                + bias;
        }

        language_candidates.sort_by(|a, b| {
            b.base_score
                .cmp(&a.base_score)
                .then_with(|| b.priority.cmp(&a.priority))
                .then_with(|| b.specificity.cmp(&a.specificity))
                .then_with(|| a.def.id.cmp(&b.def.id))
        });
        framework_overlays.sort_by(|a, b| {
            b.base_score
                .cmp(&a.base_score)
                .then_with(|| b.priority.cmp(&a.priority))
                .then_with(|| a.def.id.cmp(&b.def.id))
        });

        // 3. Determine the language.
        let mut conflicts = Vec::new();
        let fallback = detect_language(&normalized, content);
        let mut language_id = forced_language
            .clone()
            .unwrap_or_else(|| fallback.id.to_string());
        let mut extension_id = format!("anuket.lang.{}", language_id);
        let mut resolved_by = if forced_language.is_some() {
            "override".to_string()
        } else if language_candidates.is_empty() {
            "fallback".to_string()
        } else {
            "priority".to_string()
        };
        let mut parser = language_id.clone();

        if let Some(winner) = language_candidates.first() {
            let winner_language = winner
                .def
                .languages
                .first()
                .cloned()
                .unwrap_or_else(|| fallback.id.to_string());
            if forced_language.is_none() {
                language_id = winner_language;
                extension_id = winner.def.id.clone();
                parser = winner
                    .def
                    .parser_owner
                    .clone()
                    .unwrap_or_else(|| language_id.clone());
                if winner.base_score >= winner.priority * 10 + 60 || winner.def.priority >= 240 {
                    resolved_by = if content.is_some()
                        && content_bias(&winner.def.id, &winner.def.languages, content_ref, true) > 0
                    {
                        "content".to_string()
                    } else {
                        "priority".to_string()
                    };
                }
            }
            let chosen_id = winner.def.id.clone();
            let chosen_score = winner.base_score;
            for candidate in &language_candidates {
                let chosen = candidate.def.id == chosen_id;
                let reason = if chosen {
                    format!(
                        "selected via {} (score {}, pattern `{}`)",
                        resolved_by, chosen_score, candidate.matched_pattern
                    )
                } else {
                    let delta = chosen_score - candidate.base_score;
                    format!(
                        "lost to `{}` by {delta} points (pattern `{}` overlaps; override with extensions.json if undesired)",
                        chosen_id, candidate.matched_pattern
                    )
                };
                conflicts.push(ConflictNote {
                    extension_id: candidate.def.id.clone(),
                    name: candidate.def.name.clone(),
                    language: candidate.def.languages.first().cloned().unwrap_or_default(),
                    score: candidate.base_score,
                    chosen,
                    reason,
                });
            }
        }

        // 4. Framework overlays.
        let mut framework_ids = forced_frameworks;
        let mut overlay_extension = if forced_owner.is_some() && !framework_ids.is_empty() {
            forced_owner.clone()
        } else {
            None
        };
        for overlay in &framework_overlays {
            if overlay_extension.is_none() {
                overlay_extension = Some(overlay.def.id.clone());
            }
            for fw in &overlay.def.frameworks {
                if !framework_ids.contains(fw) {
                    framework_ids.push(fw.clone());
                }
            }
        }
        if language_by_id(&language_id).is_none() {
            // Forced override points to an unknown language; fall back safely.
            language_id = fallback.id.to_string();
            extension_id = format!("anuket.lang.{}", language_id);
            parser = language_id.clone();
        }
        let language_name = language_by_id(&language_id)
            .map(|l| l.name.to_string())
            .unwrap_or_else(|| language_id.clone());

        // 5. Capabilities union of active owners.
        let mut capabilities: Vec<String> = Vec::new();
        let mut push_caps = |def: &ExtensionDef| {
            for cap in &def.capabilities {
                if !capabilities.contains(cap) {
                    capabilities.push(cap.clone());
                }
            }
        };
        if let Some(def) = self.get(&extension_id) {
            push_caps(def);
        }
        if let Some(id) = &overlay_extension {
            if let Some(def) = self.get(id) {
                push_caps(def);
            }
        }
        if let Some(def) = self.defs.iter().find(|d| {
            d.kind == ExtensionKind::Linter
                && self.is_active(d)
                && d.patterns.iter().any(|p| pattern_matches(p, &normalized, &file_name))
        }) {
            push_caps(def);
        }

        FileResolution {
            path: normalized,
            language_id,
            language_name,
            extension_id,
            overlay_extension,
            framework_ids,
            capabilities,
            parser,
            resolved_by,
            conflicts,
        }
    }

    /// Active linter extensions that match a file path.
    pub fn linters_for(&self, path: &str) -> Vec<&ExtensionDef> {
        let normalized = path.replace('\\', "/");
        let file_name = normalized.rsplit('/').next().unwrap_or(&normalized);
        self.defs
            .iter()
            .filter(|def| {
                def.kind == ExtensionKind::Linter
                    && self.is_active(def)
                    && (def.patterns.is_empty()
                        || def.patterns.iter().any(|p| pattern_matches(p, &normalized, file_name)))
            })
            .collect()
    }

    /// Whether a capability (e.g. `git-studio`, `api-client`) is currently enabled.
    pub fn capability_enabled(&self, capability: &str) -> bool {
        self.defs
            .iter()
            .filter(|def| def.capabilities.iter().any(|c| c == capability))
            .any(|def| self.is_active(def))
    }
}

/// Content heuristics that disambiguate overlapping extensions.
fn content_bias(ext_id: &str, _languages: &[String], content: &str, has_content: bool) -> i32 {
    match ext_id {
        "anuket.lang.cpp" => {
            if looks_like_cpp(content) {
                400
            } else {
                0
            }
        }
        "anuket.lang.c" => {
            if looks_like_cpp(content) {
                -60
            } else if has_content {
                30
            } else {
                20
            }
        }
        "anuket.lang.objectivec" => {
            if looks_like_objc(content) {
                400
            } else if looks_like_matlab(content) {
                -80
            } else if has_content {
                12
            } else {
                10
            }
        }
        "anuket.lang.matlab" => {
            if looks_like_matlab(content) {
                400
            } else if looks_like_objc(content) {
                -60
            } else {
                0
            }
        }
        "anuket.lang.perl" => {
            if content.contains("use strict") || content.contains("#!/usr/bin/perl") || content.contains("my $") {
                200
            } else {
                5
            }
        }
        "anuket.lang.csharp" => {
            if content.contains("using System") || content.contains("namespace ") || content.contains("@page") || content.contains("@inject") {
                120
            } else {
                10
            }
        }
        "anuket.lang.html" => {
            if content.trim_start().starts_with("<!DOCTYPE") || content.contains("<html") || content.contains("<template") {
                120
            } else {
                10
            }
        }
        "anuket.lang.typescript" => {
            if content.contains(": ") && (content.contains("interface ") || content.contains("type ") || content.contains(": string") || content.contains(": number") || content.contains("import type")) {
                60
            } else {
                10
            }
        }
        "anuket.lang.javascript" => {
            if content.contains(": string") || content.contains("import type") || content.contains("interface ") {
                -40
            } else {
                10
            }
        }
        "anuket.lang.markdown" => {
            if content.contains("```") || content.lines().any(|l| l.trim_start().starts_with('#')) {
                120
            } else {
                10
            }
        }
        _ => 0,
    }
}

fn looks_like_cpp(content: &str) -> bool {
    if content.is_empty() {
        return false;
    }
    const MARKERS: &[&str] = &[
        "template<",
        "template <",
        "namespace ",
        "class ",
        "std::",
        "public:",
        "private:",
        "protected:",
        "#include <iostream>",
        "#include <string>",
        "#include <vector>",
        "#include <memory>",
        "constexpr ",
        "nullptr",
        "using namespace",
        "virtual ",
        "operator<<",
        "::",
    ];
    MARKERS.iter().any(|marker| content.contains(marker))
}

fn looks_like_objc(content: &str) -> bool {
    if content.is_empty() {
        return false;
    }
    const MARKERS: &[&str] = &[
        "@interface",
        "@implementation",
        "@end",
        "@property",
        "@protocol",
        "#import",
        "NSString",
        "NSObject",
        "alloc]",
        "init]",
    ];
    MARKERS.iter().any(|marker| content.contains(marker))
}

fn looks_like_matlab(content: &str) -> bool {
    if content.is_empty() {
        return false;
    }
    let lines: Vec<&str> = content.lines().collect();
    let first_function = lines
        .iter()
        .take(20)
        .any(|line| line.trim_start().starts_with("function "));
    let percent_comments = lines
        .iter()
        .take(40)
        .any(|line| line.trim_start().starts_with('%'));
    let matrix_ops = content.contains(".*") || content.contains(".^") || content.contains("end\n");
    first_function || (percent_comments && matrix_ops)
}

/// Match a file path against a glob pattern.
///
/// Patterns without `/` match the file name; patterns with `/` match the full
/// normalized path. `*` matches within a path segment, `**` spans segments and
/// `?` matches one non-separator character. Matching is ASCII case-insensitive.
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    if pattern.contains('/') {
        let p: Vec<char> = pattern.chars().collect();
        let t: Vec<char> = normalized.chars().collect();
        let mut memo = vec![vec![None; t.len() + 1]; p.len() + 1];
        glob_match_chars(&p, 0, &t, 0, &mut memo)
    } else {
        let file_name = normalized.rsplit('/').next().unwrap_or(&normalized);
        let p: Vec<char> = pattern.chars().collect();
        let t: Vec<char> = file_name.chars().collect();
        let mut memo = vec![vec![None; t.len() + 1]; p.len() + 1];
        glob_match_chars(&p, 0, &t, 0, &mut memo)
    }
}

fn pattern_matches(pattern: &str, normalized_path: &str, file_name: &str) -> bool {
    if pattern.contains('/') {
        let p: Vec<char> = pattern.chars().collect();
        let t: Vec<char> = normalized_path.chars().collect();
        let mut memo = vec![vec![None; t.len() + 1]; p.len() + 1];
        if glob_match_chars(&p, 0, &t, 0, &mut memo) {
            return true;
        }
        // Also allow leading `**/` to match the file name directly.
        if let Some(rest) = pattern.strip_prefix("**/") {
            let p2: Vec<char> = rest.chars().collect();
            let t2: Vec<char> = normalized_path.chars().collect();
            let mut memo2 = vec![vec![None; t2.len() + 1]; p2.len() + 1];
            return glob_match_chars(&p2, 0, &t2, 0, &mut memo2);
        }
        false
    } else {
        let p: Vec<char> = pattern.chars().collect();
        let t: Vec<char> = file_name.chars().collect();
        let mut memo = vec![vec![None; t.len() + 1]; p.len() + 1];
        glob_match_chars(&p, 0, &t, 0, &mut memo)
    }
}

fn glob_match_chars(
    p: &[char],
    pi: usize,
    t: &[char],
    ti: usize,
    memo: &mut [Vec<Option<bool>>],
) -> bool {
    if let Some(cached) = memo[pi][ti] {
        return cached;
    }
    let result = if pi == p.len() {
        ti == t.len()
    } else if p[pi] == '*' {
        if pi + 1 < p.len() && p[pi + 1] == '*' {
            // `**/` may match zero directories.
            if pi + 2 < p.len() && p[pi + 2] == '/' && glob_match_chars(p, pi + 3, t, ti, memo) {
                true
            } else if glob_match_chars(p, pi + 2, t, ti, memo) {
                true
            } else {
                ti < t.len() && glob_match_chars(p, pi, t, ti + 1, memo)
            }
        } else if glob_match_chars(p, pi + 1, t, ti, memo) {
            true
        } else {
            ti < t.len() && t[ti] != '/' && glob_match_chars(p, pi, t, ti + 1, memo)
        }
    } else if ti < t.len()
        && ((p[pi] == '?' && t[ti] != '/') || p[pi].eq_ignore_ascii_case(&t[ti]))
    {
        glob_match_chars(p, pi + 1, t, ti + 1, memo)
    } else {
        false
    };
    memo[pi][ti] = Some(result);
    result
}

fn pattern_specificity(pattern: &str) -> usize {
    let literal: usize = pattern
        .chars()
        .filter(|ch| !matches!(ch, '*' | '?'))
        .count();
    let bonus = pattern.matches('/').count() * 2;
    literal + bonus
}

// ---------------------------------------------------------------------------
// Subsidiary Engines: Conflict Resolution + Toolchain Binding + Notifications
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideIssueKind {
    MissingTarget,
    DisabledTarget,
    CircularRule,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideIssue {
    pub key: String,
    pub target: String,
    pub kind: OverrideIssueKind,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternCollision {
    pub pattern: String,
    pub claimants: Vec<String>,
    pub winner: String,
    pub reason: String,
}

/// Output of the conflict-resolution engine across all enabled extensions,
/// overrides, and `parser_owner` delegation chains.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConflictAudit {
    pub collisions: Vec<PatternCollision>,
    pub override_issues: Vec<OverrideIssue>,
}

impl ConflictAudit {
    pub fn is_clean(&self) -> bool {
        self.collisions.is_empty() && self.override_issues.is_empty()
    }
}

/// Installed vs. missing compiler/SDK bindings for one registered extension.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionToolchainReport {
    pub extension_id: String,
    pub extension_name: String,
    pub available: Vec<crate::sdk::DetectedToolchain>,
    pub missing: Vec<String>,
}

/// Combined outcome of running both subsidiary engines and routing actionable
/// alerts into [`crate::notifications::NotificationCenter`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReconcileReport {
    pub conflicts: ConflictAudit,
    pub toolchains: Vec<ExtensionToolchainReport>,
    pub notifications_emitted: usize,
}

impl ExtensionManager {
    /// Audit all enabled extensions for:
    /// 1. Glob/parser pattern collisions (with deterministic winner selection).
    /// 2. Overrides targeting missing or disabled extensions.
    /// 3. Circular `parser_owner` delegation rules (`A -> B -> A`).
    pub fn audit_conflicts(&self) -> ConflictAudit {
        let mut by_pattern: BTreeMap<String, Vec<&ExtensionDef>> = BTreeMap::new();
        let by_id: std::collections::HashMap<&str, &ExtensionDef> = self
            .defs
            .iter()
            .map(|def| (def.id.as_str(), def))
            .collect();

        for def in &self.defs {
            if !self.is_enabled(&def.id) {
                continue;
            }
            for pat in &def.patterns {
                let norm = pat.trim().to_ascii_lowercase();
                if !norm.is_empty() {
                    by_pattern.entry(norm).or_default().push(def);
                }
            }
        }

        let mut collisions = Vec::new();
        for (pattern, mut claimants) in by_pattern {
            if claimants.len() < 2 {
                continue;
            }
            // Only flag real parser/language overlap (not identical language overlays).
            let distinct_owners: HashSet<&str> = claimants
                .iter()
                .map(|d| d.parser_owner.as_deref().unwrap_or(d.id.as_str()))
                .collect();
            if distinct_owners.len() < 2 {
                continue;
            }
            claimants.sort_by(|a, b| {
                b.priority
                    .cmp(&a.priority)
                    .then_with(|| a.id.cmp(&b.id))
            });
            let (winner, reason) = if let Some(override_id) = self.overrides.get(&pattern) {
                let target = by_id.get(override_id.as_str()).copied();
                let claims_pattern = target.is_some_and(|def| {
                    def.patterns
                        .iter()
                        .any(|p| p.trim().eq_ignore_ascii_case(&pattern))
                });
                if target.is_some() && self.is_enabled(override_id) && claims_pattern {
                    (override_id.clone(), "explicit override".to_string())
                } else {
                    let why = if target.is_none() {
                        "missing"
                    } else if !self.is_enabled(override_id) {
                        "disabled"
                    } else {
                        "does not claim pattern"
                    };
                    (
                        claimants[0].id.clone(),
                        format!(
                            "priority {} (override '{}' {why})",
                            claimants[0].priority, override_id
                        ),
                    )
                }
            } else {
                (
                    claimants[0].id.clone(),
                    format!("highest priority ({})", claimants[0].priority),
                )
            };
            collisions.push(PatternCollision {
                pattern,
                claimants: claimants.iter().map(|d| d.id.clone()).collect(),
                winner,
                reason,
            });
        }

        let mut override_issues = Vec::new();
        for (key, target) in &self.overrides {
            if !by_id.contains_key(target.as_str()) {
                override_issues.push(OverrideIssue {
                    key: key.clone(),
                    target: target.clone(),
                    kind: OverrideIssueKind::MissingTarget,
                    detail: format!(
                        "Override for '{key}' points to missing extension '{target}'."
                    ),
                });
            } else if !self.is_enabled(target) {
                override_issues.push(OverrideIssue {
                    key: key.clone(),
                    target: target.clone(),
                    kind: OverrideIssueKind::DisabledTarget,
                    detail: format!(
                        "Override for '{key}' points to disabled extension '{target}'."
                    ),
                });
            }
        }

        // Detect circular `parser_owner` delegation rules via DFS.
        let mut reported_cycles: HashSet<String> = HashSet::new();
        for def in &self.defs {
            if def.parser_owner.is_none() {
                continue;
            }
            let mut visited: Vec<&str> = Vec::new();
            let mut current = def.id.as_str();
            while let Some(owner) = by_id
                .get(current)
                .and_then(|d| d.parser_owner.as_deref())
            {
                visited.push(current);
                if let Some(start_idx) = visited.iter().position(|id| *id == owner) {
                    let mut cycle_ids: Vec<&str> = visited[start_idx..].to_vec();
                    let chain = format!("{} -> {owner}", cycle_ids.join(" -> "));
                    cycle_ids.sort_unstable();
                    let sig = cycle_ids.join("|");
                    if reported_cycles.insert(sig) {
                        override_issues.push(OverrideIssue {
                            key: def.id.clone(),
                            target: owner.to_string(),
                            kind: OverrideIssueKind::CircularRule,
                            detail: format!("Circular parser_owner rule detected: {chain}"),
                        });
                    }
                    break;
                }
                if visited.len() > self.defs.len() {
                    break;
                }
                current = owner;
            }
        }

        ConflictAudit {
            collisions,
            override_issues,
        }
    }

    /// Resolve a specific detected compiler/toolchain/SDK for `ext_id`.
    pub fn resolve_tool(
        &self,
        ext_id: &str,
        tool_id: &str,
        sdk: &crate::sdk::SdkSnapshot,
    ) -> Option<crate::sdk::DetectedToolchain> {
        let def = self.defs.iter().find(|d| d.id == ext_id)?;
        if !self.is_enabled(ext_id) {
            return None;
        }
        let allowed = def
            .requires_tools
            .iter()
            .any(|t| t.eq_ignore_ascii_case(tool_id));
        if !allowed {
            return None;
        }
        sdk.toolchains
            .iter()
            .find(|tc| tc.id.eq_ignore_ascii_case(tool_id))
            .cloned()
    }

    /// Return tool IDs required by `ext_id` that are missing from `sdk`.
    pub fn missing_tools_for(&self, ext_id: &str, sdk: &crate::sdk::SdkSnapshot) -> Vec<String> {
        let Some(def) = self.defs.iter().find(|d| d.id == ext_id) else {
            return Vec::new();
        };
        def.requires_tools
            .iter()
            .filter(|req| !sdk.toolchains.iter().any(|tc| tc.id.eq_ignore_ascii_case(req)))
            .cloned()
            .collect()
    }

    /// Correlate every enabled extension with installed vs. missing toolchains
    /// detected by [`crate::sdk::SdkSnapshot`].
    pub fn toolchain_report(
        &self,
        sdk: &crate::sdk::SdkSnapshot,
    ) -> Vec<ExtensionToolchainReport> {
        self.defs
            .iter()
            .filter(|def| self.is_enabled(&def.id) && !def.requires_tools.is_empty())
            .map(|def| {
                let mut available = Vec::new();
                let mut missing = Vec::new();
                for req in &def.requires_tools {
                    if let Some(found) = sdk
                        .toolchains
                        .iter()
                        .find(|tc| tc.id.eq_ignore_ascii_case(req))
                    {
                        available.push(found.clone());
                    } else {
                        missing.push(req.clone());
                    }
                }
                ExtensionToolchainReport {
                    extension_id: def.id.clone(),
                    extension_name: def.name.clone(),
                    available,
                    missing,
                }
            })
            .collect()
    }

    /// Run both subsidiary engines (conflict resolution + toolchain detection)
    /// and emit deduped alerts into `notifications`.
    pub fn reconcile(
        &self,
        sdk: &crate::sdk::SdkSnapshot,
        notifications: &mut crate::notifications::NotificationCenter,
    ) -> ReconcileReport {
        use crate::notifications::{
            ActionKind, NotificationCategory, NotificationDraft, NotificationLevel,
        };

        let conflicts = self.audit_conflicts();
        let toolchains = self.toolchain_report(sdk);
        let mut emitted = 0usize;

        for issue in &conflicts.override_issues {
            let title = match issue.kind {
                OverrideIssueKind::CircularRule => "Circular extension rule",
                OverrideIssueKind::MissingTarget => "Missing override target",
                OverrideIssueKind::DisabledTarget => "Disabled override target",
            };
            let (_, created) = notifications.push_new(
                NotificationDraft::new(
                    NotificationLevel::Error,
                    NotificationCategory::Extension,
                    title,
                )
                .body(issue.detail.clone())
                .source("extensions.conflict-engine")
                .dedupe(&format!("ext-override-{}-{:?}", issue.key, issue.kind))
                .action(ActionKind::OpenSurface, "Open Extensions", "extensions"),
            );
            if created {
                emitted += 1;
            }
        }

        for collision in &conflicts.collisions {
            let body = format!(
                "{} claimed by [{}] → resolved to '{}' ({})",
                collision.pattern,
                collision.claimants.join(", "),
                collision.winner,
                collision.reason
            );
            let (_, created) = notifications.push_new(
                NotificationDraft::new(
                    NotificationLevel::Warning,
                    NotificationCategory::Extension,
                    &format!("Parser conflict: {}", collision.pattern),
                )
                .body(body)
                .source("extensions.conflict-engine")
                .dedupe(&format!("ext-collision-{}", collision.pattern))
                .action(ActionKind::OpenSurface, "Review Conflicts", "extensions"),
            );
            if created {
                emitted += 1;
            }
        }

        for issue in &self.manifest_issues {
            let level = match issue.severity {
                ManifestSeverity::Error => NotificationLevel::Error,
                ManifestSeverity::Warning => NotificationLevel::Warning,
            };
            let title = if issue.extension_id.is_empty() {
                format!("Extension manifest · {}", issue.file)
            } else {
                format!("Extension manifest · {} ({})", issue.file, issue.extension_id)
            };
            let (_, created) = notifications.push_new(
                NotificationDraft::new(level, NotificationCategory::Extension, &title)
                    .body(issue.message.clone())
                    .source("extensions.manifest-sdk")
                    .dedupe(&format!("ext-manifest-{}", manifest_issue_dedupe_key(issue)))
                    .action(ActionKind::OpenSurface, "Open Extensions", "extensions"),
            );
            if created {
                emitted += 1;
            }
        }

        for tc in &toolchains {
            if !tc.missing.is_empty() {
                let body = format!(
                    "{} requires missing tool(s): {}",
                    tc.extension_name,
                    tc.missing.join(", ")
                );
                let (_, created) = notifications.push_new(
                    NotificationDraft::new(
                        NotificationLevel::Warning,
                        NotificationCategory::Sdk,
                        &format!("Missing toolchain · {}", tc.extension_name),
                    )
                    .body(body)
                    .source("extensions.sdk-engine")
                    .dedupe(&format!("ext-sdk-missing-{}", tc.extension_id))
                    .action(ActionKind::OpenSurface, "Open SDK Panel", "sdk"),
                );
                if created {
                    emitted += 1;
                }
            }
        }

        ReconcileReport {
            conflicts,
            toolchains,
            notifications_emitted: emitted,
        }
    }

    /// Report any extension lifecycle action, warning, or error (including
    /// messages raised by an extension itself) into [`NotificationCenter`]
    /// with consistent source labeling (`extensions.<id>`).
    pub fn report_extension_event(
        &self,
        notifications: &mut crate::notifications::NotificationCenter,
        ext_id: &str,
        level: crate::notifications::NotificationLevel,
        title: &str,
        detail: &str,
    ) {
        use crate::notifications::{ActionKind, NotificationCategory, NotificationDraft};

        let source = if ext_id.trim().is_empty() {
            "extensions.manager".to_string()
        } else {
            format!("extensions.{ext_id}")
        };
        let body = match crate::notifications::suggest_fix_hint(
            NotificationCategory::Extension,
            title,
            detail,
        ) {
            Some(hint) => format!("{detail}\nTip: {hint}"),
            None => detail.to_string(),
        };
        notifications.push(
            NotificationDraft::new(level, NotificationCategory::Extension, title)
                .body(body)
                .source(&source)
                .dedupe(&format!("ext-event-{ext_id}-{title}"))
                .action(ActionKind::OpenSurface, "Open Extensions", "extensions"),
        );
    }

    /// Summarize diagnostics emitted by an extension-backed external checker
    /// (fpc, gfortran, clang-tidy, gleam, ruff, eslint, etc.) into one deduped
    /// notification per `(extension, file)`.
    pub fn report_external_check_results(
        &self,
        notifications: &mut crate::notifications::NotificationCenter,
        ext_id: &str,
        file_path: &str,
        diagnostics: &[crate::diagnostics::Diagnostic],
    ) {
        use crate::diagnostics::DiagnosticSeverity;
        use crate::notifications::{ActionKind, NotificationCategory, NotificationDraft, NotificationLevel};

        let errors = diagnostics
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .count();
        let warnings = diagnostics
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Warning)
            .count();
        if errors == 0 && warnings == 0 {
            return;
        }
        let level = if errors > 0 {
            NotificationLevel::Error
        } else {
            NotificationLevel::Warning
        };
        let title = format!("Diagnostics · {ext_id}");
        let body = format!("{file_path}: {errors} error(s), {warnings} warning(s)");
        notifications.push(
            NotificationDraft::new(level, NotificationCategory::Diagnostic, &title)
                .body(body)
                .source(&format!("extensions.{ext_id}"))
                .dedupe(&format!("ext-diag-{ext_id}-{file_path}"))
                .link(&format!("anuket://problems/{file_path}"))
                .action(ActionKind::OpenSurface, "Open in IDE", "ide"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("anuket-ext-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join(".anuket")).unwrap();
        root
    }

    #[test]
    fn glob_matches_segments_and_double_star() {
        assert!(glob_matches("*.rs", "src/main.rs"));
        assert!(!glob_matches("*.rs", "src/main.py"));
        assert!(glob_matches("*.blade.php", "resources/views/home.blade.php"));
        assert!(glob_matches("src/**/*.test.ts", "src/a/b/util.test.ts"));
        assert!(glob_matches("**/*.test.ts", "util.test.ts"));
        assert!(glob_matches(".github/workflows/*.yml", ".github/workflows/ci.yml"));
        assert!(!glob_matches(".github/workflows/*.yml", ".github/workflows/nested/ci.yml"));
        assert!(glob_matches("*.d.ts", "types.d.ts"));
    }

    #[test]
    fn resolves_common_files_to_language_extensions() {
        let root = temp_root("resolve");
        let manager = ExtensionManager::load(&root);
        let rs = manager.resolve_file("crates/app/src/main.rs", Some("fn main() {}"));
        assert_eq!(rs.language_id, "rust");
        assert_eq!(rs.extension_id, "anuket.lang.rust");

        let tsx = manager.resolve_file("web/src/App.tsx", Some("export const App = () => <div/>;"));
        assert_eq!(tsx.language_id, "typescript");
        assert!(tsx.framework_ids.contains(&"react".to_string()), "{tsx:?}");

        let blade = manager.resolve_file("resources/views/home.blade.php", Some("<h1>{{ $title }}</h1>"));
        assert_eq!(blade.language_id, "php");
        assert!(blade.framework_ids.contains(&"laravel".to_string()), "{blade:?}");

        let svelte = manager.resolve_file("src/App.svelte", Some("<script>let n = 1;</script>"));
        assert_eq!(svelte.language_id, "svelte");
        assert!(svelte.framework_ids.contains(&"svelte".to_string()), "{svelte:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_c_vs_cpp_header_conflict_by_content_and_override() {
        let root = temp_root("header");
        let mut manager = ExtensionManager::load(&root);

        let c_header = manager.resolve_file("include/util.h", Some("#include <stdint.h>\nuint8_t f(void);"));
        assert_eq!(c_header.language_id, "c", "{c_header:?}");
        assert!(c_header.conflicts.len() >= 2, "{c_header:?}");

        let cpp_header = manager.resolve_file(
            "include/widget.h",
            Some("#pragma once\n#include <vector>\nnamespace ui { class Widget { public: void draw(); }; }"),
        );
        assert_eq!(cpp_header.language_id, "cpp", "{cpp_header:?}");

        assert!(manager.set_override("include/util.h", "anuket.lang.cpp"));
        let forced = manager.resolve_file("include/util.h", Some("int x;"));
        assert_eq!(forced.language_id, "cpp");
        assert_eq!(forced.resolved_by, "override");

        manager.save().unwrap();
        let reloaded = ExtensionManager::load(&root);
        let again = reloaded.resolve_file("include/util.h", Some("int x;"));
        assert_eq!(again.language_id, "cpp");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_objective_c_vs_matlab_conflict() {
        let root = temp_root("objc");
        let manager = ExtensionManager::load(&root);
        let objc = manager.resolve_file(
            "ios/AppDelegate.m",
            Some("#import <UIKit/UIKit.h>\n@implementation AppDelegate\n@end"),
        );
        assert_eq!(objc.language_id, "objectivec", "{objc:?}");
        let matlab = manager.resolve_file(
            "analysis/solve.m",
            Some("function y = solve(x)\n% solve linear system\ny = x.*2;\nend\n"),
        );
        assert_eq!(matlab.language_id, "matlab", "{matlab:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn enable_disable_and_custom_extensions_persist() {
        let root = temp_root("state");
        let mut manager = ExtensionManager::load(&root);
        assert!(manager.set_enabled("anuket.lang.python", false));
        assert!(!manager.enabled("anuket.lang.python"));
        assert!(manager.set_enabled("anuket.lang.python", true));
        assert!(manager.enabled("anuket.lang.python"));

        let custom = ExtensionDef {
            id: "acme.lang.toy".into(),
            name: "Toy Language".into(),
            description: "Custom test extension".into(),
            publisher: "Acme".into(),
            kind: ExtensionKind::Language,
            languages: vec!["toy".into()],
            patterns: vec!["*.toy".into()],
            frameworks: vec![],
            capabilities: vec!["syntax-highlighting".into()],
            requires_tools: vec![],
            priority: 400,
            parser_owner: Some("plain".into()),
            builtin: false,
            enabled_by_default: true,
        };
        manager.install_custom(custom).unwrap();
        manager.save().unwrap();

        let reloaded = ExtensionManager::load(&root);
        assert!(reloaded.get("acme.lang.toy").is_some());
        assert!(reloaded.capability_enabled("git-studio"));

        let mut reloaded = reloaded;
        assert!(reloaded.uninstall("acme.lang.toy"));
        assert!(!reloaded.uninstall("anuket.lang.rust"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reconcile_detects_collisions_cycles_missing_sdks_and_notifies() {
        let root = std::env::temp_dir().join(format!("anuket-ext-reconcile-{}", uuid::Uuid::new_v4()));
        let mut mgr = ExtensionManager::load(&root);
        let ext_a = ExtensionDef {
            id: "test.parser.a".into(),
            name: "Parser A".into(),
            description: "First parser".into(),
            publisher: "test".into(),
            kind: ExtensionKind::Language,
            languages: vec!["langa".into()],
            patterns: vec!["*.xyz".into()],
            frameworks: Vec::new(),
            capabilities: vec!["syntax".into()],
            requires_tools: vec!["custom-compiler".into()],
            priority: 10,
            parser_owner: Some("test.parser.b".into()),
            builtin: false,
            enabled_by_default: true,
        };
        let ext_b = ExtensionDef {
            id: "test.parser.b".into(),
            name: "Parser B".into(),
            description: "Second parser".into(),
            publisher: "test".into(),
            kind: ExtensionKind::Language,
            languages: vec!["langb".into()],
            patterns: vec!["*.xyz".into()],
            frameworks: Vec::new(),
            capabilities: vec!["syntax".into()],
            requires_tools: Vec::new(),
            priority: 20,
            parser_owner: Some("test.parser.a".into()),
            builtin: false,
            enabled_by_default: true,
        };
        mgr.install_custom(ext_a).unwrap();
        mgr.install_custom(ext_b).unwrap();

        let sdk = crate::sdk::SdkSnapshot::default();
        let mut notifications = crate::notifications::NotificationCenter::load(&root);
        let report = mgr.reconcile(&sdk, &mut notifications);

        let collision = report
            .conflicts
            .collisions
            .iter()
            .find(|c| c.pattern == "*.xyz")
            .expect("expected *.xyz collision");
        assert_eq!(collision.winner, "test.parser.b");
        assert!(report
            .conflicts
            .override_issues
            .iter()
            .any(|i| i.kind == OverrideIssueKind::CircularRule));
        assert_eq!(
            mgr.missing_tools_for("test.parser.a", &sdk),
            vec!["custom-compiler".to_string()]
        );
        assert!(report.notifications_emitted >= 3);
        // Re-running reconcile with identical state only updates deduped
        // notifications in place and reports zero newly emitted alerts.
        let second = mgr.reconcile(&sdk, &mut notifications);
        assert_eq!(second.notifications_emitted, 0);

        // Overrides only win collisions when the target actually claims the
        // collided pattern.
        assert!(mgr.set_override("*.xyz", "anuket.lang.rust"));
        let audit_override = mgr.audit_conflicts();
        let collision_override = audit_override
            .collisions
            .iter()
            .find(|c| c.pattern == "*.xyz")
            .expect("*.xyz collision persists under invalid override");
        assert_eq!(collision_override.winner, "test.parser.b");
        assert!(collision_override.reason.contains("does not claim pattern"));
        assert!(mgr.set_override("*.xyz", "test.parser.a"));
        let audit_valid = mgr.audit_conflicts();
        assert_eq!(
            audit_valid
                .collisions
                .iter()
                .find(|c| c.pattern == "*.xyz")
                .map(|c| c.winner.as_str()),
            Some("test.parser.a")
        );
        assert!(mgr.clear_override("*.xyz"));

        // Tool resolution is restricted to the extension's declared tools and
        // requires the extension to be enabled.
        let sdk_with_tool = crate::sdk::SdkSnapshot {
            toolchains: vec![crate::sdk::DetectedToolchain {
                id: "custom-compiler".into(),
                name: "Custom Compiler".into(),
                kind: crate::sdk::ToolKind::Compiler,
                language: "langa".into(),
                command: "custom-compiler".into(),
                path: "C:/tools/custom-compiler".into(),
                version: "1.0".into(),
            }],
            ..Default::default()
        };
        assert!(mgr
            .resolve_tool("test.parser.a", "custom-compiler", &sdk_with_tool)
            .is_some());
        // Empty requires_tools is not a wildcard.
        assert!(mgr
            .resolve_tool("test.parser.b", "custom-compiler", &sdk_with_tool)
            .is_none());
        assert!(mgr
            .resolve_tool("test.parser.a", "other-tool", &sdk_with_tool)
            .is_none());
        mgr.set_enabled("test.parser.a", false);
        assert!(mgr
            .resolve_tool("test.parser.a", "custom-compiler", &sdk_with_tool)
            .is_none());
        mgr.set_enabled("test.parser.a", true);

        // Verify self-referencing cycle and direct extension/diagnostic reporting.
        let self_cycle = ExtensionDef {
            id: "test.self.loop".into(),
            name: "Self Loop".into(),
            description: "Self cycle".into(),
            publisher: "test".into(),
            kind: ExtensionKind::Language,
            languages: vec!["loop".into()],
            patterns: Vec::new(),
            frameworks: Vec::new(),
            capabilities: Vec::new(),
            requires_tools: Vec::new(),
            priority: 1,
            parser_owner: Some("test.self.loop".into()),
            builtin: false,
            enabled_by_default: true,
        };
        mgr.install_custom(self_cycle).unwrap();
        let audit2 = mgr.audit_conflicts();
        assert!(audit2
            .override_issues
            .iter()
            .any(|i| i.key == "test.self.loop" && i.kind == OverrideIssueKind::CircularRule));

        mgr.report_extension_event(
            &mut notifications,
            "test.parser.a",
            crate::notifications::NotificationLevel::Warning,
            "Extension warning",
            "API key missing",
        );
        mgr.report_external_check_results(
            &mut notifications,
            "fpc",
            "src/app.pas",
            &[crate::diagnostics::Diagnostic {
                path: "src/app.pas".into(),
                line: 1,
                col: 1,
                end_col: 1,
                severity: crate::diagnostics::DiagnosticSeverity::Error,
                source: "fpc".into(),
                code: None,
                message: "syntax error".into(),
                fix: None,
            }],
        );
        assert!(notifications
            .items()
            .iter()
            .any(|n| n.source == "extensions.test.parser.a" && n.body.contains("Tip:")));
        assert!(notifications
            .items()
            .iter()
            .any(|n| n.source == "extensions.fpc"));

        // Ensure external_diagnostics never panics on missing roots or empty paths.
        assert!(crate::diagnostics::external_diagnostics(
            Path::new("/nonexistent-anuket-root"),
            "",
            "pascal",
            ""
        )
        .is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    const VALID_MANIFEST: &str = r#"{
        "id": "acme.lang.rust-plus",
        "name": "Rust Plus",
        "version": "1.2.3",
        "description": "Adds extended Rust patterns",
        "publisher": "Acme",
        "kind": "language",
        "languages": ["rust"],
        "patterns": ["*.rs", "*.acme-rs"],
        "capabilities": ["acme-lint"],
        "priority": 500,
        "parser_owner": "rust"
    }"#;

    #[test]
    fn manifest_scan_loads_valid_manifest_and_merges_catalog() {
        let root = temp_root("manifest-valid");
        let dir = manifest_dir(&root);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("rust-plus.json"), VALID_MANIFEST).unwrap();

        let mut manager = ExtensionManager::load(&root);
        assert_eq!(manager.manifest_scanned(), 1);
        assert_eq!(manager.manifest_count(), 1);
        assert!(manager.manifest_issues().is_empty(), "{:?}", manager.manifest_issues());
        assert!(manager.is_manifest_extension("acme.lang.rust-plus"));
        let info = manager.manifest_info("acme.lang.rust-plus").unwrap();
        assert_eq!(info.version, "1.2.3");
        assert_eq!(info.file, "rust-plus.json");

        let def = manager.get("acme.lang.rust-plus").expect("manifest merged");
        assert!(!def.builtin);
        assert_eq!(def.kind, ExtensionKind::Language);
        assert_eq!(def.publisher, "Acme");
        assert_eq!(def.priority, 500);
        // Higher priority manifest replaces the built-in rust owner.
        let resolved = manager.resolve_file("src/lib.rs", Some("fn main() {}"));
        assert_eq!(resolved.extension_id, "acme.lang.rust-plus");
        assert_eq!(resolved.language_id, "rust");
        assert!(resolved.capabilities.contains(&"acme-lint".to_string()));

        // Manifest extensions cannot be uninstalled from state (file-driven).
        assert!(!manager.uninstall("acme.lang.rust-plus"));

        // Disable persists in extensions.json but manifest defs are not copied
        // into the persisted custom catalog.
        assert!(manager.set_enabled("acme.lang.rust-plus", false));
        manager.save().unwrap();
        let persisted = fs::read_to_string(root.join(".anuket").join("extensions.json")).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&persisted).unwrap();
        assert!(parsed["custom"].as_array().unwrap().is_empty());
        assert!(parsed["disabled"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "acme.lang.rust-plus"));

        let reloaded = ExtensionManager::load(&root);
        assert_eq!(reloaded.manifest_count(), 1);
        assert!(!reloaded.is_enabled("acme.lang.rust-plus"));
        assert_eq!(reloaded.manifest_info("acme.lang.rust-plus").unwrap().version, "1.2.3");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn manifest_scan_validates_and_reports_errors_and_warnings() {
        let root = temp_root("manifest-invalid");
        let dir = manifest_dir(&root);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a-bad-json.json"), "{ not json").unwrap();
        fs::write(
            dir.join("b-bad-fields.json"),
            r#"{
                "id": "anuket.lang.rust",
                "name": "",
                "version": "1.0",
                "kind": "tooling",
                "priority": 5000,
                "patterns": ["bad pattern", ""]
            }"#,
        )
        .unwrap();
        fs::write(
            dir.join("c-reserved.json"),
            r#"{
                "id": "anuket.acme.x",
                "name": "Reserved",
                "version": "1.0.0",
                "description": "Reserved namespace",
                "publisher": "Acme",
                "kind": "tooling",
                "patterns": ["*.res"]
            }"#,
        )
        .unwrap();
        fs::write(
            dir.join("d-dup1.json"),
            r#"{
                "id": "acme.dup.x",
                "name": "Dup One",
                "version": "1.0.0",
                "description": "First duplicate",
                "publisher": "Acme",
                "kind": "tooling",
                "patterns": ["*.dup"]
            }"#,
        )
        .unwrap();
        fs::write(
            dir.join("e-dup2.json"),
            r#"{
                "id": "acme.dup.x",
                "name": "Dup Two",
                "version": "1.0.0",
                "description": "Second duplicate",
                "publisher": "Acme",
                "kind": "tooling",
                "patterns": ["*.dup2"]
            }"#,
        )
        .unwrap();
        fs::write(
            dir.join("f-warn.json"),
            r#"{
                "id": "acme.warn.y",
                "name": "Warn Only",
                "version": "0.1.0",
                "kind": "tooling",
                "patterns": ["*.warn"],
                "languages": ["notalang"]
            }"#,
        )
        .unwrap();
        fs::write(dir.join("notes.txt"), "ignored").unwrap();

        let scan = scan_extension_manifests(&root);
        assert_eq!(scan.scanned_files, 6, "only .json manifests are scanned");
        let ids: Vec<&str> = scan.manifests.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["acme.dup.x", "acme.warn.y"]);

        let errors: Vec<&ManifestIssue> = scan
            .issues
            .iter()
            .filter(|i| i.severity == ManifestSeverity::Error)
            .collect();
        let warnings: Vec<&ManifestIssue> = scan
            .issues
            .iter()
            .filter(|i| i.severity == ManifestSeverity::Warning)
            .collect();
        // b-bad-fields also warns about empty publisher/description; f-warn
        // contributes publisher, description and unknown-language warnings.
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert_eq!(
            warnings.iter().filter(|w| w.file == "b-bad-fields.json").count(),
            2
        );
        assert!(warnings.iter().any(|w| w.file == "f-warn.json" && w.message.contains("publisher")));
        assert!(warnings.iter().any(|w| w.file == "f-warn.json" && w.message.contains("description")));
        assert!(warnings.iter().any(|w| w.file == "f-warn.json" && w.message.contains("notalang")));
        assert!(!errors.iter().any(|e| e.file == "f-warn.json"));
        assert!(errors.iter().any(|e| e.file == "a-bad-json.json" && e.message.contains("invalid manifest JSON")));
        assert!(errors.iter().any(|e| e.file == "b-bad-fields.json" && e.message.contains("collides with a built-in")));
        assert!(errors.iter().any(|e| e.file == "b-bad-fields.json" && e.message.contains("reserved")));
        assert!(errors.iter().any(|e| e.file == "b-bad-fields.json" && e.message.contains("version")));
        assert!(errors.iter().any(|e| e.file == "b-bad-fields.json" && e.message.contains("priority")));
        assert!(errors.iter().any(|e| e.file == "b-bad-fields.json" && e.message.contains("whitespace")));
        assert!(errors.iter().any(|e| e.file == "c-reserved.json" && e.message.contains("reserved")));
        assert!(errors.iter().any(|e| e.file == "e-dup2.json" && e.message.contains("duplicate extension id")));

        // Valid manifests still load even when other files fail.
        let manager = ExtensionManager::load(&root);
        assert_eq!(manager.manifest_scanned(), 6);
        assert_eq!(manager.manifest_count(), 2);
        assert!(manager.get("acme.dup.x").is_some());
        assert!(manager.get("acme.warn.y").is_some());
        assert!(manager.get("anuket.lang.rust").is_some());
        assert!(manager.get("anuket.lang.rust").unwrap().builtin);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn manifest_kind_aliases_and_defaults() {
        let lower: ExtensionManifest = serde_json::from_str(
            r#"{"id":"acme.k.x","name":"K","version":"1.0.0","kind":"linter","patterns":["*.k"]}"#,
        )
        .unwrap();
        assert_eq!(lower.kind, ExtensionKind::Linter);
        assert_eq!(lower.priority, 250);
        assert!(lower.enabled_by_default);
        assert!(lower.requires_tools.is_empty());
        let pascal: ExtensionManifest = serde_json::from_str(
            r#"{"id":"acme.k.x","name":"K","version":"1.0.0","kind":"Linter","patterns":["*.k"]}"#,
        )
        .unwrap();
        assert_eq!(pascal.kind, ExtensionKind::Linter);
        assert!(serde_json::from_str::<ExtensionManifest>(
            r#"{"id":"acme.k.x","name":"K","version":"1.0.0","kind":"widget","patterns":["*.k"]}"#
        )
        .is_err());
    }

    #[test]
    fn manifest_reload_picks_up_added_and_removed_files() {
        let root = temp_root("manifest-reload");
        let dir = manifest_dir(&root);
        fs::create_dir_all(&dir).unwrap();
        let mut manager = ExtensionManager::load(&root);
        assert_eq!(manager.manifest_scanned(), 0);
        assert_eq!(manager.manifest_count(), 0);

        fs::write(dir.join("rust-plus.json"), VALID_MANIFEST).unwrap();
        manager.reload_from_disk(&root);
        assert_eq!(manager.manifest_count(), 1);
        assert!(manager.get("acme.lang.rust-plus").is_some());
        // Reload preserves explicit overrides written through the manager.
        manager.reload_from_disk(&root);
        assert_eq!(manager.manifest_count(), 1);

        fs::remove_file(dir.join("rust-plus.json")).unwrap();
        manager.reload_from_disk(&root);
        assert_eq!(manager.manifest_count(), 0);
        assert!(manager.get("acme.lang.rust-plus").is_none());
        assert!(manager.manifest_info("acme.lang.rust-plus").is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn manifest_issues_are_reconciled_into_deduped_notifications() {
        let root = temp_root("manifest-notify");
        let dir = manifest_dir(&root);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("broken.json"),
            r#"{
                "id": "acme.bad.x",
                "name": "Bad",
                "version": "nope",
                "description": "Broken manifest",
                "publisher": "Acme",
                "kind": "tooling",
                "patterns": ["*.bad"]
            }"#,
        )
        .unwrap();
        let manager = ExtensionManager::load(&root);
        assert_eq!(manager.manifest_issues().len(), 1);
        assert_eq!(manager.manifest_issues()[0].severity, ManifestSeverity::Error);

        let sdk = crate::sdk::SdkSnapshot::default();
        let mut notifications = crate::notifications::NotificationCenter::load(&root);
        let first = manager.reconcile(&sdk, &mut notifications);
        assert!(first.notifications_emitted >= 1);
        let manifest_alerts = notifications
            .items()
            .iter()
            .filter(|n| n.source == "extensions.manifest-sdk")
            .count();
        assert_eq!(manifest_alerts, 1);
        let alert = notifications
            .items()
            .iter()
            .find(|n| n.source == "extensions.manifest-sdk")
            .unwrap();
        assert!(alert.title.contains("broken.json"));
        assert!(alert.body.contains("invalid version"));

        let second = manager.reconcile(&sdk, &mut notifications);
        assert_eq!(second.notifications_emitted, 0);
        let manifest_alerts = notifications
            .items()
            .iter()
            .filter(|n| n.source == "extensions.manifest-sdk")
            .count();
        assert_eq!(manifest_alerts, 1);
        let _ = fs::remove_dir_all(&root);
    }
}

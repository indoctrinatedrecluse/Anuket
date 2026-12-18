# Local-First Unified Agentic IDE

## Technical Direction, Repository Research, Architecture, and Implementation Plan

**Status:** Proposed technical direction\
**Core language:** Rust\
**Execution model:** Local-first\
**Models:** Cloud and local\
**Interface:** Native desktop application\
**Product category:** Agentic Development Environment (ADE)

------------------------------------------------------------------------

## Contents

1.  Executive summary
2.  Product definition and design principles
3.  Selected technology direction
4.  Component-by-component technology selection
5.  Repository adoption matrix
6.  Architecture overview
7.  Core subsystem design
8.  Data model and persistence
9.  Security and execution policy
10. Model gateway and provider strategy
11. Project intelligence and retrieval
12. Agent and tool interoperability
13. Suggested Rust workspace structure
14. Licensing audit checklist
15. Implementation roadmap
16. Architecture decisions and anti-patterns
17. First vertical-slice milestone
18. Repository links and research notes
19. Finalized technology stack (implementation reference)

------------------------------------------------------------------------

# 1. Executive summary

Build a **Rust-native desktop Agentic Development Environment** with two
first-class surfaces:

-   **Development:** a full IDE with editor, explorer, terminal, Git,
    diagnostics, and debugging.
-   **Agent Command Center:** an agent-management and task-orchestration
    workspace with plans, parallel tasks, approvals, execution events,
    and reviews.

Both surfaces must use one shared runtime and one shared
project/workspace model. This is not an editor with an AI sidebar, nor a
separate agent manager bolted onto an editor. It is one local
software-engineering environment in which agents can plan, modify code,
run tools, test, review, and coordinate work.

### Selected direction

  -----------------------------------------------------------------------
  Area                                Direction
  ----------------------------------- -----------------------------------
  Core language                       Rust

  Desktop interface                   Native GUI, not a browser-based
                                      desktop shell

  Application structure               Modular monolith with independently
                                      supervised child processes

  Execution                           Local by default

  Models                              Cloud APIs and local inference
                                      behind one provider abstraction

  Agent runtime                       Prototype Goose oi-kit behind a
                                      first-party adapter

  Orchestration                       First-party Rust subsystem

  External agents                     ACP

  External tools and context          MCP / RMCP

  Editor                              Custom editor surface using a
                                      rope-backed document model

  Parsing                             Tree-sitter

  Project intelligence                Symbols, lexical search, dependency
                                      graph, SCIP; optional vector
                                      retrieval later

  Persistence                         SQLite, WAL, versioned event
                                      history, filesystem artifacts

  Parallel work                       Git worktrees plus independent
                                      OS-level security controls

  Browser verification                Playwright
  -----------------------------------------------------------------------

### Core ownership principle

Adopt libraries and protocols, but own the product's:

-   orchestration and task model;
-   permissions and execution policy;
-   workspace model;
-   persistence schema and recovery;
-   project intelligence/context assembly;
-   native user experience.

The primary runtime candidate, Goose oi-kit, is promising but alpha. Its
integration must be validated before the rest of the application depends
on it.

------------------------------------------------------------------------

# 2. Product definition and design principles

## 2.1 Product definition

The product is an **Agentic Development Environment (ADE)**: a
local-first software development environment in which autonomous agents
are first-class participants in engineering work.

The product combines the characteristics of:

-   a full IDE;
-   an agent manager;
-   a multi-agent task orchestration system;
-   a project intelligence and context system;
-   a local execution and verification environment.

The user can move between the IDE and Agent Command Center without
changing applications, workspaces, or runtime state.

## 2.2 Autonomy model

The desired autonomy level is high: agents should independently execute
multi-step tasks, but with approval checkpoints for risky operations.

High autonomy does **not** mean unrestricted access. It means that once
a task and its permissions are established, an agent can carry out long
sequences of safe, authorized actions without repeatedly asking the
user.

## 2.3 Design principles

1.  **Local-first:** source code, workspace operations, orchestration,
    and persistence run locally by default.
2.  **Provider-neutral:** cloud and local models use the same model
    gateway.
3.  **Native interface:** use a native GUI framework rather than making
    a webview the primary application UI.
4.  **One shared runtime:** the IDE and Agent Command Center are
    surfaces over the same services.
5.  **First-party orchestration:** the application owns tasks, agents,
    dependencies, approvals, and recovery.
6.  **Capability-based tools:** agents access files, processes, Git,
    browsers, and other resources through controlled tool interfaces.
7.  **Durable execution:** task and session state survives process or
    application restarts.
8.  **Parallelism with isolation:** agents use separate workspaces;
    worktrees are not treated as security sandboxes.
9.  **Layered project intelligence:** combine syntax, symbols, search,
    graphs, and optional semantic retrieval.
10. **Interoperability:** ACP for agents; MCP for tools and context.
11. **Replaceable boundaries:** external libraries sit behind adapters
    where their maturity or APIs may change.
12. **Evidence-based complexity:** add vector databases, additional
    runtimes, or distributed services only when a measured need exists.

------------------------------------------------------------------------

# 3. Selected technology direction

## 3.1 High-level stack

  -----------------------------------------------------------------------
  Layer                               Recommended technology
  ----------------------------------- -----------------------------------
  Language                            Rust

  Async and process orchestration     Tokio

  Serialization                       Serde

  Diagnostics and tracing             tracing

  Native UI                           Iced

  Editor document model               ropey

  Text shaping/layout                 cosmic-text

  Syntax parsing                      Tree-sitter

  Language intelligence               LSP

  Debugging                           DAP

  Terminal emulation                  alacritty_terminal components

  PTY                                 portable-pty

  File watching                       notify

  Agent runtime candidate             Goose oi-kit

  Application orchestration           First-party Rust

  Model gateway                       First-party provider abstraction

  Additional provider candidate       Rig

  Agent interoperability              ACP Rust SDK

  Tool interoperability               MCP Rust SDK / RMCP

  Git                                 git2 plus native Git CLI fallback

  Workspace isolation                 Git worktrees

  Search                              Rust search layer; Tantivy for
                                      indexed text

  Symbol interchange                  SCIP

  Structural search                   ast-grep

  Persistence                         SQLite + WAL

  Browser automation                  Playwright

  Security                            Capability-based tool policy plus
                                      OS-specific sandbox adapters
  -----------------------------------------------------------------------

## 3.2 Native UI choice

**Recommended initial framework: Iced.**

> Superseded: §19 settles the shell on **GPUI** (Iced retained as
> fallback) for the GPU-rendered editor and graph surfaces. See §19.3.

Iced is a Rust-native GUI framework and is a reasonable fit for a
Rust-owned desktop shell: panes, menus, dialogs, command palette,
settings, notifications, and the Agent Command Center.

The editor should not be implemented as an ordinary text widget. Build a
dedicated editor surface with:

-   rope-backed document storage;
-   text shaping and layout;
-   syntax trees;
-   selections, cursors, and viewport management;
-   undo/redo;
-   diagnostics and inline annotations;
-   a document API shared with agents and language tooling.

Keep the document model independent of the UI framework. The screen is a
projection of the document state; it is not the authoritative document
itself.

**Alternative to evaluate:** Slint. It is a serious native Rust UI
option with declarative UI authoring, but its licensing has multiple
paths, including GPLv3 and a commercial licensing route. Iced is the
simpler initial licensing/product decision.

## 3.3 Agent runtime choice

**Prototype Goose oi-kit first.**

It is a Rust-first set of reusable agent components. Its conceptual
separation of state machine, operations, tools, model providers, and
context management is a strong fit for a host application that wants to
own the interface, policies, persistence, and orchestration.

Caveat: oi-kit has been described as alpha. Keep it behind an internal
adapter. Do not let oi-kit types leak into the whole application.

If it fails the required runtime tests, implement the core agent loop
in-house and reuse selected provider/tool components where appropriate.

## 3.4 One runtime, not several competing engines

Do not combine Goose, Cline, and OpenHands as three peer orchestration
engines.

Instead:

-   use one primary native runtime;
-   own the application-level task and agent model;
-   expose a stable runtime adapter;
-   use ACP to connect external agents;
-   study other implementations for design patterns.

------------------------------------------------------------------------

# 4. Component-by-component technology selection

## 4.1 Desktop and UI

  -----------------------------------------------------------------------
  Component               Selection               Responsibility
  ----------------------- ----------------------- -----------------------
  Native UI framework     Iced                    App shell, panes,
                                                  menus, dialogs, command
                                                  palette, notifications

  Editor text model       ropey                   Editable text buffers
                                                  and large-file handling

  Editor layout/rendering cosmic-text             Text shaping, layout,
                                                  glyph positioning

  Syntax parsing          Tree-sitter             Incremental syntax
                                                  trees, highlighting,
                                                  structural navigation

  Language intelligence   LSP client              Diagnostics,
                                                  completion, references,
                                                  rename, formatting,
                                                  code actions

  Debugging               DAP client              Breakpoints, stepping,
                                                  variables, debug
                                                  sessions

  Terminal                alacritty_terminal +    Terminal emulation and
                          portable-pty            PTY management

  File watching           notify                  Workspace changes and
                                                  index invalidation
  -----------------------------------------------------------------------

The document model must be authoritative. The editor, agents, LSP,
refactoring tools, and human editing all use the same document API.
Agents must not directly manipulate editor widgets.

## 4.2 Agent runtime and models

  -----------------------------------------------------------------------
  Component               Selection               Responsibility
  ----------------------- ----------------------- -----------------------
  Primary runtime         Goose oi-kit            Agent loop, operations,
  candidate                                       tools, providers,
                                                  context

  App orchestration       First-party Rust        Tasks, teams,
                                                  dependencies,
                                                  scheduling, approvals,
                                                  cancellation

  Model gateway           First-party abstraction Provider-neutral model
                                                  selection and routing

  Additional provider     Rig                     Evaluate for provider
  candidate                                       coverage or gaps

  Local inference         oi-kit-supported        Local model execution
                          inference and external  
                          local endpoints         

  External agent          ACP Rust SDK            Connect external coding
  integration                                     agents

  Tool/context            RMCP                    MCP clients and servers
  integration                                     
  -----------------------------------------------------------------------

### ACP versus MCP

-   **ACP:** IDE-to-agent communication. The application acts as an ACP
    client to connect external coding agents.
-   **MCP:** agent-to-tool/context interoperability. Exposes tools,
    resources, and prompts.
-   **Internal tool registry:** native path for first-party tools. Not
    every internal call needs MCP.

## 4.3 Workspace, execution, and source control

  -------------------------------------------------------------------------------
  Component               Selection                       Responsibility
  ----------------------- ------------------------------- -----------------------
  Git operations          git2 initially                  Status, diffs,
                                                          branches, commits,
                                                          worktrees

  Git fallback            Native Git process              Compatibility with
                                                          features not exposed
                                                          cleanly by bindings

  Agent isolation         Git worktrees                   Separate working
                                                          directories for
                                                          parallel tasks

  Process supervision     Rust process manager + OS       Launch, cancel,
                          adapters                        monitor, terminate
                                                          processes

  Linux restrictions      Landlock, namespaces, seccomp   Filesystem and process
                          adapters                        restrictions

  Windows restrictions    Job Objects,                    Process lifecycle and
                          restricted-token/AppContainer   access restrictions
                          evaluation                      

  macOS restrictions      Seatbelt profiles where         Process and filesystem
                          available                       restrictions

  Browser automation      Playwright                      Browser-based
                                                          verification and UI
                                                          testing

  File access             Internal capability-based       Scoped read/write and
                          filesystem service              audit trail
  -------------------------------------------------------------------------------

Worktrees isolate working directories and Git changes. They do not
prevent an agent from accessing other files, credentials, or processes
on the machine. Security enforcement must be separate.

## 4.4 Project intelligence and persistence

  -----------------------------------------------------------------------
  Component               Selection               Responsibility
  ----------------------- ----------------------- -----------------------
  Syntax and structure    Tree-sitter             Incremental parsing

  Text search             ignore + grep-searcher  Fast local search with
                          or equivalent           ignore rules

  Symbol index            SCIP ingestion + native Cross-file symbol
                          symbol database         relationships

  Structural search       ast-grep                AST-based search and
                                                  transformations

  Full-text index         Tantivy                 Indexed source, docs,
                                                  and project text

  Graph storage           SQLite relational       Dependencies,
                          tables initially        references, task links

  Vector retrieval        Optional abstraction    Semantic retrieval when
                                                  other methods are
                                                  insufficient

  Persistence             SQLite + WAL            Sessions, events,
                                                  tasks, approvals,
                                                  artifacts

  Serialization           Serde                   Typed data and protocol
                                                  payloads

  Async runtime           Tokio                   Async tasks, process
                                                  management, event
                                                  delivery

  Observability           tracing                 Structured diagnostics
  -----------------------------------------------------------------------

Do not start with a vector database. First implement symbol lookup,
lexical search, dependency traversal, and test discovery. Add embeddings
only if retrieval benchmarks demonstrate a material improvement.

------------------------------------------------------------------------

# 5. Repository adoption matrix

The following table distinguishes dependencies to adopt from projects to
study or prototype. Repository maturity and licenses should be rechecked
at the exact pinned revision before adoption.

  -------------------------------------------------------------------------------------------------------------------
  Repository                                                         Decision                Intended use
  ------------------------------------------------------------------ ----------------------- ------------------------
  [Goose / oi-kit](https://github.com/aaif-goose/goose)              Prototype first         Primary native
                                                                                             agent-runtime candidate

  [ACP Rust SDK](https://github.com/agentclientprotocol/rust-sdk)    Adopt                   External agent
                                                                                             connectivity

  [MCP Rust SDK /                                                    Adopt                   MCP clients and servers
  RMCP](https://github.com/modelcontextprotocol/rust-sdk)                                    

  [Tree-sitter](https://github.com/tree-sitter/tree-sitter)          Adopt                   Parsing and syntax
                                                                                             infrastructure

  [Rig](https://github.com/0xPlaygrounds/rig)                        Evaluate                Provider gateway
                                                                                             alternative/supplement

  [OpenHands Software Agent                                          Study                   Workspace abstraction
  SDK](https://github.com/OpenHands/software-agent-sdk)                                      and orchestration
                                                                                             patterns

  [Cline](https://github.com/cline/cline)                            Study                   Agent loop, sessions,
                                                                                             approvals, scheduling,
                                                                                             team workflows

  [Playwright](https://github.com/microsoft/playwright)              Adopt                   Browser automation and
                                                                                             verification

  [ast-grep](https://github.com/ast-grep/ast-grep)                   Adopt/evaluate          Structural code search
                                                                                             and transformations

  [SCIP](https://github.com/sourcegraph/scip)                        Adopt format            Symbol/reference index
                                                                                             interchange

  [Zoekt](https://github.com/sourcegraph/zoekt)                      Study                   Large-repository search
                                                                                             design

  [Salsa](https://github.com/salsa-rs/salsa)                         Evaluate                Incremental computation
                                                                                             and invalidation

  [Rowan](https://github.com/rust-analyzer/rowan)                    Evaluate                Lossless syntax trees if
                                                                                             needed for editor
                                                                                             features

  [Alacritty](https://github.com/alacritty/alacritty)                Study/adopt components  Terminal architecture
                                                                                             and parser components

  [worktree-manager](https://github.com/bejo-dev/worktree-manager)   Study                   Worktree lifecycle and
                                                                                             pooling ideas

  [Open Orchestrator](https://github.com/gitpcl/openorchestrator)    Study                   Multi-agent coordination
                                                                                             and conflict management

  [Awesome ADE](https://github.com/kyrolabs/awesome-ade)             Research index          Discover related agentic
                                                                                             development environments

  [WezTerm](https://github.com/wez/wezterm)                          Study                   GPU terminal and
                                                                                             multiplexer architecture

  [OpenAgent](https://github.com/samhu1/openagent)                   Study selectively       Local-first
                                                                                             multi-session interface
                                                                                             patterns

  [Codeintel](https://github.com/pghoshal/codeintel)                 Study                   Combination of search,
                                                                                             SCIP, AST, graph, and
                                                                                             MCP ideas
  -------------------------------------------------------------------------------------------------------------------

## 5.1 What to bring into the codebase

### Adopt as dependencies or protocol implementations

-   ACP Rust SDK
-   RMCP
-   Tree-sitter
-   Tokio
-   SQLite
-   Git bindings
-   Playwright integration
-   Search/indexing libraries

### Prototype behind adapters

-   Goose oi-kit
-   Rig
-   Salsa
-   Rowan
-   Local inference backends

### Study, do not embed initially

-   Cline SDK
-   OpenHands
-   Open Orchestrator
-   worktree-manager
-   Zoekt
-   Codeintel

## 5.2 oi-kit evaluation gate

Before committing to oi-kit, demonstrate:

1.  Start an agent with a cloud provider.
2.  Start another with a local provider.
3.  Stream agent and tool events into the UI.
4.  Pause for approval and resume without losing state.
5.  Cancel a running tool and terminate its process reliably.
6.  Persist and resume a session after restart.
7.  Inject custom filesystem, terminal, Git, and project-intelligence
    tools.
8.  Run two agents concurrently in separate workspaces.
9.  Recover from provider failure and malformed tool output.
10. Switch models without corrupting session history.

If this requires invasive forks or cannot meet reliability requirements,
implement the agent loop yourself and selectively reuse components.

## 5.3 Why Cline and OpenHands are study references

Cline's SDK separates a stateless agent loop from stateful
orchestration, session persistence, tools, and scheduling. This is
valuable design material, but the SDK is TypeScript/Node-oriented and
important packages have been labelled experimental.

OpenHands provides useful patterns for agent/workspace separation,
agent-server management, and multi-agent use cases. It is more
Python-centric and should remain an architectural reference unless a
specific capability justifies a separate service.

------------------------------------------------------------------------

# 6. Architecture overview

## 6.1 Unified application surfaces

The application has four major surfaces:

1.  **Development surface:** editor, explorer, terminal, Git, debugger,
    diagnostics.
2.  **Agent Command Center:** agents, tasks, plans, approvals, activity.
3.  **Project Intelligence:** symbols, dependencies, search, project
    context.
4.  **Task and Review Workspace:** diffs, tests, reviews, integration.

All surfaces share the same workspace, document model, task model, event
system, and services.

## 6.2 Architecture diagram

``` mermaid
flowchart TB
    subgraph UI["Unified Native Desktop Application"]
        DEV["Development Surface<br/>Editor · Explorer · Terminal · Git · Debugger"]
        AGENTUI["Agent Command Center<br/>Agents · Tasks · Plans · Approvals"]
        INTELUI["Project Intelligence<br/>Symbols · Dependencies · Search"]
        REVIEW["Task & Review Workspace<br/>Diffs · Tests · Reviews"]
    end

    SERVICES["Shared Application Services<br/>Workspace API · Document API · Event Bus · Commands · Notifications"]

    subgraph CORE["Core Rust Services"]
        ORCH["Agent Orchestration<br/>Planner · Scheduler · Agent Manager · Approvals"]
        INTEL["Project Intelligence<br/>Indexer · Symbol Graph · Retrieval · Context"]
        EXEC["Execution & Integrations<br/>Filesystem · Terminal · Git · Browser · LSP · DAP · MCP · ACP"]
        PERSIST["Persistence & Policy<br/>SQLite · Event Log · Artifacts · Permissions"]
        MODEL["Model Gateway<br/>Cloud Providers · Local Inference"]
    end

    OS["Operating System & Child Processes<br/>Git · Shells · LSP Servers · Model Servers · Browsers · Sandboxes"]

    DEV --> SERVICES
    AGENTUI --> SERVICES
    INTELUI --> SERVICES
    REVIEW --> SERVICES
    SERVICES --> ORCH
    SERVICES --> INTEL
    SERVICES --> EXEC
    SERVICES --> PERSIST
    ORCH --> MODEL
    ORCH --> EXEC
    ORCH --> INTEL
    ORCH --> PERSIST
    EXEC --> OS
    INTEL --> PERSIST
    PERSIST --> OS
```

## 6.3 Modular monolith, not microservices

Use a modular monolith with independently supervised execution
processes.

The core application should not need localhost network services to
communicate with its own subsystems. Most services should be Rust
modules/crates in one process.

External agents, terminals, language servers, model servers, and browser
automation can run as child processes with explicit lifecycle
management.

## 6.4 Critical service boundary

Agents must never control the GUI or arbitrary application internals
directly.

Use this pattern:

``` text
Agent
  ↓
Tool Registry
  ↓
Workspace / Document Service
  ↓
Filesystem or Editor Document Model
```

For example, an agent editing a file must use the document/workspace
API. It must not directly manipulate an editor widget or write to an
arbitrary UI buffer.

------------------------------------------------------------------------

# 7. Core subsystem design

## 7.1 Desktop application and editor

### Development surface

-   Multi-tab editor with split panes.
-   File explorer and project navigation.
-   Integrated terminal with multiple sessions.
-   Git changes, branches, worktrees, and commit history.
-   Problems and diagnostics.
-   Debugger panels.
-   Inline agent actions and diff previews.

### Agent Command Center

-   Agent cards showing task, model, state, and workspace.
-   Task dependency graph.
-   Agent event stream.
-   Approval queue.
-   Parallel task monitoring.
-   Pause, resume, cancel, and reassign controls.

### Project Intelligence

-   Symbol and dependency graph.
-   Search across source, documentation, and project history.
-   Context provenance: show where an agent obtained information.
-   Project conventions and architecture notes.

### Task and Review Workspace

-   Task-specific diffs.
-   Changed-file overview.
-   Test results.
-   Review comments.
-   Merge and integration controls.

The user should be able to select a task in the Command Center and jump
to its changes in the editor. A selected file or code range in the
editor should be attachable to a new agent task without manually copying
context.

## 7.2 Agent orchestration service

This is the most important first-party subsystem.

  -----------------------------------------------------------------------
  Module                              Responsibility
  ----------------------------------- -----------------------------------
  Task Manager                        Create tasks, maintain state,
                                      dependencies, priorities,
                                      acceptance criteria

  Planner                             Convert user intent into an
                                      executable plan

  Scheduler                           Determine which tasks can run
                                      concurrently

  Agent Manager                       Create, configure, monitor, and
                                      terminate agents

  Runtime Adapter                     Connect to oi-kit or another
                                      runtime

  Team Coordinator                    Manage delegation, shared task
                                      state, handoffs

  Approval Manager                    Handle permission requests and
                                      decisions

  Event Dispatcher                    Publish events to UI and
                                      persistence

  Recovery Manager                    Restore interrupted sessions and
                                      retry eligible operations

  Review Manager                      Request verification and manage
                                      integration readiness
  -----------------------------------------------------------------------

### Event-driven execution model

``` mermaid
flowchart TD
    A["TaskCreated"] --> B["PlanGenerated"]
    B --> C["PlanApproved"]
    C --> D["TaskScheduled"]
    D --> E["AgentAssigned"]
    E --> F["ToolExecutionRequested"]
    F --> G{"Approval required?"}
    G -- Yes --> H["User approval"]
    H --> I["Tool execution"]
    G -- No --> I
    I --> J["ToolExecutionCompleted"]
    J --> K["AgentTaskCompleted"]
    K --> L["ReviewRequested"]
    L --> M["ReviewPassed"]
    M --> N["IntegrationReady"]
```

Every transition should be persisted. The UI should reconstruct current
state from event history rather than depending on an agent process
remaining alive.

### Agent roles are assignments, not rigid classes

A lead, implementation agent, test agent, documentation agent, reviewer,
and integrator are useful patterns. They should be configurable
assignments or capabilities, not hardcoded agent species.

A single agent may perform multiple functions. A large task may require
several specialized agents. Parallelism should be determined by task
decomposition and conflict risk, not a fixed number of roles.

## 7.3 Agent/task data model

Keep these entities distinct:

  Entity        Meaning
  ------------- -----------------------------------------------------
  Project       Repository or workspace root
  Workspace     Working directory and permission scope
  Task          Unit of work with objective and acceptance criteria
  Agent         Execution identity and runtime configuration
  Session       Persistent conversation/execution history
  Assignment    Link between agent and task
  Artifact      File, patch, report, log, or other output
  Approval      Permission request and decision
  Event         Immutable record of an occurrence
  Integration   Bringing task changes into the primary branch

A task may involve several agents. An agent may work on several tasks
over time. A session can outlive a process. A workspace can be
associated with a task without being the task itself.

## 7.4 Workspace and execution service

Recommended arrangement:

``` text
Project
  ├── Main workspace
  │     └── Human editing and integration
  │
  ├── Task workspace A
  │     └── Git worktree A
  │           └── Agent A
  │
  ├── Task workspace B
  │     └── Git worktree B
  │           └── Agent B
  │
  └── Task workspace C
        └── Git worktree C
              └── Agent C
```

Each agent receives an explicit workspace assignment and execution
context.

Example Rust type:

``` rust
pub struct ExecutionContext {
    pub project_id: ProjectId,
    pub workspace_id: WorkspaceId,
    pub task_id: TaskId,
    pub agent_id: AgentId,
    pub permission_profile: PermissionProfile,
    pub cancellation: CancellationToken,
}
```

The tool registry must not accept arbitrary path or process access
without this context.

## 7.5 Project intelligence service

The indexing pipeline:

``` mermaid
flowchart TD
    A["Filesystem watcher"] --> B["File classifier"]
    B --> C["Ignore / exclusion rules"]
    C --> D["Tree-sitter parsing"]
    D --> E["Symbol extraction"]
    E --> F["SCIP / language-server data"]
    F --> G["Symbol and dependency graph"]
    G --> H["Full-text index"]
    H --> I["Context retrieval API"]
    I --> J["Agent context assembler"]
```

The context assembler should retrieve a bounded, task-relevant package
rather than dumping large parts of the repository into every model
prompt.

For a task involving an API endpoint, it might retrieve:

-   endpoint implementation;
-   request and response types;
-   relevant callers;
-   related tests;
-   owning modules;
-   architecture notes and conventions;
-   recent changes affecting those files.

Every retrieved item should retain provenance: file path, symbol, line
range or commit, index generation, and retrieval reason.

## 7.6 Application event system

Use typed internal events and durable persistence.

Examples:

-   `ProjectOpened`
-   `WorkspaceCreated`
-   `TaskCreated`
-   `PlanGenerated`
-   `AgentStarted`
-   `ToolCallRequested`
-   `ApprovalRequired`
-   `ApprovalGranted`
-   `ToolCallCompleted`
-   `FileChanged`
-   `IndexInvalidated`
-   `ReviewCompleted`
-   `TaskIntegrated`

The event bus can be in-process. Persist durable state transitions and
important tool execution records.

------------------------------------------------------------------------

# 8. Data model and persistence

Use SQLite with WAL mode as the initial local persistence foundation.

Suggested initial tables:

``` sql
projects
workspaces
tasks
task_dependencies
agents
agent_assignments
sessions
session_events
artifacts
approvals
tool_executions
workspace_changes
model_profiles
provider_credentials
project_symbols
project_edges
index_generations
```

Store event payloads as versioned JSON, but keep important queryable
fields---task ID, session ID, event type, timestamp, and status---in
ordinary columns.

### Persistence requirements

-   Durable event history.
-   Recoverable sessions.
-   Versioned schemas and migrations.
-   Explicit artifact storage.
-   Clear separation between secrets and ordinary configuration.
-   Index generation/version tracking.
-   Crash-safe task recovery.
-   No dependence on live agent processes for UI state reconstruction.

Keep credentials in the operating system's secure credential store where
available, not in plaintext project databases.

------------------------------------------------------------------------

# 9. Security and execution policy

## 9.1 Permission profiles

  -----------------------------------------------------------------------
  Profile                             Intended behavior
  ----------------------------------- -----------------------------------
  Trusted                             Broad access to an explicitly
                                      designated development workspace
                                      with audit

  Supervised                          Restricted filesystem/process
                                      access and approvals for risky
                                      operations

  Isolated                            OS/container sandbox with
                                      explicitly granted capabilities
  -----------------------------------------------------------------------

**Default: Supervised.**

## 9.2 Risk-based approvals

  Operation                             Suggested default
  ------------------------------------- ------------------------------
  Read project files                    Allow within assigned scope
  Edit assigned worktree                Allow
  Run tests                             Allow within policy
  Install packages                      Approval depending on policy
  Access credentials                    Explicitly restricted
  Delete files outside task workspace   Approval or deny
  Run privileged commands               Explicit approval
  Push, publish, deploy                 Separate approval gate

Each tool should declare:

-   input schema;
-   required capabilities;
-   risk level;
-   timeout;
-   cancellation behavior;
-   audit fields;
-   output limits.

Never allow the model to silently escalate permissions.

## 9.3 Platform-specific controls

-   **Linux:** evaluate Landlock, namespaces, and seccomp.
-   **Windows:** evaluate Job Objects, restricted tokens, and
    AppContainer.
-   **macOS:** evaluate Seatbelt sandbox profiles where available.

Do not make Docker mandatory. Local execution should work on the host
with restricted adapters. Containers can be an optional stronger
isolation backend.

------------------------------------------------------------------------

# 10. Model gateway and provider strategy

The application supports cloud and local models behind one provider
abstraction.

Conceptual Rust interface:

``` rust
#[async_trait]
pub trait ModelProvider: Send + Sync {
    async fn complete(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
    ) -> Result<ModelResponse, ModelError>;

    async fn stream(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
    ) -> Result<ModelStream, ModelError>;

    async fn capabilities(
        &self,
    ) -> Result<ModelCapabilities, ModelError>;
}
```

The exact streaming types should be adapted to the chosen
implementation. The important principle is that the agent runtime should
not be coupled to one provider SDK.

Support provider classes:

1.  Hosted API providers.
2.  OpenAI-compatible endpoints.
3.  Ollama-compatible local endpoints.
4.  llama.cpp-compatible local endpoints.
5.  In-process inference where supported.

Model profiles should include:

-   provider and model identifier;
-   context window;
-   tool-calling support;
-   structured-output support;
-   vision support;
-   streaming support;
-   maximum output size;
-   hosted cost metadata;
-   local memory/hardware requirements;
-   preferred task categories.

Do not assume all models have equal capabilities. Planner, coding, and
reviewer models may have different profiles. The scheduler should select
based on task requirements while allowing user override.

------------------------------------------------------------------------

# 11. Agent and tool interoperability

``` mermaid
flowchart TD
    ADE["Your ADE"]
    ORCH["Agent orchestration"]
    NATIVE["Native runtime"]
    ACP["ACP client"]
    OIKIT["oi-kit"]
    EXT["External coding agents"]
    TOOLS["Native tool registry"]
    MCP["MCP client"]
    FS["Filesystem"]
    TERM["Terminal"]
    GIT["Git"]
    EXTERNAL["External MCP tools"]

    ADE --> ORCH
    ORCH --> NATIVE
    ORCH --> ACP
    NATIVE --> OIKIT
    ACP --> EXT
    NATIVE --> TOOLS
    TOOLS --> FS
    TOOLS --> TERM
    TOOLS --> GIT
    ORCH --> MCP
    MCP --> EXTERNAL
```

ACP is the integration boundary for external agents. RMCP is the
integration boundary for external tools and resources. The internal tool
registry remains the native path for first-party tools.

------------------------------------------------------------------------

# 12. Suggested Rust workspace structure

``` text
ade/
├── Cargo.toml
├── Cargo.lock
├── deny.toml
├── crates/
│   ├── ade-app/
│   ├── ade-ui/
│   ├── ade-core/
│   ├── ade-events/
│   ├── ade-storage/
│   ├── ade-project/
│   ├── ade-editor/
│   ├── ade-terminal/
│   ├── ade-git/
│   ├── ade-agent/
│   ├── ade-agent-runtime/
│   ├── ade-models/
│   ├── ade-tools/
│   ├── ade-workspace/
│   ├── ade-execution/
│   ├── ade-policy/
│   ├── ade-intelligence/
│   ├── ade-indexer/
│   ├── ade-search/
│   ├── ade-acp/
│   ├── ade-mcp/
│   ├── ade-lsp/
│   ├── ade-dap/
│   └── ade-platform/
│
├── assets/
│   ├── icons/
│   ├── themes/
│   └── grammars/
├── migrations/
├── tests/
│   ├── integration/
│   ├── agent-runtime/
│   ├── workspace-security/
│   └── recovery/
└── docs/
    ├── architecture/
    ├── decisions/
    └── threat-model/
```

## 12.1 Dependency direction

The UI depends on application services, not directly on the agent
runtime, Git implementation, or database.

Agents depend on tool interfaces, not concrete operating-system APIs.

``` mermaid
flowchart TD
    APP["ade-app"] --> UI["ade-ui"]
    APP --> CORE["ade-core"]
    APP --> PLATFORM["ade-platform"]

    CORE --> AGENT["ade-agent"]
    CORE --> PROJECT["ade-project"]
    CORE --> WORKSPACE["ade-workspace"]
    CORE --> INTEL["ade-intelligence"]
    CORE --> STORAGE["ade-storage"]

    AGENT --> RUNTIME["ade-agent-runtime"]
    AGENT --> MODELS["ade-models"]
    AGENT --> TOOLS["ade-tools"]
    AGENT --> POLICY["ade-policy"]

    TOOLS --> WORKSPACE
    TOOLS --> GIT["ade-git"]
    TOOLS --> TERMINAL["ade-terminal"]
    TOOLS --> INTEL
```

Use traits at subsystem boundaries and concrete implementations inside
subsystems. Avoid creating traits for every small function or struct.

------------------------------------------------------------------------

# 13. Licensing audit checklist

This is a supply-chain process, not merely a check of each repository's
root `LICENSE` file. A permissive top-level license does not
automatically cover all dependencies, assets, optional components, or
model weights.

## 13.1 Initial license risk register

  -----------------------------------------------------------------------
  Project                 Initial position to     Required review
                          verify                  
  ----------------------- ----------------------- -----------------------
  Goose / oi-kit          Apache-2.0 declared in  Every crate, vendored
                          workspace metadata      dependency, model
                                                  runtime, and bundled
                                                  asset

  ACP Rust SDK            Verify exact license at SDK crates, generated
                          pinned revision         code, schemas,
                                                  dependencies

  RMCP                    Verify exact license    Macro crates,
                          and crate metadata      transports, auth
                                                  features, dependencies

  Iced                    MIT / Apache-2.0        Renderer, widgets,
                          project licensing       fonts, icons, bundled
                                                  assets

  Tree-sitter             MIT                     Each grammar repository
                                                  separately

  Rig                     Verify repository and   Provider adapters and
                          crate metadata          optional integrations

  Playwright              Apache-2.0              Browser binaries,
                                                  redistribution,
                                                  third-party notices

  ast-grep                Verify repository and   Parser grammars and
                          crate metadata          language components

  Alacritty components    Verify exact crate      Dependencies and copied
                          licenses                code

  Cline / OpenHands       Verify repository-wide  Dependencies, copied
                          and package notices     snippets, assets
  -----------------------------------------------------------------------

Do not treat this table as a completed legal audit. Recheck exact pinned
versions and package metadata before shipping.

## 13.2 Release checklist

-   [ ] Inventory every dependency, including optional and
    target-specific dependencies.
-   [ ] Pin release versions and Git dependencies to immutable commits.
-   [ ] Record source URLs and checksums.
-   [ ] Collect SPDX expressions and compare them with actual license
    files.
-   [ ] Review copyleft, weak-copyleft, attribution, patent, notice, and
    source-distribution obligations.
-   [ ] Inspect vendored crates, copied snippets, generated code,
    patches, and embedded binaries.
-   [ ] Audit fonts, icons, themes, images, and other UI assets.
-   [ ] Separate model weights from application code; record each
    model's license and restrictions.
-   [ ] Document Playwright browser binaries and bundled native
    executables.
-   [ ] Generate third-party notices for each release.
-   [ ] Generate a CycloneDX or SPDX SBOM.
-   [ ] Fail CI on unknown licenses, unapproved changes, missing
    notices, or unreviewed dependencies.
-   [ ] Maintain a human-reviewed exception register with owner,
    rationale, affected version, and review date.

## 13.3 Suggested tooling

-   `cargo-deny` --- license, advisory, and source policy checks.
-   `cargo about` --- third-party license report generation.
-   `cargo metadata` --- machine-readable dependency inventory.
-   SBOM generator --- CycloneDX or SPDX output.
-   Manual review --- assets, model weights, bundled executables, and
    copied code.

**Default policy:** prefer MIT, Apache-2.0, BSD, and similarly
permissive dependencies. Other licenses require explicit review. Do not
copy implementation code from GPL/AGPL projects into the codebase merely
because they are useful architectural references. Have counsel review
the actual distribution model before commercial release.

------------------------------------------------------------------------

# 14. Implementation roadmap

Build in six phases. Each phase should produce a usable application, not
just disconnected libraries.

## Phase 1 --- Native shell and workspace foundation

-   Iced application shell.
-   Project/workspace management.
-   File explorer and document model.
-   Basic code editor.
-   SQLite persistence and event system.
-   Git status and diff view.

**Deliverable:** native Rust IDE shell that opens, edits, saves, and
manages a repository.

## Phase 2 --- Single-agent execution

-   Model gateway.
-   oi-kit integration spike and runtime adapter.
-   Native tool registry.
-   Filesystem, terminal, and Git tools.
-   Approval manager.
-   Persistent agent sessions.

**Deliverable:** an agent can take a task, modify code in an assigned
workspace, run tests, and present a diff.

## Phase 3 --- Agent Command Center

-   Task manager and planner.
-   Scheduler.
-   Agent lifecycle management.
-   Event stream UI.
-   Pause/resume/cancel.
-   Approval queue.

**Deliverable:** multiple agent sessions can be supervised from one
unified interface.

## Phase 4 --- Parallel engineering

-   Git worktree manager.
-   Task dependency graph.
-   Agent workspace isolation.
-   Integration and conflict detection.
-   Independent review agents.
-   Test and verification reports.

**Deliverable:** several agents can work on separate parts of a project
concurrently.

## Phase 5 --- Project intelligence

-   Tree-sitter indexing.
-   Symbol and dependency graph.
-   SCIP ingestion.
-   Full-text search.
-   Context assembler.
-   Project memory and retrieval provenance.

**Deliverable:** agents can reason across a repository rather than only
respond to individual file prompts.

## Phase 6 --- Full autonomous engineering

-   ACP external agents.
-   MCP integrations.
-   Browser automation.
-   LSP and DAP integration.
-   Local model inference.
-   Advanced sandbox policies.
-   Automated test, review, and integration workflows.

**Deliverable:** a full local-first Agentic Development Environment.

------------------------------------------------------------------------

# 15. Architecture decisions and anti-patterns

## 15.1 Non-negotiable decisions

  -----------------------------------------------------------------------
  Decision                            Rule
  ----------------------------------- -----------------------------------
  Application model                   One unified desktop application

  Core language                       Rust

  UI                                  Native framework

  Runtime                             One primary native agent runtime
                                      behind an adapter

  Orchestration                       First-party subsystem

  Models                              Cloud and local behind one gateway

  Execution                           Local by default

  Parallelism                         Separate workspaces and explicit
                                      task dependencies

  Security                            Capability-based tool execution and
                                      OS-level enforcement

  Persistence                         Durable event history and
                                      recoverable sessions

  Intelligence                        Symbol-aware, lexical, graph, and
                                      optional semantic retrieval

  Interoperability                    ACP for agents, MCP for tools

  Extensibility                       Internal tool/plugin registry with
                                      explicit permissions
  -----------------------------------------------------------------------

## 15.2 Avoid

-   Building the entire IDE around a webview and trying to make it feel
    native.
-   Letting the agent runtime own the product database schema or task
    model.
-   Making MCP the only internal communication mechanism.
-   Treating Git worktrees as security boundaries.
-   Letting agents directly manipulate UI state.
-   Making a vector database mandatory.
-   Starting with a dozen rigid agent roles and a fixed hierarchy.
-   Making Docker a prerequisite.
-   Letting a model silently switch to a provider with different privacy
    or execution characteristics.
-   Introducing microservices before there is a measured need.
-   Allowing external runtime types to leak throughout the application.

------------------------------------------------------------------------

# 16. First vertical-slice milestone

The first milestone should be a vertical slice, not a polished editor or
an elaborate agent dashboard.

It must:

1.  Open a real repository.
2.  Display and edit a source file.
3.  Create a task from the UI.
4.  Launch one native agent using oi-kit.
5.  Give it a scoped workspace and a small set of tools.
6.  Let it modify a file and execute a test.
7.  Display live execution events.
8.  Pause for approval when it attempts a restricted operation.
9.  Persist the session and task.
10. Restart the application and recover the session and diff.

This validates the hardest architectural seam: the native IDE, agent
runtime, workspace manager, tool system, and persistence layer working
as one product.

If it works reliably, multi-agent orchestration becomes an extension of
a proven foundation rather than an attempt to coordinate several
unproven subsystems.

------------------------------------------------------------------------

# 17. Final technology shortlist

  -----------------------------------------------------------------------
  Area                                Recommended baseline
  ----------------------------------- -----------------------------------
  Core language                       Rust, Tokio, Serde, tracing

  Native UI                           Iced

  Editor                              Custom editor surface, ropey,
                                      cosmic-text

  Agent runtime                       Goose oi-kit behind an adapter;
                                      prototype gate

  Orchestration                       First-party Rust

  Model gateway                       Internal provider trait; oi-kit
                                      providers; Rig evaluation

  Interoperability                    ACP Rust SDK, RMCP

  Code intelligence                   Tree-sitter, SCIP, Tantivy, SQLite,
                                      ast-grep

  Execution                           Git worktrees, portable-pty,
                                      OS-specific sandbox adapters

  Verification                        Playwright, LSP, DAP, native test
                                      runners

  Persistence                         SQLite, WAL, versioned event log,
                                      filesystem artifacts
  -----------------------------------------------------------------------

## Final recommendation

Start with **Iced + a custom editor model + oi-kit behind an adapter**.

> Superseded by §19 (Finalized Technology Stack): GPUI shell,
> cosmic-text-only editor, first-party agent loop (oi-kit as adapter),
> rmcp 1.4, and the new graph-visualization subsystem.
Keep orchestration, workspace security, the task graph, and persistence
entirely first-party.

The highest-priority technical spike is oi-kit evaluation. Its
Rust-native architecture is promising, but its alpha status means the
runtime boundary must be proven before the rest of the application
depends on it.

------------------------------------------------------------------------

# 18. Repository links and research notes

## Primary candidates

-   [Goose / oi-kit](https://github.com/aaif-goose/goose)
-   [ACP Rust SDK](https://github.com/agentclientprotocol/rust-sdk)
-   [MCP Rust SDK](https://github.com/modelcontextprotocol/rust-sdk)
-   [Rig](https://github.com/0xPlaygrounds/rig)
-   [Cline](https://github.com/cline/cline)
-   [OpenHands Software Agent
    SDK](https://github.com/OpenHands/software-agent-sdk)

## Editor, parsing, and intelligence

-   [Iced](https://github.com/iced-rs/iced)
-   [Slint](https://github.com/slint-ui/slint)
-   [ropey](https://github.com/cessen/ropey)
-   [cosmic-text](https://github.com/pop-os/cosmic-text)
-   [Tree-sitter](https://github.com/tree-sitter/tree-sitter)
-   [Rowan](https://github.com/rust-analyzer/rowan)
-   [Salsa](https://github.com/salsa-rs/salsa)
-   [SCIP](https://github.com/sourcegraph/scip)
-   [Zoekt](https://github.com/sourcegraph/zoekt)
-   [ast-grep](https://github.com/ast-grep/ast-grep)
-   [Tantivy](https://github.com/quickwit-oss/tantivy)

## Execution, terminal, and browser

-   [Alacritty](https://github.com/alacritty/alacritty)
-   [WezTerm](https://github.com/wez/wezterm)
-   [Playwright](https://github.com/microsoft/playwright)
-   [worktree-manager](https://github.com/bejo-dev/worktree-manager)
-   [Open Orchestrator](https://github.com/gitpcl/openorchestrator)

## Additional research

-   [Awesome ADE](https://github.com/kyrolabs/awesome-ade)
-   [Codeintel](https://github.com/pghoshal/codeintel)
-   [OpenAgent](https://github.com/samhu1/openagent)

## Research caveat

Repository status, APIs, package boundaries, and licenses change. Before
adopting a dependency, inspect the exact upstream revision, release
activity, issue tracker, license files, Cargo metadata, transitive
dependencies, and platform support. The repository matrix is a research
shortlist and architecture recommendation, not a claim that every listed
project is production-ready or already approved for distribution.

------------------------------------------------------------------------

# 19. Finalized Technology Stack (Implementation Reference)

This is the authoritative stack used for implementation. **Where it
differs from §3.2, §4.1, §4.2, and §17, this section supersedes them.**
The earlier sections are retained as the research trail that produced
these decisions.

Selection rule for every dependency: **actively maintained, generally
≥1k stars (or official/first-party), stable enough to build on.** The
application is Rust-first and native (no webview/Electron); the owner
writes thin adapters and bridge services rather than re-implementing
mature primitives. Licenses and exact versions are still pinned per §13
before any release.

## 19.1 Decision overrides vs earlier sections

  -----------------------------------------------------------------------
  Area                    Earlier (tentative)     Finalized             Reason
  ----------------------- ----------------------- ----------------------- ------------------
  UI shell                Iced                    **GPUI** (Zed,         Editor + graph
                                                  standalone,           surfaces are
                                                  Apache-2.0)           GPU-rendered

  UI fallback             (none)                  Iced                  Lower-risk
                                                                        alternative

  Editor buffer           ropey + cosmic-text     **cosmic-text only**  Two competing
                                                                        text models is a
                                                                        rot risk

  Agent runtime           Goose oi-kit primary    **First-party loop**  Alpha runtime
                                                  (codex-rs as          should not be the
                                                  reference)            product spine

  MCP SDK                 RMCP (prototype)        **rmcp 1.4 adopt**    Official + stable

  Graph rendering         (omitted)               **New subsystem**     Two surfaces
                                                  (§19.5)               require it

  Windows sandbox         "evaluate"              **object-safety**     Primary OS is
                                                  named                 Windows
  -----------------------------------------------------------------------

## 19.2 Core platform crates

  -----------------------------------------------------------------------
  Concern                   Crate                         License
  ----------------------- ----------------------- -----------------------
  Async runtime             tokio                         MIT

  CPU-parallelism           rayon                         MIT/Apache

  Serialization             serde, serde_json             MIT/Apache

  Compact internal format   postcard / bitcode            MIT

  Library errors            thiserror                     MIT/Apache

  Binary/aggregate errors   anyhow                        MIT/Apache

  Tracing / logs            tracing, tracing-subscriber,  MIT
                            tracing-appender

  Optional APM/telemetry    opentelemetry + OTLP          Apache-2.0

  Config files              config / toml                 MIT/Apache

  App paths                 directories                   MIT/Apache

  Time                      time                          MIT/Apache

  Identifiers               uuid, ulid-rs                 MIT/Apache

  Global alloc (perf)       mimalloc / tikv-jemallocator  MIT
  -----------------------------------------------------------------------

## 19.3 UI shell and visual direction

**Primary: GPUI.** Extracted from Zed, now a standalone Apache-2.0 crate
with a crates.io release. It is built around a GPU scene graph and is
the framework a production code editor (Zed) renders on, giving
multi-window, keymap/focus/input, subpixel text, and immediate-mode
canvas for custom views out of the box. This is exactly what the
Development surface, dependency graph, and live event feed need.

**Widget/app-kit layer (evaluate):** gpui-component / gpui-kit
(Longbridge, Apache-2.0) for ready controls (tree, table, dialogs,
command palette, theming). Own what it lacks.

**Fallback:** Iced (MIT/Apache) if GPUI's ecosystem proves too thin; the
code editor core (§19.4) is framework-agnostic by design so this stays a
swap, not a rewrite.

Text/font plumbing shared with the editor: fontdb (font loading),
swash + cosmic-text (shaping/rasterization). No proprietary UI fonts; audit
bundled font and icon assets per §13.

### Visual direction from the mockup brief

The reference brief (Oboro, Cursor 3, Codeflow, TRAE) targets a dense,
professional, graph-forward, native IDE — not a chat sidebar. (Note: the
.docx contained only reference text/URLs; the mockup images did not
embed, so this maps the stated intent, not pixel layouts.)

  -----------------------------------------------------------------------
  Design target                 Implementation
  ----------------------------- -------------------------------------------
  High-density, keyboard-first  GPUI keymap + command palette
  IDE chrome                    (fuzzy matcher via `nucleo`)

  Dark, calm, token-based theme Own design-token system; runtime
                                theming; no hardcoded colors

  Strong editor focus,          custom editor surface (§19.4) +
  rearrangeable panels          GPUI dockable-pane layout

  Understandable parallel       Agent Command Center on GPUI graph +
  work at a glance              virtualized event stream (§19.5)

  Repository/architecture map   Project Intelligence graph view (§19.5)

  Evidence before integration   side-by-side diff + test-evidence review
                                pane (§19.11)

  Persistent cross-surface      shared event-bus subscription rendered as
  activity panel                an always-available GPUI overlay
  -----------------------------------------------------------------------

### 19.3.1 Visual design reference board

> The four mockup images are stored locally under
> `assets/ui-references/` (the original
> `agentic_ide_visual_design_reference_brief.docx` carried only external,
> signed reference URLs, no embedded images). Each is referenced by its
> source product for provenance. See
> [`assets/ui-references/README.md`](assets/ui-references/README.md).

**01 - Development (Core IDE)** - reference: Oboro IDE
(<https://oboro.dev/>)
![Development IDE](assets/ui-references/01-development-ide.jpg)

**02 - Agent Command Center** - reference: Cursor 3
(<https://www.cursor.com/>)
![Agent Command Center](assets/ui-references/02-agent-command-center.jpg)

**03 - Project Intelligence** - reference: Codeflow
(<https://tool.lu/fr_FR/library/3SE>)
![Project Intelligence](assets/ui-references/03-project-intelligence.jpg)

**04 - Task and Review Workspace** - reference: TRAE
(<https://www.trae.ai/>)
![Task and Review Workspace](assets/ui-references/04-task-review-workspace.jpg)

## 19.4 Editor core (Development surface)

  -----------------------------------------------------------------------
  Layer                   Crate / choice            Role
  ----------------------- ------------------------- -----------------------
  Document buffer +       cosmic-text               Authoritative rope,
  layout                                          shaping, editing

  Syntax                  tree-sitter +             Incremental trees,
                          tree-sitter-highlight     highlighting, indents

  Semantic intelligence   lsp-types + own           Diagnostics, completion,
                          JSON-RPC/tokio LSP client rename, references

  Debugging               DAP client (dap-types     Breakpoints, stepping,
                          + tokio)                  variables

  Derived/incremental     Salsa                     Recompute analysis,
                          engine                    symbol/dep state

  Editor control layer    **Owned (written by      Carets, multi-cursor,
                          you)**                    selection, folding,
                                                  inlays, viewport, IME
  -----------------------------------------------------------------------

The document model is the single source of truth. Editor UI, agents, LSP,
and refactors all go through the shared Document/Workspace API (§6.4).
Agents never touch editor widgets. ropey is **removed** — cosmic-text
owns the rope internally.

## 19.5 Graph visualization subsystem (NEW)

Required by Project Intelligence (Codeflow-style dependency/architecture
map) and the Agent Command Center task graph.

  -----------------------------------------------------------------------
  Concern            Choice                       Note
  ------------------ ---------------------------- -------------------------
  Graph model        petgraph (StableGraph/       Mature, in-memory
                     DiGraph)

  Layout             graphviz `dot` as a          Supervised child process
                     supervised subprocess        per §6.3; vendor a native
                                                  layout later

  Edge tessellation  lyon                         Smooth curves/arrows on
                                                  wgpu

  Node labels        cosmic-text                  Consistent text with
                                                  editor

  Canvas/rendering   GPUI custom view             Pan/zoom/hit-test on the
                                                  scene graph

  Provenance links   own                          Node → file/symbol/task
                                                  jump
  -----------------------------------------------------------------------

## 19.6 Terminal / PTY

alacritty_terminal (emulation, Apache-2.0) + portable-pty (WezTerm, MIT)
+ an owned process/PTY supervisor. Multiple terminal sessions per
workspace.

## 19.7 Agent runtime and orchestration

  -----------------------------------------------------------------------
  Element                Decision
  ---------------------- --------------------------------------------------
  Agent loop spine       **First-party Rust**: state machine, tool
                         dispatch, approval gates, cancellation

  Reference impl         codex-rs (openai/codex) — study; selectively
                         reuse; mature Rust runtime with Thread/Turn +
                         sandboxing

  Component candidates   goose oi-kit, swiftide — behind adapters, not the
                         spine

  Orchestration          First-party: task graph (petgraph), planner,
                         scheduler, team coordinator, approval manager
                         (§7.2)

  Durability             Event-sourced sessions persisted to SQLite (§8);
                         UI rebuilt from event history

  Context compaction     Owned summarization/rolling-context strategy for
                         long autonomous runs

  Behavioral evals       Replayable scenario harness to guard runtime
                         swaps / model changes
  -----------------------------------------------------------------------

## 19.8 Model gateway

Own `ModelProvider` trait (§10) is the seam. Behind it:

  -----------------------------------------------------------------------
  Need                    Crate / approach
  ----------------------- -------------------------------------------------
  Provider breadth        rig (or lighter: genai) behind the trait

  OpenAI-compatible       own adapter

  Local server            Ollama adapter

  In-process inference    mistral.rs (turnkey local tool-calling);
                          candle / burn for lower level

  Structured output       schemars / jsonschema

  Capability profiles     per §10 (context, tools, vision, cost, VRAM)
  -----------------------------------------------------------------------

## 19.9 Interoperability

  -----------------------------------------------------------------------
  Protocol          Crate                Decision
  ----------------- -------------------- ----------------------------------
  MCP (tools)       rmcp (v1.4 stable)   Adopt

  ACP (agents)      agentclientprotocol  Adopt behind adapter; note
                    rust-sdk             distinct from IBM's unrelated
                                         "Agent Communication Protocol"

  Internal tools    native registry      First-party fast path (§4.2)
  ----------------- -------------------- ----------------------------------
  -----------------------------------------------------------------------

## 19.10 Project intelligence and indexing

tree-sitter (syntax) + SCIP ingestion (via prost protobuf) + Tantivy
(full-text) + ast-grep (structural) + ignore / grep-regex / grep-searcher
(lexical search) + walkdir. Salsa drives incremental invalidation from
file-watcher events. **Vector retrieval stays optional** (§4.4): add
embeddings only on measured retrieval gain, using the model gateway for
the embedder.

## 19.11 Git, worktrees, and diff/review

  -----------------------------------------------------------------------
  Concern               Choice
  --------------------- --------------------------------------------------
  Git operations        git2 (primary) + native git CLI fallback

  Git (watch)           gix — consider later for pure-Rust worktree plumbing

  Workspace isolation   Git worktrees (first-party manager; study
                        bejo-dev/worktree-manager)

  Cheap file copies     reflink (CoW for workspaces/artifacts)

  Diff engine           similar (or imara-diff for large diffs)

  Review surface        side-by-side diff + test/build evidence +
                        checkpoint restore (§7.1, TRAE reference)
  -----------------------------------------------------------------------

Worktrees are working-directory isolation only, never a security
boundary (§9).

## 19.12 Persistence

  -----------------------------------------------------------------------
  Concern            Choice
  ------------------ -----------------------------------------------------
  Database           SQLite via rusqlite (bundled), WAL mode

  Migrations         refinery or sqlx migrations; versioned schema

  Events             append-only, versioned; JSON payloads with key
                     columns queryable (§8)

  Artifacts          filesystem + content-addressed (sha2), reflinked

  Secrets            keyring (OS credential store), never plaintext

  Future sync        design event schema CRDT-friendly; optional
                     later: loro / automerge / cr-sqlite
  -----------------------------------------------------------------------

## 19.13 Security and sandbox (platform)

  -----------------------------------------------------------------------
  Platform         Mechanism
  ---------------- -------------------------------------------------------
  Windows (primary) object-safety — restricted tokens, AppContainer,
                   capability SIDs, job objects

  Linux            landlock crate + seccomp (libseccomp), namespaces

  macOS            Seatbelt sandbox-exec profiles

  Cross-platform   wasmtime / Spin — Wasm-component tools, deny-by-
  strong isolation default capability sandbox (optional backend)

  Enforcement      Capability-based tool registry + risk-based approvals
                   (§9.1–§9.2) in every layer
  -----------------------------------------------------------------------

Docker is not mandatory (§9.3).

## 19.14 Verification, testing, and CI

  -----------------------------------------------------------------------
  Area        Tools
  ----------- -----------------------------------------------------------
  Unit/prop   cargo test, cargo-nextest, proptest, insta (snapshots)
  Perf        criterion (editor + graph render budgets)
  Browser     Playwright (subprocess/driver) for UI verification
  Lint/CI     cargo fmt, clippy, cargo-deny (licenses/advisories),
              cargo-audit
  -----------------------------------------------------------------------

## 19.15 Build, packaging, distribution

No Electron/webview. Use cargo-dist for release automation. Platform
bundles: Windows MSI/MSIX (WiX) + Authenticode signing; macOS .app/.dmg
(cargo-bundle) + notarization; Linux AppImage/deb. Ship a CycloneDX/SPDX
SBOM and third-party notices per §13.2.

## 19.16 Ownership boundary (build vs borrow)

  -----------------------------------------------------------------------
  You own / write                       Borrow / adopt
  ------------------------------------- ----------------------------------
  Editor control layer                  GPUI, cosmic-text, tree-sitter,
  Document/Workspace API                lsp-types, alacritty_terminal,
  Agent loop + orchestration            portable-pty
  Task graph + scheduler                petgraph, lyon, graphviz(dot)
  Platform sandbox adapters             object-safety, landlock, wasmtime
  Model gateway trait                   rmcp, ACP rust-sdk
  Persistence/event schema              rusqlite, refinery, keyring
  Graph + Command Center views          rig/genai, mistral.rs
  Project-intelligence assembler        Tantivy, SCIP, ast-grep, Salsa
  Visual theming/tokens                 git2, reflink, similar
  -----------------------------------------------------------------------

## 19.17 Final pinned shortlist (supersedes §17)

  -----------------------------------------------------------------------
  Area             Baseline
  ---------------- -------------------------------------------------------
  Language/runtime Rust, tokio, serde, tracing, thiserror/anyhow

  Shell            GPUI (fallback Iced); gpui-component evaluated

  Editor           cosmic-text + tree-sitter + own LSP/DAP clients

  Graph viz        petgraph + lyon + graphviz(dot) on GPUI

  Agent runtime    First-party loop (codex-rs reference); oi-kit/swiftide
                   as adapters

  Models           Own trait; rig/genai; mistral.rs/candle local

  Interop          rmcp 1.4, ACP rust-sdk

  Intelligence     tree-sitter, SCIP, Tantivy, ast-grep, Salsa

  Git/workspace    git2 + git CLI, worktrees, reflink, similar

  Terminal         alacritty_terminal + portable-pty

  Persistence      rusqlite (SQLite/WAL), refinery, keyring

  Security         object-safety / landlock+seccomp / seatbelt /
                   wasmtime+Spin

  Verification     Playwright, cargo-nextest, proptest, criterion

  Packaging        cargo-dist, WiX/cargo-bundle, SBOM
  -----------------------------------------------------------------------

## 19.18 First implementation spikes (de-risk before committing)

1.  GPUI + cosmic-text + tree-sitter: open a 50k-line file, 60fps
    scroll, drive LSP diagnostics + an inline diff overlay. Validates
    §19.3–§19.4.
2.  petgraph + lyon + `dot`: render a real dependency graph with
    pan/zoom/hit-test. Validates §19.5.
3.  First-party loop vs oi-kit, both against a codex-rs-style
    tool/approval/resume test. Validates §19.7.
4.  object-safety: confine a build subprocess (filesystem + process
    restrictions) on Windows. Validates §19.13.

## 19.19 POC scope (build-now vs defer)

The proof-of-concept validates the §16 vertical slice only: open a real
repo, edit a file, run **one** agent with a small scoped toolset behind
an approval gate, and recover the session + diff after a restart. Keep
the surface area minimal; defer anything that is not on that critical
seam.

### Build now (POC spine)

  -----------------------------------------------------------------------
  Concern            Pick
  ------------------ ------------------------------------------------------
  Runtime            Rust + tokio

  Shell              GPUI (Iced fallback)

  Editor             cosmic-text + tree-sitter + own control layer

  Shared model       Document/Workspace API (agents edit through it)

  Terminal           alacritty_terminal + portable-pty

  Agent loop         First-party (codex-rs reference); oi-kit adapter

  Models             Own `ModelProvider` trait + rig (1 cloud, 1 Ollama)

  Tools              Native registry: filesystem, terminal, git

  Git                git2 + git CLI (single worktree is fine)

  Persistence        rusqlite (SQLite/WAL) + refinery + keyring

  Security           Capability-scoped "Supervised" tool policy + approval
                     gate

  Diff/review        similar

  Plumbing           thiserror/anyhow, config/toml, tracing
  -----------------------------------------------------------------------

### Defer (post-POC phases)

-   **Graph visualization** (petgraph + lyon + graphviz `dot`) — Command
    Center / Intelligence graph views use a plain event list/feed in the
    POC.
-   **Project intelligence indexing** — SCIP, Tantivy, ast-grep, Salsa
    (Phase 5); rely on the live LSP for the POC.
-   **Interoperability** — rmcp (MCP) and the ACP SDK come after the
    native loop works.
-   **Verification/debug breadth** — Playwright, DAP, multi-agent
    scheduling, parallel worktrees, advanced OS sandboxing
    (object-safety/landlock/wasmtime).
-   **Local in-process inference** — mistral.rs/candle; the POC uses an
    Ollama HTTP endpoint instead.

### POC acceptance criteria

1.  Opens a real repository and displays/edits a source file at
    acceptable frame rate.
2.  One agent takes a task, edits a file **through the Document API**,
    and runs a test via the terminal tool.
3.  A restricted operation raises an approval gate; approving resumes
    without lost state.
4.  Live agent/tool events stream into the UI.
5.  Session + task + diff persist to SQLite; restarting the app
    reconstructs them without a live agent process.

**One-line POC stack:** Rust + tokio + GPUI + cosmic-text + tree-sitter
+ alacritty_terminal/portable-pty + first-party agent loop
(codex-rs-referenced) + own model trait over rig + rusqlite/WAL event
log + git2 + similar + keyring; MCP/ACP, graph viz, indexing, and
advanced sandboxing held back.

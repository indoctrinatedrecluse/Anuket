# Demo Workspace

A tiny polyglot project that exists so Anuket has something realistic to
scan, graph, edit and review. It is not meant to be a production application.

| Path | Language | Purpose |
| --- | --- | --- |
| `src/main.rs` | Rust | CLI entry point wiring the agent loop to the journal store |
| `src/lib.rs` | Rust | Library root |
| `src/agent.rs` | Rust | Minimal plan/act loop with tool gating |
| `src/storage.rs` | Rust | Append-only JSONL journal |
| `scripts/check.py` | Python | Consistency checker for data and web assets |
| `web/app.ts` | TypeScript | Small UI controller for the journal viewer |
| `web/styles.css` | CSS | Styling for the viewer |
| `data/schema.sql` | SQL | Journal and task tables |
| `docs/notes.md` | Markdown | Design notes |

## Try it with Anuket

From the repository root:

```powershell
cargo run -p anuket-app --features gpui-shell -- `
  examples/demo-workspace `
  --auto-approve `
  --prompt "Add a health-check note and verify the workspace" `
  --title "Demo: workspace notes" `
  --ui
```

The scripted provider writes `anuket-demo/hello.txt`, requests approval for a
short command and records the whole session in SQLite so every Anuket surface
has real data to show. See `../README.md` for the full walkthrough.
